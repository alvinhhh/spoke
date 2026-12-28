use super::*;
use crate::{SendOutcome, Store};
use spoke_model::{Account, Draft, Message, Page};

const RECIPIENT: &str = "maya@paper.example";

fn incoming(id: &str, at: i64) -> Message {
    Message {
        account_id: "work".into(),
        thread_id: "quote".into(),
        id: id.into(),
        internet_id: format!("{id}@paper.example"),
        from: RECIPIENT.into(),
        folder: "inbox".into(),
        at,
        ..Message::default()
    }
}

fn receive(m: &mut Mailbox, message: Message) -> Result<()> {
    let page = Page {
        messages: vec![message],
        ..Page::default()
    };
    m.apply(&page, None)?;
    Ok(())
}

fn open_store(dir: &tempfile::TempDir) -> Result<Store> {
    let mut store = Store::open(dir.path(), &[17; 32])?;
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../../fixtures/accounts.json"))?;
    let mut work = accounts.into_iter().find(|a| a.id == "work").unwrap();
    work.sample = false;
    store.register(work)?;
    Ok(store)
}

fn queue_follow_up(m: &mut Mailbox) -> Result<crate::Delivery> {
    m.set_reminder_alerts(true)?;
    let mut original = incoming("original", 90);
    original.account_id = m.account.id.clone();
    receive(m, original)?;
    let draft = Draft {
        account_id: m.account.id.clone(),
        id: "follow-up".into(),
        thread_id: Some("quote".into()),
        to: RECIPIENT.into(),
        body: "Please confirm".into(),
        remind_at: Some(200),
        revision: 1,
        ..Draft::default()
    };
    m.origin(&draft, &m.account.email, Some("original"), 100)?;
    m.queue(&draft, 100)?;
    let job = m.claim(110)?.unwrap();
    Ok(job)
}

fn sent(m: &mut Mailbox, job: &crate::Delivery, at: i64, thread: &str) -> Result<()> {
    receive(
        m,
        Message {
            internet_id: job.internet_id.clone(),
            from: m.account.email.clone(),
            folder: "sent".into(),
            thread_id: thread.into(),
            revision: at.to_string(),
            ..incoming("copy", at)
        },
    )
}

fn edit_during_post(m: &mut Mailbox, due: Option<i64>) -> Result<(String, String, String)> {
    let job = queue_follow_up(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    let alert = m.reminder_alert(205)?;
    assert!(alert.notify);
    let item = m.thread_follow_ups("quote")?.pop().unwrap();
    let edit = m.change_follow_up("quote", &item.draft_id, &item.revision, due, 210)?;
    Ok((
        alert.id.unwrap(),
        alert.revision.unwrap(),
        edit.receipt.unwrap(),
    ))
}

#[test]
fn a_post_accepted_during_done_or_later_counts_only_on_undo() -> Result<()> {
    for due in [None, Some(500)] {
        for read_first in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = open_store(&dir)?;
            let m = store.mailbox_mut("work")?;
            let (id, revision, receipt) = edit_during_post(m, due)?;
            if read_first {
                for _ in 0..3 {
                    assert!(m.reminder_alert(210)?.id.is_none());
                }
                assert_eq!(m.get::<Delivery>(KEY)?.unwrap().pending.len(), 1);
            }
            assert_eq!(
                m.acknowledge_reminder_alert(&id, &revision, 211),
                Err(Error::Conflict)
            );
            assert!(m.reminder_alert(211)?.id.is_none());
            m.undo_follow_up(&receipt, 212)?;
            let restored = m.reminder_alert(212)?;
            assert!(restored.id.is_some() && !restored.notify);
            assert!(m.get::<Delivery>(KEY)?.unwrap().pending.is_empty());
        }
    }
    Ok(())
}

#[test]
fn stale_delivery_cannot_cover_a_new_date_or_another_draft() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let (id, revision, _) = edit_during_post(m, Some(215))?;
    assert!(m.reminder_alert(210)?.id.is_none());
    let job = new_conversation(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    sent(m, &job, 111, "other")?;
    let other = m.reminder_alert(211)?;
    assert!(other.notify);
    assert_eq!(
        m.acknowledge_reminder_alert(&id, &revision, 212),
        Err(Error::Conflict)
    );
    assert!(m.reminder_alert(212)?.notify);
    m.acknowledge_reminder_alert(&other.id.unwrap(), &other.revision.unwrap(), 213)?;
    assert!(!m.reminder_alert(214)?.notify);
    assert!(m.reminder_alert(215)?.notify);
    Ok(())
}

#[test]
fn a_rescheduled_alert_missed_offline_retries_until_accepted() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let (old_id, old_revision, _) = edit_during_post(store.mailbox_mut("work")?, Some(500))?;
    // Quit before the next poll can clear the original alert.
    drop(store);

    let store = Store::open(dir.path(), &[17; 32])?;
    let missed = store.mailbox("work")?.reminder_alert(600)?;
    assert!(missed.notify);
    let (id, revision) = (missed.id.unwrap(), missed.revision.unwrap());
    assert_ne!(id, old_id);
    // Denied notification permission leaves the alert unacknowledged.
    drop(store);

    let store = Store::open(dir.path(), &[17; 32])?;
    let m = store.mailbox("work")?;
    assert_eq!(
        m.acknowledge_reminder_alert(&old_id, &old_revision, 601),
        Err(Error::Conflict)
    );
    let retry = m.reminder_alert(602)?;
    assert!(retry.notify);
    assert_eq!(retry.id.as_ref(), Some(&id));
    assert_eq!(retry.revision.as_ref(), Some(&revision));
    m.acknowledge_reminder_alert(&id, &revision, 603)?;
    assert!(!m.reminder_alert(604)?.notify);
    Ok(())
}

#[test]
fn pending_posts_require_both_tokens_in_the_same_enabled_mailbox() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let mut account = store.mailbox("work")?.account.clone();
    account.id = "other".into();
    account.email = "other@paper.example".into();
    store.register(account)?;
    let (id, revision, receipt) = edit_during_post(store.mailbox_mut("work")?, None)?;
    let (other_id, other_revision, own) = edit_during_post(store.mailbox_mut("other")?, None)?;
    let other = store.mailbox("other")?;
    for (post, rev) in [
        (&id, &revision),
        (&other_id, &revision),
        (&id, &other_revision),
    ] {
        assert_eq!(
            other.acknowledge_reminder_alert(post, rev, 211),
            Err(Error::Conflict)
        );
    }
    other.undo_follow_up(&own, 212)?;
    assert!(other.reminder_alert(212)?.notify);

    let work = store.mailbox("work")?;
    assert!(work.reminder_alert(210)?.id.is_none());
    work.set_reminder_alerts(false)?;
    work.set_reminder_alerts(true)?;
    assert_eq!(
        work.acknowledge_reminder_alert(&id, &revision, 211),
        Err(Error::Conflict)
    );
    work.undo_follow_up(&receipt, 212)?;
    assert!(work.reminder_alert(212)?.notify);
    Ok(())
}

#[test]
fn expired_edits_drop_pending_posts_even_when_the_group_stays_empty() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let (id, revision, _) = edit_during_post(m, None)?;
    assert!(m.reminder_alert(239)?.id.is_none());
    assert_eq!(m.get::<Delivery>(KEY)?.unwrap().pending.len(), 1);
    assert_eq!(
        m.acknowledge_reminder_alert(&id, &revision, 240),
        Err(Error::Conflict)
    );
    let state = m.get::<Delivery>(KEY)?.unwrap();
    assert!(state.pending.is_empty() && state.delivered.is_empty());
    Ok(())
}

#[test]
fn late_sent_copy_rechecks_a_headerless_reply_without_repeating_an_alert() -> Result<()> {
    // Removing a reply after seeing it cannot move it to the other side
    // of the provider's send time. Only the newest qualifying reply counts.
    for (acknowledged, sent_at, remove, second_reply) in [
        (true, 130, false, false),
        (false, 130, false, false),
        (true, 115, false, false),
        (false, 115, true, false),
        (false, 130, true, false),
        (false, 130, true, true),
        (true, 140, true, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open_store(&dir)?;
        let m = store.mailbox_mut("work")?;
        let job = queue_follow_up(m)?;
        m.settle(&job, SendOutcome::Submitted)?;

        // Wake after the deadline, before the provider has synced Sent.
        assert!(m.reminder_alert(199)?.id.is_none());
        let first = m.reminder_alert(500)?;
        assert!(first.notify);
        let (id, revision) = (first.id.unwrap(), first.revision.unwrap());
        if acknowledged {
            m.acknowledge_reminder_alert(&id, &revision, 500)?;
        }

        // The local pickup time makes this look like a reply.
        receive(m, incoming("uncertain", 120))?;
        assert_eq!(m.reminders()?[0].state, "answered");
        if second_reply {
            receive(m, incoming("later", 140))?;
            // Replaying the older page must not reduce the last reply time.
            receive(m, incoming("uncertain", 120))?;
        }
        if remove {
            for (id, at) in [("uncertain", 120), ("later", 140)] {
                if id != "later" || second_reply {
                    receive(
                        m,
                        Message {
                            folder: "trash".into(),
                            ..incoming(id, at)
                        },
                    )?;
                }
            }
            // Neither a third party nor an automatic reply should advance
            // the clock even when they arrive after all other messages.
            receive(
                m,
                Message {
                    from: "other@example.org".into(),
                    ..incoming("other", 155)
                },
            )?;
            receive(
                m,
                Message {
                    auto_submitted: true,
                    ..incoming("away", 160)
                },
            )?;
            assert_eq!(m.reminders()?[0].state, "answered");
        }
        let cancelled = m.reminder_alert(501)?;
        assert!(cancelled.id.is_none() && !cancelled.notify);
        assert_eq!(
            m.acknowledge_reminder_alert(&id, &revision, 501),
            Err(Error::Conflict)
        );
        drop(store);

        let mut store = Store::open(dir.path(), &[17; 32])?;
        let m = store.mailbox_mut("work")?;
        assert!(m.reminder_alert(502)?.id.is_none());
        sent(m, &job, sent_at, "quote")?;
        let after = m.reminder_alert(503)?;
        let last_reply = if second_reply { 140 } else { 120 };
        assert_eq!(
            m.db.query_row(
                "SELECT answered_at FROM thread_reply_times WHERE parent=?1",
                [&job.internet_id],
                |row| row.get::<_, i64>(0),
            )?,
            last_reply
        );
        if sent_at > last_reply {
            assert_eq!(m.reminders()?[0].state, "active");
            assert!(after.id.is_some());
            assert_eq!(after.notify, !acknowledged);
        } else {
            assert_eq!(m.reminders()?[0].state, "answered");
            assert!(after.id.is_none() && !after.notify);
            // A newer provider timestamp places the reply before the send.
            // A previous notification for this exact reminder still counts.
            sent(m, &job, last_reply + 1, "quote")?;
            let correction = m.reminder_alert(504)?;
            assert_eq!(m.reminders()?[0].state, "active");
            assert!(correction.id.is_some());
            assert_eq!(correction.notify, !acknowledged);
            // A direct reference settles the reminder regardless of clocks.
            receive(
                m,
                Message {
                    in_reply_to: job.internet_id.clone(),
                    ..incoming("explicit", 118)
                },
            )?;
            assert!(m.reminder_alert(505)?.id.is_none());
            assert!(m.get::<Delivery>(KEY)?.unwrap().delivered.is_empty());
            assert!(
                !m.db
                    .prepare("SELECT 1 FROM thread_reply_times")?
                    .exists([])?
            );
        }
    }
    Ok(())
}

#[test]
fn an_upgrade_keeps_a_headerless_answer_through_removal_and_clock_correction() -> Result<()> {
    for (received, initial) in [(120, "answered"), (105, "active")] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open_store(&dir)?;
        let m = store.mailbox_mut("work")?;
        let job = queue_follow_up(m)?;
        m.settle(&job, SendOutcome::Submitted)?;
        receive(m, incoming("reply", received))?;
        assert_eq!(m.reminders()?[0].state, initial);
        // Simulate the prior schema with cached mail and no time evidence.
        m.clear("thread-reply-times-v1")?;
        m.db.execute_batch("DROP TABLE thread_reply_times")?;
        drop(store);

        let mut store = Store::open(dir.path(), &[17; 32])?;
        let m = store.mailbox_mut("work")?;
        assert_eq!(m.reminders()?[0].state, initial);
        receive(
            m,
            Message {
                folder: "trash".into(),
                ..incoming("reply", received)
            },
        )?;
        sent(m, &job, 100, "quote")?;
        assert_eq!(m.reminders()?[0].state, "answered");
        assert!(m.reminder_alert(500)?.id.is_none());
        sent(m, &job, 101, "another")?;
        assert_eq!(m.reminders()?[0].state, "active");
        assert!(m.reminder_alert(501)?.notify);
    }
    Ok(())
}

#[test]
fn an_unavailable_refresh_keeps_the_complete_reply_for_out_of_order_settlement() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = queue_follow_up(m)?;
    receive(
        m,
        Message {
            body: "Approved".into(),
            ..incoming("reply", 120)
        },
    )?;
    receive(
        m,
        Message {
            labels: vec!["spoke:body-unavailable".into()],
            revision: "updated".into(),
            ..incoming("reply", 120)
        },
    )?;
    m.settle(&job, SendOutcome::Submitted)?;
    assert_eq!(m.reminders()?[0].state, "answered");
    assert!(m.reminder_alert(500)?.id.is_none());
    Ok(())
}

#[test]
fn another_copy_in_the_inbox_cannot_change_an_already_confirmed_send() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = queue_follow_up(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    sent(m, &job, 111, "quote")?;
    receive(m, incoming("reply", 120))?;
    assert_eq!(m.reminders()?[0].state, "answered");
    for thread in ["quote", "copy"] {
        receive(
            m,
            Message {
                internet_id: job.internet_id.clone(),
                from: m.account.email.clone(),
                thread_id: thread.into(),
                ..incoming("echo", 125)
            },
        )?;
        assert_eq!(m.reminders()?[0].state, "answered");
        assert!(m.reminder_alert(500)?.id.is_none());
    }
    // A correction from Sent is still authoritative.
    sent(m, &job, 124, "quote")?;
    assert!(m.reminder_alert(500)?.notify);
    Ok(())
}

#[test]
fn an_answer_can_arrive_and_leave_before_the_provider_confirms_the_thread() -> Result<()> {
    for (new_thread, known) in [(true, true), (false, false), (true, false)] {
        for (who, tid, replied) in [
            (RECIPIENT, "quote", true),
            (RECIPIENT, "unrelated", false),
            ("another@paper.example", "quote", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = open_store(&dir)?;
            let m = store.mailbox_mut("work")?;
            let job = if new_thread {
                new_conversation(m)?
            } else {
                queue_follow_up(m)?
            };
            m.settle(
                &job,
                if known {
                    SendOutcome::Submitted
                } else {
                    SendOutcome::Unknown
                },
            )?;
            for folder in ["inbox", "trash"] {
                receive(
                    m,
                    Message {
                        folder: folder.into(),
                        thread_id: tid.into(),
                        from: who.into(),
                        ..incoming("early-reply", 120)
                    },
                )?;
            }
            drop(store);
            let mut store = Store::open(dir.path(), &[17; 32])?;
            let m = store.mailbox_mut("work")?;
            sent(m, &job, 111, "quote")?;
            assert_eq!(
                m.reminders()?[0].state,
                if replied { "answered" } else { "active" },
                "new conversation {new_thread}, known delivery {known}, sender {who}, thread {tid}"
            );
            assert_eq!(m.reminder_alert(500)?.notify, !replied);
        }
    }
    Ok(())
}

#[test]
fn sent_can_split_an_existing_thread_after_a_reply_leaves_the_inbox() -> Result<()> {
    for submitted in [false, true] {
        for (thread, at, answered) in [
            ("split", 120, true),
            ("split", 105, false),
            ("unrelated", 120, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = open_store(&dir)?;
            let m = store.mailbox_mut("work")?;
            let job = queue_follow_up(m)?;
            if submitted {
                m.settle(&job, SendOutcome::Submitted)?;
            }
            for folder in ["inbox", "trash"] {
                receive(
                    m,
                    Message {
                        thread_id: thread.into(),
                        folder: folder.into(),
                        ..incoming("reply", at)
                    },
                )?;
            }
            if !submitted {
                m.settle(&job, SendOutcome::Submitted)?;
            }
            // The draft is still in "quote". A candidate alone cannot cancel it.
            assert!(m.reminder_alert(205)?.notify);
            sent(m, &job, 111, "split")?;
            assert_eq!(
                m.reminders()?[0].state,
                if answered { "answered" } else { "active" },
                "submitted={submitted}, thread={thread}, at={at}"
            );
            assert_eq!(m.reminder_alert(206)?.id.is_none(), answered);
        }
    }
    Ok(())
}

#[test]
fn upgrading_can_recover_a_previous_answer_in_trash_but_never_infer_a_new_one() -> Result<()> {
    for seen in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open_store(&dir)?;
        let m = store.mailbox_mut("work")?;
        let job = queue_follow_up(m)?;
        m.settle(&job, SendOutcome::Submitted)?;
        if seen {
            receive(m, incoming("answer", 120))?;
        }
        receive(
            m,
            Message {
                folder: "trash".into(),
                ..incoming("answer", 120)
            },
        )?;
        assert_eq!(m.reminders()?[0].state == "answered", seen);
        m.clear("thread-reply-times-v1")?;
        m.db.execute_batch("DROP TABLE thread_reply_times")?;
        drop(store);
        let mut store = Store::open(dir.path(), &[17; 32])?;
        let m = store.mailbox_mut("work")?;
        sent(m, &job, 115, "quote")?;
        assert_eq!(m.reminder_alert(500)?.notify, !seen);
        sent(m, &job, 125, "quote")?;
        assert!(m.reminder_alert(501)?.notify);
    }
    Ok(())
}

fn new_conversation(m: &mut Mailbox) -> Result<crate::Delivery> {
    m.set_reminder_alerts(true)?;
    let d = Draft {
        account_id: "work".into(),
        id: "first".into(),
        to: RECIPIENT.into(),
        body: "Check this".into(),
        subject: "Order".into(),
        revision: 1,
        remind_at: Some(200),
        ..Draft::default()
    };
    m.origin(&d, &m.account.email, None, 100)?;
    m.queue(&d, 100)?;
    Ok(m.claim(110)?.unwrap())
}

#[test]
fn a_list_echo_before_sent_cannot_erase_evidence_from_the_real_conversation() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = new_conversation(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    receive(m, incoming("reply", 120))?;
    receive(
        m,
        Message {
            folder: "trash".into(),
            ..incoming("reply", 120)
        },
    )?;
    receive(
        m,
        Message {
            internet_id: job.internet_id.clone(),
            from: m.account.email.clone(),
            thread_id: "list".into(),
            ..incoming("echo", 125)
        },
    )?;
    sent(m, &job, 111, "quote")?;
    assert_eq!(m.reminders()?[0].state, "answered");
    Ok(())
}

#[test]
fn an_upgrade_does_not_move_a_known_reply_forward_using_mail_only_seen_in_trash() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = queue_follow_up(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    receive(
        m,
        Message {
            folder: "trash".into(),
            ..incoming("other", 150)
        },
    )?;
    receive(m, incoming("reply", 120))?;
    m.clear("thread-reply-times-v1")?;
    m.db.execute_batch("DROP TABLE thread_reply_times")?;
    drop(store);
    let mut store = Store::open(dir.path(), &[17; 32])?;
    let m = store.mailbox_mut("work")?;
    sent(m, &job, 130, "quote")?;
    assert!(m.reminder_alert(500)?.notify);
    Ok(())
}

#[test]
fn unrelated_backfill_cannot_evict_the_original_thread_reply() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = queue_follow_up(m)?;
    receive(m, incoming("reply", 120))?;
    receive(
        m,
        Message {
            folder: "trash".into(),
            ..incoming("reply", 120)
        },
    )?;
    for n in 0..32 {
        let tid = format!("other-{n}");
        receive(
            m,
            Message {
                thread_id: tid.clone(),
                ..incoming(&tid, 130 + n)
            },
        )?;
    }
    sent(m, &job, 111, "quote")?;
    assert_eq!(m.reminders()?[0].state, "answered");
    Ok(())
}

#[test]
fn candidate_threads_are_bounded_and_dismissal_stops_collection() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_store(&dir)?;
    let m = store.mailbox_mut("work")?;
    let job = new_conversation(m)?;
    m.settle(&job, SendOutcome::Submitted)?;
    let count = |m: &Mailbox| {
        m.db.query_row(
            "SELECT count(*),min(answered_at) FROM thread_reply_times",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
    };
    for n in (0..40).rev() {
        let tid = format!("candidate-{n}");
        receive(
            m,
            Message {
                thread_id: tid.clone(),
                ..incoming(&tid, 120 + n)
            },
        )?;
    }
    assert_eq!(count(m)?, (32, Some(128)));
    m.dismiss(&job.draft.id)?;
    assert_eq!(count(m)?, (0, None));
    receive(m, incoming("late", 200))?;
    assert_eq!(count(m)?, (0, None));
    sent(m, &job, 110, "quote")?;
    assert_eq!(m.reminders()?[0].state, "dismissed");
    Ok(())
}
