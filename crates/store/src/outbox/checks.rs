//! Gmail lookup results are scoped to one queued send and one
//! possible earlier Message-ID. Only immutable provider IDs are retained.
use super::*;
use spoke_model::SentProgress;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(super) struct Checks {
    progress: HashMap<String, SentProgress>,
    // Only the live Delivery can return from preflight. After a restart
    // an interrupted send stays uncertain, regardless of this flag.
    submission_authorized: AtomicBool,
}

impl Checks {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn submission_authorized(&self) -> bool {
        self.submission_authorized.load(Ordering::Relaxed)
    }

    pub(super) fn authorize_once(&self) -> bool {
        !self.submission_authorized.swap(true, Ordering::Relaxed)
    }
}

pub(super) fn load(db: &Connection, draft: &str) -> Result<Checks> {
    let mut query =
        db.prepare_cached("SELECT candidate,checked FROM delivery_checks WHERE draft=?1")?;
    let mut rows = query.query([draft])?;
    let mut checks = Checks::new();
    while let Some(row) = rows.next()? {
        checks
            .progress
            .insert(row.get(0)?, decode(&row.get::<_, String>(1)?)?);
    }
    Ok(checks)
}

pub(super) type History = HashMap<String, String>;

pub(super) fn prior_history(db: &Connection, draft: &str) -> Result<History> {
    let mut query =
        db.prepare_cached(&format!(
        "SELECT h.internet_id,h.cursor FROM attempts a JOIN gmail_send_history h USING(internet_id)
         WHERE a.draft IN ({})", senders::family("?1")))?;
    Ok(query
        .query_map([draft], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Delivery {
    /// History observed before the very first write of this submission or draft copy.
    pub fn history_before(&self, id: &str) -> Option<&str> {
        self.history.get(id).map(String::as_str)
    }

    pub(super) fn defer_before_send(&self, tx: &Connection, at: i64) -> Result<()> {
        if !self.hold_before_send(tx)? {
            return Err(Error::Conflict);
        }
        // claim() consumed the refusal for the previous pickup. This
        // pickup never submitted, so restore it with its original time.
        if self.prior_refused
            && let Some(started) = self.previous
        {
            tx.execute(
                "INSERT INTO refused_replies(internet_id,started) VALUES(?1,?2)",
                params![self.internet_id, started],
            )?;
        }
        tx.execute(
            "UPDATE attempts SET retry_at=?1 WHERE internet_id=?2",
            params![at, self.internet_id],
        )?;
        tx.execute(
            "UPDATE outbox SET state='queued' WHERE id=?1",
            [&self.draft.id],
        )?;
        drafts::hold(tx, &self.draft.id, self.watching_copy())
    }

    pub fn checked_for(&self, id: &str) -> Option<&SentProgress> {
        self.checks.progress.get(id)
    }
}

fn decode(raw: &str) -> Result<SentProgress> {
    if raw.trim_start().starts_with('[') {
        return Ok(SentProgress {
            checked: parse(raw)?,
            unresolved: vec![],
        });
    }
    parse(raw)
}

pub(super) fn remember(
    db: &Connection,
    draft: &str,
    candidate: &str,
    checked: &SentProgress,
) -> Result<()> {
    if checked.is_empty() {
        return Ok(());
    }
    if checked.len() > 50_000
        || checked
            .checked
            .iter()
            .chain(&checked.unresolved)
            .any(|id| id.is_empty() || id.len() > 256)
    {
        return Err(Error::Invalid);
    }
    db.execute(
        "INSERT INTO delivery_checks (draft,candidate,checked) VALUES(?1,?2,?3)
         ON CONFLICT(draft,candidate) DO UPDATE SET checked=excluded.checked WHERE delivery_checks.checked<>excluded.checked",
        params![draft, candidate, json(&checked)?],
    )?;
    Ok(())
}

impl Mailbox {
    /// Yield a busy preflight to incoming mail and other queued messages.
    /// A continuation can never submit or revive a withdrawn send.
    pub fn continue_preflight(
        &mut self,
        job: &Delivery,
        candidate: &str,
        checked: &SentProgress,
        now: i64,
    ) -> Result<()> {
        if self.account.provider != spoke_model::Provider::Gmail
            || !(job.internet_id == candidate
                || job.earlier_submissions.iter().any(|x| x.0 == candidate)
                || job
                    .missing_copies
                    .iter()
                    .any(|x| x.internet_id == candidate))
        {
            return Err(Error::Invalid);
        }
        self.check_preflight(job, now, Some((candidate, checked)))?;
        Ok(())
    }

    /// Background checks can improve the evidence for an uncertain send,
    /// but only a person can put it back into the queue.
    pub fn continue_uncertain(
        &mut self,
        pending: &UncertainSend,
        checked: &SentProgress,
    ) -> Result<()> {
        if self.account.provider != spoke_model::Provider::Gmail
            || self.account.id != pending.account_id
        {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.transaction()?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1 AND internet_id=?2 AND state='uncertain')",
            params![pending.draft_id,pending.internet_id],|r| r.get::<_,bool>(0))? {
            remember(&tx,&pending.draft_id,&pending.internet_id,checked)?;
        }
        Ok(tx.commit()?)
    }

    pub fn checked_uncertain(&self, pending: &UncertainSend) -> Result<SentProgress> {
        if self.account.id != pending.account_id {
            return Err(Error::WrongAccount);
        }
        let raw: Option<String> = self
            .db
            .query_row(
                "SELECT checked FROM delivery_checks WHERE draft=?1 AND candidate=?2",
                params![pending.draft_id, pending.internet_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.map(|s| decode(&s)).transpose()?.unwrap_or_default())
    }
}

/// A different version went out after the user queued this one. Remember
/// that fact even during an active lease. The last preflight check or a
/// transient failure will put the current version back in front of the user.
pub(super) fn changed_copy(db: &Connection, earlier: &evidence::Attempt) -> Result<()> {
    db.execute(
        &format!(
            "INSERT INTO copy_reviews(draft,candidate,sent,acknowledged)
         SELECT o.id,?2,1,0 FROM outbox o
         WHERE o.state IN ('queued','sending','uncertain')
           AND o.id IN ({})
           AND NOT EXISTS (
             SELECT 1 FROM attempt_content original JOIN attempt_content pending USING(content)
             WHERE original.internet_id=?2 AND pending.internet_id=o.internet_id
           )
         ON CONFLICT(draft,candidate) DO UPDATE SET sent=1,acknowledged=0",
            senders::family("?1")
        ),
        params![earlier.draft, earlier.internet_id],
    )?;
    db.execute(
        "UPDATE outbox SET state='uncertain'
         WHERE state='queued' AND id IN (
             SELECT draft FROM copy_reviews WHERE candidate=?1 AND sent=1 AND acknowledged=0
         )",
        [&earlier.internet_id],
    )?;
    Ok(())
}

pub(super) fn unreviewed_send(db: &Connection, draft: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT candidate FROM copy_reviews WHERE draft=?1 AND sent=1 AND acknowledged=0
         ORDER BY candidate LIMIT 1",
            [draft],
            |r| r.get(0),
        )
        .optional()?)
}

// An edited version could have appeared while comparing provider copies.
// No body, or only the public recipients, cannot rule out a duplicate either.
pub(super) fn review_needed(db: &Connection, job: &Delivery) -> Result<Option<String>> {
    if let Some(candidate) = unreviewed_send(db, &job.draft.id)? {
        return Ok(Some(candidate));
    }
    let mut query = db.prepare_cached(&format!(
        "SELECT a.internet_id,c.content,a.revision FROM attempts a
         LEFT JOIN attempt_content c USING(internet_id)
         LEFT JOIN copy_reviews v ON v.draft=?1 AND v.candidate=a.internet_id
         WHERE a.draft IN ({})
         AND a.sent_at IS NOT NULL
         AND NOT (coalesce(v.sent,0) AND coalesce(v.acknowledged,0))
         ORDER BY a.sent_at DESC,a.internet_id",
        senders::family("?1")
    ))?;
    let mut rows = query.query([&job.draft.id])?;
    let mut visible = None;
    let mut expected = None;
    while let Some(row) = rows.next()? {
        let actual: Option<String> = row.get(1)?;
        let id: String = row.get(0)?;
        // Finding a child in Sent can confirm its own content and promote
        // its revision. The parent still needs to compare that content with
        // its own. Ignore other confirmed sends from before this claim.
        let checked = job.missing_copies.iter().any(|copy| copy.internet_id == id);
        if !checked && row.get::<_, i64>(2)? >= 0 {
            continue;
        }
        if actual.is_none()
            || (checked
                && actual.as_ref()
                    != Some(expected.get_or_insert_with(|| fingerprint::of(&job.draft))))
            || (!job.draft.bcc.is_empty()
                && *visible.get_or_insert_with(|| fingerprint::without_bcc(&job.draft)) == actual)
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub(super) fn warn(tx: &Connection, job: &Delivery, candidate: &str, sent: bool) -> Result<()> {
    if !job.hold_before_send(tx)? {
        return Err(Error::Conflict);
    }
    warn_held(tx, job, candidate, sent)
}

pub(super) fn warn_held(
    tx: &Connection,
    job: &Delivery,
    candidate: &str,
    sent: bool,
) -> Result<()> {
    tx.execute(
        "INSERT INTO copy_reviews(draft,candidate,sent,acknowledged) VALUES(?1,?2,?3,0)
         ON CONFLICT(draft,candidate) DO UPDATE SET sent=max(sent,excluded.sent),acknowledged=0",
        params![job.draft.id, candidate, sent],
    )?;
    tx.execute(
        "UPDATE outbox SET state='uncertain' WHERE id=?1 AND state='failed'",
        [&job.draft.id],
    )?;
    Ok(())
}

impl Mailbox {
    /// Someone may have sent the original on another device. Asking about
    /// it must not mark the replacement's own provider draft as missing.
    pub fn hold_missing_source(&mut self, job: &Delivery, candidate: &str, now: i64) -> Result<()> {
        if self.generation != job.generation || self.account.id != job.draft.account_id {
            return Err(Error::WrongAccount);
        }
        if !job
            .missing_copies
            .iter()
            .any(|m| m.internet_id == candidate && !m.reviewed)
        {
            return Err(Error::Conflict);
        }
        if !self.check_preflight(job, now, None)? {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        warn(&tx, job, candidate, false)?;
        Ok(tx.commit()?)
    }
}
