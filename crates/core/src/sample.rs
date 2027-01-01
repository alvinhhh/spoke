use super::*;
use spoke_model::{Account, Message, Page};

pub fn install(store: &mut Store, now: i64) -> Result<Vec<Account>> {
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json"))?;
    let mut messages: Vec<Message> =
        serde_json::from_str(include_str!("../../../fixtures/messages.json"))?;
    let mut fresh = vec![];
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
        fresh.push(account.id.as_str());
    }
    upgrade(store)?;
    // Use the Sent copies already in the inbox fixture. Reopening sample
    // mail must never reset a date or bring back a completed follow-up.
    for (account, id, hours) in [("work", "w4", 3), ("personal", "ex3", 24)] {
        if fresh.contains(&account) {
            store
                .mailbox(account)?
                .sample_follow_up(id, now + hours * 3600)?;
        }
    }
    Ok(store.accounts())
}

/// Refresh derived snippets without replaying mail over local edits or drafts.
pub fn upgrade(store: &mut Store) -> Result<()> {
    let mut preview_sources = Vec::new();
    for m in store.iter_mut() {
        if !m.account.sample || !m.get::<bool>("seeded")?.unwrap_or(false) {
            continue;
        }
        if !m.get::<bool>("samplePreviews")?.unwrap_or(false) {
            if preview_sources.is_empty() {
                for source in [
                    include_str!("../../../fixtures/messages.json"),
                    include_str!("../../../fixtures/history.json"),
                ] {
                    preview_sources.extend(serde_json::from_str::<Vec<Message>>(source)?);
                }
            }
            let ids: Vec<_> = preview_sources
                .iter()
                .filter(|mail| mail.account_id == m.account.id)
                .map(|mail| mail.id.as_str())
                .collect();
            m.refresh_sample_previews(&ids)?;
        }
        if m.get::<bool>("sampleHistory")?.unwrap_or(false) {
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
        if job.is_separate() {
            m.expand_separate(&job, now)?;
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn send_and_done_waits_for_delivery_and_keeps_the_sent_copy() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &[23; 32])?;
        let run = |input| app.execute(serde_json::from_value(input).unwrap());
        run(json!({"op":"sample"}))?;
        let mut draft = run(json!({
            "op":"compose", "mode":"reply", "accountId":"work", "threadId":"quote"
        }))?;
        draft["body"] = json!("Please use the revised quote.");
        draft["revision"] = json!(1);
        let submit = |sender: &str| {
            run(json!({
                "op":"queueAndDone", "draft":draft, "sender":sender
            }))
        };
        assert_eq!(submit("alex@harbor.example"), Err(Error::WrongAccount));
        assert_eq!(submit("alex@northwind.example")?["state"], "queued");

        let mut state = app.lock()?;
        let mailbox = state.store.mailbox_mut("work")?;
        let before = mailbox.thread("quote")?;
        assert!(before.iter().any(|message| message.folder == "inbox"));
        tick(mailbox, now() + 20)?;
        let after = mailbox.thread("quote")?;
        assert_eq!(after.len(), before.len() + 1);
        for message in before.iter().filter(|message| message.folder == "inbox") {
            assert!(
                after
                    .iter()
                    .any(|m| m.id == message.id && m.folder == "archive")
            );
        }
        assert!(after.iter().any(|m| m.folder == "sent"
            && m.from == "alex@northwind.example"
            && m.body == "Please use the revised quote."));
        Ok(())
    }
}
