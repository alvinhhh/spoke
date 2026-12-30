//! Local edits and their delivery to the provider.
//!
//! An edit shows at once and waits as `pending`. A worker marks it `applying` for the
//! provider call, which ends as `done` or `failed`. An uncertain MOVE waits in `checking`.
//! A lost answer to a flag change returns it to `pending`,
//! and so does a restart. A `cancelled` change is never sent again.
//!
//! Operations set absolute states, so sending one twice is safe. Calls for one message run
//! in order, one at a time. Undo withdraws an edit that was never sent. Otherwise the
//! provider may hold it, and undo queues a reversal behind it.
pub(crate) mod moves;
use super::*;
use serde::{Deserialize, Serialize};
use spoke_model::{Message, Mutation};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub seq: i64,
    pub uid: String,
    pub thread_id: String,
    /// IMAP checks this header before changing a UID on restored mailboxes.
    #[serde(skip)]
    pub internet_id: String,
    pub action: Mutation,
}

/// The `undone` column is odd once a change must not be sent, retried or undone again. Each
/// attempt adds 2, and a refused first attempt takes it back, so the rest counts attempts
/// that may have got through. `status` cannot tell, because a restart resets it.
struct Change {
    seq: i64,
    /// Empty for a reversal queued by undo.
    receipt: String,
    uid: String,
    op: Mutation,
    /// What the provider last showed without this change.
    inverse: Mutation,
    status: String,
    undone: bool,
    attempts: i64,
}

fn select(db: &Connection, filter: &str, params: impl rusqlite::Params) -> Result<Vec<Change>> {
    let mut stmt = db.prepare_cached(&format!(
        "SELECT seq,receipt,uid,operation,inverse,status,undone FROM changes WHERE {filter}"
    ))?;
    let mut rows = stmt.query(params)?;
    let mut changes = vec![];
    while let Some(r) = rows.next()? {
        let undone: i64 = r.get(6)?;
        changes.push(Change {
            seq: r.get(0)?,
            receipt: r.get(1)?,
            uid: r.get(2)?,
            op: parse(&r.get::<_, String>(3)?)?,
            inverse: parse(&r.get::<_, String>(4)?)?,
            status: r.get(5)?,
            undone: undone % 2 == 1,
            attempts: undone / 2,
        });
    }
    Ok(changes)
}
/// Changes on top of the provider's version of a message, oldest first.
fn queue(db: &Connection, uid: &str) -> Result<Vec<Change>> {
    select(
        db,
        "uid=?1 AND status IN ('applying','pending','checking') AND undone%2=0 ORDER BY seq",
        [uid],
    )
}
fn record(
    db: &Connection,
    receipt: &str,
    m: &Message,
    op: &Mutation,
    inverse: &Mutation,
    status: &str,
    provider: spoke_model::Provider,
) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO changes(receipt,tid,uid,operation,inverse,status) VALUES(?1,?2,?3,?4,?5,?6)",
    )?
    .execute(params![
        receipt,
        m.thread_id,
        m.id,
        json(op)?,
        json(inverse)?,
        status
    ])?;
    if status == "pending" && provider == spoke_model::Provider::Imap {
        moves::remember(db, db.last_insert_rowid(), m, op)?;
    }
    Ok(())
}
fn retire(db: &Connection, seq: i64) -> Result<()> {
    db.prepare_cached("UPDATE changes SET status='cancelled',undone=undone|1 WHERE seq=?1")?
        .execute([seq])?;
    Ok(())
}
/// Ends every change to a message the provider deleted, including one in flight. Call it in
/// the transaction that deletes the message. Its receipts can still undo other messages.
pub(super) fn removed(db: &Connection, uid: &str) -> Result<()> {
    db.prepare_cached(
        "UPDATE changes SET status=CASE status WHEN 'done' THEN status ELSE 'cancelled' END,undone=undone|1 WHERE uid=?1",
    )?
    .execute([uid])?;
    Ok(())
}
/// A newer decision about a property replaces changes to it that the provider refused.
fn supersede(db: &Connection, uid: &str, op: &Mutation) -> Result<bool> {
    let mut any = false;
    for c in select(db, "uid=?1 AND status='failed' AND undone%2=0", [uid])? {
        if property(&c.op) == property(op) {
            retire(db, c.seq)?;
            any = true;
        }
    }
    Ok(any)
}

fn valid(op: &Mutation) -> bool {
    match op {
        Mutation::Move { folder } => !folder.trim().is_empty() && folder.len() <= 1024,
        Mutation::Label { label, .. } => !label.trim().is_empty() && label.len() <= 256,
        _ => true,
    }
}
fn property(op: &Mutation) -> (u8, &str) {
    match op {
        Mutation::Archive | Mutation::Trash | Mutation::Move { .. } => (0, ""),
        Mutation::Star { .. } => (1, ""),
        Mutation::Read { .. } => (2, ""),
        Mutation::Label { label, .. } => (3, label),
    }
}
fn value(m: &Message, op: &Mutation) -> Mutation {
    match op {
        Mutation::Archive | Mutation::Trash | Mutation::Move { .. } => Mutation::Move {
            folder: m.folder.clone(),
        },
        Mutation::Star { .. } => Mutation::Star { value: m.starred },
        Mutation::Read { .. } => Mutation::Read { value: !m.unread },
        Mutation::Label { label, .. } => Mutation::Label {
            label: label.clone(),
            value: m.labels.contains(label),
        },
    }
}
/// Whether `m` shows the outcome of `op`. Gmail has no archive and files mail by label, so
/// a refresh can report archived mail as sent or a draft, and a move as a label.
fn holds(m: &Message, op: &Mutation) -> bool {
    match op {
        Mutation::Archive => matches!(m.folder.as_str(), "archive" | "sent" | "drafts"),
        Mutation::Trash => m.folder == "trash",
        Mutation::Move { folder } => {
            m.folder == *folder
                || m.labels.contains(folder)
                || (folder == "archive" && holds(m, &Mutation::Archive))
        }
        _ => value(m, op) == *op,
    }
}
fn perform(m: &mut Message, op: &Mutation) {
    match op {
        Mutation::Archive => {
            if m.folder == "inbox" {
                m.folder = "archive".into()
            }
        }
        Mutation::Trash => m.folder = "trash".into(),
        Mutation::Move { folder } => m.folder = folder.clone(),
        Mutation::Star { value } => m.starred = *value,
        Mutation::Read { value } => m.unread = !*value,
        Mutation::Label { label, value } => {
            if !*value {
                m.labels.retain(|l| l != label)
            } else if !m.labels.contains(label) {
                m.labels.push(label.clone())
            }
        }
    }
}

fn load(db: &Connection, uid: &str) -> Result<Option<Message>> {
    db.prepare_cached("SELECT payload FROM messages WHERE uid=?1")?
        .query_row([uid], |r| r.get::<_, String>(0))
        .optional()?
        .map(|raw| parse(&raw))
        .transpose()
}
pub(crate) fn rekey_move(db: &Connection, old: &str, new: &str) -> Result<()> {
    if load(db, new)?.is_some() {
        return Err(Error::Conflict);
    }
    let mut message = load(db, old)?.ok_or(Error::Unavailable)?;
    message.id = new.to_owned();
    // Older caches have immediate foreign keys. Keep the original rowid so
    // the search index and conversation's newest pointer both stay valid.
    db.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    db.execute(
        "UPDATE messages SET uid=?1,payload=?2 WHERE uid=?3",
        params![new, json(&message)?, old],
    )?;
    for query in [
        "UPDATE files SET uid=?1 WHERE uid=?2",
        "UPDATE recheck SET uid=?1 WHERE uid=?2",
        "UPDATE missing_content SET uid=?1 WHERE uid=?2",
        "UPDATE changes SET uid=?1 WHERE uid=?2",
        "UPDATE origins SET parent=?1 WHERE parent=?2",
    ] {
        db.execute(query, [new, old])?;
    }
    Ok(())
}

fn update(db: &Connection, m: &Message) -> Result<()> {
    db.prepare_cached(
        "UPDATE messages SET folder=?1,unread=?2,starred=?3,labels=?4,payload=?5 WHERE uid=?6",
    )?
    .execute(params![
        m.folder,
        m.unread,
        m.starred,
        json(&m.labels)?,
        json(m)?,
        m.id
    ])?;
    Ok(())
}

/// Archives only the inbox messages captured for a confirmed Send & Done.
/// The caller owns the transaction that also records successful submission.
pub(crate) fn archive_submitted(
    db: &Connection,
    provider: spoke_model::Provider,
    sample: bool,
    tid: &str,
    uids: &[String],
    receipt: &str,
) -> Result<usize> {
    if receipt.is_empty() {
        return Err(Error::Invalid);
    }
    let status = if sample || provider == spoke_model::Provider::Pop3 {
        "done"
    } else {
        "pending"
    };
    let op = Mutation::Archive;
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for uid in uids {
        if !seen.insert(uid) {
            continue;
        }
        let raw: Option<String> = db
            .prepare_cached(
                "SELECT payload FROM messages WHERE uid=?1 AND tid=?2 AND folder='inbox'",
            )?
            .query_row(params![uid, tid], |r| r.get(0))
            .optional()?;
        let Some(raw) = raw else {
            continue;
        };
        let mut m: Message = parse(&raw)?;
        if m.id != *uid || m.thread_id != tid || m.folder != "inbox" {
            continue;
        }
        supersede(db, uid, &op)?;
        let inverse = value(&m, &op);
        perform(&mut m, &op);
        update(db, &m)?;
        // A local SMTP copy can have been moved back into the inbox.
        let target = if provider.is_standard() && m.id.starts_with("smtp-copy:") {
            "done"
        } else {
            status
        };
        record(db, receipt, &m, &op, &inverse, target, provider)?;
        count += 1;
    }
    if count > 0 {
        mail::rebuild(db, tid)?;
        achievements::cleared(db, sample, receipt)?;
    }
    Ok(count)
}

/// Takes a message back to the provider's version.
fn rewind(m: &mut Message, queue: &[Change]) {
    for c in queue.iter().rev() {
        perform(m, &c.inverse);
    }
}
/// Replays queued changes over the provider's version of a message. Each one remembers the
/// value beneath it, since a delta page that arrives meanwhile is not delivered again.
pub(super) fn overlay(db: &Connection, m: &mut Message) -> Result<()> {
    for c in queue(db, &m.id)? {
        let before = value(m, &c.op);
        // This may be our own attempt coming back. Undo still needs the older value.
        let echo = c.attempts > 0 && holds(m, &c.op);
        if before != c.inverse && !echo {
            db.prepare_cached("UPDATE changes SET inverse=?1 WHERE seq=?2")?
                .execute(params![json(&before)?, c.seq])?;
        }
        perform(m, &c.op);
    }
    Ok(())
}

/// Threads a receipt can still undo. A later edit to one of them has to be undone first.
fn revertible(db: &Connection, receipt: &str) -> Result<Vec<String>> {
    if receipt.is_empty() {
        return Err(Error::Invalid);
    }
    if db.query_row(
        // A later open only conflicts if Undo would make the message
        // unread again. Undoing Mark unread already leaves it read.
        "WITH mine AS (SELECT seq,tid,uid,inverse FROM changes WHERE receipt=?1 AND undone%2=0 AND status<>'lost')
         SELECT EXISTS(SELECT 1 FROM changes WHERE seq>(SELECT min(seq) FROM mine) AND receipt NOT IN ('',?1)
         AND undone%2=0 AND status NOT IN ('failed','lost') AND (tid IN (SELECT tid FROM mine) OR uid IN (SELECT uid FROM mine))
         AND (receipt NOT GLOB 'view:*' OR uid IN (SELECT uid FROM mine WHERE inverse=?2)))",
        params![receipt, json(&Mutation::Read { value: false })?],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Conflict);
    }
    Ok(db
        .prepare(
            "SELECT coalesce(m.tid,c.tid) AS thread FROM changes c LEFT JOIN messages m ON m.uid=c.uid
             WHERE c.receipt=?1 AND c.undone%2=0 AND c.status<>'lost' AND (c.uid IS NULL OR m.uid IS NOT NULL)
             GROUP BY thread ORDER BY min(c.seq)",
        )?
        .query_map([receipt], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

impl Mailbox {
    pub fn mutate(&mut self, tids: &[String], op: &Mutation, receipt: &str) -> Result<usize> {
        self.mutate_matching(tids, op, receipt, |_| true)
    }

    /// An open is tied to the messages the reader loaded. A sync may have
    /// appended new mail or replaced a message before we acquire the writer.
    pub fn mark_viewed_read(
        &mut self,
        tid: &str,
        versions: &BTreeMap<&str, &str>,
    ) -> Result<(String, usize)> {
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        let receipt = format!("view:{}", random_id());
        let changed = self.mutate_matching(
            &[tid.to_owned()],
            &Mutation::Read { value: true },
            &receipt,
            |m| {
                m.unread
                    && m.folder != "drafts"
                    && !m.labels.iter().any(|l| {
                        l == "spoke:body-unavailable" || (gmail && l.eq_ignore_ascii_case("DRAFT"))
                    })
                    && versions.get(m.id.as_str()).copied() == Some(m.revision.as_str())
            },
        )?;
        Ok((receipt, changed))
    }

    fn mutate_matching(
        &mut self,
        tids: &[String],
        op: &Mutation,
        receipt: &str,
        matches: impl Fn(&Message) -> bool,
    ) -> Result<usize> {
        if receipt.is_empty() || !valid(op) {
            return Err(Error::Invalid);
        }
        let status = if self.account.sample || self.account.provider == spoke_model::Provider::Pop3
        {
            "done"
        } else {
            "pending"
        };
        let tx = self.db.transaction()?;
        let mut count = 0;
        let mut removed_from_inbox = false;
        for tid in tids {
            let before = count;
            let messages = tx
                .prepare_cached("SELECT payload FROM messages WHERE tid=?1")?
                .query_map([tid], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if messages.is_empty() {
                return Err(Error::Unavailable);
            }
            // A conversation in Done can also contain Sent copies, drafts,
            // or mail filed elsewhere. Only restore its archived messages.
            let restore = matches!(op, Mutation::Move { folder } if folder == "inbox")
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM threads t WHERE t.tid=?1 AND t.inbox=0
                         AND EXISTS(SELECT 1 FROM messages m WHERE m.tid=t.tid AND m.folder='archive'))",
                    [tid],
                    |row| row.get::<_, bool>(0),
                )?;
            for raw in messages {
                let mut m: Message = parse(&raw)?;
                if !matches(&m) || (restore && m.folder != "archive") {
                    continue;
                }
                supersede(&tx, &m.id, op)?;
                let inverse = value(&m, op);
                perform(&mut m, op);
                if inverse == value(&m, op) {
                    continue;
                }
                removed_from_inbox |= matches!(&inverse, Mutation::Move { folder } if folder == "inbox")
                    && m.folder != "inbox";
                update(&tx, &m)?;
                let target = if outbox::local_sent::local(&self.account, &m.id) {
                    "done"
                } else {
                    status
                };
                record(
                    &tx,
                    receipt,
                    &m,
                    op,
                    &inverse,
                    target,
                    self.account.provider,
                )?;
                count += 1;
            }
            if count != before {
                mail::rebuild(&tx, tid)?;
            }
        }
        if removed_from_inbox {
            achievements::cleared(&tx, self.account.sample, receipt)?;
        }
        tx.commit()?;
        Ok(count)
    }
    pub fn snooze(&mut self, tids: &[String], until: i64, receipt: &str) -> Result<usize> {
        if until < 0 || receipt.is_empty() {
            return Err(Error::Invalid);
        }
        let tx = self.db.transaction()?;
        let mut count = 0;
        for tid in tids {
            let old: i64 = tx
                .query_row("SELECT snooze FROM threads WHERE tid=?1", [tid], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or(Error::Unavailable)?;
            if old == until {
                continue;
            }
            tx.execute(
                "UPDATE threads SET snooze=?1 WHERE tid=?2",
                params![until, tid],
            )?;
            tx.execute(
                "INSERT INTO changes(receipt,tid,operation,inverse,status) VALUES(?1,?2,?3,?4,'done')",
                params![receipt, tid, until.to_string(), old.to_string()],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }
    pub fn check_undo(&self, receipt: &str) -> Result<Vec<String>> {
        revertible(&self.db, receipt)
    }
    /// Returns the threads it restored. Messages deleted or since changed at the provider are
    /// left alone, so one of them does not block the rest.
    pub fn undo(&mut self, receipt: &str) -> Result<Vec<String>> {
        let tx = self.db.transaction()?;
        revertible(&tx, receipt)?;
        let mut touched = vec![];
        for c in select(
            &tx,
            "receipt=?1 AND uid IS NOT NULL AND undone%2=0 AND status<>'lost' ORDER BY seq DESC",
            [receipt],
        )? {
            let Some(mut m) = load(&tx, &c.uid)? else {
                removed(&tx, &c.uid)?;
                continue;
            };
            let shown = value(&m, &c.op);
            let applied = holds(&m, &c.op);
            let replaced = supersede(&tx, &c.uid, &c.op)?;
            // `beneath` is what the mailbox falls back to if the reversal is refused.
            let (revert, beneath) = match c.status.as_str() {
                // Anything else came from another device, unless a refused change of ours was
                // in the way. A stale page can show the original while the edit still stands.
                "done" => (applied || replaced || shown == c.inverse, &shown),
                // Taken back already, unless an earlier attempt got through after all.
                "failed" => (applied && c.attempts > 0, &shown),
                _ => (true, &c.inverse),
            };
            if revert {
                if c.status == "pending"
                    && c.attempts == 0
                    && matches!(c.op, Mutation::Read { value: false })
                {
                    // The server never saw Mark unread. If it rejects a later
                    // open, roll back to the state before the cancelled edit.
                    tx.execute(
                        "UPDATE changes SET inverse=?1 WHERE seq=(SELECT seq FROM changes
                         WHERE uid=?2 AND seq>?3 AND undone%2=0 AND status='pending'
                         AND receipt GLOB 'view:*' ORDER BY seq LIMIT 1)",
                        params![json(&c.inverse)?, c.uid, c.seq],
                    )?;
                }
                perform(&mut m, &c.inverse);
                update(&tx, &m)?;
                if !self.account.sample
                    && self.account.provider != spoke_model::Provider::Pop3
                    && !outbox::local_sent::local(&self.account, &m.id)
                    && (c.status == "done" || c.attempts > 0)
                {
                    record(
                        &tx,
                        "",
                        &m,
                        &c.inverse,
                        beneath,
                        "pending",
                        self.account.provider,
                    )?;
                }
            }
            if revert || c.status == "failed" {
                touched.push(m.thread_id);
            }
        }
        {
            let mut stmt = tx.prepare(
                "SELECT inverse,tid,operation FROM changes WHERE receipt=?1 AND uid IS NULL AND undone%2=0 ORDER BY seq DESC",
            )?;
            let mut rows = stmt.query([receipt])?;
            while let Some(r) = rows.next()? {
                let old: i64 = parse(&r.get::<_, String>(0)?)?;
                let tid: String = r.get(1)?;
                let set: Option<String> = r.get(2)?;
                let set: Option<i64> = set.map(|s| parse(&s)).transpose()?;
                // Skip a thread that was woken or replaced since.
                if tx.execute(
                    "UPDATE threads SET snooze=?1 WHERE tid=?2 AND snooze=coalesce(?3,snooze)",
                    params![old, tid, set],
                )? > 0
                {
                    touched.push(tid);
                }
            }
        }
        // A change in flight stays `applying` until its answer arrives.
        tx.execute(
            "UPDATE changes SET undone=undone|1,status=CASE WHEN status IN ('pending','failed') THEN 'cancelled' ELSE status END
             WHERE receipt=?1 AND undone%2=0 AND status<>'lost'",
            [receipt],
        )?;
        touched.reverse();
        let mut seen = BTreeSet::new();
        touched.retain(|tid| seen.insert(tid.clone()));
        for tid in &touched {
            mail::rebuild(&tx, tid)?;
        }
        if !touched.is_empty() {
            achievements::reversed(&tx, self.account.sample, receipt)?;
        }
        tx.commit()?;
        Ok(touched)
    }
    pub fn take_pending(&mut self) -> Result<Option<Pending>> {
        if self.account.sample || self.account.provider == spoke_model::Provider::Pop3 {
            return Ok(None);
        }
        let tx = self.db.transaction()?;
        // Undone during a call that a restart interrupted. The reversal is queued separately.
        tx.execute(
            "UPDATE changes SET status='cancelled' WHERE status='pending' AND undone%2=1",
            [],
        )?;
        let mut taken = None;
        while let Some(c) = select(
            &tx,
            "status='pending' AND NOT EXISTS(SELECT 1 FROM changes busy WHERE busy.uid=changes.uid AND busy.status='applying')
             AND NOT EXISTS(SELECT 1 FROM imap_moves im WHERE im.uid=changes.uid)
             ORDER BY seq LIMIT 1",
            [],
        )?
        .pop()
        {
            let Some((thread_id, internet_id)) = tx
                .query_row("SELECT tid,internet_id FROM messages WHERE uid=?1", [&c.uid], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?
            else {
                removed(&tx, &c.uid)?;
                continue;
            };
            // Another device took the message out of the inbox. Graph would still move it.
            if c.op == Mutation::Archive
                && !matches!(&c.inverse, Mutation::Move { folder } if folder == "inbox")
            {
                retire(&tx, c.seq)?;
                continue;
            }
            tx.execute(
                "UPDATE changes SET status='applying',undone=undone+2 WHERE seq=?1",
                [c.seq],
            )?;
            taken = Some(Pending {
                seq: c.seq,
                uid: c.uid,
                thread_id,
                internet_id,
                action: c.op,
            });
            break;
        }
        tx.commit()?;
        Ok(taken)
    }
    /// Records the answer to a change from `take_pending`. `retry` covers temporary errors,
    /// after which the provider may have applied it or not. Any other failure is a refusal,
    /// and the mailbox goes back to showing the provider's version.
    pub fn complete_pending(&self, seq: i64, success: bool, retry: bool) -> Result<()> {
        self.complete_pending_with_id(seq, success, retry, None)
    }
    /// An IMAP MOVE can assign a new UID. Change it in the same transaction as
    /// the acknowledgment, including any reversal queued while MOVE was in flight.
    pub fn complete_pending_with_id(
        &self,
        seq: i64,
        success: bool,
        retry: bool,
        replacement: Option<&str>,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        // It may have been answered, requeued or deleted since the call began.
        let Some(mut c) = select(&tx, "seq=?1 AND status='applying'", [seq])?.pop() else {
            return Ok(());
        };
        if success
            && !retry
            && replacement.is_none()
            && self.account.provider == spoke_model::Provider::Imap
            && property(&c.op).0 == 0
        {
            moves::hold(&tx, &c, moves::MoveResult::MovedWithoutUid)?;
            tx.commit()?;
            return Ok(());
        }
        if let Some(uid) = replacement {
            if !success
                || retry
                || self.account.provider != spoke_model::Provider::Imap
                || property(&c.op).0 != 0
                || !uid.starts_with("imap:")
                || uid.len() > 4096
                || uid.chars().any(char::is_control)
            {
                return Err(Error::Invalid);
            }
            if c.uid != uid {
                if load(&tx, uid)?.is_some() {
                    moves::merge(&tx, &c.uid, uid)?;
                } else {
                    rekey_move(&tx, &c.uid, uid)?;
                    // The destination came from COPYUID, outside the sync
                    // cursor. Until its first echo, a reset or expunge may
                    // leave no removal record for it in the next listing.
                    tx.execute("INSERT OR IGNORE INTO recheck(uid) VALUES(?1)", [uid])?;
                }
                c.uid = uid.to_owned();
            }
        }
        let refused = !success && !retry;
        // Only a refused first attempt proves that the provider never had the change.
        let untouched = refused && c.attempts == 1;
        let queued = queue(&tx, &c.uid)?;
        let status = match (success, retry) {
            (true, _) => "done",
            _ if c.undone => "cancelled",
            (_, true) => "pending",
            _ => "failed",
        };
        tx.execute(
            "UPDATE changes SET status=?1,undone=undone-?2 WHERE seq=?3",
            params![status, if untouched { 2 } else { 0 }, seq],
        )?;
        if refused || (success && c.undone) {
            let Some(mut m) = load(&tx, &c.uid)? else {
                removed(&tx, &c.uid)?;
                tx.commit()?;
                return Ok(());
            };
            let later: Vec<_> = queued
                .iter()
                .filter(|n| n.seq > seq && property(&n.op) == property(&c.op))
                .collect();
            rewind(&mut m, &queued);
            if success {
                perform(&mut m, &c.op);
            }
            if c.undone
                && untouched
                && let Some(reversal) = later.iter().find(|n| n.receipt.is_empty())
            {
                retire(&tx, reversal.seq)?;
            }
            overlay(&tx, &mut m)?;
            // A newer edit already decides what is shown, so there is no failure to report.
            if !c.undone && later.iter().any(|n| holds(&m, &n.op)) {
                retire(&tx, seq)?;
            }
            update(&tx, &m)?;
            mail::rebuild(&tx, &m.thread_id)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn pending_counts(&self) -> Result<(u32, u32)> {
        Ok(self.db.query_row("SELECT (SELECT count(*) FROM changes WHERE status IN ('applying','pending','checking') AND undone%2=0),
            (SELECT count(*) FROM changes WHERE status IN ('failed','lost') AND undone%2=0)",[],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }
    pub fn lost_edits(&self) -> Result<u32> {
        Ok(self.db.query_row(
            "SELECT count(*) FROM changes WHERE status='lost' AND undone%2=0",
            [],
            |r| r.get(0),
        )?)
    }

    /// Acknowledge changes for retired UIDs. They cannot be replayed.
    pub fn dismiss_lost(&self) -> Result<()> {
        self.db.execute(
            "UPDATE changes SET status='cancelled',undone=undone|1 WHERE status='lost'",
            [],
        )?;
        Ok(())
    }

    /// Shows refused changes again and puts them back in the queue.
    pub fn retry_failed(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let uids = tx
            .prepare("SELECT DISTINCT uid FROM changes WHERE status='failed' AND undone%2=0")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for uid in uids {
            let Some(mut m) = load(&tx, &uid)? else {
                removed(&tx, &uid)?;
                continue;
            };
            rewind(&mut m, &queue(&tx, &uid)?);
            tx.execute(
                "UPDATE changes SET status='pending' WHERE uid=?1 AND status='failed' AND undone%2=0",
                [&uid],
            )?;
            overlay(&tx, &mut m)?;
            update(&tx, &m)?;
            mail::rebuild(&tx, &m.thread_id)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod archive_submitted_tests {
    use super::*;
    use spoke_model::Provider;

    fn mailbox(provider: Provider, sample: bool) -> Mailbox {
        let db = Connection::open_in_memory().unwrap();
        apply_schema(&db).unwrap();
        let mailbox = Mailbox {
            account: Account {
                id: "work".into(),
                provider,
                email: "sender@example.test".into(),
                name: String::new(),
                aliases: vec![],
                signature: String::new(),
                sample,
            },
            generation: "test".into(),
            checkpoints: None,
            db,
        };
        crate::outbox::migrate_and_recover(&mailbox.db, &mailbox.account).unwrap();
        mailbox
    }

    fn add(m: &Mailbox, uid: &str, tid: &str, folder: &str) -> Message {
        let message = Message {
            account_id: m.account.id.clone(),
            id: uid.into(),
            thread_id: tid.into(),
            internet_id: format!("<{uid}@example.test>"),
            folder: folder.into(),
            unread: true,
            starred: true,
            labels: vec!["keep".into()],
            ..Message::default()
        };
        mail::insert(&m.db, &m.account, &message, None).unwrap();
        mail::rebuild(&m.db, tid).unwrap();
        message
    }

    fn submit(m: &mut Mailbox, uids: &[&str], receipt: &str) -> usize {
        let tx = m.db.transaction().unwrap();
        let count = archive_submitted(
            &tx,
            m.account.provider,
            m.account.sample,
            "thread",
            &uids.iter().map(|uid| (*uid).to_owned()).collect::<Vec<_>>(),
            receipt,
        )
        .unwrap();
        tx.commit().unwrap();
        count
    }

    fn inbox(m: &Mailbox) -> bool {
        m.db.query_row("SELECT inbox FROM threads WHERE tid='thread'", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn opening_keeps_undo_for_a_different_property_but_protects_newer_reads() {
        let mut m = mailbox(Provider::Gmail, true);
        let a = add(&m, "a", "thread", "inbox");
        let thread = ["thread".to_string()];
        let versions = BTreeMap::from([("a", a.revision.as_str())]);
        m.mutate(&thread, &Mutation::Read { value: true }, "read")
            .unwrap();
        m.mutate(&thread, &Mutation::Read { value: false }, "unread")
            .unwrap();
        m.mutate(&thread, &Mutation::Archive, "done").unwrap();
        let (_, changed) = m.mark_viewed_read("thread", &versions).unwrap();
        assert_eq!(changed, 1);
        assert_eq!(m.undo("done").unwrap(), ["thread"]);
        let now = load(&m.db, "a").unwrap().unwrap();
        assert_eq!(now.folder, "inbox");
        assert!(!now.unread);
        assert_eq!(m.undo("unread").unwrap(), ["thread"]);
        assert!(matches!(m.undo("read"), Err(Error::Conflict)));
        assert!(!load(&m.db, "a").unwrap().unwrap().unread);
    }

    #[test]
    fn opening_one_conversation_keeps_batch_undo_even_when_the_provider_refuses_the_open() {
        let mut m = mailbox(Provider::Gmail, false);
        let ids = ["a", "b", "c"];
        for id in ids {
            let mut msg = add(&m, id, id, "inbox");
            msg.unread = false;
            update(&m.db, &msg).unwrap();
            mail::rebuild(&m.db, id).unwrap();
        }
        let threads = ids.map(str::to_owned);
        m.mutate(&threads, &Mutation::Read { value: false }, "batch")
            .unwrap();
        let versions = BTreeMap::from([("b", "")]);
        assert_eq!(m.mark_viewed_read("b", &versions).unwrap().1, 1);
        assert_eq!(m.undo("batch").unwrap(), ids);
        let pending = m.take_pending().unwrap().unwrap();
        assert_eq!(pending.uid, "b");
        assert_eq!(pending.action, Mutation::Read { value: true });
        m.complete_pending(pending.seq, false, false).unwrap();
        assert!(m.take_pending().unwrap().is_none());
        for id in ids {
            assert!(!load(&m.db, id).unwrap().unwrap().unread);
        }
    }

    #[test]
    fn viewing_does_not_acknowledge_unseen_mail_or_partial_bodies() {
        let mut m = mailbox(Provider::Gmail, false);
        let mut read = add(&m, "seen", "thread", "inbox");
        let other = add(&m, "other", "different", "inbox");
        let draft = add(&m, "draft", "thread", "drafts");
        let mut label = add(&m, "label", "thread", "inbox");
        label.labels.push("DRAFT".into());
        update(&m.db, &label).unwrap();
        let mut partial = add(&m, "partial", "thread", "inbox");
        partial.labels.push("spoke:body-unavailable".into());
        update(&m.db, &partial).unwrap();
        let versions = BTreeMap::from([
            ("seen", ""),
            ("other", ""),
            ("draft", ""),
            ("label", ""),
            ("partial", ""),
            ("updated", "before"),
            ("gone", ""),
        ]);
        let latest = add(&m, "latest", "thread", "inbox");
        let updated = add(&m, "updated", "thread", "inbox");
        let (visit, changed) = m.mark_viewed_read("thread", &versions).unwrap();
        assert_eq!(changed, 1);
        read.unread = false;
        for expected in [read, other, draft, label, partial, latest, updated] {
            assert_eq!(load(&m.db, &expected.id).unwrap(), Some(expected));
        }
        let (again, changed) = m.mark_viewed_read("thread", &versions).unwrap();
        assert_eq!(changed, 0);
        assert_eq!(m.check_undo(&visit).unwrap(), ["thread"]);
        assert!(m.check_undo(&again).unwrap().is_empty());
    }

    #[test]
    fn archives_only_distinct_submitted_uids_still_in_the_thread_inbox() {
        let mut m = mailbox(Provider::Gmail, false);
        let first = add(&m, "first", "thread", "inbox");
        let second = add(&m, "second", "thread", "inbox");
        let untouched = [
            add(&m, "moved", "other-thread", "inbox"),
            add(&m, "archived", "thread", "archive"),
            add(&m, "trashed", "thread", "trash"),
            add(&m, "sent", "thread", "sent"),
            add(&m, "draft", "thread", "drafts"),
            add(&m, "incoming", "thread", "inbox"),
        ];
        assert_eq!(
            submit(
                &mut m,
                &[
                    "first", "missing", "moved", "archived", "trashed", "sent", "draft", "first",
                    "second"
                ],
                "submitted",
            ),
            2
        );
        for mut expected in [first, second] {
            expected.folder = "archive".into();
            assert_eq!(load(&m.db, &expected.id).unwrap(), Some(expected));
        }
        for expected in untouched {
            assert_eq!(load(&m.db, &expected.id).unwrap(), Some(expected));
        }
        assert!(inbox(&m));
        let changes = select(&m.db, "receipt='submitted' ORDER BY seq", []).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|c| c.op == Mutation::Archive
            && c.inverse
                == Mutation::Move {
                    folder: "inbox".into()
                }
            && c.status == "pending"));
        assert_eq!(submit(&mut m, &["first", "second"], "again"), 0);
        assert!(select(&m.db, "receipt='again'", []).unwrap().is_empty());
    }

    #[test]
    fn queues_provider_archives_and_keeps_sample_and_pop_local() {
        for provider in [
            Provider::Gmail,
            Provider::Graph,
            Provider::Imap,
            Provider::Pop3,
        ] {
            for sample in [false, true] {
                let mut m = mailbox(provider, sample);
                add(&m, "source", "thread", "inbox");
                assert_eq!(submit(&mut m, &["source"], "submitted"), 1);
                assert!(!inbox(&m));
                let change = select(&m.db, "receipt='submitted'", [])
                    .unwrap()
                    .pop()
                    .unwrap();
                let local = sample || provider == Provider::Pop3;
                assert_eq!(change.status, if local { "done" } else { "pending" });
                let intents: i64 =
                    m.db.query_row("SELECT count(*) FROM imap_intents", [], |r| r.get(0))
                        .unwrap();
                assert_eq!(
                    intents,
                    if provider == Provider::Imap && !sample {
                        1
                    } else {
                        0
                    }
                );
                assert_eq!(m.check_undo("submitted").unwrap(), vec!["thread"]);
                assert_eq!(m.undo("submitted").unwrap(), vec!["thread"]);
                assert_eq!(load(&m.db, "source").unwrap().unwrap().folder, "inbox");
                assert!(inbox(&m));
                assert_eq!(m.pending_counts().unwrap(), (0, 0));
            }
        }
    }

    #[test]
    fn a_destination_bound_belongs_to_just_one_move_attempt() {
        let mut m = mailbox(Provider::Imap, false);
        let source = "imap:SU5CT1g:1:2";
        let dest = "imap:QXJjaGl2ZQ:2:94";
        add(&m, source, "thread", "inbox");
        assert_eq!(submit(&mut m, &[source], "submitted"), 1);
        let seq = m.take_pending().unwrap().unwrap().seq;
        let count = |m: &Mailbox| {
            m.db.query_row("SELECT count(*) FROM imap_move_bounds", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(
            m.record_move_bound(seq, source, "imap:name:2:0"),
            Err(Error::Invalid)
        );
        assert_eq!(
            m.record_move_bound(seq, "other", dest),
            Err(Error::Conflict)
        );
        assert_eq!(count(&m), 0);
        m.record_move_bound(seq, source, dest).unwrap();
        m.uncertain_pending(seq).unwrap();
        assert_eq!(count(&m), 1);
        m.verify_move(source, true).unwrap();
        assert_eq!(count(&m), 0);
        assert_eq!(m.record_move_bound(seq, source, dest), Err(Error::Conflict));
        assert_eq!(m.take_pending().unwrap().unwrap().seq, seq);
        m.record_move_bound(seq, source, dest).unwrap();
        m.complete_pending_with_id(seq, true, false, Some(dest))
            .unwrap();
        assert_eq!(count(&m), 0);
    }

    #[test]
    fn keeps_an_imap_smtp_copy_moved_to_the_inbox_local() {
        let mut m = mailbox(Provider::Imap, false);
        add(&m, "smtp-copy:accepted", "thread", "inbox");
        assert_eq!(submit(&mut m, &["smtp-copy:accepted"], "submitted"), 1);
        let changes = select(&m.db, "receipt='submitted'", []).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].status, "done");
        assert_eq!(m.pending_counts().unwrap(), (0, 0));
        assert_eq!(m.undo("submitted").unwrap(), vec!["thread"]);
        assert_eq!(m.pending_counts().unwrap(), (0, 0));
        assert!(inbox(&m));
    }

    #[test]
    fn retains_clearance_receipt_for_undo_without_awarding_a_noop() {
        let mut m = mailbox(Provider::Gmail, true);
        add(&m, "source", "thread", "inbox");
        assert_eq!(submit(&mut m, &["source"], "submitted"), 1);
        let saved: String =
            m.db.query_row(
                "SELECT v FROM settings WHERE k='inboxMilestones'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let history: serde_json::Value = parse(&saved).unwrap();
        assert_eq!(history["candidate"], "submitted");
        assert_eq!(submit(&mut m, &["missing", "source"], "noop"), 0);
        let after: String =
            m.db.query_row(
                "SELECT v FROM settings WHERE k='inboxMilestones'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(saved, after);
        m.undo("submitted").unwrap();
        let saved: String =
            m.db.query_row(
                "SELECT v FROM settings WHERE k='inboxMilestones'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let history: serde_json::Value = parse(&saved).unwrap();
        assert!(history["candidate"].is_null());
    }

    #[test]
    fn supersedes_failed_folder_edits_only_for_eligible_messages() {
        let mut m = mailbox(Provider::Graph, false);
        let source = add(&m, "source", "thread", "inbox");
        let moved = add(&m, "moved", "thread", "trash");
        for message in [&source, &moved] {
            record(
                &m.db,
                "failed",
                message,
                &Mutation::Archive,
                &Mutation::Move {
                    folder: "inbox".into(),
                },
                "failed",
                Provider::Graph,
            )
            .unwrap();
        }
        assert_eq!(submit(&mut m, &["source", "moved"], "submitted"), 1);
        let old = select(&m.db, "receipt='failed' ORDER BY seq", []).unwrap();
        assert_eq!(old[0].status, "cancelled");
        assert!(old[0].undone);
        assert_eq!(old[1].status, "failed");
        assert!(!old[1].undone);
        assert_eq!(load(&m.db, "moved").unwrap(), Some(moved));
    }

    #[test]
    fn participates_in_the_callers_transaction_and_rolls_back_on_failure() {
        let mut m = mailbox(Provider::Imap, true);
        let source = add(&m, "source", "thread", "inbox");
        {
            let tx = m.db.transaction().unwrap();
            assert_eq!(
                archive_submitted(
                    &tx,
                    Provider::Imap,
                    true,
                    "thread",
                    &["source".into()],
                    "submitted"
                )
                .unwrap(),
                1
            );
            assert_eq!(load(&tx, "source").unwrap().unwrap().folder, "archive");
            tx.rollback().unwrap();
        }
        assert_eq!(load(&m.db, "source").unwrap(), Some(source.clone()));
        assert!(inbox(&m));
        assert!(select(&m.db, "1=1", []).unwrap().is_empty());
        assert!(
            !m.db
                .prepare("SELECT 1 FROM settings WHERE k='inboxMilestones'")
                .unwrap()
                .exists([])
                .unwrap()
        );
        m.db.execute_batch("CREATE TRIGGER refuse_archive BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'refused'); END;").unwrap();
        {
            let tx = m.db.transaction().unwrap();
            assert_eq!(
                archive_submitted(
                    &tx,
                    Provider::Imap,
                    true,
                    "thread",
                    &["source".into()],
                    "submitted"
                ),
                Err(Error::Storage)
            );
        }
        assert_eq!(load(&m.db, "source").unwrap(), Some(source));
        assert!(inbox(&m));
        assert!(select(&m.db, "1=1", []).unwrap().is_empty());
    }

    #[test]
    fn rejects_empty_receipts_before_changing_mail() {
        let m = mailbox(Provider::Gmail, false);
        let source = add(&m, "source", "thread", "inbox");
        assert_eq!(
            archive_submitted(
                &m.db,
                Provider::Gmail,
                false,
                "thread",
                &["source".into()],
                ""
            ),
            Err(Error::Invalid)
        );
        assert_eq!(load(&m.db, "source").unwrap(), Some(source));
        assert!(select(&m.db, "1=1", []).unwrap().is_empty());
    }
}
