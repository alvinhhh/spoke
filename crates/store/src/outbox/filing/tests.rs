use super::*;
use spoke_model::{Account, Page};

const ME: &str = "alex@northwind.example";
const MAYA: &str = "maya@paper.example";

fn mailbox(provider: Provider, sample: bool) -> Mailbox {
    let m = Mailbox {
        checkpoints: None,
        account: Account {
            id: "work".into(),
            provider,
            email: ME.into(),
            name: "Alex Morgan".into(),
            aliases: vec![],
            signature: String::new(),
            sample,
        },
        generation: "owner".into(),
        db: Connection::open_in_memory().unwrap(),
    };
    reopen(&m);
    m
}

fn reopen(m: &Mailbox) {
    crate::apply_schema(&m.db).unwrap();
    migrate_and_recover(&m.db, &m.account).unwrap();
}

fn mail(uid: &str, tid: &str, folder: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: uid.into(),
        thread_id: tid.into(),
        internet_id: format!("{uid}@paper.example"),
        from: MAYA.into(),
        to: vec![ME.into()],
        subject: "Quote".into(),
        body: "Please confirm.".into(),
        folder: folder.into(),
        at: 50,
        ..Message::default()
    }
}

fn receive(m: &mut Mailbox, messages: Vec<Message>) {
    m.apply(
        &Page {
            messages,
            ..Page::default()
        },
        None,
    )
    .unwrap();
}

fn reply(m: &mut Mailbox, id: &str) -> Draft {
    receive(m, vec![mail("parent", "quote", "inbox")]);
    let d = Draft {
        id: id.into(),
        account_id: "work".into(),
        thread_id: Some("quote".into()),
        to: MAYA.into(),
        subject: "Re: Quote".into(),
        body: "Agreed.".into(),
        revision: 1,
        ..Draft::default()
    };
    m.origin(&d, ME, Some("parent"), 100).unwrap();
    m.save(&d, 100).unwrap();
    d
}

fn queued(m: &mut Mailbox, d: &Draft) -> Delivery {
    m.queue_and_done(d, 110, Some(d.revision), false).unwrap();
    m.claim(120).unwrap().unwrap()
}

fn scheduled_reply(m: &mut Mailbox, send_at: i64) -> (Draft, Outbox) {
    let mut d = reply(m, "d");
    let saved = d.revision;
    d.send_at = Some(send_at);
    d.revision += 1;
    let queue = m.queue_and_done(&d, 110, Some(saved), false).unwrap();
    (d, queue)
}

fn copy(job: &Delivery) -> Message {
    Message {
        internet_id: job.internet_id.clone(),
        from: ME.into(),
        to: vec![MAYA.into()],
        at: 125,
        ..mail("sent-copy", "provider-thread", "sent")
    }
}

fn count(m: &Mailbox, table: &str) -> i64 {
    m.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn folder(m: &Mailbox, uid: &str) -> String {
    m.message(uid).unwrap().folder
}

fn assert_quote_in_inbox(m: &Mailbox) {
    let inbox: bool =
        m.db.query_row("SELECT inbox FROM threads WHERE tid='quote'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(inbox, "new mail keeps the conversation in the inbox");
}

#[test]
fn success_files_only_the_captured_inbox_items_for_every_provider_and_sample() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Imap,
        Provider::Pop3,
    ] {
        for sample in [false, true] {
            let mut m = mailbox(provider, sample);
            let d = reply(&mut m, "d");
            receive(
                &mut m,
                vec![
                    mail("second", "quote", "inbox"),
                    mail("already-filed", "quote", "archive"),
                    mail("old-sent", "quote", "sent"),
                    mail("trash", "quote", "trash"),
                    mail("other", "elsewhere", "inbox"),
                ],
            );
            let job = queued(&mut m, &d);
            assert_eq!(count(&m, "outbox_filing_items"), 2);
            assert_eq!(count(&m, "changes"), 0);
            receive(&mut m, vec![mail("new", "quote", "inbox")]);
            m.settle(&job, SendOutcome::Submitted).unwrap();
            assert_eq!(folder(&m, "parent"), "archive", "{provider:?} {sample}");
            assert_eq!(folder(&m, "second"), "archive");
            assert_eq!(folder(&m, "new"), "inbox");
            assert_eq!(folder(&m, "other"), "inbox");
            assert_eq!(folder(&m, "trash"), "trash");
            assert_eq!(folder(&m, "old-sent"), "sent");
            assert_eq!(count(&m, "outbox_filing"), 0);
            assert_eq!(count(&m, "outbox_filing_items"), 0);
            let rows =
                m.db.prepare("SELECT uid,status,receipt FROM changes ORDER BY uid")
                    .unwrap()
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].0, "parent");
            assert_eq!(rows[1].0, "second");
            assert_eq!(rows[0].2, rows[1].2);
            assert!(!rows[0].2.is_empty());
            assert_eq!(
                rows[0].1,
                if sample || provider == Provider::Pop3 {
                    "done"
                } else {
                    "pending"
                }
            );
            assert_quote_in_inbox(&m);
            assert!(m.claim(99_999).unwrap().is_none());
        }
    }
}

#[test]
fn every_positive_settle_entry_point_consumes_once() {
    for route in 0..4 {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let job = queued(&mut m, &d);
        match route {
            0 => m.settle(&job, SendOutcome::Submitted).unwrap(),
            1 => m
                .settle_delivery(&job, SendOutcome::Submitted, false)
                .unwrap(),
            2 => m
                .settle_delivery_with_item(
                    &job,
                    SendOutcome::Submitted,
                    false,
                    Some("provider-item"),
                )
                .unwrap(),
            _ => {
                m.settle(&job, SendOutcome::Unknown).unwrap();
                assert!(
                    m.confirm_sent_item(&job.internet_id, Some("provider-item"))
                        .unwrap()
                );
            }
        }
        assert_eq!(folder(&m, "parent"), "archive", "route {route}");
        let receipt: String =
            m.db.query_row("SELECT receipt FROM changes WHERE uid='parent'", [], |r| {
                r.get(0)
            })
            .unwrap();
        m.undo(&receipt).unwrap();
        assert_eq!(folder(&m, "parent"), "inbox");
        receive(&mut m, vec![mail("new", "quote", "inbox"), copy(&job)]);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        assert!(m.confirm_sent(&job.internet_id).unwrap());
        assert_eq!(
            folder(&m, "parent"),
            "inbox",
            "duplicate evidence must not undo Undo"
        );
        assert_eq!(folder(&m, "new"), "inbox");
        assert_eq!(count(&m, "changes"), 1);
    }
}

#[test]
fn sent_feed_settles_unknown_after_restart_in_either_arrival_order() {
    for incoming_first in [false, true] {
        for provider in [
            Provider::Gmail,
            Provider::Graph,
            Provider::Imap,
            Provider::Pop3,
        ] {
            let mut m = mailbox(provider, false);
            let d = reply(&mut m, "d");
            let job = queued(&mut m, &d);
            m.settle(&job, SendOutcome::Unknown).unwrap();
            assert_eq!(folder(&m, "parent"), "inbox");
            reopen(&m);
            let mut messages = vec![copy(&job), mail("new", "quote", "inbox")];
            if incoming_first {
                messages.reverse();
            }
            receive(&mut m, messages);
            assert_eq!(folder(&m, "parent"), "archive", "{provider:?}");
            assert_eq!(folder(&m, "new"), "inbox");
            assert_eq!(count(&m, "changes"), 1);
            assert_eq!(count(&m, "outbox_filing"), 0);
            m.settle(&job, SendOutcome::Submitted).unwrap();
            assert_eq!(count(&m, "changes"), 1);
        }
    }
}

#[test]
fn a_provider_drafts_sent_copy_files_only_a_matching_current_queue() {
    for provider in [Provider::Gmail, Provider::Graph] {
        for different in [false, true] {
            for picked_up in [false, true] {
                let mut m = mailbox(provider, false);
                let d = reply(&mut m, "d");
                let upload = m.claim_draft(104).unwrap().unwrap();
                let provider_id = upload.delivery.internet_id.clone();
                m.settle_draft(&upload, DraftOutcome::Saved("remote-copy"), 105)
                    .unwrap();
                let queue = m.queue_and_done(&d, 110, Some(1), false).unwrap();
                if picked_up {
                    let job = m.claim(120).unwrap().unwrap();
                    assert_ne!(job.internet_id, provider_id);
                    m.settle(&job, SendOutcome::Unknown).unwrap();
                }
                receive(
                    &mut m,
                    vec![
                        mail("new", "quote", "inbox"),
                        Message {
                            internet_id: provider_id,
                            from: ME.into(),
                            to: vec![MAYA.into()],
                            subject: d.subject.clone(),
                            body: if different {
                                "Changed elsewhere.".into()
                            } else {
                                d.body.clone()
                            },
                            ..mail("provider-sent", "provider-thread", "sent")
                        },
                    ],
                );
                assert_eq!(
                    folder(&m, "parent"),
                    if different { "inbox" } else { "archive" }
                );
                assert_eq!(folder(&m, "new"), "inbox");
                assert_eq!(count(&m, "changes"), if different { 0 } else { 1 });
                if !different {
                    assert_eq!(m.send_state(&d.id, &queue.ticket).unwrap(), "submitted");
                    assert_eq!(count(&m, "outbox_filing"), 0);
                }
            }
        }
    }
}

#[test]
fn a_verified_preflight_copy_can_finish_the_current_queue_under_a_different_wire_id() {
    for provider in [Provider::Gmail, Provider::Graph] {
        let mut m = mailbox(provider, false);
        let d = reply(&mut m, "d");
        let upload = m.claim_draft(104).unwrap().unwrap();
        let provider_id = upload.delivery.internet_id.clone();
        m.settle_draft(&upload, DraftOutcome::Saved("remote-copy"), 105)
            .unwrap();
        m.queue_and_done(&d, 110, Some(1), false).unwrap();
        let missing = m.claim(120).unwrap().unwrap();
        m.settle(&missing, SendOutcome::Missing).unwrap();
        assert_eq!(count(&m, "changes"), 0);
        m.abandon(&d.id, &missing.internet_id, true).unwrap();
        let queue = m.queue_and_done(&d, 130, Some(1), true).unwrap();
        let job = m.claim(140).unwrap().unwrap();
        assert!(
            job.missing_copies
                .iter()
                .any(|copy| copy.internet_id == provider_id)
        );
        receive(&mut m, vec![mail("new", "quote", "inbox")]);
        let sent = Message {
            internet_id: "rewritten@provider.example".into(),
            from: ME.into(),
            to: vec![MAYA.into()],
            subject: d.subject.clone(),
            body: d.body.clone(),
            ..mail("provider-sent", "provider-thread", "sent")
        };
        m.settle_found_copy(&job, &provider_id, &sent).unwrap();
        assert_eq!(folder(&m, "parent"), "archive");
        assert_eq!(folder(&m, "new"), "inbox");
        assert_eq!(m.send_state(&d.id, &queue.ticket).unwrap(), "submitted");
        assert_eq!(count(&m, "changes"), 1);
        assert_eq!(count(&m, "outbox_filing"), 0);
    }
}

#[test]
fn uncertain_refused_and_retry_outcomes_do_not_file() {
    for outcome in [
        SendOutcome::Unknown,
        SendOutcome::Failed,
        SendOutcome::Retry { at: 200 },
        SendOutcome::Missing,
        SendOutcome::Conflict,
    ] {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let job = queued(&mut m, &d);
        m.settle(&job, outcome).unwrap();
        assert_eq!(folder(&m, "parent"), "inbox", "{outcome:?}");
        assert_eq!(count(&m, "changes"), 0);
    }
}

#[test]
fn retry_keeps_the_original_item_set() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    let first = queued(&mut m, &d);
    m.settle(&first, SendOutcome::Retry { at: 200 }).unwrap();
    receive(&mut m, vec![mail("new", "quote", "inbox")]);
    let job = m.claim(200).unwrap().unwrap();
    assert_eq!(job.internet_id, first.internet_id);
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "archive");
    assert_eq!(folder(&m, "new"), "inbox");
}

#[test]
fn scheduled_send_files_only_the_original_inbox_items_after_delivery() {
    let mut m = mailbox(Provider::Gmail, false);
    let (_, queue) = scheduled_reply(&mut m, 1_000);
    assert_eq!(queue.due, 1_000);
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "changes"), 0);

    let mut incoming = mail("new", "quote", "inbox");
    incoming.at = 500;
    receive(&mut m, vec![incoming]);
    assert!(m.claim(999).unwrap().is_none());
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "changes"), 0);

    let job = m.claim(1_000).unwrap().unwrap();
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "changes"), 0);
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "archive");
    assert_eq!(folder(&m, "new"), "inbox");
    assert_quote_in_inbox(&m);
    assert_eq!(count(&m, "changes"), 1);
}

#[test]
fn rescheduling_preserves_the_original_filing_receipt_items_and_follow_up() {
    let mut m = mailbox(Provider::Gmail, false);
    let mut d = reply(&mut m, "d");
    d.send_at = Some(300);
    d.remind_at = Some(800);
    d.revision += 1;
    let old = m.queue_and_done(&d, 110, Some(1), false).unwrap();
    let (internet_id, receipt): (String, String) =
        m.db.query_row("SELECT internet_id,receipt FROM outbox_filing", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    receive(&mut m, vec![mail("new", "quote", "inbox")]);
    let moved = m.reschedule_send("d", &old.ticket, 600, 200).unwrap();
    assert_ne!(old.ticket, moved.ticket);
    assert!(moved.done_after_send);
    reopen(&m);
    assert_eq!(m.outbox().unwrap(), [moved]);
    assert!(m.claim(599).unwrap().is_none());
    let job = m.claim(600).unwrap().unwrap();
    d.send_at = Some(600);
    assert_eq!(job.draft, d);
    assert_eq!(job.internet_id, internet_id);
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "archive");
    assert_eq!(folder(&m, "new"), "inbox");
    assert_eq!(count(&m, "changes"), 1);
    let filed: String =
        m.db.query_row("SELECT receipt FROM changes", [], |r| r.get(0))
            .unwrap();
    assert_eq!(filed, receipt);
    assert_eq!(m.reminders().unwrap()[0].due, 800);
    assert!(m.claim(999).unwrap().is_none());
}

#[test]
fn a_failed_filing_ticket_update_rolls_back_both_schedules_and_the_undo_ticket() {
    let mut m = mailbox(Provider::Gmail, false);
    let (d, old) = scheduled_reply(&mut m, 300);
    m.db.execute_batch(
        "CREATE TEMP TRIGGER fail_move BEFORE UPDATE OF ticket ON outbox_filing
         BEGIN SELECT RAISE(ABORT,'filing unavailable'); END;",
    )
    .unwrap();
    assert_eq!(
        m.reschedule_send("d", &old.ticket, 600, 200),
        Err(Error::Storage)
    );
    assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&old));
    assert_eq!(m.draft("d").unwrap(), Some(d.clone()));
    assert_eq!(m.cancel_if_current("d", Some(&old.ticket), None), Ok(d));
}

#[test]
fn undo_scheduled_send_then_send_now_does_not_file_or_send_again() {
    let mut m = mailbox(Provider::Gmail, false);
    let (d, queue) = scheduled_reply(&mut m, 1_000);
    assert!(m.claim(500).unwrap().is_none());
    let mut restored = m
        .cancel_if_current(&d.id, Some(&queue.ticket), Some(d.revision))
        .unwrap();
    assert_eq!(count(&m, "outbox_filing"), 0);
    assert_eq!(count(&m, "outbox_filing_items"), 0);

    restored.send_at = None;
    restored.revision += 1;
    m.queue_if_current(&restored, 510, Some(d.revision), false)
        .unwrap();
    let job = m.claim(520).unwrap().unwrap();
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert!(m.claim(1_000).unwrap().is_none());
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "changes"), 0);
}

#[test]
fn undo_send_and_requeue_never_carry_filing_into_an_ordinary_send() {
    for attempted in [false, true] {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let old = m.queue_and_done(&d, 110, Some(1), false).unwrap();
        let old_id: String =
            m.db.query_row("SELECT internet_id FROM outbox", [], |r| r.get(0))
                .unwrap();
        if attempted {
            let job = m.claim(120).unwrap().unwrap();
            m.settle(&job, SendOutcome::Failed).unwrap();
        }
        m.cancel_if_current(&d.id, Some(&old.ticket), Some(1))
            .unwrap();
        assert_eq!(count(&m, "outbox_filing"), 0);
        assert_eq!(count(&m, "outbox_filing_items"), 0);
        let ordinary = m.queue_if_current(&d, 200, Some(1), false).unwrap();
        assert_ne!(ordinary.ticket, old.ticket);
        assert_eq!(
            m.cancel_if_current(&d.id, Some(&old.ticket), Some(1)),
            Err(Error::Conflict)
        );
        let job = m.claim(210).unwrap().unwrap();
        if attempted {
            assert_eq!(job.internet_id, old_id);
        }
        m.settle(&job, SendOutcome::Submitted).unwrap();
        assert_eq!(folder(&m, "parent"), "inbox");
        assert_eq!(count(&m, "changes"), 0);
    }
}

#[test]
fn an_old_attempt_cannot_consume_a_new_edits_approval() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    let old = queued(&mut m, &d);
    m.settle(&old, SendOutcome::Unknown).unwrap();
    m.abandon(&d.id, &old.internet_id, true).unwrap();
    let edited = Draft {
        body: "A different reply.".into(),
        revision: 2,
        ..d
    };
    m.save(&edited, 200).unwrap();
    m.queue_and_done(&edited, 210, Some(2), false).unwrap();
    receive(&mut m, vec![copy(&old)]);
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "outbox_filing"), 1);
    assert_eq!(count(&m, "changes"), 0);
    let current = m.claim(220).unwrap().unwrap();
    assert_ne!(current.internet_id, old.internet_id);
    m.settle(&current, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "archive");
}

#[test]
fn abandoning_and_editing_then_sending_normally_leaves_the_inbox_alone() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    let old = queued(&mut m, &d);
    m.settle(&old, SendOutcome::Unknown).unwrap();
    m.abandon(&d.id, &old.internet_id, true).unwrap();
    let edited = Draft {
        body: "Changed.".into(),
        revision: 2,
        ..d
    };
    m.save(&edited, 200).unwrap();
    m.queue(&edited, 210).unwrap();
    receive(&mut m, vec![copy(&old)]);
    let current = m.claim(220).unwrap().unwrap();
    m.settle(&current, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "changes"), 0);
}

#[test]
fn already_delivered_content_files_only_with_a_fresh_explicit_approval() {
    for done in [false, true] {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let old = queued(&mut m, &d);
        m.settle(&old, SendOutcome::Unknown).unwrap();
        m.abandon(&d.id, &old.internet_id, true).unwrap();
        receive(&mut m, vec![copy(&old), mail("new", "quote", "inbox")]);
        assert_eq!(folder(&m, "parent"), "inbox");
        let queue = if done {
            m.queue_and_done(&d, 200, Some(1), false)
        } else {
            m.queue_if_current(&d, 200, Some(1), false)
        }
        .unwrap();
        assert_eq!(queue.state, "submitted");
        assert_eq!(folder(&m, "parent"), if done { "archive" } else { "inbox" });
        assert_eq!(folder(&m, "new"), if done { "archive" } else { "inbox" });
        assert_eq!(count(&m, "changes"), if done { 2 } else { 0 });
        assert!(m.claim(99_999).unwrap().is_none());
    }
}

#[test]
fn outbox_identifies_the_queued_reply_and_only_its_current_filing_choice() {
    let mut m = mailbox(Provider::Gmail, false);
    let (d, queued) = scheduled_reply(&mut m, 900);
    assert_eq!(queued.thread_id, d.thread_id);
    assert!(queued.thread_id.is_some() && queued.done_after_send);
    assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&queued));
    let json = serde_json::to_value(&queued).unwrap();
    assert_eq!(json["threadId"], d.thread_id.as_deref().unwrap());
    assert_eq!(json["doneAfterSend"], true);
    assert!(json.get("body").is_none());

    m.cancel_if_current(&d.id, Some(&queued.ticket), Some(d.revision))
        .unwrap();
    let replacement = m
        .queue_if_current(&d, 200, Some(d.revision), false)
        .unwrap();
    assert_ne!(replacement.ticket, queued.ticket);
    assert_eq!(replacement.thread_id, d.thread_id);
    assert!(!replacement.done_after_send);
    assert_eq!(m.outbox().unwrap(), [replacement]);
}

#[test]
fn outbox_hides_the_filing_choice_when_a_ticket_or_thread_no_longer_matches() {
    for update in [
        "UPDATE outbox_tickets SET ticket='changed'",
        "UPDATE outbox SET tid='other'",
        "UPDATE drafts SET revision=revision+1",
    ] {
        let mut m = mailbox(Provider::Gmail, false);
        scheduled_reply(&mut m, 900);
        m.db.execute(update, []).unwrap();
        assert!(!m.outbox().unwrap()[0].done_after_send);
    }
}

#[test]
fn a_changed_revision_ticket_or_queued_identity_cannot_use_stale_approval() {
    for change in 0..3 {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let job = queued(&mut m, &d);
        match change {
            0 => {
                m.db.execute("UPDATE drafts SET revision=2 WHERE id='d'", [])
            }
            1 => m.db.execute(
                "UPDATE outbox_tickets SET ticket='replacement' WHERE draft='d'",
                [],
            ),
            _ => m.db.execute(
                "UPDATE outbox SET internet_id='replacement@spoke.invalid' WHERE id='d'",
                [],
            ),
        }
        .unwrap();
        m.settle(&job, SendOutcome::Submitted).unwrap();
        assert_eq!(folder(&m, "parent"), "inbox", "change {change}");
        assert_eq!(count(&m, "changes"), 0);
        assert_eq!(count(&m, "outbox_filing"), 0);
    }
}

#[test]
fn missing_moved_and_reused_message_ids_are_not_filed() {
    for change in 0..4 {
        let mut m = mailbox(Provider::Gmail, false);
        let d = reply(&mut m, "d");
        let job = queued(&mut m, &d);
        match change {
            0 => {
                m.apply(
                    &Page {
                        removed: vec!["parent".into()],
                        ..Page::default()
                    },
                    None,
                )
                .unwrap();
            }
            1 => receive(&mut m, vec![mail("parent", "quote", "trash")]),
            2 => receive(&mut m, vec![mail("parent", "elsewhere", "inbox")]),
            _ => receive(
                &mut m,
                vec![Message {
                    internet_id: "replacement@paper.example".into(),
                    ..mail("parent", "quote", "inbox")
                }],
            ),
        }
        m.settle(&job, SendOutcome::Submitted).unwrap();
        assert_eq!(count(&m, "changes"), 0, "change {change}");
        assert_eq!(count(&m, "outbox_filing"), 0);
        if change > 0 {
            assert_ne!(folder(&m, "parent"), "archive");
        }
    }
}

#[test]
fn requires_a_bound_reply_and_checks_the_expected_revision() {
    for variant in 0..3 {
        let mut m = mailbox(Provider::Gmail, false);
        receive(&mut m, vec![mail("parent", "quote", "inbox")]);
        let d = Draft {
            id: "new".into(),
            account_id: "work".into(),
            to: MAYA.into(),
            body: "Hello.".into(),
            revision: 1,
            thread_id: if variant == 0 {
                None
            } else {
                Some("quote".into())
            },
            ..Draft::default()
        };
        let parent = if variant == 2 {
            Some("unrelated")
        } else {
            None
        };
        m.origin(&d, ME, parent, 100).unwrap();
        assert!(matches!(
            m.queue_and_done(&d, 110, Some(-1), false),
            Err(Error::Invalid)
        ));
        assert_eq!(count(&m, "outbox"), 0);
        assert_eq!(count(&m, "drafts"), 0);
        assert_eq!(count(&m, "outbox_filing"), 0);
    }
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    assert!(matches!(
        m.queue_and_done(&d, 110, Some(0), false),
        Err(Error::Conflict)
    ));
    assert_eq!(count(&m, "outbox"), 0);
    assert_eq!(count(&m, "outbox_filing"), 0);
}

#[test]
fn queue_and_capture_commit_together() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    m.db.execute_batch(
        "CREATE TEMP TRIGGER refuse_capture BEFORE INSERT ON outbox_filing_items
        BEGIN SELECT RAISE(ABORT,'capture refused'); END;",
    )
    .unwrap();
    assert!(matches!(
        m.queue_and_done(&d, 110, Some(1), false),
        Err(Error::Storage)
    ));
    assert_eq!(count(&m, "outbox"), 0);
    assert_eq!(count(&m, "attempts"), 0);
    assert_eq!(count(&m, "outbox_filing"), 0);
    assert_eq!(m.draft(&d.id).unwrap(), Some(d));
}

#[test]
fn filing_failure_rolls_back_partial_filing_but_never_retries_the_delivered_reply() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "d");
    receive(&mut m, vec![mail("second", "quote", "inbox")]);
    let job = queued(&mut m, &d);
    m.db.execute_batch(
        "CREATE TEMP TRIGGER refuse_filing BEFORE INSERT ON changes WHEN NEW.uid='second'
        BEGIN SELECT RAISE(ABORT,'filing refused'); END;",
    )
    .unwrap();
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert!(m.outbox().unwrap().is_empty());
    assert!(m.drafts().unwrap().is_empty());
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(folder(&m, "second"), "inbox");
    assert_eq!(count(&m, "changes"), 0);
    assert_eq!(count(&m, "outbox_filing"), 0);
    assert!(m.claim(99_999).unwrap().is_none());
    m.db.execute_batch("DROP TRIGGER refuse_filing").unwrap();
    m.settle(&job, SendOutcome::Submitted).unwrap();
    receive(&mut m, vec![copy(&job)]);
    assert!(m.confirm_sent(&job.internet_id).unwrap());
    assert_eq!(
        count(&m, "changes"),
        0,
        "filing approval was consumed even on failure"
    );
}

#[test]
fn sample_status_is_captured_with_the_approval() {
    let mut m = mailbox(Provider::Gmail, true);
    let d = reply(&mut m, "d");
    let job = queued(&mut m, &d);
    m.account.sample = false;
    m.settle(&job, SendOutcome::Submitted).unwrap();
    let status: String =
        m.db.query_row("SELECT status FROM changes WHERE uid='parent'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "done");
}

#[test]
fn another_drafts_success_does_not_consume_the_approval() {
    let mut m = mailbox(Provider::Gmail, false);
    let d = reply(&mut m, "a");
    m.queue_and_done(&d, 200, Some(1), false).unwrap();
    let other = Draft {
        id: "b".into(),
        thread_id: None,
        ..d
    };
    m.origin(&other, ME, None, 100).unwrap();
    m.queue(&other, 110).unwrap();
    let job = m.claim(120).unwrap().unwrap();
    assert_eq!(job.draft.id, "b");
    m.settle(&job, SendOutcome::Submitted).unwrap();
    assert_eq!(folder(&m, "parent"), "inbox");
    assert_eq!(count(&m, "outbox_filing"), 1);
}
