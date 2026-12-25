use super::*;
use spoke_model::{Account, Message, Page};

pub fn install(store: &mut Store, now: i64) -> Result<Vec<Account>> {
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json"))?;
    let mut messages: Vec<Message> =
        serde_json::from_str(include_str!("../../../fixtures/messages.json"))?;
    for account in &accounts {
        store.register(account.clone())?;
        let m = store.mailbox_mut(&account.id)?;
        if m.get::<bool>("seeded")?.unwrap_or(false) {
            continue;
        }
        let mut page = Page::default();
        for mail in messages.iter_mut().filter(|v| v.account_id == account.id) {
            mail.at += now;
            if mail.to.is_empty() {
                mail.to.push(account.email.clone())
            }
            mail.internet_id = format!(
                "{}@{}",
                mail.id,
                mail.from.split_once('@').ok_or(Error::Invalid)?.1
            );
            mail.revision = "1".into();
            page.messages.push(mail.clone());
        }
        m.apply(&page, Some(("seeded", "true")))?;
    }
    upgrade(store)?;
    Ok(store.accounts())
}

/// Older sample installations keep their read state, edits and ordering.
/// Only add the extra conversations to a previously seeded sample mailbox.
pub fn upgrade(store: &mut Store) -> Result<()> {
    for m in store.iter_mut() {
        if !m.account.sample
            || !m.get::<bool>("seeded")?.unwrap_or(false)
            || m.get::<bool>("sampleHistory")?.unwrap_or(false)
        {
            continue;
        }
        let (id, offset) = match m.account.id.as_str() {
            "work" => ("q2", 125),
            "personal" => ("p1", 840),
            _ => continue,
        };
        let anchor = match m.message(id) {
            Ok(mail) => mail.at.saturating_add(offset),
            // A different fixture can also use the sample account IDs.
            Err(spoke_store::Error::Unavailable) => continue,
            Err(error) => return Err(error.into()),
        };
        let history: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/history.json"))?;
        let mut page = Page::default();
        for mut mail in history
            .into_iter()
            .filter(|mail| mail.account_id == m.account.id)
        {
            mail.at = mail.at.saturating_add(anchor);
            if mail.to.is_empty() {
                mail.to.push(m.account.email.clone());
            }
            mail.internet_id = format!(
                "{}@{}",
                mail.id,
                mail.from.split_once('@').ok_or(Error::Invalid)?.1
            );
            mail.revision = "1".into();
            page.messages.push(mail);
        }
        m.apply(&page, Some(("sampleHistory", "true")))?;
    }
    Ok(())
}

pub fn tick(m: &mut spoke_store::Mailbox, now: i64) -> Result<Vec<ThreadKey>> {
    let mut touched = vec![];
    if !m.account.sample {
        return Ok(touched);
    }
    for _ in 0..10 {
        let Some(job) = m.claim(now)? else { break };
        let parent = match compose::parent(m, &job) {
            Ok(value) => value,
            Err(_) => {
                m.settle(&job, spoke_store::SendOutcome::Failed)?;
                continue;
            }
        };
        let d = job.draft;
        let tid = d
            .thread_id
            .clone()
            .unwrap_or_else(|| job.internet_id.clone());
        let split = |s: &str| {
            s.split([',', ';'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        };
        let sent = Message {
            account_id: m.account.id.clone(),
            id: format!("sent-{}", d.id),
            thread_id: tid.clone(),
            internet_id: job.internet_id,
            in_reply_to: parent.map(|p| p.internet_id).unwrap_or_default(),
            from: job.sender,
            sender_name: m.account.name.clone(),
            to: split(&d.to),
            cc: split(&d.cc),
            bcc: split(&d.bcc),
            subject: d.subject,
            body: d.body,
            at: now,
            folder: "sent".into(),
            attachments: d.attachments,
            revision: "1".into(),
            ..Default::default()
        };
        m.apply(
            &Page {
                messages: vec![sent],
                ..Default::default()
            },
            None,
        )?;
        touched.push(ThreadKey {
            account_id: m.account.id.clone(),
            thread_id: tid,
        });
    }
    Ok(touched)
}
