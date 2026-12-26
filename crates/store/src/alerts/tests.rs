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

#[test]
fn late_sent_copy_rechecks_a_headerless_reply_without_repeating_an_alert() -> Result<()> {
    for (acknowledged, sent_at) in [(true, 130), (false, 130), (true, 115)] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[17; 32])?;
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../../fixtures/accounts.json"))?;
        let mut work = accounts.into_iter().find(|a| a.id == "work").unwrap();
        work.sample = false;
        store.register(work)?;
        let m = store.mailbox_mut("work")?;
        m.set_reminder_alerts(true)?;
        receive(m, incoming("original", 90))?;
        let draft = Draft {
            account_id: "work".into(),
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
        let sent = Message {
            internet_id: job.internet_id,
            from: m.account.email.clone(),
            folder: "sent".into(),
            ..incoming("copy", sent_at)
        };
        receive(m, sent)?;
        let after = m.reminder_alert(503)?;
        if sent_at > 120 {
            assert_eq!(m.reminders()?[0].state, "active");
            assert!(after.id.is_some());
            assert_eq!(after.notify, !acknowledged);
        } else {
            assert_eq!(m.reminders()?[0].state, "answered");
            assert!(after.id.is_none() && !after.notify);
            assert!(m.get::<Delivery>(KEY)?.unwrap().delivered.is_empty());
        }
    }
    Ok(())
}
