//! Keeps the provider's copy of a draft in step with the local one. `drafts.conflict` says what
//! the draft is. `draft_copies` says what is known about the provider's copy, so trouble there never
//! gets in the way of editing or discarding. Sending waits if another client may have sent the copy.
//!
//! `drafts.synced` is the revision that the copy holds, or -1 without one. It is -2 - revision once the
//! copy was seen in a state we cannot account for, until someone has looked at the copy itself.
use super::*;

/// Discarded or sent, but the provider may still hold a copy. Never shown and never saved again.
const TOMBSTONE: i64 = 3;
/// Another client changed the provider's copy. Synced again once the user has decided.
pub(super) const CONFLICT: i64 = 4;
/// `draft_copies.rejected` when the copy is gone. No revision is uploaded until a person asks.
/// `drafts.remote` then says what it was, because it may still turn up in Sent.
const MISSING: i64 = i64::MAX;
/// How long a copy that never turned up is looked for.
const WEEK: i64 = 7 * 86_400;
/// `draft_copies.busy` while a request may change the copy, and while it only looks at it.
const WRITING: i64 = 1;
const LOOKING: i64 = 2;

/// The copy that a provider holds of a draft, as far as this mailbox knows.
#[derive(PartialEq, Eq)]
pub struct DraftCopy {
    /// What it was created under. The message itself is sent with another Message-ID.
    pub internet_id: String,
    /// `None` if the answer to its creation was lost. Look it up by `internet_id`.
    pub remote: Option<String>,
    /// The sender reviewed an earlier disappearance. Recheck this copy
    /// before making separate messages in case the draft has reappeared.
    pub reviewed_missing: bool,
    written: Vec<String>,
}
impl DraftCopy {
    /// Like `DraftSync::wrote_draft`.
    pub fn wrote_draft(&self, copy: &Draft) -> bool {
        fingerprint::known(&self.written, copy)
    }
}

/// The provider's name for a copy and its version, as `online/delivery.rs` stores them.
#[derive(Deserialize)]
struct Reference {
    id: String,
    revision: String,
}
pub(super) fn graph_item(remote: &str) -> Option<String> {
    parse::<Reference>(remote)
        .ok()
        .map(|item| item.id)
        .filter(|id| !id.is_empty())
}

impl Reference {
    /// Graph keeps the ID of a draft when it is changed, moved or sent. At Gmail every edit makes
    /// another message, and the revision is the ID of that.
    fn names(&self, m: &Message) -> bool {
        m.id == self.id || m.id == self.revision
    }
    /// Whether this is the version we know. Graph lists the change key that is part of the ETag.
    fn shows(&self, m: &Message) -> bool {
        let tag = self.revision.strip_prefix("W/").unwrap_or(&self.revision);
        m.id == self.revision || m.id == self.id && tag.trim_matches('"') == m.revision
    }
}

pub struct DraftSync {
    started: i64,
    /// When the last request started that may have changed the provider's copy unnoticed, or 0.
    doubt: i64,
    /// Fingerprints of what the provider's copy may hold through us, and of the content of this job.
    written: Vec<String>,
    /// The stored fingerprints from before this job, as they were read.
    before: String,
    pub delivery: Delivery,
    pub remote: Option<String>,
    pub discard: bool,
    /// The copy was seen in a state we cannot account for. Look at it and write nothing. Report
    /// `Saved` with its current reference if it still is our own, else `Conflict` or `Missing`.
    pub check: bool,
    /// An earlier request may have created a copy whose reference was lost. Look it up by
    /// `delivery.internet_id` and go on from there. Do not create another one.
    pub reconcile: bool,
    /// That request is long over. Report `Missing` if the lookup finds nothing. While this is false
    /// the copy may still turn up, so report `Unknown`.
    pub conclusive: bool,
}
impl DraftSync {
    /// Whether `copy`, as the provider holds it now, is what this mailbox wrote there last, attempted
    /// to write since, or is about to write. An unexpected version of such a copy holds nobody else's
    /// work: go on from its current reference. Anything else is a conflict.
    ///
    /// Tolerates what providers change, by the rules of `spoke_sync::same_draft`. A draft that cannot
    /// be read with certainty has to match byte for byte.
    pub fn wrote_draft(&self, copy: &Draft) -> bool {
        fingerprint::known(&self.written, copy)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftOutcome<'a> {
    /// The provider holds this revision under the given reference.
    Saved(&'a str),
    /// Answers a `discard` job: the copy is deleted, or the known one was gone already.
    Removed,
    /// The provider confirmed deletion of the checked draft.
    Deleted,
    /// Nothing was changed. Try again, no sooner than `at`.
    Retry { at: i64 },
    /// The request may have been applied. This is the safe answer to any unexpected error.
    Unknown,
    /// Nothing was changed, and this revision will never be accepted.
    Rejected,
    /// Another client changed the provider's copy. A message that is waiting in the outbox is held.
    Conflict,
    /// The provider holds no copy: the known one is gone, or a `conclusive` lookup found nothing.
    /// Another client may have sent it, so a message that is waiting in the outbox is held. Editing
    /// goes on, and so does sending once a person asks for it again. Another copy is made only on
    /// request. For a `discard` job the lookup is repeated during a week, in case the copy turns up
    /// late.
    Missing,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DraftTrouble {
    pub draft_id: String,
    /// `conflict`, `missing`, `rejected`, `unconfirmed` or `retrying`.
    pub state: String,
    /// When it is tried again, or 0 if that takes a person or another edit.
    pub retry_at: i64,
}

/// Takes a draft out of use. An empty tombstone stays while the provider may hold our copy.
pub(super) fn bury(db: &Connection, id: &str) -> Result<()> {
    parents::forget(db, id)?;
    let row = db
        .query_row(
            "SELECT d.conflict,d.payload,(d.remote IS NOT NULL AND coalesce(s.rejected,-1)<>?2) OR coalesce(s.busy OR s.doubt,0)
            FROM drafts d LEFT JOIN draft_copies s ON s.draft=d.id WHERE d.id=?1",
            params![id, MISSING],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    match row {
        None | Some((TOMBSTONE, ..)) => Ok(()),
        // In a conflict the provider holds the other client's version. It is not ours to delete.
        Some((state, _, copied)) if state == CONFLICT || !copied => erase(db, id),
        Some((_, payload, _)) => {
            db.execute(
                "UPDATE drafts SET conflict=?1,payload=?2 WHERE id=?3",
                params![TOMBSTONE, json(&blank(parse(&payload)?))?, id],
            )?;
            db.execute(
                "UPDATE draft_copies SET tries=0,retry_at=0 WHERE draft=?1",
                [id],
            )?;
            Ok(())
        }
    }
}
/// What a tombstone keeps of a draft.
fn blank(d: Draft) -> Draft {
    Draft {
        id: d.id,
        account_id: d.account_id,
        thread_id: d.thread_id,
        revision: d.revision,
        ..Draft::default()
    }
}
/// Makes the next upload a new copy under a new Message-ID. If the old one never turned up, it gets
/// a tombstone of its own and is still deleted when it does.
fn renew(db: &Connection, id: &str) -> Result<()> {
    // A stale Retry or Keep both action must not clear evidence that an
    // outgoing copy was lost while delivery is checking it.
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
        [id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(Error::Conflict);
    }
    // Uploading a replacement does not tell us whether someone sent the
    // original elsewhere. A definitively refused first upload has no
    // attempt left to review, even if a send spotted its absence first.
    db.execute(
        "INSERT INTO copy_reviews(draft,candidate,sent,acknowledged)
         SELECT s.draft,s.internet_id,0,0 FROM draft_copies s
         JOIN attempts a ON a.internet_id=s.internet_id
         WHERE s.draft=?1 AND s.rejected=?2
         ON CONFLICT(draft,candidate) DO NOTHING",
        params![id, MISSING],
    )?;
    let lost: Option<(String, String)> = db
        .query_row(
            "SELECT s.internet_id,d.payload FROM drafts d JOIN draft_copies s ON s.draft=d.id
            WHERE d.id=?1 AND s.rejected=?2 AND s.doubt<>0",
            params![id, MISSING],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((grave, payload)) = lost {
        let rest = Draft {
            id: grave.clone(),
            ..blank(parse(&payload)?)
        };
        db.execute(
            "INSERT INTO origins(id,tid,sender,parent,created) SELECT ?1,tid,sender,parent,created FROM origins WHERE id=?2",
            [grave.as_str(), id],
        )?;
        db.execute(
            "INSERT INTO drafts(id,revision,payload,updated,synced,conflict) SELECT ?1,revision,?2,updated,-1,?3 FROM drafts WHERE id=?4",
            params![grave, json(&rest)?, TOMBSTONE, id],
        )?;
        // Its turn comes after the new upload, which a person is waiting for.
        db.execute(
            "UPDATE draft_copies SET draft=?1,tries=0,retry_at=1 WHERE draft=?2",
            [grave.as_str(), id],
        )?;
    }
    db.execute("DELETE FROM draft_copies WHERE draft=?1", [id])?;
    db.execute(
        "UPDATE drafts SET conflict=0,remote=NULL,synced=-1 WHERE id=?1",
        [id],
    )?;
    Ok(())
}
/// What a feed or a search says about the copy of a draft. That can be old or lack recipients, so an
/// unknown version does not prove an edit. It only calls for a look at the copy itself. `sent` means
/// that the message is in Sent. If it is a copy, its Message-ID is returned.
pub(super) fn sighted(db: &Connection, m: &Message, sent: bool) -> Result<Option<String>> {
    // This runs for every message of our own. Only a match may read the row of a draft, because the
    // reference is stored behind the text and up to 32 MB of files.
    let found = db
        .prepare_cached(
            "SELECT d.id,s.internet_id,d.remote,s.written,o.sender FROM drafts d JOIN draft_copies s ON s.draft=d.id
            JOIN origins o ON o.id=d.id
            WHERE d.id IN (SELECT draft FROM draft_copies WHERE internet_id=?1 UNION ALL
                SELECT id FROM drafts INDEXED BY draft_references WHERE remote IS NOT NULL AND instr(remote,?2))
            AND d.conflict<>?3",
        )?
        .query_map(params![m.internet_id, m.id, TOMBSTONE], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, internet_id, remote, written, sender) in found {
        let known = remote.and_then(|text| parse::<Reference>(&text).ok());
        if internet_id != m.internet_id && !known.as_ref().is_some_and(|r| r.names(m)) {
            continue;
        }
        // A matching identifier on a message written by a different
        // sender cannot dispose of this draft or resolve its queued send.
        if sent && address::addresses(&m.from) == [sender.to_ascii_lowercase()] {
            evidence::expect(db, &id, m.at)?;
            if known.is_some_and(|r| r.id != m.id) {
                // This is another message. The draft may still be there.
                suspect(db, &id)?;
            } else {
                // The copy itself went out, so there is none left to look for.
                db.execute("UPDATE draft_copies SET doubt=0 WHERE draft=?1", [&id])?;
                if !missing(db, &id)? {
                    lose(db, &id, m.at)?;
                }
            }
            return Ok(Some(internet_id));
        }
        let ours = m.folder == "drafts"
            && (known.is_some_and(|r| r.shows(m))
                || evidence::content(db, m)?.is_some_and(|c| {
                    parse::<Vec<String>>(&written).is_ok_and(|w| fingerprint::known(&w, &c))
                }));
        if !ours {
            suspect(db, &id)?;
        }
    }
    Ok(None)
}
/// Asks for a look at a known copy.
fn suspect(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE drafts SET synced=-2-synced WHERE id=?1 AND synced>=0 AND remote IS NOT NULL AND conflict=0",
        [id],
    )?;
    Ok(())
}
/// The copy is gone, or it never arrived. Another client may have sent it.
pub(super) fn lose(db: &Connection, id: &str, now: i64) -> Result<()> {
    evidence::expect(db, id, now)?;
    // One whose reference was never known may still turn up.
    db.execute(
        "UPDATE draft_copies SET rejected=?2,
        doubt=CASE WHEN (SELECT remote FROM drafts WHERE id=?1) IS NULL THEN doubt ELSE 0 END WHERE draft=?1",
        params![id, MISSING],
    )?;
    db.execute("UPDATE drafts SET synced=-1 WHERE id=?1", [id])?;
    // Unlike an ordinary delivery the group claim only checks the original
    // draft. Interrupt it now so a restart cannot treat this loss as reviewed.
    if db.execute(
        "UPDATE attempts SET claim=NULL,started=NULL WHERE draft=?1 AND sent_at IS NULL
         AND internet_id=(SELECT o.internet_id FROM outbox o JOIN separate_sends s ON s.draft=o.id
             WHERE o.id=?1 AND o.state='sending')",
        [id],
    )? == 1
    {
        db.execute("UPDATE outbox SET state='uncertain' WHERE id=?1", [id])?;
    }
    hold(db, id, true)
}
/// The copy holds another client's work. The user has to choose between the versions.
pub(super) fn dispute(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE drafts SET conflict=?1 WHERE id=?2",
        params![CONFLICT, id],
    )?;
    hold(db, id, true)
}
/// Keeps a waiting message from going out by itself once another client has touched its draft. A copy
/// that was missing before the message was queued does not count: whoever queued it had been told.
pub(super) fn hold(db: &Connection, id: &str, copied: bool) -> Result<()> {
    db.execute(
        "UPDATE outbox SET state=CASE WHEN (SELECT conflict FROM drafts WHERE id=?1)=?2 THEN 'failed' ELSE 'uncertain' END
        WHERE id=?1 AND state='queued' AND EXISTS(SELECT 1 FROM drafts d JOIN draft_copies s ON s.draft=d.id
            WHERE d.id=?1 AND (d.conflict=?2 OR (?3 AND s.rejected=?4)))",
        params![id, CONFLICT, copied, MISSING],
    )?;
    Ok(())
}
/// Whether drafts stay on this device. Then there is no copy to upload, to look at or to lose.
pub(super) fn local_only(account: &Account) -> bool {
    account.sample || account.provider.is_standard()
}
/// A normal send skips a previously acknowledged missing draft. Separate sends
/// check again so they cannot leave a live group draft alongside the copies.
pub(super) fn copy(
    db: &Connection,
    account: &Account,
    id: &str,
    include_missing: bool,
) -> Result<Option<DraftCopy>> {
    if local_only(account) {
        return Ok(None);
    }
    let row = db
        .query_row(
            "SELECT s.internet_id,d.remote,s.written,coalesce(s.rejected,-1)=?2
             FROM drafts d JOIN draft_copies s ON s.draft=d.id
             WHERE d.id=?1 AND (?3 OR coalesce(s.rejected,-1)<>?2)
             AND (d.remote IS NOT NULL OR s.busy OR s.doubt)",
            params![id, MISSING, include_missing],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?;
    row.map(|(internet_id, remote, written, reviewed_missing)| {
        Ok(DraftCopy {
            internet_id,
            remote,
            reviewed_missing,
            written: parse(&written)?,
        })
    })
    .transpose()
}
/// Sent can be searchable before the next successful feed page. Keep
/// checking the old Message-ID even if the user requested a fresh copy.
pub(super) fn missing_copies(
    db: &Connection,
    account: &Account,
    draft: &str,
) -> Result<Vec<MissingCopy>> {
    if local_only(account) {
        return Ok(Vec::new());
    }
    let mut query = db.prepare_cached(&format!(
        "SELECT a.internet_id,i.remote,coalesce(i.sender,o.sender,r.sender),a.draft,
            coalesce(i.created,o.created,a.started,0),a.draft<>?1 AND coalesce(v.acknowledged,0)=0,
            coalesce(v.acknowledged,0)
         FROM attempts a LEFT JOIN draft_copy_refs i USING(internet_id)
         LEFT JOIN origins o ON o.id=a.draft LEFT JOIN retired_senders r ON r.draft=a.draft
         LEFT JOIN copy_reviews v ON v.draft=?1 AND v.candidate=a.internet_id
         WHERE a.draft IN ({})
         AND a.revision<0 AND a.sent_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM draft_copies s WHERE s.draft=?1 AND s.internet_id=a.internet_id
                         AND coalesce(s.rejected,-1)<>?2)
         ORDER BY a.started DESC,a.internet_id", senders::family("?1")),
    )?;
    let mut rows = query.query(params![draft, MISSING])?;
    let mut copies = Vec::new();
    while let Some(row) = rows.next()? {
        let item = row.get::<_, Option<String>>(1)?.and_then(|value| {
            parse::<Reference>(&value)
                .ok()
                .map(|reference| reference.id)
        });
        copies.push(MissingCopy {
            internet_id: row.get(0)?,
            item,
            sender: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            source: row.get(3)?,
            created: row.get(4)?,
            check_source: row.get(5)?,
            reviewed: row.get(6)?,
        });
    }
    Ok(copies)
}

/// A replacement can be synced while an earlier copy is still missing.
/// Acknowledging an uncertain delivery only lets the person resume editing.
/// Each new send must confirm the saved revision until the copy turns up.
/// A recovered draft owns the review if its source check held the send.
pub(super) fn needs_missing_review(db: &Connection, id: &str) -> Result<bool> {
    Ok(missing(db, id)? || db.query_row(
        "SELECT EXISTS(SELECT 1 FROM copy_reviews v JOIN attempts a ON a.internet_id=v.candidate
         WHERE v.draft=?1 AND v.sent=0 AND a.sent_at IS NULL)",
        [id],
        |r| r.get(0),
    )?)
}

pub(super) fn missing(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_copies WHERE draft=?1 AND rejected=?2)",
        params![id, MISSING],
        |r| r.get(0),
    )?)
}
pub(super) fn erase(db: &Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM drafts WHERE id=?1", [id])?;
    db.execute("DELETE FROM draft_copies WHERE draft=?1", [id])?;
    db.execute(
        "DELETE FROM origins WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
        [id],
    )?;
    Ok(())
}

/// Syncs whose owner is gone may or may not have reached the provider.
pub(super) fn interrupted(db: &Connection, started_before: i64) -> Result<()> {
    db.execute(
        "UPDATE draft_copies SET busy=0,doubt=CASE busy WHEN ?2 THEN max(started,1) ELSE doubt END
        WHERE busy<>0 AND started<?1",
        [started_before, WRITING],
    )?;
    Ok(())
}

/// A subsequent discard can remove the last reference to the provider
/// copy before its replacement reaches the outbox.
fn remember_if_copied(db: &Connection, source: &str, now: i64) -> Result<()> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_sources WHERE source=?1 OR copy=?1)",
        [source],
        |r| r.get::<_, bool>(0),
    )? {
        evidence::expect(db, source, now)?;
    }
    Ok(())
}

impl Mailbox {
    /// Bind the wire reply headers before upload. The same record follows
    /// a forgotten creation into cleanup and expires with its provider copy.
    pub fn draft_link(&self, job: &DraftSync, stamp: Option<[u8; 32]>) -> Result<Option<[u8; 32]>> {
        if job.delivery.generation != self.generation
            || job.delivery.draft.account_id != self.account.id
        {
            return Err(Error::WrongAccount);
        }
        let id = &job.delivery.draft.id;
        let claim = &job.delivery.claim;
        if let Some(expected) = stamp {
            if job.discard || job.check {
                return Err(Error::Invalid);
            }
            self.db.execute(
                "INSERT OR IGNORE INTO draft_links(draft,stamp)
                 SELECT draft,?3 FROM draft_copies WHERE draft=?1 AND claim=?2 AND busy=1",
                params![id, claim, expected],
            )?;
        }
        let saved = self
            .db
            .query_row(
                "SELECT l.stamp FROM draft_copies c LEFT JOIN draft_links l ON l.draft=c.draft
                WHERE c.draft=?1 AND c.claim=?2 AND c.busy<>0",
                params![id, claim],
                |row| row.get::<_, Option<[u8; 32]>>(0),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        if stamp.is_some() && saved != stamp {
            return Err(Error::Conflict);
        }
        Ok(saved)
    }

    pub fn claim_draft(&mut self, now: i64) -> Result<Option<DraftSync>> {
        if local_only(&self.account) {
            return Ok(None);
        }
        let tx = self.db.unchecked_transaction()?;
        interrupted(&tx, now.saturating_sub(LEASE))?;
        let row = tx
            .query_row(
                "SELECT d.payload,d.remote,d.conflict=?2,d.conflict<>?2 AND d.synced<-1,
                    coalesce(s.doubt,0),coalesce(s.written,'[]'),s.internet_id,o.sender,o.parent
                FROM drafts d JOIN origins o ON o.id=d.id LEFT JOIN draft_copies s ON s.draft=d.id
                WHERE coalesce(s.busy,0)=0 AND coalesce(s.retry_at,0)<=?1 AND (d.conflict=?2 OR (d.conflict<>?3
                    AND (d.synced<-1 OR (d.synced<d.revision AND d.updated<=?1-3
                        AND coalesce(s.rejected,-1)<d.revision AND d.id NOT IN (SELECT id FROM outbox)))))
                ORDER BY coalesce(s.retry_at,0),d.updated,d.id LIMIT 1",
                params![now, TOMBSTONE, CONFLICT],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, Option<String>>(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((payload, remote, discard, check, doubt, before, internet_id, sender, parent)) =
            row
        else {
            tx.commit()?;
            return Ok(None);
        };
        let draft: Draft = parse(&payload)?;
        let mut written: Vec<String> = parse(&before)?;
        if !discard && !check {
            let content = fingerprint::of(&draft);
            written.retain(|w| *w != content);
            written.push(content);
        }
        let new_copy = internet_id.is_none();
        let internet_id = internet_id.unwrap_or_else(evidence::message_id);
        let claim = random_id();
        tx.execute(
            "INSERT INTO draft_copies(draft,internet_id,claim,busy,started,written) VALUES(?1,?2,?3,?4,?5,?6)
            ON CONFLICT(draft) DO UPDATE SET claim=excluded.claim,busy=excluded.busy,started=excluded.started,written=excluded.written",
            params![
                draft.id,
                internet_id,
                claim,
                if check { LOOKING } else { WRITING },
                now,
                json(&written)?
            ],
        )?;
        if new_copy && self.account.provider == spoke_model::Provider::Gmail {
            tx.execute(
                "INSERT OR IGNORE INTO gmail_draft_history(draft,cursor)
                 SELECT ?1,json_extract(v,'$') FROM settings WHERE k='gmailHistory'",
                [&draft.id],
            )?;
        }
        // Both uploads and comparisons need the original reply headers.
        // Tombstones have already dropped them.
        let (parent, headers) = if discard {
            (parent, None)
        } else {
            parents::find(&tx, &draft.id, parent)?
        };
        tx.commit()?;
        Ok(Some(DraftSync {
            started: now,
            doubt,
            written,
            before,
            reconcile: doubt != 0 && remote.is_none(),
            conclusive: doubt != 0 && remote.is_none() && doubt <= now.saturating_sub(LEASE),
            delivery: Delivery {
                separate: false,
                separate_sources_checked: false,
                group_review: separate::Review::None,
                draft,
                internet_id,
                sender,
                parent,
                headers,
                copy: None,
                earlier_submissions: Vec::new(),
                missing_copies: Vec::new(),
                generation: self.generation.clone(),
                claim,
                previous: None,
                lookup_start: None,
                checks: checks::Checks::new(),
                history: checks::History::new(),
                prior_refused: false,
            },
            remote,
            discard,
            check,
        }))
    }
    /// Reports what became of a claimed sync. `Conflict` means the claim was taken over.
    pub fn settle_draft(&self, job: &DraftSync, outcome: DraftOutcome<'_>, now: i64) -> Result<()> {
        let d = &job.delivery.draft;
        if job.delivery.generation != self.generation || d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.unchecked_transaction()?;
        let (state, stored, tries, refused, open): (i64, bool, u32, Option<i64>, i64) = tx
            .query_row(
                "SELECT d.conflict,d.remote IS NOT NULL,s.tries,s.rejected,s.doubt FROM drafts d
                JOIN draft_copies s ON s.draft=d.id WHERE d.id=?1 AND s.claim=?2",
                params![d.id, job.delivery.claim],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let buried = state == TOMBSTONE;
        let lost = !buried && refused == Some(MISSING);
        let waiting = job.reconcile && !job.conclusive;
        if !stored
            && job.doubt == 0
            && !job.check
            && !job.discard
            && matches!(outcome, DraftOutcome::Rejected | DraftOutcome::Retry { .. })
        {
            // A relative may have queued while this first upload was in
            // flight. The provider definitively wrote nothing. Keep any
            // independent Sent proof, even if the editor was discarded.
            tx.execute(
                "DELETE FROM attempts WHERE internet_id=?1 AND revision<0 AND sent_at IS NULL",
                [&job.delivery.internet_id],
            )?;
        } else if buried || matches!(outcome, DraftOutcome::Unknown) {
            remember_if_copied(&tx, &d.id, now)?;
        }
        if !lost && let DraftOutcome::Saved(_) = outcome {
            tx.execute(
                "INSERT INTO draft_checks(draft,checked) VALUES(?1,?2)
                        ON CONFLICT(draft) DO UPDATE SET checked=excluded.checked",
                params![d.id, job.started],
            )?;
            tx.execute(
                "UPDATE draft_copy_refs SET created=?1 WHERE internet_id=?2",
                params![job.started, job.delivery.internet_id],
            )?;
        }
        let (doubt, rejected, retry_at) = match outcome {
            DraftOutcome::Removed | DraftOutcome::Deleted if job.discard => {
                if matches!(outcome, DraftOutcome::Deleted) {
                    // A successful delete settles only this provider copy.
                    // Never erase a send attempt or proof already in the feed.
                    tx.execute(
                        "DELETE FROM attempts WHERE internet_id=?1 AND revision<0 AND sent_at IS NULL",
                        [&job.delivery.internet_id],
                    )?;
                }
                erase(&tx, &d.id)?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Saved(_) if job.discard => return Err(Error::Invalid),
            DraftOutcome::Removed | DraftOutcome::Deleted => return Err(Error::Invalid),
            // While the request was open the copy was found in Sent. All that it saw is older, but its
            // reference still helps to recognise the copy.
            _ if lost => {
                if let DraftOutcome::Saved(remote) = outcome {
                    tx.execute(
                        "UPDATE drafts SET remote=?1 WHERE id=?2",
                        params![remote, d.id],
                    )?;
                    evidence::expect(&tx, &d.id, now)?;
                }
                (open, refused, 0)
            }
            DraftOutcome::Saved(remote) if job.check => {
                tx.execute(
                    "UPDATE drafts SET remote=?1,synced=-2-synced WHERE id=?2 AND synced<-1",
                    params![remote, d.id],
                )?;
                tx.execute(
                    "UPDATE draft_copies SET claim=NULL,busy=0,tries=0,retry_at=0 WHERE draft=?1",
                    [&d.id],
                )?;
                remember_if_copied(&tx, &d.id, now)?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Saved(remote) => {
                tx.execute(
                    "UPDATE drafts SET remote=?1,synced=?2 WHERE id=?3",
                    params![remote, d.revision, d.id],
                )?;
                let content = job.written.last();
                tx.execute(
                    "UPDATE draft_copies SET claim=NULL,busy=0,doubt=0,written=?1,tries=0,retry_at=0,rejected=NULL WHERE draft=?2",
                    params![json(&content.as_slice())?, d.id],
                )?;
                remember_if_copied(&tx, &d.id, now)?;
                return Ok(tx.commit()?);
            }
            // Nothing was written, so all that was known still holds. The question stays open.
            DraftOutcome::Unknown | DraftOutcome::Rejected if job.check => (job.doubt, refused, 0),
            DraftOutcome::Retry { at } if job.check => (job.doubt, refused, at),
            // The other client's version stays, whatever became of ours.
            DraftOutcome::Conflict if buried => {
                erase(&tx, &d.id)?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Conflict => {
                dispute(&tx, &d.id)?;
                (job.doubt, None, 0)
            }
            // It only looked for the result of an earlier request, and cannot say yet.
            DraftOutcome::Unknown | DraftOutcome::Missing if waiting => (job.doubt, None, 0),
            DraftOutcome::Unknown => (job.started.max(1), None, 0),
            DraftOutcome::Missing if buried => {
                let age = now.saturating_sub(job.doubt);
                if !job.reconcile || age > WEEK {
                    erase(&tx, &d.id)?;
                    return Ok(tx.commit()?);
                }
                // It may turn up late. Look again when twice as much time has passed.
                (job.doubt, None, now.saturating_add(age))
            }
            DraftOutcome::Missing => {
                lose(&tx, &d.id, now)?;
                let doubt = if job.reconcile { job.doubt } else { 0 };
                (doubt, Some(MISSING), 0)
            }
            DraftOutcome::Rejected => (job.doubt, Some(d.revision), 0),
            DraftOutcome::Retry { at } => (job.doubt, None, at),
        };
        if buried && !stored && doubt == 0 {
            // Discarded while its first upload was under way, and that never arrived.
            erase(&tx, &d.id)?;
            return Ok(tx.commit()?);
        }
        let pause = (5_i64 << tries.min(8)).min(LEASE);
        tx.execute(
            "UPDATE draft_copies SET claim=NULL,busy=0,doubt=?1,rejected=?2,tries=tries+1,retry_at=?3 WHERE draft=?4",
            params![doubt, rejected, retry_at.max(now.saturating_add(pause)), d.id],
        )?;
        if outcome != DraftOutcome::Unknown {
            tx.execute(
                "UPDATE draft_copies SET written=?1 WHERE draft=?2",
                params![job.before, d.id],
            )?;
        }
        Ok(tx.commit()?)
    }
    /// `settle_draft` for callers that cannot tell failures apart. Any failure counts as unknown.
    pub fn finish_draft(
        &self,
        job: &DraftSync,
        new_remote: Option<&str>,
        failed: bool,
    ) -> Result<()> {
        let outcome = match new_remote {
            _ if failed => DraftOutcome::Unknown,
            _ if job.discard => DraftOutcome::Removed,
            Some(remote) => DraftOutcome::Saved(remote),
            None => DraftOutcome::Unknown,
        };
        self.settle_draft(job, outcome, job.started)
    }
    /// Drafts that another client changed too. See `keep_local`.
    pub fn conflicts(&self) -> Result<Vec<String>> {
        Ok(self
            .db
            .prepare("SELECT id FROM drafts WHERE conflict=?1 ORDER BY updated DESC,id")?
            .query_map([CONFLICT], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Drafts whose latest edit has not reached the provider, or whose copy may have been changed there,
    /// and why. Once a draft is in the outbox only a conflict still matters.
    pub fn draft_troubles(&self) -> Result<Vec<DraftTrouble>> {
        Ok(self
            .db
            .prepare(
                "SELECT d.id,CASE WHEN d.conflict=?1 THEN 'conflict' WHEN s.rejected=?3 THEN 'missing'
                    WHEN s.rejected=d.revision THEN 'rejected' WHEN s.doubt OR d.synced<-1 THEN 'unconfirmed' ELSE 'retrying' END,
                    CASE WHEN d.conflict=?1 OR s.rejected>=d.revision THEN 0 ELSE s.retry_at END
                FROM drafts d JOIN draft_copies s ON s.draft=d.id WHERE d.conflict=?1 OR (d.conflict<>?2
                    AND d.synced<d.revision AND (s.rejected=?3 OR (s.busy=0 AND (s.doubt OR s.tries>0 OR d.synced<-1)))
                    AND d.id NOT IN (SELECT id FROM outbox)) ORDER BY d.updated DESC,d.id",
            )?
            .query_map([CONFLICT, TOMBSTONE, MISSING], |r| {
                Ok(DraftTrouble {
                    draft_id: r.get(0)?,
                    state: r.get(1)?,
                    retry_at: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// A person asks for another attempt: at the next opportunity, also after a rejection, and with a
    /// new copy if the old one is missing. A conflict needs `keep_local` or `discard` instead.
    pub fn retry_draft(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        match state(&tx, id)? {
            CONFLICT => return Err(Error::Conflict),
            TOMBSTONE => return Err(Error::Unavailable),
            _ if missing(&tx, id)? => renew(&tx, id)?,
            _ => {
                tx.execute(
                    "UPDATE draft_copies SET tries=0,retry_at=0,rejected=NULL WHERE draft=?1",
                    [id],
                )?;
            }
        }
        Ok(tx.commit()?)
    }
    /// Settles a conflict in favour of the local copy without touching the other client's version:
    /// the draft keeps its id and is uploaded as a new one. `discard` settles it the other way.
    pub fn keep_local(&mut self, id: &str) -> Result<Draft> {
        let tx = self.db.unchecked_transaction()?;
        match state(&tx, id)? {
            TOMBSTONE => return Err(Error::Unavailable),
            CONFLICT => {
                // The other client can still send its version. Remember the last
                // check or upload before renew removes the provider reference.
                if let Some(started) = tx
                    .query_row(
                        "SELECT started FROM draft_copies WHERE draft=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?
                {
                    evidence::expect(&tx, id, started)?;
                }
                renew(&tx, id)?;
            }
            _ if missing(&tx, id)? => renew(&tx, id)?,
            _ => {}
        }
        let payload: String =
            tx.query_row("SELECT payload FROM drafts WHERE id=?1", [id], |r| r.get(0))?;
        tx.commit()?;
        parse(&payload)
    }
}
pub(super) fn state(db: &Connection, id: &str) -> Result<i64> {
    db.query_row("SELECT conflict FROM drafts WHERE id=?1", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or(Error::Unavailable)
}
