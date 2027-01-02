//! SMTP submission doesn't promise to file a copy. Persist exactly the
//! accepted revision in the same transaction as the acknowledgment. If the
//! provider also files it, adopt that UID without losing local references.
use super::*;
use spoke_model::Provider;

const PREFIX: &str = "smtp-copy:";

pub(crate) fn local(account: &Account, id: &str) -> bool {
    account.provider.is_standard() && id.starts_with(PREFIX)
}

pub(super) fn save(db: &Connection, account: &Account, job: &Delivery, started: i64) -> Result<()> {
    let draft = &job.draft;
    if draft.account_id != account.id || address::own(account, &job.sender).is_none() {
        return Err(Error::WrongAccount);
    }
    let id = format!("{PREFIX}{}", job.internet_id);
    let reply = job
        .parent
        .as_ref()
        .map(|uid| {
            db.query_row(
                "SELECT internet_id FROM messages WHERE uid=?1",
                [uid],
                |row| row.get::<_, String>(0),
            )
            .optional()
        })
        .transpose()?
        .flatten()
        .unwrap_or_default();
    let (body, body_runs, body_images) = draft.local_body().ok_or(Error::Invalid)?;
    let mail = Message {
        account_id: account.id.clone(),
        id,
        thread_id: draft
            .thread_id
            .clone()
            .unwrap_or_else(|| job.internet_id.clone()),
        internet_id: job.internet_id.clone(),
        in_reply_to: reply,
        from: job.sender.clone(),
        sender_name: account.name.clone(),
        to: address::addresses(&draft.to),
        cc: address::addresses(&draft.cc),
        bcc: address::addresses(&draft.bcc),
        subject: draft.subject.clone(),
        body,
        body_runs,
        body_images,
        at: started,
        folder: "sent".into(),
        attachments: draft.attachments.clone(),
        revision: draft.revision.to_string(),
        ..Message::default()
    };
    let tid = mail::insert(db, account, &mail, None)?;
    mail::rebuild(db, &tid)
}

/// The Sent folder can refresh while SMTP is still waiting for the final
/// reply. Keep the private envelope from that submission before observe()
/// retires the exact queued draft. Never take Bcc from another revision.
pub(crate) fn restore_blind_recipients(
    db: &Connection,
    account: &Account,
    mail: &mut Message,
    previous: Option<&Message>,
) -> Result<()> {
    if account.provider != Provider::Imap
        || mail.folder != "sent"
        || !mail.bcc.is_empty()
        || !mail.id.starts_with("imap:")
        || !evidence::generated(&mail.internet_id)
        || mail.labels.iter().any(|l| l.eq_ignore_ascii_case("draft"))
        || address::own(account, &mail.from).is_none()
    {
        return Ok(());
    }
    if let Some(old) = previous.filter(|old| {
        old.folder == "sent"
            && old.internet_id == mail.internet_id
            && old.from.eq_ignore_ascii_case(&mail.from)
    }) {
        mail.bcc.clone_from(&old.bcc);
        return Ok(());
    }
    let queued = db
        .prepare_cached(
            "SELECT o.payload, a.revision, s.sender FROM outbox o
         JOIN attempts a ON o.internet_id=a.internet_id AND a.draft=o.id
         JOIN origins s ON o.id=s.id
         WHERE o.internet_id=?1 AND o.payload<>'' AND a.started IS NOT NULL",
        )?
        .query_row([&mail.internet_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    if let Some((raw, revision, sender)) = queued
        && sender.eq_ignore_ascii_case(&mail.from)
    {
        let draft = parse::<Draft>(&raw)?;
        if draft.account_id == account.id && draft.revision == revision {
            mail.bcc = address::addresses(&draft.bcc);
        }
    }
    Ok(())
}

/// Only a Sent item from one of our addresses with our own generated ID can
/// take over a copy. A forwarded message, quote or a self-addressed delivery
/// in the inbox is not enough.
pub(crate) fn adopt(db: &Connection, account: &Account, message: &Message) -> Result<()> {
    if account.provider != Provider::Imap
        || message.folder != "sent"
        || !message.id.starts_with("imap:")
        || !evidence::generated(&message.internet_id)
        || address::own(account, &message.from).is_none()
        || message
            .labels
            .iter()
            .any(|l| l.eq_ignore_ascii_case("draft"))
    {
        return Ok(());
    }
    let local = format!("{PREFIX}{}", message.internet_id);
    let Some(our_sender) = db
        .prepare_cached(
            "SELECT json_extract(payload,'$.from') FROM messages WHERE uid=?1 AND internet_id=?2",
        )?
        .query_row(params![local, message.internet_id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    if our_sender.eq_ignore_ascii_case(&message.from) {
        operations::rekey_move(db, &local, &message.id)?;
    }
    Ok(())
}
