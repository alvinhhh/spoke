use super::*;
use spoke_store::{QueueOptions, tracking::Settings};

fn scheduled(f: &Fixture) -> Draft {
    let mut d = f.draft();
    d.to = "maya@example.net, lee@example.net".into();
    d.bcc.clear();
    d.revision += 1;
    f.mailbox(|m| m.save(&d, now() - 55)).unwrap();
    f.push().unwrap();
    assert_eq!(f.server().drafts(), 1);
    f.mailbox(|m| {
        m.queue_separately(
            &d,
            now() - 40,
            QueueOptions::default(),
            2,
            &Settings::default(),
        )
    })
    .unwrap();
    d
}

#[test]
fn a_saved_provider_draft_is_removed_before_either_separate_message_can_send() {
    each(|mut f| {
        let d = scheduled(&f);
        f.server().calls.clear();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.server().drafts(), 0);
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
        assert!(f.mailbox(|m| m.draft(&d.id).unwrap()).is_none());
        f.restart();
        f.push().unwrap();
        f.push().unwrap();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 2);
        assert!(f.mailbox(|m| m.outbox().unwrap()).is_empty());
        let server = f.server();
        let mut recipients = server
            .items
            .iter()
            .filter(|mail| mail.folder == "sent")
            .map(|item| spoke_sync::parse_mime(item.mime.as_bytes()).unwrap().to)
            .collect::<Vec<_>>();
        recipients.sort();
        assert_eq!(
            recipients,
            vec![vec!["lee@example.net"], vec!["maya@example.net"]]
        );
    });
}

#[test]
fn another_clients_edit_delete_or_send_stops_separate_delivery() {
    for change in [
        Change::Rewritten,
        Change::Deleted,
        Change::Renamed,
        Change::Sent,
    ] {
        each(|mut f| {
            scheduled(&f);
            f.server().change(change);
            f.server().calls.clear();
            f.push().unwrap();
            f.restart();
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0, "{change:?}");
            let items = f.mailbox(|m| m.outbox().unwrap());
            assert!(
                items
                    .iter()
                    .all(|item| item.separate_count == Some(2) && item.state != "queued"),
                "{change:?} {items:?}"
            );
            if change == Change::Rewritten {
                assert_eq!(f.server().drafts(), 1);
            }
        });
    }
}

#[test]
fn a_missing_or_unacknowledged_delete_never_starts_the_individual_deliveries() {
    for lost_response in [true, false] {
        each(|mut f| {
            scheduled(&f);
            f.server().gone_on_delete = !lost_response;
            f.server().mute = lost_response;
            let _ = f.push();
            assert!(
                f.server()
                    .calls
                    .iter()
                    .any(|call| call.starts_with("DELETE "))
            );
            assert_eq!(f.server().drafts(), 0);
            f.server().mute = false;
            f.restart();
            let _ = f.push();
            assert_eq!(f.server().sends(), 0);
            let items = f.mailbox(|m| m.outbox().unwrap());
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].separate_count, Some(2));
            assert_ne!(items[0].state, "sending");
        });
    }
}

#[test]
fn a_failed_delete_keeps_the_existing_draft_for_a_fresh_check() {
    each(|mut f| {
        let d = scheduled(&f);
        f.server().reject_delete = Some(503);
        let _ = f.push();
        assert!(f.server().calls.iter().any(|x| x.starts_with("DELETE ")));
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.server().drafts(), 1);
        f.server().reject_delete = None;
        f.restart();
        f.mailbox(|m| {
            if let Some(held) = m.uncertain_sends().unwrap().pop() {
                m.abandon(&d.id, &held.internet_id, true).unwrap();
            } else {
                m.cancel(&d.id).unwrap();
            }
            m.queue_separately(
                &d,
                now() - 40,
                QueueOptions {
                    acknowledge_missing: true,
                    expected_revision: Some(d.revision),
                    ..QueueOptions::default()
                },
                2,
                &Settings::default(),
            )
            .unwrap();
        });
        f.push().unwrap();
        assert_eq!(
            f.server().drafts(),
            0,
            "a live group draft must be removed first"
        );
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
        f.push().unwrap();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 2);
    });
}

fn reviewed_missing(f: &mut Fixture, lost_upload: bool) -> Vec<Item> {
    reviewed_group(f, lost_upload, false)
}

fn reviewed_group(f: &mut Fixture, lost_upload: bool, review_search: bool) -> Vec<Item> {
    let mut d = f.draft();
    d.to = "maya@example.net, lee@example.net".into();
    d.bcc.clear();
    d.revision += 1;
    f.mailbox(|m| m.save(&d, now() - 55)).unwrap();
    f.server().mute = lost_upload;
    f.push().unwrap();
    f.server().mute = false;
    assert_eq!(f.server().drafts(), 1);
    let remote = std::mem::take(&mut f.server().items);
    let send = |f: &Fixture, acknowledge_missing| {
        f.mailbox(|m| {
            m.queue_separately(
                &d,
                now() - 165,
                QueueOptions {
                    acknowledge_missing,
                    expected_revision: Some(d.revision),
                    ..QueueOptions::default()
                },
                2,
                &Settings::default(),
            )
        })
        .unwrap();
    };
    send(f, false);
    f.push().unwrap();
    f.mailbox(|m| {
        let first = m.uncertain_sends().unwrap().pop().unwrap();
        m.abandon(&d.id, &first.internet_id, true).unwrap();
    });
    f.restart();
    send(f, true);
    if review_search {
        f.mailbox(|m| {
            let job = m.claim(now()).unwrap().unwrap();
            let copy = job.copy.as_ref().unwrap();
            m.hold_missing_source(&job, &copy.internet_id, now())
                .unwrap();
            m.abandon(&d.id, &job.internet_id, true).unwrap();
        });
        f.restart();
        send(f, true);
    }

    remote
}

#[test]
fn gmail_cannot_reuse_a_review_after_listing_a_matching_draft() {
    for code in [404, 429, 503] {
        let mut f = Fixture::new(Provider::Gmail);
        let mut remote = reviewed_missing(&mut f, true);
        f.server().items.append(&mut remote);
        f.server().metadata_error = Some(code);
        let _ = f.push();
        assert_eq!(f.server().metadata_error, None);
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1, "HTTP {code}");
        f.restart();
        if code == 404 {
            assert_eq!(f.state().as_deref(), Some("uncertain"));
        } else {
            f.server().change(Change::Renamed);
            let time = f.mailbox(|m| m.next_send_at()).unwrap().unwrap();
            let next = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
            assert!(!next.copy.as_ref().unwrap().reviewed_missing, "HTTP {code}");
            assert!(!f.mailbox(|m| m.expand_separate(&next, time)).unwrap());
        }
        assert_eq!(f.server().sends(), 0);
    }
}

#[test]
fn a_recent_gmail_draft_disappearing_before_identification_is_not_confirmed_absent() {
    let mut f = Fixture::new(Provider::Gmail);
    let mut remote = reviewed_missing(&mut f, true);
    f.server().items.append(&mut remote);
    f.server().draft_index_lags = true;
    f.server().metadata_error = Some(404);
    f.push().unwrap();
    assert_eq!(f.server().metadata_error, None);
    assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    assert_eq!(f.server().sends(), 0);
}

#[test]
fn an_outlook_draft_sent_during_lookup_is_not_confirmed_absent() {
    let mut f = Fixture::new(Provider::Graph);
    let mut remote = reviewed_missing(&mut f, false);
    f.server().items.append(&mut remote);
    f.server().send_on_draft_refresh = true;
    f.push().unwrap();
    assert!(!f.server().send_on_draft_refresh);
    assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    assert_eq!(f.server().sends(), 0);
}

#[test]
fn sending_the_original_during_a_reviewed_lookup_never_releases_individual_copies() {
    for (provider, lost_upload) in [
        (Provider::Gmail, false),
        (Provider::Gmail, true),
        (Provider::Graph, true),
    ] {
        for edited in [false, true] {
            let mut f = Fixture::new(provider);
            let mut remote = reviewed_missing(&mut f, lost_upload);
            f.server().items.append(&mut remote);
            if edited {
                f.server().change(Change::Rewritten);
            }
            f.server().send_on_draft_lookup = true;
            f.push().unwrap();
            assert!(!f.server().send_on_draft_lookup);
            if edited {
                assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1, "{provider:?}");
                assert_eq!(f.state().as_deref(), Some("uncertain"));
            } else {
                assert_eq!(f.state(), None, "{provider:?}");
                assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
            }
            f.restart();
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0);
        }
    }
}

#[test]
fn reviewed_search_does_not_cover_a_new_ambiguous_match_during_removal() {
    each(|mut f| {
        let mut remote = reviewed_group(&mut f, true, true);
        f.server().items.append(&mut remote);
        f.server().change(Change::OtherSender);
        f.server().send_on_draft_lookup = true;
        f.push().unwrap();
        assert!(!f.server().send_on_draft_lookup);
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn the_same_reviewed_uncertainty_on_both_checks_does_not_loop() {
    each(|mut f| {
        let mut remote = reviewed_group(&mut f, true, true);
        f.server().items.append(&mut remote);
        f.server().change(Change::OtherSender);
        f.server().change(Change::Sent);
        f.push().unwrap();
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn a_second_disappearance_during_comparison_needs_review() {
    each(|mut f| {
        let mut remote = reviewed_missing(&mut f, true);
        f.server().items.append(&mut remote);
        f.server().gone_on_compare = true;
        f.push().unwrap();
        assert!(!f.server().gone_on_compare);
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
    });
}

#[test]
fn prior_review_does_not_apply_to_another_lost_delete_response() {
    each(|mut f| {
        let mut remote = reviewed_missing(&mut f, true);
        f.server().items.append(&mut remote);
        f.server().mute = true;
        let _ = f.push();
        f.server().mute = false;
        assert!(f.server().calls.iter().any(|c| c.starts_with("DELETE ")));
        assert_eq!(f.server().drafts(), 0);
        f.restart();
        // An unanswered deletion is retried, but a missing draft now needs
        // another review even if the first approval survived a restart.
        assert_eq!(f.state().as_deref(), Some("queued"));
        let time = f.mailbox(|m| m.next_send_at()).unwrap().unwrap();
        let mut job = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
        job.checked_separate_sources();
        assert!(f.mailbox(|m| m.begin_group_lookup(&mut job, time)).unwrap());
        assert!(matches!(
            remove_group_draft(&f.client(), &mut job, &Cancel::default()),
            Err(Remote::NotFound)
        ));
        f.mailbox(|m| m.settle(&job, SendOutcome::Missing)).unwrap();
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn a_restart_after_finding_the_draft_never_restores_the_old_review() {
    for lost_upload in [false, true] {
        each(|mut f| {
            let mut remote = reviewed_missing(&mut f, lost_upload);
            f.server().items.append(&mut remote);
            let mut job = f.mailbox(|m| m.claim(now())).unwrap().unwrap();
            let client = f.client();
            let cancel = Cancel::default();
            assert_eq!(
                preflight(&client, &job, &cancel, &mut ReviewedMatches::new()).unwrap(),
                Decision::Send
            );
            job.checked_separate_sources();
            assert!(
                f.mailbox(|m| m.begin_group_lookup(&mut job, now()))
                    .unwrap()
            );

            // Quit before settling the request. Even if the DELETE succeeded,
            // nobody got the provider's answer and another client could have sent it.
            f.server().mute = true;
            assert!(remove_group_draft(&client, &mut job, &cancel).is_err());
            f.server().mute = false;
            assert_eq!(f.server().drafts(), 0);
            f.restart();
            f.push().unwrap();
            assert_eq!(f.state().as_deref(), Some("uncertain"));
            assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
            assert_eq!(f.server().sends(), 0);
        });
    }
}

#[test]
fn another_device_sends_the_returning_draft_during_delete_backoff() {
    each(|mut f| {
        let mut remote = reviewed_missing(&mut f, true);
        f.server().items.append(&mut remote);
        f.server().reject_delete = Some(429);
        let _ = f.push();
        assert!(f.server().calls.iter().any(|c| c.starts_with("DELETE ")));
        assert_eq!(f.server().drafts(), 1);
        assert_eq!(f.state().as_deref(), Some("queued"));
        f.server().reject_delete = None;
        f.server().change(Change::Renamed);
        f.restart();
        let time = f.mailbox(|m| m.next_send_at()).unwrap().unwrap();
        let mut job = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
        let cancel = Cancel::default();
        let client = f.client();
        assert_eq!(
            preflight(&client, &job, &cancel, &mut ReviewedMatches::new()).unwrap(),
            Decision::Send
        );
        job.checked_separate_sources();
        assert!(f.mailbox(|m| m.begin_group_lookup(&mut job, time)).unwrap());
        assert!(matches!(
            remove_group_draft(&client, &mut job, &cancel),
            Err(Remote::NotFound)
        ));
        f.mailbox(|m| m.settle(&job, SendOutcome::Missing)).unwrap();
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 1);
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn an_automatic_retry_after_a_failed_delete_rechecks_the_live_draft() {
    each(|mut f| {
        scheduled(&f);
        f.server().reject_delete = Some(503);
        let _ = f.push();
        assert_eq!(f.state().as_deref(), Some("queued"));
        assert_eq!(f.server().drafts(), 1);
        f.server().reject_delete = None;
        f.restart();
        f.server().change(Change::Rewritten);
        let time = now() + 60;
        let mut job = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
        let cancel = Cancel::default();
        let client = f.client();
        assert_eq!(
            preflight(&client, &job, &cancel, &mut ReviewedMatches::new()).unwrap(),
            Decision::Send
        );
        job.checked_separate_sources();
        assert!(f.mailbox(|m| m.begin_group_lookup(&mut job, time)).unwrap());
        assert!(matches!(
            remove_group_draft(&client, &mut job, &cancel),
            Err(Remote::Conflict)
        ));
        assert_eq!(f.server().drafts(), 1);
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn a_reviewed_absence_survives_multiple_pages_of_sent_mail() {
    let mut f = Fixture::new(Provider::Gmail);
    reviewed_missing(&mut f, false);
    {
        let mut server = f.server();
        for n in 1..=48 {
            let mime =
                format!("From: {ME}\r\nMessage-ID: <busy-{n}@paper.example>\r\n\r\nOther mail\r\n");
            server.add("sent", mime);
            server.items.last_mut().unwrap().gmail_at = now() - n;
        }
    }
    let time = now() - 80;
    let job = f.mailbox(|m| m.claim(time)).unwrap().unwrap();
    let Decision::Continue(candidate, checked) = preflight(
        &f.client(),
        &job,
        &Cancel::default(),
        &mut ReviewedMatches::new(),
    )
    .unwrap() else {
        panic!("the entire Sent search is required")
    };
    assert_eq!(checked.len(), 32);
    f.mailbox(|m| m.continue_preflight(&job, candidate, &checked, time))
        .unwrap();
    assert_eq!(f.state().as_deref(), Some("queued"));
    f.restart();
    f.push().unwrap();
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
}

#[test]
fn a_returning_provider_copy_is_checked_again_before_sending_separately() {
    for lost_upload in [true, false] {
        for rewritten in [true, false] {
            each(|mut f| {
                let mut remote = reviewed_missing(&mut f, lost_upload);
                f.server().items.append(&mut remote);
                if rewritten {
                    f.server().change(Change::Rewritten);
                }
                f.push().unwrap();
                assert_eq!(f.server().sends(), 0);
                if rewritten {
                    assert_eq!(f.server().drafts(), 1);
                    assert_eq!(f.state().as_deref(), Some("failed"));
                    assert_eq!(f.trouble().as_deref(), Some("conflict"));
                } else {
                    assert_eq!(f.server().drafts(), 0);
                    assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
                }
            });
        }
    }
}

#[test]
fn held_separate_delivery_accepts_a_fresh_review_of_the_saved_copy() {
    for change in [Change::Rewritten, Change::Deleted] {
        each(|mut f| {
            let d = scheduled(&f);
            f.server().change(change);
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0);
            let back = f.mailbox(|m| {
                if change == Change::Rewritten {
                    m.cancel(&d.id).unwrap();
                    m.keep_local(&d.id).unwrap()
                } else {
                    let held = m.uncertain_sends().unwrap().pop().unwrap();
                    m.abandon(&d.id, &held.internet_id, true).unwrap()
                }
            });
            f.restart();
            let queue = |acknowledge_missing| {
                f.mailbox(|m| {
                    m.queue_separately(
                        &back,
                        now() - 32,
                        QueueOptions {
                            expected_revision: Some(back.revision),
                            acknowledge_missing,
                            ..QueueOptions::default()
                        },
                        2,
                        &Settings::default(),
                    )
                })
            };
            if change == Change::Deleted {
                assert_eq!(queue(false), Err(spoke_store::Error::DraftMissing));
            }
            queue(change == Change::Deleted).unwrap();
            f.push().unwrap();
            assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
            f.push().unwrap();
            f.push().unwrap();
            assert_eq!(f.server().sends(), 2);
            assert_eq!(
                f.server().drafts(),
                usize::from(change == Change::Rewritten)
            );
        });
    }
}

#[test]
fn another_open_copy_does_not_stall_a_scheduled_separate_send() {
    each(|mut f| {
        let d = scheduled(&f);
        let batch = f.mailbox(|m| m.outbox().unwrap().pop().unwrap());
        let later = f
            .mailbox(|m| m.reschedule_send(&d.id, &batch.ticket, now() + 3600, now()))
            .unwrap();
        let mut edit = d.clone();
        edit.body = "This time works too.".into();
        let recovered = f
            .mailbox(|m| m.recover_draft(edit, ME, now() - 45))
            .unwrap();
        f.push().unwrap();
        assert_eq!(f.server().drafts(), 2);
        f.mailbox(|m| m.reschedule_send(&d.id, &later.ticket, now() - 5, now() - 40))
            .unwrap();
        f.restart();
        f.push().unwrap();
        assert_eq!(f.mailbox(|m| m.outbox().unwrap().len()), 2);
        assert_eq!(f.server().drafts(), 1);
        assert!(f.mailbox(|m| m.draft(&recovered.id).unwrap()).is_some());
        f.push().unwrap();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 2);
    });
}
