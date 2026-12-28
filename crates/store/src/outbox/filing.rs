//! Filing approval belongs to one queued reply and the inbox items present when it was queued.
use super::*;
use spoke_model::Provider;

#[cfg(test)]
mod tests;

pub(super) fn capture(db: &Connection, d: &Draft, internet_id: &str, sample: bool) -> Result<()> {
    let tid = d
        .thread_id
        .as_deref()
        .filter(|tid| !tid.is_empty())
        .ok_or(Error::Invalid)?;
    // A conversation ID supplied to a new composition is not a bound reply. The parent headers
    // were captured while its parent actually belonged to this conversation, and survive moves.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM origins o JOIN reply_parents p ON p.draft=o.id
         WHERE o.id=?1 AND o.tid=?2 AND o.parent IS NOT NULL)",
        params![d.id, tid],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Invalid);
    }
    db.execute(
        "INSERT INTO outbox_filing(draft,internet_id,revision,ticket,tid,sample,receipt)
         SELECT ?1,?2,?3,ticket,?4,?5,?6 FROM outbox_tickets WHERE draft=?1",
        params![d.id, internet_id, d.revision, tid, sample, random_id()],
    )?;
    db.execute(
        "INSERT INTO outbox_filing_items(draft,uid,internet_id)
         SELECT ?1,uid,internet_id FROM messages WHERE tid=?2 AND folder='inbox'",
        params![d.id, tid],
    )?;
    Ok(())
}

/// A provider draft can be sent under its own older Message-ID. Its complete content has already
/// matched the current draft; consume the current queue's approval before its identity is replaced.
pub(super) fn matched_copy(
    db: &Connection,
    provider: Provider,
    d: &Draft,
    m: &Message,
) -> Result<()> {
    let queued: Option<(String, String)> = db
        .query_row(
            "SELECT f.internet_id,c.sender FROM outbox_filing f
             JOIN attempt_content c ON c.internet_id=f.internet_id
             WHERE f.draft=?1 AND f.revision=?2",
            params![d.id, d.revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((internet_id, sender)) = queued
        && address::addresses(&m.from) == [sender.to_ascii_lowercase()]
        && let Some(a) = evidence::attempt(db, &internet_id)?
    {
        submitted(db, provider, &a)?;
    }
    Ok(())
}

/// Called only by positive delivery evidence, before the outbox payload and draft are retired.
/// Consume approval outside the filing savepoint: a filing failure must never retry the send.
pub(super) fn submitted(db: &Connection, provider: Provider, a: &evidence::Attempt) -> Result<()> {
    let approval: Option<(String, bool, String)> = db
        .query_row(
            "SELECT f.tid,f.sample,f.receipt FROM outbox_filing f
             JOIN outbox q ON q.id=f.draft AND q.internet_id=f.internet_id AND q.tid=f.tid
             JOIN outbox_tickets t ON t.draft=q.id AND t.ticket=f.ticket
             JOIN drafts d ON d.id=f.draft AND d.revision=f.revision
             WHERE f.draft=?1 AND f.internet_id=?2 AND f.revision=?3 AND q.state<>'submitted'
             AND json_extract(q.payload,'$.revision')=f.revision",
            params![a.draft, a.internet_id, a.revision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((tid, sample, receipt)) = approval else {
        return Ok(());
    };
    let uids = db
        .prepare_cached(
            "SELECT i.uid FROM outbox_filing_items i JOIN messages m
             ON m.uid=i.uid AND m.internet_id=i.internet_id
             WHERE i.draft=?1 AND m.tid=?2 AND m.folder='inbox' ORDER BY i.uid",
        )?
        .query_map(params![a.draft, tid], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    db.execute("DELETE FROM outbox_filing WHERE draft=?1", [&a.draft])?;
    if uids.is_empty() {
        return Ok(());
    }
    db.execute_batch("SAVEPOINT submitted_filing")?;
    if crate::operations::archive_submitted(db, provider, sample, &tid, &uids, &receipt).is_err() {
        db.execute_batch("ROLLBACK TO submitted_filing")?;
    }
    db.execute_batch("RELEASE submitted_filing")?;
    Ok(())
}
