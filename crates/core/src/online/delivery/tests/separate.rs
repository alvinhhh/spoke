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
        f.server().reject_delete = true;
        let _ = f.push();
        assert!(f.server().calls.iter().any(|x| x.starts_with("DELETE ")));
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.server().drafts(), 1);
        f.server().reject_delete = false;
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

#[test]
fn a_returning_provider_copy_is_checked_again_before_sending_separately() {
    for lost_upload in [true, false] {
        for rewritten in [true, false] {
            each(|mut f| {
                let mut d = f.draft();
                d.to = "maya@example.net, lee@example.net".into();
                d.bcc.clear();
                d.revision += 1;
                f.mailbox(|m| m.save(&d, now() - 55)).unwrap();
                f.server().mute = lost_upload;
                f.push().unwrap();
                f.server().mute = false;
                assert_eq!(f.server().drafts(), 1);
                let mut remote = std::mem::take(&mut f.server().items);
                let send = |f: &Fixture, acknowledge_missing| {
                    f.mailbox(|m| {
                        m.queue_separately(
                            &d,
                            now() - 40,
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
                send(&f, false);
                f.push().unwrap();
                f.mailbox(|m| {
                    let first = m.uncertain_sends().unwrap().pop().unwrap();
                    m.abandon(&d.id, &first.internet_id, true).unwrap();
                });
                f.restart();
                send(&f, true);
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
