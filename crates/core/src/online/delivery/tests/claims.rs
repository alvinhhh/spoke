//! Durable ownership can change while the network is busy.
use super::*;

#[test]
fn quit_during_submission_keeps_the_claim_until_the_answer_is_saved() {
    struct QuitOnSend<'a>(&'a Fixture, &'a Cancel);
    impl Transport for QuitOnSend<'_> {
        fn execute(&self, request: WireRequest) -> Reply {
            let mut server = self.0.server();
            let before = server.sends();
            let result = server.answer(&request);
            if server.sends() > before {
                assert!(!self.0.engine.as_ref().unwrap().try_stop_delivery());
                self.1.store(true, Ordering::Release);
            }
            result
        }
    }

    each(|mut f| {
        let draft = f.draft();
        f.queue(&draft);
        let cancel = Cancel::default();
        let engine = f.engine.as_ref().unwrap();
        let client = Client::with_transport(f.account.clone(), QuitOnSend(&f, &cancel)).unwrap();
        let result = engine.send_next_with(&f.account.id, &client, &cancel, |_| {
            assert!(!engine.try_stop_delivery());
            Ok(Default::default())
        });
        assert_eq!(result, Err(Error::Cancelled));
        assert_eq!((f.state(), f.server().sends()), (None, 1));
        assert!(engine.try_stop_delivery());
        f.restart();
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
    });
}

#[test]
fn quit_leaves_unclaimed_mail_queued_until_the_next_launch() {
    each(|mut f| {
        let draft = f.draft();
        f.queue(&draft);
        let engine = f.engine.as_ref().unwrap();
        // A background import can own the store without making quit wait.
        {
            let _busy = engine.lock().unwrap();
            assert!(engine.try_stop_delivery());
        }
        assert!(engine.try_stop_delivery());
        engine
            .send_next(&f.account.id, &f.client(), &Cancel::default())
            .unwrap();
        assert_eq!(f.state().as_deref(), Some("queued"));
        assert_eq!(f.server().sends(), 0);
        f.restart();
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
    });
}

#[test]
fn a_worker_that_lost_its_claim_cannot_submit() {
    each(|f| {
        let draft = f.draft();
        f.queue(&draft);
        f.engine
            .as_ref()
            .unwrap()
            .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |job| {
                assert!(f.mailbox(|m| m.confirm_sent(&job.internet_id)).unwrap());
                Ok(Default::default())
            })
            .unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state(), None);
    });
    each(|f| {
        let mut draft = f.draft();
        f.queue(&draft);
        f.engine
            .as_ref()
            .unwrap()
            .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |job| {
                f.mailbox(|m| {
                    assert!(m.claim(now() + 1000).unwrap().is_none());
                    m.abandon(&draft.id, &job.internet_id, true).unwrap();
                    draft.revision += 1;
                    draft.body.push_str(" Please wait for my call.");
                    m.save(&draft, now()).unwrap();
                });
                Ok(Default::default())
            })
            .unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state(), None);
        assert_eq!(f.mailbox(|m| m.draft(&draft.id)), Ok(Some(draft)));
    });
}

#[test]
fn a_live_graph_draft_does_not_prevent_sending_a_recovered_edit() {
    let f = Fixture::new(Provider::Graph);
    let source = f.uploaded();
    let mut local = source.clone();
    local.body.push_str(" Move us to Friday.");
    let copy = f.mailbox(|m| m.recover_draft(local, ME, now())).unwrap();
    f.queue(&copy);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 1);
    assert_eq!(f.state(), None);
    assert_eq!(f.mailbox(|m| m.draft(&source.id)), Ok(Some(source)));
}

#[test]
fn a_late_save_supplies_the_immutable_id_for_a_missing_graph_copy() {
    let mut f = Fixture::new(Provider::Graph);
    let draft = f.draft();
    let upload = f.mailbox(|m| m.claim_draft(now())).unwrap().unwrap();
    f.queue(&draft);
    f.mailbox(|m| {
        let send = m.claim(now()).unwrap().unwrap();
        assert!(send.copy.is_some());
        m.settle(&send, SendOutcome::Missing).unwrap();
        m.settle_draft(
            &upload,
            DraftOutcome::Saved(r#"{"id":"item1","revision":"v1"}"#),
            now(),
        )
        .unwrap();
        m.abandon(&draft.id, &send.internet_id, true).unwrap();
    });
    f.restart();
    f.mailbox(|m| m.retry_draft(&draft.id)).unwrap();
    f.assert_missing_review_required(&draft);
    f.queue_after_review(&draft);
    let next = f.mailbox(|m| m.claim(now())).unwrap().unwrap();
    assert_eq!(next.missing_copies.len(), 1);
    assert_eq!(next.missing_copies[0].item.as_deref(), Some("item1"));
}

#[test]
fn losing_the_source_of_a_replacement_requires_an_explicit_decision() {
    for provider in [Provider::Gmail, Provider::Graph] {
        let mut f = Fixture::new(provider);
        let source = f.uploaded();
        let copy = f
            .mailbox(|m| m.recover_draft(source.clone(), ME, now()))
            .unwrap();
        f.queue(&copy);
        // Gmail can discard both the original ID and its original-ID
        // header. A Graph draft can be purged before the next delta.
        f.server().change(if provider == Provider::Gmail {
            Change::Renamed
        } else {
            Change::Deleted
        });
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        f.restart();
        let uncertain = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        assert!(!uncertain.submitted);
        assert_eq!(
            f.mailbox(|m| m.abandon(&copy.id, &uncertain.internet_id, false)),
            Err(spoke_store::Error::Uncertain)
        );
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(
            f.mailbox(|m| m.abandon(&copy.id, &uncertain.internet_id, true)),
            Ok(copy.clone())
        );
        f.restart();
        f.assert_missing_review_required(&copy);
        f.queue_after_review(&copy);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
    }
}

/// The original is waiting locally. Only its recovered copy has reached
/// the remote Drafts folder, where a different client can send it.
fn uploaded_child(f: &Fixture) -> Draft {
    let original = f.draft();
    f.queue(&original);
    f.mailbox(|m| m.recover_draft(original.clone(), ME, now() - 20))
        .unwrap();
    f.engine
        .as_ref()
        .unwrap()
        .push_changes(&f.account.id, &f.client(), &Cancel::default())
        .unwrap();
    assert_eq!(f.server().drafts(), 1);
    assert_eq!(f.server().sends(), 0);
    original
}

#[test]
fn the_original_checks_its_uploaded_child_before_submitting() {
    for sent in [false, true] {
        each(|mut f| {
            let original = uploaded_child(&f);
            if sent {
                f.server().change(Change::Sent);
            }
            f.restart();
            f.push().unwrap();
            assert_eq!(f.server().sends(), usize::from(!sent));
            if sent {
                assert_eq!(f.state().as_deref(), Some("failed"));
                assert_eq!(f.mailbox(|m| m.draft(&original.id)), Ok(Some(original)));
            }
        });
    }
}

#[test]
fn partial_proof_of_a_related_send_can_never_release_the_other_draft() {
    for child_sent in [false, true] {
        for missing_body in [false, true] {
            for during_send in [false, true] {
                each(|mut f| {
                    let waiting = if child_sent {
                        uploaded_child(&f)
                    } else {
                        let source = f.uploaded();
                        let copy = f.mailbox(|m| m.recover_draft(source, ME, now())).unwrap();
                        f.queue(&copy);
                        copy
                    };
                    f.server().change(Change::Sent);
                    let deliver = || {
                        let item = f.server().items[0].clone();
                        let meta = if f.server().graph {
                            item.graph()
                        } else {
                            item.gmail()
                        };
                        let mut sent = f.client().message(meta["id"].as_str().unwrap()).unwrap();
                        assert!(!sent.bcc.is_empty());
                        if missing_body {
                            sent.body.clear();
                            sent.labels.push("spoke:body-unavailable".into());
                        } else {
                            sent.bcc.clear();
                        }
                        f.mailbox(|m| {
                            m.apply(
                                &Page {
                                    messages: vec![sent],
                                    ..Page::default()
                                },
                                None,
                            )
                        })
                        .unwrap();
                        f.server().items.clear();
                    };
                    if during_send {
                        f.engine
                            .as_ref()
                            .unwrap()
                            .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |_| {
                                deliver();
                                Ok(Default::default())
                            })
                            .unwrap();
                    } else {
                        deliver();
                        f.restart();
                        f.push().unwrap();
                    }
                    assert_eq!(f.server().sends(), 0);
                    assert_eq!(f.state().as_deref(), Some("uncertain"));
                    assert_eq!(f.mailbox(|m| m.draft(&waiting.id)), Ok(Some(waiting)));
                });
            }
        }
    }
}

#[test]
fn discarding_the_original_only_releases_a_copy_after_confirmed_deletion() {
    for missing in [true, false] {
        let mut f = Fixture::new(Provider::Gmail);
        let source = f.uploaded();
        let copy = f
            .mailbox(|m| m.recover_draft(source.clone(), ME, now()))
            .unwrap();
        f.mailbox(|m| m.discard(&source.id)).unwrap();
        if missing {
            f.server().change(Change::Renamed);
        }
        f.push().unwrap();
        f.restart();
        f.queue(&copy);
        f.push().unwrap();
        assert_eq!(f.server().sends(), usize::from(!missing));
        if missing {
            assert_eq!(f.state().as_deref(), Some("uncertain"));
        }
    }
}

#[test]
fn a_replacement_tracks_the_first_upload_even_if_it_was_copied_offline() {
    for lost in [false, true] {
        each(|mut f| {
            let source = f.draft();
            let copy = f
                .mailbox(|m| m.recover_draft(source.clone(), ME, now()))
                .unwrap();
            f.push().unwrap();
            assert_eq!(f.server().drafts(), 1);
            f.restart();
            f.server()
                .change(if lost { Change::Deleted } else { Change::Sent });
            f.queue(&copy);
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0);
            assert_eq!(
                f.state().as_deref(),
                Some(if lost { "uncertain" } else { "failed" })
            );
        });
    }
}

#[test]
fn partial_proof_of_the_original_draft_must_be_reviewed_before_retry() {
    each(|mut f| {
        let source = f.uploaded();
        f.server().change(Change::Sent);
        let item = f.server().items[0].clone();
        let meta = if f.server().graph {
            item.graph()
        } else {
            item.gmail()
        };
        let mut sent = f.client().message(meta["id"].as_str().unwrap()).unwrap();
        sent.body.clear();
        sent.labels.push("spoke:body-unavailable".into());
        f.mailbox(|m| {
            m.apply(
                &Page {
                    messages: vec![sent],
                    ..Page::default()
                },
                None,
            )
        })
        .unwrap();
        f.server().items.clear();
        f.restart();
        f.queue_after_review(&source);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        let pending = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        assert!(!pending.submitted);
        f.mailbox(|m| m.abandon(&source.id, &pending.internet_id, true))
            .unwrap();
        f.queue_after_review(&source);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
    });
}

#[test]
fn a_contradictory_sender_cannot_confirm_delivery_or_approve_the_copy() {
    each(|mut f| {
        let source = f.uploaded();
        let copy = f
            .mailbox(|m| m.recover_draft(source.clone(), ME, now()))
            .unwrap();
        f.server().change(Change::OtherSender);
        f.server().change(Change::Sent);
        f.queue(&copy);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        let open = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        assert!(!open.submitted);
        f.restart();
        f.mailbox(|m| m.abandon(&copy.id, &open.internet_id, true))
            .unwrap();
        f.assert_missing_review_required(&copy);
        f.queue_after_review(&copy);
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
        let delivered = f.server().items.last().unwrap().mime.clone();
        assert!(delivered.contains(ME));
        assert!(!delivered.contains("office@northwind.example"));
    });
}

#[test]
fn an_upload_that_finishes_during_preflight_must_be_checked_before_submit() {
    each(|mut f| {
        let source = f.draft();
        let copy = f
            .mailbox(|m| m.recover_draft(source.clone(), ME, now()))
            .unwrap();
        f.queue(&copy);
        f.engine
            .as_ref()
            .unwrap()
            .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |job| {
                assert!(job.missing_copies.is_empty());
                let upload = f.mailbox(|m| m.claim_draft(now())).unwrap().unwrap();
                assert_eq!(upload.delivery.draft.id, source.id);
                f.mailbox(|m| {
                    m.settle_draft(
                        &upload,
                        DraftOutcome::Saved(r#"{"id":"gone","revision":"v1"}"#),
                        now(),
                    )
                })
                .unwrap();
                Ok(Default::default())
            })
            .unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("queued"));
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("uncertain"));
    });
}

#[test]
fn an_edited_copy_in_the_feed_stops_the_pending_version_even_if_sent_search_lags() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Moment {
        Queued,
        Preparing,
        Retry,
    }
    for replacement in [false, true] {
        for moment in [Moment::Queued, Moment::Preparing, Moment::Retry] {
            each(|mut f| {
                let original = f.uploaded();
                let local = if replacement {
                    f.mailbox(|m| m.recover_draft(original.clone(), ME, now()))
                        .unwrap()
                } else {
                    f.server().change(Change::Touched);
                    f.hear(false);
                    original
                };
                f.server().change(Change::Rewritten);
                f.server().change(Change::Sent);
                if !replacement {
                    f.push().unwrap();
                    assert_eq!(f.trouble().as_deref(), Some("missing"));
                }
                f.queue_after_review(&local);
                let report = || {
                    f.hear(true);
                    // Simulate a stale Sent index without losing the feed evidence.
                    f.server().items.clear();
                };
                match moment {
                    Moment::Queued => report(),
                    Moment::Preparing => f
                        .engine
                        .as_ref()
                        .unwrap()
                        .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |_| {
                            report();
                            Ok(Default::default())
                        })
                        .unwrap(),
                    Moment::Retry => {
                        let job = f.mailbox(|m| m.claim(now())).unwrap().unwrap();
                        report();
                        f.mailbox(|m| m.settle(&job, SendOutcome::Retry { at: now() - 1 }))
                            .unwrap();
                    }
                }
                f.restart();
                f.push().unwrap();
                let case = format!("{:?} {replacement} {moment:?}", f.account.provider);
                assert_eq!(f.server().sends(), 0, "{case}");
                assert_eq!(f.state().as_deref(), Some("uncertain"), "{case}");
                let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
                assert_eq!(
                    f.mailbox(|m| m.abandon(&local.id, &held.internet_id, false)),
                    Err(spoke_store::Error::Uncertain)
                );
                assert_eq!(
                    f.mailbox(|m| m.abandon(&local.id, &held.internet_id, true)),
                    Ok(local.clone())
                );
                f.restart();
                f.queue_after_review(&local);
                f.push().unwrap();
                assert_eq!(f.server().sends(), 1, "{case}");
            });
        }
    }
}
