//! Resolve server-assigned IMAP UIDs. Neither a missing COPYUID nor a lost
//! tagged response is a refusal. The old UID is never reused for a reversal
//! until an explicit lookup shows that it still names the original message.
use super::*;
use spoke_model::Provider;

fn target(op: &Mutation) -> Option<&str> {
    match op {
        Mutation::Archive => Some("archive"),
        Mutation::Trash => Some("trash"),
        Mutation::Move { folder } => Some(folder),
        _ => None,
    }
}

pub(super) fn remember(db: &Connection, seq: i64, m: &Message, op: &Mutation) -> Result<()> {
    if let Some(folder) = target(op) {
        db.prepare_cached(
            "INSERT INTO imap_intents(seq, prior_copy) VALUES(?1, EXISTS(
               SELECT 1 FROM messages WHERE internet_id=?2 AND sent_at=?3 AND folder=?4 AND uid<>?5
             ))",
        )?
        .execute(params![seq, m.internet_id, m.at, folder, m.id])?;
    }
    Ok(())
}

pub(super) enum MoveResult {
    Interrupted,
    MovedWithoutUid,
    MissingBeforeWrite,
}

pub(super) fn hold(db: &Connection, c: &Change, result: MoveResult) -> Result<()> {
    let folder = target(&c.op).ok_or(Error::Invalid)?;
    let absent = !matches!(result, MoveResult::Interrupted);
    // If MOVE was never issued, even a copy first seen on the next page
    // predates our write. Never transfer Undo or later edits to that copy.
    let not_sent = matches!(result, MoveResult::MissingBeforeWrite);
    db.execute(
        "INSERT INTO imap_moves(uid,seq,destination,absent,prior_copy)
         SELECT src.uid,?2,?3,?4,?5 OR coalesce((SELECT prior_copy FROM imap_intents WHERE seq=?2),EXISTS(
           SELECT 1 FROM messages m WHERE m.internet_id=src.internet_id
           AND m.sent_at=src.sent_at AND m.folder=?3 AND m.uid<>src.uid
         )) FROM messages src WHERE src.uid=?1",
        params![c.uid, c.seq, folder, absent, not_sent],
    )?;
    db.execute("UPDATE changes SET status='checking',undone=CASE WHEN undone<2 THEN undone+2 ELSE undone END WHERE seq=?1", [c.seq])?;
    if !absent {
        db.execute(
            "INSERT OR REPLACE INTO recheck(uid,retry_after) VALUES(?1,0)",
            [&c.uid],
        )?;
    }
    Ok(())
}

pub(crate) fn recover(db: &Connection, provider: Provider) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    if provider == Provider::Imap {
        for c in select(&tx, "status='applying' AND uid IS NOT NULL", [])? {
            if target(&c.op).is_some() {
                hold(&tx, &c, MoveResult::Interrupted)?;
            }
        }
    }
    // Flags use absolute values. Retrying them is safe. If an undo arrived
    // during the call only the reversal should go out.
    tx.execute(
        "UPDATE changes SET status=CASE WHEN undone%2=1 THEN 'cancelled' ELSE 'pending' END
         WHERE status='applying'",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

impl Mailbox {
    /// Save the destination's UIDNEXT before issuing MOVE on the same connection.
    /// If a server omits this information, only an explicit COPYUID can map the move.
    pub fn record_move_bound(&self, seq: i64, source: &str, first_uid: &str) -> Result<()> {
        if self.account.provider != Provider::Imap {
            return Err(Error::WrongAccount);
        }
        if position(first_uid).is_none() {
            return Err(Error::Invalid);
        }
        let tx = self.db.unchecked_transaction()?;
        let change = select(&tx, "seq=?1 AND status='applying'", [seq])?
            .pop()
            .ok_or(Error::Conflict)?;
        if change.uid != source || target(&change.op).is_none() {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO imap_move_bounds(seq,first_uid) VALUES(?1,?2)",
            params![seq, first_uid],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The server could not find the original UID during the preflight.
    /// A later listing may restore it or confirm its disappearance.
    pub fn missing_move_source(&self, seq: i64) -> Result<()> {
        if self.account.provider != Provider::Imap {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.unchecked_transaction()?;
        if let Some(c) = select(&tx, "seq=?1 AND status='applying'", [seq])?.pop() {
            hold(&tx, &c, MoveResult::MissingBeforeWrite)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Used only when a write may have reached the server.
    pub fn uncertain_pending(&self, seq: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let Some(c) = select(&tx, "seq=?1 AND status='applying'", [seq])?.pop() else {
            return Ok(());
        };
        if self.account.provider == Provider::Imap && target(&c.op).is_some() {
            hold(&tx, &c, MoveResult::Interrupted)?;
            tx.commit()?;
            Ok(())
        } else {
            drop(tx);
            self.complete_pending(seq, false, true)
        }
    }

    /// A flag lookup has a much smaller cost than downloading an entire
    /// message and must not wait behind missing body repairs.
    pub fn move_to_verify(&self, clock: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT uid FROM imap_moves JOIN recheck USING(uid)
             WHERE absent=0 AND retry_after<=?1 ORDER BY retry_after,seq LIMIT 1",
                [clock],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn verify_move(&self, uid: &str, present: bool) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if present {
            source(&tx, uid, true)?;
        } else {
            missing(&tx, uid)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Counts only work that another push can make progress on.
    pub fn ready_edits(&self) -> Result<u32> {
        Ok(self.db.query_row(
            "SELECT count(*) FROM changes c WHERE status='pending' AND undone%2=0
             AND NOT EXISTS(SELECT 1 FROM imap_moves i WHERE i.uid=c.uid)",
            [],
            |r| r.get(0),
        )?)
    }
}

/// A server restore may violate UID stability. Separate the new row before
/// applying any optimistic changes, label exceptions or cached attachments.
pub(crate) fn check_identity(
    db: &Connection,
    m: &Message,
    touched: &mut BTreeSet<String>,
) -> Result<()> {
    if m.internet_id.is_empty() && m.labels.iter().any(|l| l == "spoke:body-unavailable") {
        return Ok(());
    }
    let previous: Option<(i64, String)> = db
        .prepare_cached(
            "SELECT rowid,tid FROM messages WHERE uid=?1 AND internet_id<>?2 AND internet_id<>''",
        )?
        .query_row(params![m.id, m.internet_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if let Some((row, thread)) = previous {
        lost(db, &m.id)?;
        db.execute("DELETE FROM search WHERE rowid=?1", [row])?;
        db.execute("DELETE FROM messages WHERE rowid=?1", [row])?;
        touched.insert(thread);
    }
    Ok(())
}

pub(crate) fn missing(db: &Connection, uid: &str) -> Result<bool> {
    if db.execute("UPDATE imap_moves SET absent=1 WHERE uid=?1", [uid])? == 0 {
        // Another device can remove a message before we submit a queued
        // move. Its destination is unknown even if we find identical mail.
        let Some(c) = queue(db, uid)?
            .into_iter()
            .find(|c| target(&c.op).is_some())
        else {
            return Ok(false);
        };
        hold(db, &c, MoveResult::MissingBeforeWrite)?;
    }
    db.execute("DELETE FROM recheck WHERE uid=?1", [uid])?;
    Ok(true)
}

/// Skip an echo for a UID awaiting verification. A list page can predate
/// the write, so only an individual server lookup may release a pending move.
pub(crate) fn source(db: &Connection, uid: &str, direct: bool) -> Result<bool> {
    let Some((seq, absent)) = db
        .prepare_cached("SELECT seq,absent FROM imap_moves WHERE uid=?1")?
        .query_row([uid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))
        .optional()?
    else {
        return Ok(false);
    };
    if !direct {
        if absent {
            // Another client may have cleared the Deleted flag. A fresh
            // presence check takes precedence over either list page.
            db.execute(
                "UPDATE imap_moves SET absent=0, passes=0 WHERE uid=?1",
                [uid],
            )?;
            db.execute(
                "INSERT OR REPLACE INTO recheck(uid,retry_after) VALUES(?1,0)",
                [uid],
            )?;
        }
        return Ok(true);
    }
    db.execute("DELETE FROM imap_moves WHERE uid=?1", [uid])?;
    db.execute(
        "DELETE FROM recheck WHERE uid=?1 AND NOT EXISTS(
                SELECT 1 FROM missing_content WHERE uid=?1)",
        [uid],
    )?;
    if let Some(move_change) = select(db, "seq=?1 AND undone%2=1", [seq])?.pop() {
        // The original UID still exists. Remove only its own queued reversal.
        if let Some(undo) = queue(db, uid)?.into_iter().find(|c| {
            c.seq > seq && c.receipt.is_empty() && c.op == move_change.inverse && c.attempts == 0
        }) {
            retire(db, undo.seq)?;
        }
    }
    db.execute(
        "UPDATE changes SET status=CASE WHEN undone%2=1 THEN 'cancelled' ELSE 'pending' END WHERE seq=?1",
        [seq],
    )?;
    Ok(false)
}

fn same(db: &Connection, a: &Message, b: &Message) -> Result<bool> {
    if a.internet_id.trim().is_empty()
        || a.at <= 0
        || a.internet_id != b.internet_id
        || a.at != b.at
        || a.from != b.from
        || a.to != b.to
        || a.cc != b.cc
        || a.reply_to != b.reply_to
        || a.bcc != b.bcc
        || a.in_reply_to != b.in_reply_to
        || a.auto_submitted != b.auto_submitted
        // A copy cached before this field existed has no value to compare.
        || (a.sent_with.is_some() && b.sent_with.is_some() && a.sent_with != b.sent_with)
        || a.references != b.references
        || a.subject != b.subject
        || a.body != b.body
        || a.attachments != b.attachments
        || a.labels
            .iter()
            .chain(&b.labels)
            .any(|l| l == "spoke:body-unavailable")
    {
        return Ok(false);
    }
    if a.attachments.is_empty() {
        return Ok(true);
    }
    Ok(db.query_row(
        "SELECT COUNT(*)=?3 FROM files a JOIN files b ON a.position=b.position
            WHERE a.uid=?1 AND b.uid=?2 AND a.position>=0 AND a.position<?3 AND a.data=b.data",
        params![a.id, b.id, a.attachments.len() as i64],
        |r| r.get(0),
    )?)
}

/// Retire at most one exact copy during a partial folder rebuild. The old
/// generation stays searchable until its replacements arrive. Never transfer
/// queued actions to a UID inferred from message content.
pub(crate) fn retire_duplicate(
    db: &Connection,
    incoming: &Message,
    supersedes: &dyn Fn(&str, &str) -> bool,
    touched: &mut BTreeSet<String>,
) -> Result<()> {
    if incoming.internet_id.trim().is_empty() || incoming.at <= 0 {
        return Ok(());
    }
    let Some(old) = unique_copy(db, incoming, &incoming.folder)? else {
        return Ok(());
    };
    if !supersedes(&incoming.id, &old)
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM changes WHERE uid=?1)
          OR EXISTS(SELECT 1 FROM imap_moves WHERE uid=?1)
          OR EXISTS(SELECT 1 FROM origins WHERE parent=?1)",
            [&old],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    let Some(a) = load(db, &old)? else {
        return Ok(());
    };
    let Some(b) = load(db, &incoming.id)? else {
        return Ok(());
    };
    if a.thread_id != b.thread_id
        || a.sender_name != b.sender_name
        || a.body_runs != b.body_runs
        || a.receipt_requested != b.receipt_requested
        || a.auto_submitted != b.auto_submitted
        || a.remote_images != b.remote_images
        || a.suspected_trackers != b.suspected_trackers
        || !same(db, &a, &b)?
    {
        return Ok(());
    }
    merge(db, &old, &incoming.id)?;
    touched.insert(a.thread_id);
    Ok(())
}

/// Merge only a verified duplicate. Prefer the destination's current flags,
/// keeping explicit label exceptions, undo receipts, edits and reply origins.
pub(super) fn merge(db: &Connection, old: &str, new: &str) -> Result<()> {
    let a = load(db, old)?.ok_or(Error::Unavailable)?;
    let mut b = load(db, new)?.ok_or(Error::Unavailable)?;
    if !same(db, &a, &b)?
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM imap_moves WHERE uid=?1)
          OR EXISTS(SELECT 1 FROM changes WHERE uid=?1 AND status='applying')",
            [new],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Error::Conflict);
    }
    db.execute(
        "INSERT INTO local_labels(uid,label_key,label,excluded,receipt,applied_at)
         SELECT ?1,label_key,label,excluded,receipt,applied_at FROM local_labels WHERE uid=?2
         ON CONFLICT(uid,label_key) DO UPDATE SET label=excluded.label,excluded=excluded.excluded,
           receipt=excluded.receipt,applied_at=excluded.applied_at
         WHERE local_labels.receipt IS NULL AND local_labels.excluded=0",
        [new, old],
    )?;
    // Only the message headers identify the copy. A parent received in
    // between the two copies can make the same headers thread differently.
    let previous_thread = std::mem::replace(&mut b.thread_id, a.thread_id);
    b.sent_with = b.sent_with.or(a.sent_with);
    if previous_thread != b.thread_id {
        db.execute(
            "UPDATE messages SET tid=?1 WHERE uid=?2",
            params![b.thread_id, new],
        )?;
    }
    rewind(&mut b, &queue(db, new)?);
    db.execute("UPDATE changes SET uid=?1 WHERE uid=?2", [new, old])?;
    db.execute("UPDATE origins SET parent=?1 WHERE parent=?2", [new, old])?;
    db.execute(
        "UPDATE discard_replies SET parent=?1 WHERE parent=?2",
        [new, old],
    )?;
    db.execute(
        "DELETE FROM search WHERE rowid=(SELECT rowid FROM messages WHERE uid=?1)",
        [old],
    )?;
    db.execute("DELETE FROM messages WHERE uid=?1", [old])?;
    overlay(db, &mut b)?;
    update(db, &b)?;
    mail::rebuild(db, &b.thread_id)?;
    if previous_thread != b.thread_id {
        mail::rebuild(db, &previous_thread)?;
    }
    Ok(())
}

/// Preserve failures the user needs to see even after the original row
/// disappears. Retrying a missing UID could affect an unrelated message.
pub(crate) fn lost(db: &Connection, old: &str) -> Result<()> {
    db.execute(
        "UPDATE changes SET status='lost'
         WHERE uid=?1 AND undone%2=0 AND status IN ('checking','applying','pending','failed')",
        [old],
    )?;
    db.execute(
        "UPDATE changes SET undone=undone|1 WHERE uid=?1 AND status<>'lost'",
        [old],
    )?;
    db.execute("DELETE FROM imap_moves WHERE uid=?1", [old])?;
    Ok(())
}

// Compare the opaque, encoded mailbox and its UIDVALIDITY as one prefix.
// The final UID is numeric, so 100 follows 99.
fn position(id: &str) -> Option<(&str, u32)> {
    let (folder_epoch, uid) = id.strip_prefix("imap:")?.rsplit_once(':')?;
    let (name, epoch) = folder_epoch.split_once(':')?;
    let uid = uid.parse::<u32>().ok()?;
    (!name.is_empty() && epoch.parse::<u32>().ok()? > 0 && uid > 0).then_some((folder_epoch, uid))
}

fn in_range(first: &str, candidate: &str) -> bool {
    matches!((position(first), position(candidate)), (Some((a, lo)), Some((b, uid))) if a == b && uid >= lo)
}

fn candidate(db: &Connection, m: &Message, folder: &str) -> Result<Option<String>> {
    if m.internet_id.trim().is_empty() || m.at <= 0 {
        return Ok(None);
    }
    // A move visible in a different page or still being repaired may compete
    // for this exact same copy. Bail on either kind of ambiguity.
    let peers: i64 = db.query_row(
        "SELECT count(*) FROM messages m JOIN imap_moves i ON i.uid=m.uid
         WHERE m.internet_id=?1 AND m.sent_at=?2 AND i.destination=?3",
        params![m.internet_id, m.at, folder],
        |r| r.get(0),
    )?;
    if peers != 1 {
        return Ok(None);
    }
    unique_copy(db, m, folder)
}

fn unique_copy(db: &Connection, m: &Message, folder: &str) -> Result<Option<String>> {
    let matches = db
        .prepare_cached(
            "SELECT uid FROM messages WHERE internet_id=?1 AND sent_at=?2 AND folder=?3
         AND uid<>?4 LIMIT 2",
        )?
        .query_map(params![m.internet_id, m.at, folder, m.id], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(if matches.len() == 1 {
        matches.into_iter().next()
    } else {
        None
    })
}

pub(crate) fn finish(
    db: &Connection,
    touched: &mut BTreeSet<String>,
    covered: Option<&[String]>,
    end_of_pass: bool,
    may_merge: impl Fn(&str) -> bool,
) -> Result<()> {
    let checks = db
        .prepare_cached(
            "SELECT uid,seq,destination,prior_copy,passes,first_uid
             FROM imap_moves LEFT JOIN imap_move_bounds USING(seq) WHERE absent=1",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Classify the entire set before changing any UIDs. Resolving one pair
    // cannot make a second, conflicting pair appear unique.
    let mut plans = Vec::new();
    for (uid, seq, folder, prior, passes, first) in checks {
        let verified = may_merge(&uid);
        if covered.is_some_and(|folders| !verified || !folders.contains(&folder)) {
            continue;
        }
        let m = load(db, &uid)?.ok_or(Error::Storage)?;
        // A complete listing can lose a folder altogether. Retire the old
        // change after the usual two passes without acting on a lookalike.
        let replacement = match first {
            Some(first) if !prior && verified => {
                candidate(db, &m, &folder)?.filter(|uid| in_range(&first, uid))
            }
            _ => None,
        };
        plans.push((uid, seq, m.thread_id, replacement, passes));
    }
    for (uid, seq, thread, replacement, passes) in plans {
        if let Some(dest) = replacement {
            match merge(db, &uid, &dest) {
                Ok(()) => {
                    db.execute("UPDATE changes SET status='done' WHERE seq=?1", [seq])?;
                    db.execute("DELETE FROM imap_moves WHERE uid=?1", [uid])?;
                    touched.insert(thread);
                    continue;
                }
                Err(Error::Conflict) => {}
                Err(e) => return Err(e),
            }
        }
        if !end_of_pass {
            // Never count two pages of one backfill as two passes.
            continue;
        }
        if passes == 0 {
            // The pass that observed the disappearance may have visited
            // the destination *before* the server processed the operation.
            db.execute("UPDATE imap_moves SET passes=1 WHERE uid=?1", [uid])?;
            continue;
        }
        lost(db, &uid)?;
        db.execute(
            "DELETE FROM search WHERE rowid=(SELECT rowid FROM messages WHERE uid=?1)",
            [&uid],
        )?;
        db.execute("DELETE FROM messages WHERE uid=?1", [&uid])?;
        touched.insert(thread);
    }
    Ok(())
}
