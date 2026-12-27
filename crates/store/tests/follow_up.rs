use spoke_model::{Account, Draft, Message, Mutation, Page};
use spoke_store::{Error, Mailbox, Result, SendOutcome, Store, View};
use tempfile::TempDir;

const KEY: [u8; 32] = [17; 32];
const RECIPIENT: &str = "maya@paper.example";

fn setup() -> Result<(TempDir, Store)> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY)?;
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json"))?;
    let mut work = accounts.into_iter().find(|a| a.id == "work").unwrap();
    work.sample = false;
    store.register(work)?;
    Ok((dir, store))
}

fn incoming(m: &Mailbox, id: &str, at: i64) -> Message {
    Message {
        account_id: m.account.id.clone(),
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
    m.apply(
        &Page {
            messages: vec![message],
            ..Page::default()
        },
        None,
    )?;
    Ok(())
}

fn send(m: &mut Mailbox) -> Result<Message> {
    let original = incoming(m, "original", 90);
    receive(m, original)?;
    let draft = Draft {
        account_id: m.account.id.clone(),
        id: "request".into(),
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
    m.settle(&job, SendOutcome::Submitted)?;
    let sent = Message {
        internet_id: job.internet_id,
        from: m.account.email.clone(),
        folder: "sent".into(),
        to: vec![RECIPIENT.into()],
        revision: "1".into(),
        ..incoming(m, "copy", 111)
    };
    receive(m, sent.clone())?;
    Ok(sent)
}

fn revision(m: &Mailbox, now: i64, due: i64) -> Result<String> {
    let mut rows = m.list(View::FollowUps, "", now, 10, Default::default())?;
    assert_eq!(rows.len(), 1);
    let row = rows.pop().unwrap();
    assert_eq!(row.thread_id, "quote");
    let item = row.follow_up.unwrap();
    assert_eq!(item.draft_id, "request");
    assert_eq!(item.recipient.as_deref(), Some(RECIPIENT));
    assert_eq!(item.count, 1);
    assert_eq!(item.due, due);
    Ok(item.revision)
}

fn done(m: &Mailbox) -> Result<String> {
    let rev = revision(m, 210, 200)?;
    let change = m.change_follow_up("quote", "request", &rev, None, 210)?;
    assert_eq!(change.thread_id, "quote");
    Ok(change.receipt.unwrap())
}

fn hidden(m: &Mailbox, now: i64) -> Result<()> {
    for view in [View::FollowUps, View::Reminders] {
        assert!(m.list(view, "", now, 10, Default::default())?.is_empty());
    }
    Ok(())
}

#[test]
fn undo_done_preserves_replies_even_after_the_reply_moves_to_trash() -> Result<()> {
    for explicit in [true, false] {
        let (_dir, mut store) = setup()?;
        let m = store.mailbox_mut("work")?;
        let sent = send(m)?;
        let receipt = done(m)?;
        // A skewed sender clock makes only the direct reference decisive.
        let mut reply = incoming(m, "answer", if explicit { 105 } else { 211 });
        if explicit {
            reply.in_reply_to = sent.internet_id;
        }
        receive(m, reply.clone())?;
        reply.folder = "trash".into();
        reply.revision = "2".into();
        receive(m, reply)?;
        assert_eq!(m.message("answer")?.folder, "trash");
        m.undo_follow_up(&receipt, 215)?;
        assert_eq!(m.reminders()?[0].state, "answered", "explicit={explicit}");
        hidden(m, 215)?;
    }
    Ok(())
}

#[test]
fn done_and_undo_survive_reopening_the_mailbox() -> Result<()> {
    let (dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    send(m)?;
    let receipt = done(m)?;
    hidden(m, 210)?;
    drop(store);

    let store = Store::open(dir.path(), &KEY)?;
    let m = store.mailbox("work")?;
    hidden(m, 220)?;
    m.undo_follow_up(&receipt, 220)?;
    drop(store);

    let store = Store::open(dir.path(), &KEY)?;
    let m = store.mailbox("work")?;
    let rev = revision(m, 221, 200)?;
    assert!(m.undo_follow_up(&receipt, 221).is_err());
    let later = m.change_follow_up("quote", "request", &rev, None, 222)?;
    drop(store);

    let store = Store::open(dir.path(), &KEY)?;
    let m = store.mailbox("work")?;
    assert!(m.undo_follow_up(&later.receipt.unwrap(), 253).is_err());
    hidden(m, 253)?;
    Ok(())
}

#[test]
fn stale_edits_and_superseded_or_expired_receipts_cannot_overwrite_a_new_date() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    send(m)?;
    let old = revision(m, 210, 200)?;
    let first = m.change_follow_up("quote", "request", &old, Some(500), 210)?;
    let current = revision(m, 211, 500)?;
    assert!(
        m.change_follow_up("quote", "request", &old, None, 211)
            .is_err()
    );
    let second = m.change_follow_up("quote", "request", &current, Some(600), 212)?;
    assert!(m.undo_follow_up(&first.receipt.unwrap(), 213).is_err());
    assert!(m.undo_follow_up(&second.receipt.unwrap(), 243).is_err());
    revision(m, 243, 600)?;
    Ok(())
}

#[test]
fn matching_thread_and_draft_ids_do_not_authorize_cross_account_edits() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let mut other = store.mailbox("work")?.account.clone();
    other.id = "other".into();
    other.email = "other@paper.example".into();
    store.register(other)?;
    send(store.mailbox_mut("work")?)?;
    send(store.mailbox_mut("other")?)?;
    let work = store.mailbox("work")?;
    let other = store.mailbox("other")?;
    let rev = revision(work, 210, 200)?;
    assert!(
        other
            .change_follow_up("quote", "request", &rev, None, 210)
            .is_err()
    );
    let receipt = done(work)?;
    let own = done(other)?;
    assert!(other.undo_follow_up(&receipt, 211).is_err());
    hidden(other, 211)?;
    other.undo_follow_up(&own, 212)?;
    work.undo_follow_up(&receipt, 212)?;
    Ok(())
}

#[test]
fn sent_replay_preserves_the_rescheduled_date() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    let mut sent = send(m)?;
    let rev = revision(m, 210, 200)?;
    m.change_follow_up("quote", "request", &rev, Some(500), 210)?;
    sent.revision = "2".into();
    receive(m, sent)?;
    revision(m, 211, 500)?;
    assert!(
        m.list(View::Reminders, "", 499, 10, Default::default())?
            .is_empty()
    );
    assert_eq!(
        m.list(View::Reminders, "", 500, 10, Default::default())?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn undo_done_does_not_repeat_a_delivered_alert() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    m.set_reminder_alerts(true)?;
    send(m)?;
    let alert = m.reminder_alert(205)?;
    assert!(alert.notify);
    m.acknowledge_reminder_alert(&alert.id.unwrap(), &alert.revision.unwrap(), 205)?;
    let receipt = done(m)?;
    assert!(m.reminder_alert(211)?.id.is_none());
    m.undo_follow_up(&receipt, 212)?;
    let restored = m.reminder_alert(212)?;
    assert!(restored.id.is_some() && !restored.notify);
    Ok(())
}

#[test]
fn hidden_conversation_reply_replay_after_restart_cancels_only_its_accounts_follow_up() -> Result<()>
{
    for archived in [false, true] {
        let (dir, mut store) = setup()?;
        let mut other = store.mailbox("work")?.account.clone();
        other.id = "other".into();
        other.email = "other@paper.example".into();
        store.register(other)?;

        // Both accounts use the same provider thread, message and draft IDs.
        let sent = send(store.mailbox_mut("work")?)?;
        let other_sent = send(store.mailbox_mut("other")?)?;
        assert_ne!(sent.internet_id, other_sent.internet_id);
        for account in ["work", "other"] {
            let m = store.mailbox_mut(account)?;
            m.set_reminder_alerts(true)?;
            if archived {
                m.mutate(&["quote".into()], &Mutation::Archive, "archive")?;
            } else {
                m.snooze(&["quote".into()], 1000, "snooze")?;
            }
            assert!(
                m.list(View::Inbox, "", 205, 10, Default::default())?
                    .is_empty()
            );
            revision(m, 205, 200)?;
        }
        let pending = store.mailbox("work")?.reminder_alert(205)?;
        assert!(pending.notify);
        let delivered = store.mailbox("other")?.reminder_alert(205)?;
        assert!(delivered.notify);
        store.mailbox("other")?.acknowledge_reminder_alert(
            delivered.id.as_deref().unwrap(),
            delivered.revision.as_deref().unwrap(),
            205,
        )?;
        let reply = Message {
            in_reply_to: sent.internet_id.clone(),
            folder: "archive".into(),
            ..incoming(store.mailbox("work")?, "answer", 211)
        };
        drop(store);

        let mut store = Store::open(dir.path(), &KEY)?;
        // A mirrored conversation in the other mailbox has the same recipient
        // and IDs, but this reply explicitly answers only the work send.
        receive(
            store.mailbox_mut("other")?,
            Message {
                account_id: "other".into(),
                ..reply.clone()
            },
        )?;
        let mut page = Page {
            messages: vec![sent, reply],
            ..Page::default()
        };
        store
            .mailbox_mut("work")?
            .apply(&page, Some(("cursor", "reply-page-complete")))?;
        assert_eq!(store.mailbox("work")?.reminders()?[0].state, "answered");
        hidden(store.mailbox("work")?, 215)?;
        assert_eq!(
            store.mailbox("work")?.acknowledge_reminder_alert(
                pending.id.as_deref().unwrap(),
                pending.revision.as_deref().unwrap(),
                215,
            ),
            Err(Error::Conflict),
        );

        // Restart, then replay the page in the opposite order twice.
        drop(store);
        let mut store = Store::open(dir.path(), &KEY)?;
        assert_eq!(
            store.mailbox("work")?.get::<String>("cursor")?.as_deref(),
            Some("reply-page-complete"),
        );
        assert_eq!(store.mailbox("work")?.reminders()?[0].state, "answered");
        hidden(store.mailbox("work")?, 220)?;
        assert!(store.mailbox("work")?.reminder_alert(220)?.id.is_none());
        page.messages.reverse();
        for _ in 0..2 {
            store
                .mailbox_mut("work")?
                .apply(&page, Some(("cursor", "reply-page-complete")))?;
            let work = store.mailbox("work")?;
            let reminders = work.reminders()?;
            assert_eq!(reminders.len(), 1);
            assert_eq!(reminders[0].state, "answered");
            hidden(work, 220)?;
            let alert = work.reminder_alert(220)?;
            assert!(alert.enabled && alert.id.is_none() && !alert.notify);

            let other = store.mailbox("other")?;
            let reminders = other.reminders()?;
            assert_eq!(reminders.len(), 1);
            assert_eq!(reminders[0].state, "active");
            revision(other, 220, 200)?;
            assert_eq!(
                other
                    .list(View::Reminders, "", 220, 10, Default::default())?
                    .len(),
                1
            );
            let alert = other.reminder_alert(220)?;
            assert_eq!(alert.id, delivered.id);
            assert_eq!(alert.revision, delivered.revision);
            assert!(!alert.notify);
        }
    }
    Ok(())
}
