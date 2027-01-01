//! One undoable choice until delivery starts, then one durable send per recipient.
//! The original draft must never be submitted as a group, even after a downgrade.
use super::*;
use std::collections::HashSet;

const MAX_BYTES: usize = 128 * 1024 * 1024;

pub(super) fn owner(generation: &str, separate: bool) -> String {
    if separate {
        // Older clients only submit rows owned by the exact mailbox generation.
        format!("separate:{generation}")
    } else {
        generation.to_owned()
    }
}

fn recipients(d: &Draft, count: u32) -> Result<Vec<&str>> {
    if !(2..=25).contains(&count)
        || d.thread_id.is_some()
        || !d.cc.trim().is_empty()
        || !d.bcc.trim().is_empty()
    {
        return Err(Error::Invalid);
    }
    let addresses = address::strict(&d.to).ok_or(Error::Invalid)?;
    if addresses.len() != count as usize
        || addresses.iter().collect::<HashSet<_>>().len() != count as usize
    {
        return Err(Error::Invalid);
    }
    // Keep the spelling, capitalization and display name in each To header.
    let mut quoted = false;
    let entries: Vec<_> =
        d.to.split(|c| {
            quoted ^= c == '"';
            !quoted && matches!(c, ',' | ';')
        })
        .map(str::trim)
        .collect();
    if entries.len() != count as usize {
        return Err(Error::Invalid);
    }
    Ok(entries)
}

pub(super) fn was_separate(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM separate_intent WHERE draft=?1)
         OR EXISTS(SELECT 1 FROM draft_sources s JOIN separate_intent i ON s.source=i.draft WHERE s.copy=?1)",
        [id], |row| row.get(0),
    )?)
}

fn is_new(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM new_compositions n JOIN origins o ON o.id=n.draft
         WHERE n.draft=?1 AND o.parent IS NULL AND o.tid IS NULL)",
        [id],
        |r| r.get(0),
    )?)
}

pub(super) fn validate(
    db: &Connection,
    d: &Draft,
    count: u32,
    reviewed: &tracking::Settings,
) -> Result<()> {
    let entries = recipients(d, count)?;
    if !is_new(db, &d.id)? {
        return Err(Error::Invalid);
    }
    // Negative revisions are provider drafts, not submissions. They still
    // go through Sent lookup and the same source checks as ordinary sends.
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_sources WHERE copy=?1)
         OR EXISTS(SELECT 1 FROM attempts WHERE draft=?1
                  AND (sent_at IS NOT NULL OR (revision>=0 AND started IS NOT NULL)))
         OR EXISTS(SELECT 1 FROM draft_sources s JOIN attempts a ON s.copy=a.draft
                  LEFT JOIN outbox o ON o.internet_id=a.internet_id
                  WHERE s.source=?1 AND (a.sent_at IS NOT NULL OR o.state IN ('queued','sending','uncertain')
                         OR (a.revision>=0 AND a.started IS NOT NULL)))",
        [&d.id], |r| r.get::<_, bool>(0)
    )? {
        return Err(Error::Uncertain);
    }
    if tracking::resolve(db, &d.id)? != *reviewed {
        return Err(Error::DeliveryChanged);
    }
    // Every child gets a random 32-byte ASCII ID. Count encoded attachments
    // once instead of serializing the full message for every recipient here.
    let base = json(d)?.len() - json(&d.to)?.len() - json(&d.id)?.len() + 34;
    let mut total = base.saturating_mul(count as usize);
    for entry in entries {
        total = total.saturating_add(json(&entry)?.len());
    }
    if total > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    Ok(())
}

// Recovery copies refer to their original even if the user discarded an
// intermediate copy. The original can be queued or already split. Do not
// treat it as a submitted message in the Sent folder or for reminders.
pub(super) fn matches_group(db: &Connection, d: &Draft) -> Result<bool> {
    let mut q = db.prepare_cached(
        "SELECT h.content FROM draft_sources s JOIN separate_history h ON h.parent=s.source
         WHERE s.copy=?1
         UNION ALL
         SELECT a.content FROM draft_sources s JOIN separate_sends g ON g.draft=s.source
         JOIN outbox o ON o.id=g.draft JOIN attempt_content a ON a.internet_id=o.internet_id
         WHERE s.copy=?1
         UNION ALL
         SELECT a.content FROM draft_sources s JOIN separate_copies c ON c.parent=s.source
         JOIN attempts t ON t.internet_id=c.internet_id
         JOIN attempt_content a ON a.internet_id=t.internet_id
         LEFT JOIN outbox o ON o.internet_id=t.internet_id
         WHERE s.copy=?1 AND (t.sent_at IS NOT NULL OR o.state IN ('queued','sending','uncertain'))",
    )?;
    let mut rows = q.query([&d.id])?;
    let mut content = None;
    while let Some(row) = rows.next()? {
        if content.get_or_insert_with(|| fingerprint::of(d)) == &row.get::<_, String>(0)? {
            return Ok(true);
        }
    }
    // Until expansion there is no child attempt to look up. A stale editor
    // can still narrow the original to just one of its intended recipients.
    if let Some(content) = content
        && d.cc.trim().is_empty()
        && d.bcc.trim().is_empty()
        && let Some(to) = address::strict(&d.to)
        && let [one] = to.as_slice()
    {
        let mut pending=db.prepare_cached(
            "SELECT o.payload FROM draft_sources s JOIN separate_sends g ON g.draft=s.source
             JOIN outbox o ON o.id=g.draft WHERE s.copy=?1 AND o.state IN ('queued','sending','uncertain')"
        )?;
        let mut rows = pending.query([&d.id])?;
        while let Some(row) = rows.next()? {
            let mut parent: Draft = parse(&row.get::<_, String>(0)?)?;
            if address::strict(&parent.to).is_some_and(|all| all.contains(one)) {
                parent.to.clone_from(&d.to);
                if fingerprint::of(&parent) == content {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// A grouped ticket only ever performed checks. The children are created
/// atomically with its removal, so a surviving ticket cannot have sent mail.
pub(super) fn recover(db: &Connection, before: i64) -> Result<()> {
    db.execute(
        "UPDATE attempts SET started=NULL,claim=NULL WHERE started<?1 AND sent_at IS NULL
         AND internet_id IN (SELECT o.internet_id FROM separate_sends s JOIN outbox o ON o.id=s.draft
            WHERE o.state='sending')", [before])?;
    db.execute(
        "UPDATE outbox SET state='queued' WHERE state='sending' AND id IN (SELECT draft FROM separate_sends)
         AND internet_id IN (SELECT internet_id FROM attempts WHERE started IS NULL AND sent_at IS NULL AND claim IS NULL)", [])?;
    Ok(())
}

/// Poll the original ticket after expansion. A cancelled or redrafted child
/// can never be counted as delivered by a later send of that draft.
pub(super) fn state(db: &Connection, id: &str, ticket: &str) -> Result<String> {
    Ok(db.query_row(
        "SELECT CASE
           WHEN count(*)=0 THEN 'withdrawn'
           WHEN max(o.state='uncertain') THEN 'uncertain'
           WHEN count(o.id)<>count(*) OR max(o.state='failed') THEN 'failed'
           WHEN min(o.state='submitted') THEN 'submitted'
           ELSE 'sending' END
         FROM separate_copies c LEFT JOIN outbox o ON o.id=c.draft AND o.internet_id=c.internet_id
         WHERE c.parent=?1 AND c.ticket=?2",
        params![id, ticket],
        |r| r.get(0),
    )?)
}

#[derive(PartialEq, Eq)]
pub(super) enum Review {
    None,
    Checking,
    Confirmed,
}

impl Delivery {
    /// Only after Sent lookup and verifying any live source drafts. This
    /// applies to this claim alone and is forgotten on every new pickup.
    pub fn checked_separate_sources(&mut self) {
        self.separate_sources_checked = true;
    }

    /// The provider lookup must have completed without finding the draft.
    /// Never use this to infer success from a failed comparison or DELETE.
    pub fn accept_group_absence(&mut self) -> bool {
        if self.group_review == Review::Checking && self.separate_sources_checked {
            self.group_review = Review::Confirmed;
            true
        } else {
            false
        }
    }
}

impl Mailbox {
    /// A forward also has no thread ID. Record the editor action explicitly
    /// instead of trying to infer it from message content.
    pub fn new_composition(&self, d: &Draft, sender: &str, now: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        self.bind_origin(&tx, d, sender, None, now)?;
        tx.execute("INSERT INTO new_compositions(draft) VALUES(?1)", [&d.id])?;
        Ok(tx.commit()?)
    }

    pub fn was_separate(&self, id: &str) -> Result<bool> {
        was_separate(&self.db, id)
    }

    pub fn is_new_composition(&self, id: &str) -> Result<bool> {
        is_new(&self.db, id)
    }

    pub fn queue_separately(
        &mut self,
        d: &Draft,
        now: i64,
        options: QueueOptions,
        count: u32,
        reviewed: &tracking::Settings,
    ) -> Result<Outbox> {
        if options.file_when_sent {
            return Err(Error::Invalid);
        }
        self.queue_reviewed(d, now, options, Some((count, reviewed)))
    }

    /// Check that the provider draft is the same one the worker inspected.
    /// A draft upload may already have been running when Send was pressed.
    pub fn may_separate(&mut self, job: &Delivery, now: i64) -> Result<bool> {
        if !job.is_separate() || !self.check_preflight(job, now, None)? {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        drafts::interrupted(&tx, now.saturating_sub(LEASE))?;
        let id = &job.draft.id;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM draft_copies WHERE draft=?1 AND busy<>0)",
            [id],
            |row| row.get::<_, bool>(0),
        )? || drafts::copy(&tx, &self.account, id, true)? != job.copy
        {
            job.defer_before_send(&tx, now.saturating_add(3))?;
        } else if (!job.missing_copies.is_empty() && !job.separate_sources_checked)
            || !job.earlier_submissions.is_empty()
            || tx
                .query_row(
                    "SELECT o.payload FROM outbox o JOIN separate_sends s ON s.draft=o.id
                 JOIN origins a ON a.id=o.id JOIN drafts d ON d.id=o.id
                 WHERE o.id=?1 AND d.payload=o.payload AND a.sender=?2
                 AND a.parent IS NULL AND a.tid IS NULL AND d.conflict=0",
                    params![id, job.sender],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .as_deref()
                .map(parse::<Draft>)
                .transpose()?
                .as_ref()
                != Some(&job.draft)
        {
            job.hold_before_send(&tx)?;
        } else {
            tx.commit()?;
            return Ok(true);
        }
        tx.commit()?;
        Ok(false)
    }

    /// Spend the review before asking the provider about the original draft.
    /// Only this pickup can rely on it. A timeout, a crash during a paged
    /// search or a device going to sleep must not give it to the next pickup.
    pub fn begin_group_lookup(&mut self, job: &mut Delivery, now: i64) -> Result<bool> {
        if !self.may_separate(job, now)? {
            return Ok(false);
        }
        if let Some(copy) = &mut job.copy
            && copy.reviewed_missing
        {
            // Keep the last verified revision. Without one, compare the
            // provider copy again even when the first upload's reply was lost.
            if self.db.execute(
                "UPDATE draft_copies SET rejected=NULL WHERE draft=?1 AND busy=0",
                [&job.draft.id],
            )? != 1
            {
                return Err(Error::Conflict);
            }
            copy.reviewed_missing = false;
            job.group_review = Review::Checking;
        }
        Ok(true)
    }

    /// Persist a confirmed provider deletion before creating the copies. A
    /// slow response may outlive the lease. A later pickup can still use
    /// that confirmation as long as nobody has replaced the claim or copy.
    pub fn confirm_separate_removal(&mut self, job: &mut Delivery) -> Result<bool> {
        if job.generation != self.generation || job.draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let Some(copy) = &job.copy else {
            return Err(Error::Invalid);
        };
        let tx = self.db.transaction()?;
        let id = &job.draft.id;
        if !job.is_separate()
            || drafts::copy(&tx, &self.account, id, true)? != job.copy
            || tx.execute(
                "UPDATE drafts SET remote=NULL,synced=-1 WHERE id=?1 AND conflict=0
                 AND EXISTS(SELECT 1 FROM draft_copies WHERE draft=?1 AND busy=0)
                 AND EXISTS(SELECT 1 FROM separate_sends s JOIN outbox o ON s.draft=o.id
                    JOIN attempts a ON o.internet_id=a.internet_id
                    WHERE o.id=?1 AND o.internet_id=?2 AND o.owner=?3 AND a.claim=?4
                    AND o.state='sending' AND a.sent_at IS NULL AND a.draft=o.id)",
                params![id, job.internet_id, job.owner(), job.claim],
            )? != 1
        {
            return Ok(false);
        }
        tx.execute("DELETE FROM draft_copies WHERE draft=?1", [id])?;
        tx.execute(
            "DELETE FROM attempts WHERE internet_id=?1 AND draft=?2 AND revision<0 AND sent_at IS NULL",
            params![copy.internet_id,id])?;
        tx.commit()?;
        job.copy = None;
        Ok(true)
    }

    /// Never enqueue even the first copy until the group draft is gone.
    pub fn expand_separate(&mut self, job: &Delivery, now: i64) -> Result<bool> {
        if (job.copy.is_some() && job.group_review != Review::Confirmed)
            || !self.may_separate(job, now)?
        {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        let d = &job.draft;
        let (ticket, count, due, created): (String, u32, i64, i64) = tx.query_row(
            "SELECT t.ticket,s.recipients,o.due,o.created FROM outbox o
             JOIN separate_sends s ON s.draft=o.id JOIN outbox_tickets t ON t.draft=o.id
             WHERE o.id=?1 AND o.internet_id=?2 AND o.state='sending'",
            params![d.id, job.internet_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let own = address::all_own(&self.account);
        let mut child = d.clone();
        for recipient in recipients(d, count)? {
            child.id = random_id();
            child.to = recipient.to_owned();
            child.cc.clear();
            child.bcc.clear();
            let internet_id = evidence::message_id();
            replies::copy_origin(&tx, &d.id, &child.id, &job.sender, now)?;
            store(&tx, &self.account, &child, now)?;
            evidence::prepare(&tx, &internet_id, &child, &own)?;
            // Freeze what the sender saw, even when preferences changed while
            // scheduled. Each image is registered later, against one child.
            if tx.execute(
                "INSERT INTO delivery_choices(internet_id,origin,receipt,spoke_footer)
                 SELECT ?1,origin,receipt,spoke_footer FROM delivery_choices WHERE internet_id=?2",
                params![internet_id, job.internet_id],
            )? != 1
            {
                return Err(Error::Conflict);
            }
            tx.execute(
                "INSERT INTO tracking_choices(draft,origin,receipt,spoke_footer)
                 SELECT ?1,origin,receipt,spoke_footer FROM delivery_choices WHERE internet_id=?2",
                params![child.id, internet_id],
            )?;
            tx.execute(
                "INSERT INTO outbox(id,tid,subject,due,state,internet_id,payload,created,owner)
                 SELECT id,NULL,?2,?3,'queued',?4,payload,?5,?6 FROM drafts WHERE id=?1",
                params![
                    child.id,
                    child.subject,
                    due,
                    internet_id,
                    created,
                    self.generation
                ],
            )?;
            tx.execute(
                "INSERT INTO outbox_recipients(draft,recipient) VALUES(?1,substr(?2,1,501))",
                params![child.id, child.to],
            )?;
            tx.execute(
                "INSERT INTO separate_copies(parent,ticket,draft,internet_id) VALUES(?1,?2,?3,?4)",
                params![d.id, ticket, child.id, internet_id],
            )?;
        }
        // Preserve evidence for stale editors before cascading deletion of
        // the parent attempt. Detached drafts cannot inherit tracking consent.
        tx.execute("INSERT INTO retired(draft) VALUES(?1)", [&d.id])?;
        if self.account.provider == spoke_model::Provider::Gmail && !self.account.sample {
            tx.execute(
                "INSERT INTO retired_senders(draft,sender) VALUES(?1,?2)",
                params![d.id, job.sender],
            )?;
        }
        if tx.execute(
            "INSERT INTO separate_history(parent,content,spoke_footer)
             SELECT ?1,c.content,d.spoke_footer FROM attempt_content c
             JOIN delivery_choices d USING(internet_id) WHERE c.internet_id=?2",
            params![d.id, job.internet_id],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.execute("DELETE FROM outbox WHERE id=?1", [&d.id])?;
        tx.execute(
            "DELETE FROM attempts WHERE draft=?1 AND sent_at IS NULL",
            [&d.id],
        )?;
        // A draft upload whose reply went missing can still appear after
        // the sender checks Sent. Retain only the normal cleanup record.
        drafts::bury(&tx, &d.id)?;
        tx.commit()?;
        Ok(true)
    }
}
