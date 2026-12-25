//! Keeps the provider's copy of a draft in step with the local one. `drafts.conflict` says what
//! the draft is. `draft_copies` says what is known about the provider's copy, so trouble there never
//! gets in the way of editing, sending or discarding.
use super::*;

/// Discarded or sent, but the provider may still hold a copy. Never shown and never saved again.
const TOMBSTONE: i64 = 3;
/// Another client changed the provider's copy. Synced again once the user has decided.
pub(super) const CONFLICT: i64 = 4;
/// `draft_copies.rejected` when the copy is gone. No revision is uploaded until a person asks.
const MISSING: i64 = i64::MAX;
/// How long a copy that never turned up is looked for.
const WEEK: i64 = 7 * 86_400;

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
    /// Nothing was changed. Try again, no sooner than `at`.
    Retry { at: i64 },
    /// The request may have been applied. This is the safe answer to any unexpected error.
    Unknown,
    /// Nothing was changed, and this revision will never be accepted.
    Rejected,
    /// Another client changed the provider's copy.
    Conflict,
    /// The provider holds no copy: the known one is gone, or a `conclusive` lookup found nothing.
    /// Editing and sending go on. Another copy is made only if a person asks for it. For a `discard`
    /// job the lookup is repeated during a week, in case the copy turns up late.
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
    let row = db
        .query_row(
            "SELECT d.conflict,d.payload,d.remote IS NOT NULL OR coalesce(s.busy OR s.doubt,0)
            FROM drafts d LEFT JOIN draft_copies s ON s.draft=d.id WHERE d.id=?1",
            [id],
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
fn missing(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_copies WHERE draft=?1 AND rejected=?2)",
        params![id, MISSING],
        |r| r.get(0),
    )?)
}
fn erase(db: &Connection, id: &str) -> Result<()> {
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
        "UPDATE draft_copies SET busy=0,doubt=max(started,1) WHERE busy=1 AND started<?1",
        [started_before],
    )?;
    Ok(())
}

impl Mailbox {
    pub fn claim_draft(&mut self, now: i64) -> Result<Option<DraftSync>> {
        if self.account.sample {
            return Ok(None);
        }
        let tx = self.db.unchecked_transaction()?;
        interrupted(&tx, now.saturating_sub(LEASE))?;
        let row = tx
            .query_row(
                "SELECT d.payload,d.remote,d.conflict=?2,coalesce(s.doubt,0),coalesce(s.written,'[]'),s.internet_id,o.sender,o.parent
                FROM drafts d JOIN origins o ON o.id=d.id LEFT JOIN draft_copies s ON s.draft=d.id
                WHERE coalesce(s.busy,0)=0 AND coalesce(s.retry_at,0)<=?1 AND (d.conflict=?2 OR (d.conflict<>?3
                    AND d.synced<d.revision AND d.updated<=?1-3 AND coalesce(s.rejected,-1)<d.revision
                    AND d.id NOT IN (SELECT id FROM outbox)))
                ORDER BY coalesce(s.retry_at,0),d.updated,d.id LIMIT 1",
                params![now, TOMBSTONE, CONFLICT],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((payload, remote, discard, doubt, before, internet_id, sender, parent)) = row
        else {
            tx.commit()?;
            return Ok(None);
        };
        let draft: Draft = parse(&payload)?;
        let mut written: Vec<String> = parse(&before)?;
        if !discard {
            let content = fingerprint::of(&draft);
            written.retain(|w| *w != content);
            written.push(content);
        }
        let internet_id = internet_id.unwrap_or_else(evidence::message_id);
        let claim = random_id();
        tx.execute(
            "INSERT INTO draft_copies(draft,internet_id,claim,busy,started,written) VALUES(?1,?2,?3,1,?4,?5)
            ON CONFLICT(draft) DO UPDATE SET claim=excluded.claim,busy=1,started=excluded.started,written=excluded.written",
            params![draft.id, internet_id, claim, now, json(&written)?],
        )?;
        tx.commit()?;
        Ok(Some(DraftSync {
            started: now,
            doubt,
            written,
            before,
            reconcile: doubt != 0 && remote.is_none(),
            conclusive: doubt != 0 && remote.is_none() && doubt <= now.saturating_sub(LEASE),
            delivery: Delivery {
                draft,
                internet_id,
                sender,
                parent,
                generation: self.generation.clone(),
                claim,
            },
            remote,
            discard,
        }))
    }
    /// Reports what became of a claimed sync. `Conflict` means the claim was taken over.
    pub fn settle_draft(&self, job: &DraftSync, outcome: DraftOutcome<'_>, now: i64) -> Result<()> {
        let d = &job.delivery.draft;
        if job.delivery.generation != self.generation || d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.unchecked_transaction()?;
        let (state, stored, tries): (i64, bool, u32) = tx
            .query_row(
                "SELECT d.conflict,d.remote IS NOT NULL,s.tries FROM drafts d
                JOIN draft_copies s ON s.draft=d.id WHERE d.id=?1 AND s.claim=?2",
                params![d.id, job.delivery.claim],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let buried = state == TOMBSTONE;
        let waiting = job.reconcile && !job.conclusive;
        let (doubt, rejected, retry_at) = match outcome {
            DraftOutcome::Saved(remote) if !job.discard => {
                tx.execute(
                    "UPDATE drafts SET remote=?1,synced=?2 WHERE id=?3",
                    params![remote, d.revision, d.id],
                )?;
                let content = job.written.last();
                tx.execute(
                    "UPDATE draft_copies SET claim=NULL,busy=0,doubt=0,written=?1,tries=0,retry_at=0,rejected=NULL WHERE draft=?2",
                    params![json(&content.as_slice())?, d.id],
                )?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Removed if job.discard => {
                erase(&tx, &d.id)?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Saved(_) | DraftOutcome::Removed => return Err(Error::Invalid),
            // The other client's version stays, whatever became of ours.
            DraftOutcome::Conflict if buried => {
                erase(&tx, &d.id)?;
                return Ok(tx.commit()?);
            }
            DraftOutcome::Conflict => {
                tx.execute(
                    "UPDATE drafts SET conflict=?1 WHERE id=?2",
                    params![CONFLICT, d.id],
                )?;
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
                tx.execute(
                    "UPDATE drafts SET remote=NULL,synced=-1 WHERE id=?1",
                    [&d.id],
                )?;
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
    /// Drafts whose latest edit has not reached the provider, and why. Once a draft is in the outbox
    /// only a conflict still matters.
    pub fn draft_troubles(&self) -> Result<Vec<DraftTrouble>> {
        Ok(self
            .db
            .prepare(
                "SELECT d.id,CASE WHEN d.conflict=?1 THEN 'conflict' WHEN s.rejected=?3 THEN 'missing'
                    WHEN s.rejected=d.revision THEN 'rejected' WHEN s.doubt THEN 'unconfirmed' ELSE 'retrying' END,
                    CASE WHEN d.conflict=?1 OR s.rejected>=d.revision THEN 0 ELSE s.retry_at END
                FROM drafts d JOIN draft_copies s ON s.draft=d.id WHERE d.conflict=?1 OR (d.conflict<>?2
                    AND d.synced<d.revision AND s.busy=0 AND (s.doubt OR s.tries>0)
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
            CONFLICT => renew(&tx, id)?,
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
