//! Keeps the provider's copy of a draft in step with the local one. `drafts.conflict` says what
//! the draft is. `draft_copies` says what is known about the provider's copy, so trouble there never
//! gets in the way of editing, sending or discarding.
use super::*;
use sha2::{Digest, Sha256};

/// Discarded or sent, but the provider may still hold a copy. Never shown and never saved again.
const TOMBSTONE: i64 = 3;
/// Another client changed the provider's copy. Synced again once the user has decided.
pub(super) const CONFLICT: i64 = 4;

pub struct DraftSync {
    started: i64,
    doubt: bool,
    /// Fingerprints of what the provider's copy may hold through us, and of the content of this job.
    written: Vec<String>,
    /// The stored fingerprints from before this job, as they were read.
    before: String,
    pub delivery: Delivery,
    pub remote: Option<String>,
    pub discard: bool,
    /// An earlier request may have created a copy whose reference was lost. Look it up by
    /// `delivery.internet_id` before creating, or in order to delete it.
    pub reconcile: bool,
}
impl DraftSync {
    /// Whether `copy`, as the provider holds it now, is exactly what this mailbox wrote there last,
    /// attempted to write since, or is about to write. An unexpected version of such a copy holds
    /// nobody else's work: go on from its current reference. Anything else is a conflict.
    ///
    /// Compares recipients, subject, body and attachments. The other fields are local.
    pub fn wrote_draft(&self, copy: &Draft) -> bool {
        self.written.contains(&fingerprint(copy))
    }
}
/// Byte for byte, except that a CRLF in the body counts as a newline. Any other difference, however
/// small, may be another client's edit. The value is stored, so its definition must not change.
fn fingerprint(d: &Draft) -> String {
    let mut hasher = Sha256::new();
    // Lengths keep text from moving between neighbouring fields unnoticed.
    let mut add = |part: &str| {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    };
    for part in [&d.to, &d.cc, &d.bcc, &d.subject] {
        add(part);
    }
    add(&d.body.replace("\r\n", "\n"));
    for file in &d.attachments {
        for part in [&file.name, &file.mime, &file.data] {
            add(part);
        }
    }
    format!("{:x}", hasher.finalize())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftOutcome<'a> {
    /// The provider holds this revision under the given reference.
    Saved(&'a str),
    /// Answers a `discard` job: the copy is deleted, or there was none.
    Removed,
    /// Nothing was changed. Try again, no sooner than `at`.
    Retry { at: i64 },
    /// The request may have been applied. This is the safe answer to any unexpected error.
    Unknown,
    /// Nothing was changed, and this revision will never be accepted.
    Rejected,
    /// Another client changed or deleted the provider's copy.
    Conflict,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DraftTrouble {
    pub draft_id: String,
    /// `conflict`, `rejected`, `unconfirmed` or `retrying`.
    pub state: String,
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
            let d: Draft = parse(&payload)?;
            let empty = Draft {
                id: d.id,
                account_id: d.account_id,
                thread_id: d.thread_id,
                revision: d.revision,
                ..Draft::default()
            };
            db.execute(
                "UPDATE drafts SET conflict=?1,payload=?2 WHERE id=?3",
                params![TOMBSTONE, json(&empty)?, id],
            )?;
            db.execute(
                "UPDATE draft_copies SET tries=0,retry_at=0 WHERE draft=?1",
                [id],
            )?;
            Ok(())
        }
    }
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
        "UPDATE draft_copies SET busy=0,doubt=1 WHERE busy=1 AND started<?1",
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
                        r.get::<_, bool>(3)?,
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
            let content = fingerprint(&draft);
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
            reconcile: doubt && remote.is_none(),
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
            DraftOutcome::Unknown => (true, None, 0),
            DraftOutcome::Rejected => (job.doubt, Some(d.revision), 0),
            DraftOutcome::Retry { at } => (job.doubt, None, at),
        };
        if buried && !stored && !doubt {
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
    /// Drafts whose latest edit has not reached the provider, and why.
    pub fn draft_troubles(&self) -> Result<Vec<DraftTrouble>> {
        Ok(self
            .db
            .prepare(
                "SELECT d.id,CASE WHEN d.conflict=?1 THEN 'conflict' WHEN s.rejected=d.revision THEN 'rejected'
                    WHEN s.doubt THEN 'unconfirmed' ELSE 'retrying' END,s.retry_at
                FROM drafts d JOIN draft_copies s ON s.draft=d.id WHERE d.conflict=?1 OR (d.conflict<>?2
                    AND d.synced<d.revision AND s.busy=0 AND (s.doubt OR s.tries>0)) ORDER BY d.updated DESC,d.id",
            )?
            .query_map([CONFLICT, TOMBSTONE], |r| {
                Ok(DraftTrouble {
                    draft_id: r.get(0)?,
                    state: r.get(1)?,
                    retry_at: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Syncs a draft at the next opportunity, also after a rejection. A conflict needs a decision
    /// instead: `keep_local` or `discard`.
    pub fn retry_draft(&self, id: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        match state(&tx, id)? {
            CONFLICT => return Err(Error::Conflict),
            TOMBSTONE => return Err(Error::Unavailable),
            _ => {}
        }
        tx.execute(
            "UPDATE draft_copies SET tries=0,retry_at=0,rejected=NULL WHERE draft=?1",
            [id],
        )?;
        Ok(tx.commit()?)
    }
    /// Settles a conflict in favour of the local copy without touching the other client's version:
    /// the draft keeps its id and is uploaded as a new one. `discard` settles it the other way.
    pub fn keep_local(&mut self, id: &str) -> Result<Draft> {
        let tx = self.db.unchecked_transaction()?;
        match state(&tx, id)? {
            CONFLICT => {
                tx.execute(
                    "UPDATE drafts SET conflict=0,remote=NULL,synced=-1 WHERE id=?1",
                    [id],
                )?;
                // The next upload gets its own Message-ID, so a lookup cannot find the old copy.
                tx.execute("DELETE FROM draft_copies WHERE draft=?1", [id])?;
            }
            TOMBSTONE => return Err(Error::Unavailable),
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
