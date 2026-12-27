use spoke_model::{Account, Draft, Message, Page};
use spoke_store::{Error, Mailbox, Result, SendOutcome, Store};

fn receive(m: &mut Mailbox, message: Message) -> Result<()> {
    m.apply(
        &Page {
            messages: vec![message],
            ..Default::default()
        },
        None,
    )?;
    Ok(())
}

#[test]
fn stale_done_cannot_dismiss_a_follow_up_restored_by_late_sent_mail() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &[17; 32])?;
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json"))?;
    let mut work = accounts.into_iter().find(|a| a.id == "work").unwrap();
    work.sample = false;
    store.register(work)?;
    let m = store.mailbox_mut("work")?;
    m.set_reminder_alerts(true)?;
    let incoming = |id: &str, at| Message {
        account_id: "work".into(),
        thread_id: "quote".into(),
        id: id.into(),
        internet_id: format!("{id}@paper.example"),
        from: "maya@paper.example".into(),
        folder: "inbox".into(),
        at,
        ..Default::default()
    };
    receive(m, incoming("original", 90))?;
    let draft = Draft {
        account_id: "work".into(),
        id: "request".into(),
        thread_id: Some("quote".into()),
        to: "maya@paper.example".into(),
        body: "Please confirm".into(),
        remind_at: Some(200),
        revision: 1,
        ..Default::default()
    };
    m.origin(&draft, &m.account.email, Some("original"), 100)?;
    m.queue(&draft, 100)?;
    let job = m.claim(110)?.unwrap();
    m.settle(&job, SendOutcome::Submitted)?;
    let alert = m.reminder_alert(205)?;
    assert!(alert.notify);
    m.acknowledge_reminder_alert(&alert.id.unwrap(), &alert.revision.unwrap(), 205)?;
    let old = m.thread_follow_ups("quote")?.pop().unwrap();

    // Backfill finds a headerless message after pickup but before the actual send.
    receive(m, incoming("earlier", 120))?;
    assert_eq!(m.reminders()?[0].state, "answered");
    assert!(m.reminder_alert(206)?.id.is_none());
    let sent = Message {
        internet_id: job.internet_id,
        from: m.account.email.clone(),
        folder: "sent".into(),
        ..incoming("copy", 130)
    };
    receive(m, sent)?;
    let restored = m.thread_follow_ups("quote")?.pop().unwrap();
    assert!(matches!(
        m.change_follow_up("quote", &old.draft_id, &old.revision, None, 207),
        Err(Error::Conflict)
    ));
    let alert = m.reminder_alert(207)?;
    assert!(alert.id.is_some() && !alert.notify);
    m.change_follow_up("quote", &restored.draft_id, &restored.revision, None, 208)?;
    Ok(())
}
