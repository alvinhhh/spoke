//! Drafts, the send queue and reply reminders of one mailbox.
//!
//! A Message-ID stands for one exact content of a draft, so proof that it was sent never consumes
//! a later edit. Work handed out carries a claim. When the owner of a claim disappears nobody knows
//! what was done, and that is what gets recorded: such a send waits for proof or for a person.
mod address;
mod drafts;
mod evidence;
mod recover;

use super::*;
pub use drafts::{DraftOutcome, DraftSync, DraftTrouble};
use serde::{Deserialize, Serialize};
use spoke_model::{Draft, Message};

/// Longer than any request. A claim held for this many seconds has lost its owner.
const LEASE: i64 = 900;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Outbox {
    pub account_id: String,
    pub draft_id: String,
    pub subject: String,
    pub due: i64,
    pub state: String,
}

pub struct Delivery {
    pub draft: Draft,
    pub internet_id: String,
    pub sender: String,
    pub parent: Option<String>,
    generation: String,
    claim: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Accepted by the provider, or found there.
    Submitted,
    /// It may have been accepted. Held until it is found or a person decides.
    Unknown,
    /// Certainly not accepted. Goes again, no sooner than `at`.
    Retry { at: i64 },
    /// Refused. Held for the user to change or withdraw.
    Failed,
}
/// A send that may or may not have been accepted.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UncertainSend {
    pub account_id: String,
    pub draft_id: String,
    pub internet_id: String,
    pub subject: String,
    pub attempted_at: i64,
    /// Someone it was addressed to has answered it.
    pub replied: bool,
}
/// A version of a draft that went out although it had been taken back for editing.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EarlierSend {
    pub draft_id: String,
    pub internet_id: String,
    pub sent_at: i64,
    /// The draft still has exactly that content.
    pub unchanged: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub draft_id: String,
    pub thread_id: String,
    pub due: i64,
    pub state: String,
}

/// Call at every open, right after the schema and before the mailbox is used. The caller owns the
/// mailbox alone, so every claim found here belongs to a process that is gone.
pub(super) fn migrate_and_recover(db: &Connection, sample: bool) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    recover::adopt(&tx)?;
    // Nothing leaves a sample mailbox, so an interrupted send can simply go again.
    tx.execute_batch(if sample {
        "UPDATE outbox SET state='queued' WHERE state IN ('sending','uncertain')"
    } else {
        "UPDATE outbox SET state='uncertain' WHERE state='sending'"
    })?;
    tx.execute("UPDATE attempts SET claim=NULL WHERE claim IS NOT NULL", [])?;
    drafts::interrupted(&tx, i64::MAX)?;
    Ok(tx.commit()?)
}
pub(super) fn observe(db: &Connection, account: &Account, m: &Message) -> Result<()> {
    evidence::observe(db, account, m)
}

fn valid_origin(db: &Connection, d: &Draft) -> Result<(String, Option<String>)> {
    let result: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT sender,parent FROM origins WHERE id=?1 AND tid IS ?2",
            params![d.id, d.thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    result.ok_or(Error::WrongAccount)
}
fn retired(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM retired WHERE draft=?1)",
        [id],
        |r| r.get(0),
    )?)
}

fn store(db: &Connection, account: &Account, d: &Draft, now: i64) -> Result<()> {
    if account.id != d.account_id {
        return Err(Error::WrongAccount);
    }
    // An editor that is still open may save after the draft was discarded.
    if retired(db, &d.id)? {
        return Err(Error::Conflict);
    }
    valid_origin(db, d)?;
    if d.revision < 0
        || d.subject.contains(['\n', '\r', '\0'])
        || [&d.to, &d.cc, &d.bcc]
            .iter()
            .any(|v| v.contains(['\n', '\r', '\0']))
        || d.body.len() > 5 * 1024 * 1024
        || d.attachments.len() > 100
        || d.attachments.iter().map(|a| a.data.len()).sum::<usize>() > 32 * 1024 * 1024
    {
        return Err(Error::Invalid);
    }
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
        [&d.id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Conflict);
    }
    let attempted: Option<(i64, String)> = db
        .query_row(
            "SELECT d.revision,d.payload FROM drafts d JOIN attempts a ON a.draft=d.id AND a.revision=d.revision
            WHERE d.id=?1 AND d.revision<?2",
            params![d.id, d.revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let raw = json(d)?;
    let n=db.execute("INSERT INTO drafts(id,revision,payload,updated,synced) VALUES(?1,?2,?3,?4,-1)
        ON CONFLICT(id) DO UPDATE SET revision=?2,payload=?3,updated=?4
        WHERE (drafts.revision<?2 OR (drafts.revision=?2 AND drafts.payload=?3)) AND drafts.conflict<>3",params![d.id,d.revision,raw,now])?;
    if n != 1 {
        return Err(Error::Conflict);
    }
    // A save that changes no content is still the message that was attempted.
    if let Some((revision, old)) = attempted
        && same_message(&parse(&old)?, d)
    {
        db.execute(
            "UPDATE attempts SET revision=?1 WHERE draft=?2 AND revision=?3",
            params![d.revision, d.id, revision],
        )?;
    }
    Ok(())
}
/// Equal for the recipient. Schedule and reminder may differ.
fn same_message(a: &Draft, b: &Draft) -> bool {
    (
        &a.to,
        &a.cc,
        &a.bcc,
        &a.subject,
        &a.body,
        &a.attachments,
        &a.thread_id,
    ) == (
        &b.to,
        &b.cc,
        &b.bcc,
        &b.subject,
        &b.body,
        &b.attachments,
        &b.thread_id,
    )
}

fn settle(
    db: &Connection,
    internet_id: &str,
    claim: Option<&str>,
    outcome: SendOutcome,
) -> Result<()> {
    let attempt = evidence::attempt(db, internet_id)?.ok_or(Error::Conflict)?;
    let (state, retry_at) = match outcome {
        // Proof counts whoever holds the claim by now.
        SendOutcome::Submitted => return evidence::deliver(db, &attempt, None),
        // The Sent copy arrived while the request was still open.
        _ if attempt.sent_at.is_some() => return Ok(()),
        SendOutcome::Unknown => ("uncertain", 0),
        SendOutcome::Retry { at } => ("queued", at),
        SendOutcome::Failed => ("failed", 0),
    };
    // A claim that ran out is `uncertain` by now, but its owner still knows better.
    if claim.is_none()
        || attempt.claim.as_deref() != claim
        || db.execute(
            "UPDATE outbox SET state=?1 WHERE internet_id=?2 AND state IN ('sending','uncertain')",
            params![state, internet_id],
        )? != 1
    {
        return Err(Error::Conflict);
    }
    db.execute(
        "UPDATE attempts SET claim=NULL,retry_at=?1 WHERE internet_id=?2",
        params![retry_at, internet_id],
    )?;
    Ok(())
}
impl Mailbox {
    /// The configured spelling of one of the account's own addresses.
    pub fn own_address(&self, address: &str) -> Option<&str> {
        address::own(&self.account, address)
    }
    pub fn origin(&self, d: &Draft, sender: &str, parent: Option<&str>, now: i64) -> Result<()> {
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let sender = self.own_address(sender).ok_or(Error::WrongAccount)?;
        if retired(&self.db, &d.id)? {
            return Err(Error::Conflict);
        }
        self.db.execute(
            "INSERT INTO origins(id,tid,sender,parent,created) VALUES(?1,?2,?3,?4,?5)",
            params![d.id, d.thread_id, sender, parent, now],
        )?;
        Ok(())
    }
    pub fn sender(&self, d: &Draft) -> Result<String> {
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        Ok(valid_origin(&self.db, d)?.0)
    }
    pub fn save(&self, d: &Draft, now: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        store(&tx, &self.account, d, now)?;
        Ok(tx.commit()?)
    }
    pub fn drafts(&self) -> Result<Vec<Draft>> {
        let mut stmt=self.db.prepare("SELECT payload FROM drafts WHERE conflict<>3 AND id NOT IN (SELECT id FROM outbox) ORDER BY updated DESC,id")?;
        let mut rows = stmt.query([])?;
        let mut drafts = Vec::new();
        while let Some(r) = rows.next()? {
            drafts.push(parse(&r.get::<_, String>(0)?)?);
        }
        Ok(drafts)
    }
    pub fn draft(&self, id: &str) -> Result<Option<Draft>> {
        self.db
            .query_row(
                "SELECT payload FROM drafts WHERE id=?1 AND conflict<>3",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|s| parse(&s))
            .transpose()
    }
    /// Anything that removing the account now would lose, changes to mail included.
    pub fn has_unsent(&self) -> Result<bool> {
        let (pending, failed) = self.pending_counts()?;
        Ok(pending + failed > 0
            || self.db.query_row("SELECT EXISTS(SELECT 1 FROM drafts WHERE conflict<>3) OR EXISTS(SELECT 1 FROM outbox WHERE state<>'submitted')",[],|r|r.get(0))?)
    }
    pub fn discard(&mut self, id: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT OR IGNORE INTO retired(draft) SELECT id FROM origins WHERE id=?1",
            [id],
        )?;
        tx.execute(
            "DELETE FROM attempts WHERE draft=?1 AND started IS NULL",
            [id],
        )?;
        drafts::bury(&tx, id)?;
        tx.execute(
            "DELETE FROM origins WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM drafts WHERE id=?1)",
            [id],
        )?;
        Ok(tx.commit()?)
    }
    /// Queueing content that is known to have gone out already does not send it twice. The result
    /// is then `submitted` instead of `queued`.
    pub fn queue(&mut self, d: &Draft, now: i64) -> Result<Outbox> {
        if d.to.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let due = d.send_at.unwrap_or(now).max(now.saturating_add(10));
        if d.remind_at.is_some_and(|at| at <= due) {
            return Err(Error::Invalid);
        }
        let tx = self.db.transaction()?;
        store(&tx, &self.account, d, now)?;
        if drafts::state(&tx, &d.id)? == drafts::CONFLICT {
            return Err(Error::Conflict);
        }
        let known: Option<String> = tx
            .query_row(
                "SELECT internet_id FROM attempts WHERE draft=?1 AND revision=?2",
                params![d.id, d.revision],
                |r| r.get(0),
            )
            .optional()?;
        let internet_id = known.unwrap_or_else(evidence::message_id);
        evidence::prepare(&tx, &internet_id, d, &address::all_own(&self.account))?;
        tx.execute(
            "INSERT INTO outbox(id,tid,subject,due,state,internet_id,payload,created,owner) VALUES(?1,?2,?3,?4,'queued',?5,?6,?7,?8)",
            params![
                d.id,
                d.thread_id,
                d.subject,
                due,
                internet_id,
                json(d)?,
                now,
                self.generation
            ],
        )?;
        let mut state = "queued";
        if let Some(a) = evidence::attempt(&tx, &internet_id)?
            && a.sent_at.is_some()
        {
            evidence::deliver(&tx, &a, None)?;
            state = "submitted";
        }
        tx.commit()?;
        Ok(Outbox {
            account_id: self.account.id.clone(),
            draft_id: d.id.clone(),
            subject: d.subject.clone(),
            due,
            state: state.into(),
        })
    }
    pub fn outbox(&self) -> Result<Vec<Outbox>> {
        let mut s = self.db.prepare(
            "SELECT id,subject,due,state FROM outbox WHERE state<>'submitted' ORDER BY due,id",
        )?;
        let rows = s.query_map([], |r| {
            Ok(Outbox {
                account_id: self.account.id.clone(),
                draft_id: r.get(0)?,
                subject: r.get(1)?,
                due: r.get(2)?,
                state: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Takes a message back that is certainly not under way. `Uncertain` if that cannot be said.
    pub fn cancel(&mut self, id: &str) -> Result<Draft> {
        self.withdraw(id, None)
            .and_then(|d| d.ok_or(Error::Uncertain))
    }
    /// Takes back a message that may have been accepted. Only a person may decide this, having been
    /// told so: pass `confirmed` from their answer and the `internet_id` they were asked about. The
    /// draft becomes editable and is not sent again by itself. If the message turns out to have
    /// been accepted after all, `earlier_sends` says so.
    pub fn abandon(&mut self, id: &str, internet_id: &str, confirmed: bool) -> Result<Draft> {
        if !confirmed {
            return Err(Error::Uncertain);
        }
        self.withdraw(id, Some(internet_id))
            .and_then(|d| d.ok_or(Error::Conflict))
    }
    fn withdraw(&mut self, id: &str, uncertain: Option<&str>) -> Result<Option<Draft>> {
        let tx = self.db.transaction()?;
        let row: Option<(String, String)> = tx
            .query_row(
                "DELETE FROM outbox WHERE id=?1 AND ((?2 IS NULL AND state IN ('queued','failed'))
                OR (internet_id=?2 AND state='uncertain')) RETURNING payload,internet_id",
                params![id, uncertain],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((raw, internet_id)) = row else {
            return Ok(None);
        };
        // What was handed to the provider stays on record. It may still turn up.
        tx.execute(
            "UPDATE attempts SET claim=NULL WHERE internet_id=?1",
            [&internet_id],
        )?;
        tx.execute(
            "DELETE FROM attempts WHERE internet_id=?1 AND started IS NULL",
            [&internet_id],
        )?;
        let d = parse(&raw)?;
        tx.commit()?;
        Ok(Some(d))
    }
    pub fn claim(&mut self, now: i64) -> Result<Option<Delivery>> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE outbox SET state=?1 WHERE state='sending' AND internet_id IN (SELECT internet_id FROM attempts WHERE started<?2)",
            params![
                if self.account.sample { "queued" } else { "uncertain" },
                now.saturating_sub(LEASE)
            ],
        )?;
        let row = tx
            .query_row(
                "SELECT o.payload,o.internet_id,s.sender,s.parent FROM outbox o JOIN origins s ON s.id=o.id
                LEFT JOIN attempts a ON a.internet_id=o.internet_id
                WHERE o.state='queued' AND o.due<=?1 AND o.owner=?2 AND coalesce(a.retry_at,0)<=?1
                ORDER BY coalesce(a.retry_at,0),o.due,o.id LIMIT 1",
                params![now, self.generation],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((payload, internet_id, sender, parent)) = row else {
            tx.commit()?;
            return Ok(None);
        };
        let draft: Draft = parse(&payload)?;
        if evidence::attempt(&tx, &internet_id)?.is_none() {
            evidence::prepare(&tx, &internet_id, &draft, &address::all_own(&self.account))?;
        }
        let claim = random_id();
        tx.execute(
            "UPDATE outbox SET state='sending' WHERE internet_id=?1",
            [&internet_id],
        )?;
        tx.execute(
            "UPDATE attempts SET claim=?1,started=?2 WHERE internet_id=?3",
            params![claim, now, internet_id],
        )?;
        tx.commit()?;
        Ok(Some(Delivery {
            draft,
            internet_id,
            sender,
            parent,
            generation: self.generation.clone(),
            claim,
        }))
    }
    /// Reports what became of a claimed send. `Conflict` means the claim no longer counts, because
    /// the message was taken back or picked up again.
    pub fn settle(&mut self, job: &Delivery, outcome: SendOutcome) -> Result<()> {
        if job.generation != self.generation {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.transaction()?;
        settle(&tx, &job.internet_id, Some(&job.claim), outcome)?;
        Ok(tx.commit()?)
    }
    /// `settle` by draft id, for whatever is queued under it now. After a restart only `submitted`
    /// is accepted, and only for a message that was handed to the provider before.
    pub fn finish(&mut self, id: &str, state: &str, now: i64) -> Result<()> {
        let outcome = match state {
            "submitted" => SendOutcome::Submitted,
            "failed" => SendOutcome::Failed,
            "uncertain" => SendOutcome::Unknown,
            "queued" => SendOutcome::Retry { at: now },
            _ => return Err(Error::Invalid),
        };
        let tx = self.db.transaction()?;
        let (internet_id, claim): (String, Option<String>) = tx
            .query_row(
                "SELECT a.internet_id,a.claim FROM outbox o JOIN attempts a ON a.internet_id=o.internet_id
                WHERE o.id=?1 AND a.started IS NOT NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        settle(&tx, &internet_id, claim.as_deref(), outcome)?;
        Ok(tx.commit()?)
    }
    /// Records that a lookup, or a person, found a message at the provider. False if it was never
    /// handed over from here.
    pub fn confirm_sent(&mut self, internet_id: &str) -> Result<bool> {
        let tx = self.db.transaction()?;
        let Some(a) = evidence::attempt(&tx, internet_id)?.filter(|a| a.started.is_some()) else {
            return Ok(false);
        };
        evidence::deliver(&tx, &a, None)?;
        tx.commit()?;
        Ok(true)
    }
    pub fn uncertain(&self) -> Result<Option<(String, String)>> {
        Ok(self
            .db
            .query_row(
                "SELECT id,internet_id FROM outbox WHERE state='uncertain' ORDER BY due LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    /// Every send that needs a lookup or a decision, oldest first.
    pub fn uncertain_sends(&self) -> Result<Vec<UncertainSend>> {
        Ok(self
            .db
            .prepare(
                "SELECT o.id,o.internet_id,o.subject,coalesce(a.started,o.due),coalesce(a.replied,0)
                FROM outbox o LEFT JOIN attempts a ON a.internet_id=o.internet_id
                WHERE o.state='uncertain' ORDER BY 4,o.id",
            )?
            .query_map([], |r| {
                Ok(UncertainSend {
                    account_id: self.account.id.clone(),
                    draft_id: r.get(0)?,
                    internet_id: r.get(1)?,
                    subject: r.get(2)?,
                    attempted_at: r.get(3)?,
                    replied: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Drafts to warn about before they are sent again.
    pub fn earlier_sends(&self) -> Result<Vec<EarlierSend>> {
        Ok(self
            .db
            .prepare(
                "SELECT a.draft,a.internet_id,a.sent_at,a.revision=d.revision FROM attempts a JOIN drafts d ON d.id=a.draft
                WHERE a.sent_at IS NOT NULL AND d.conflict<>3 ORDER BY a.sent_at,a.internet_id",
            )?
            .query_map([], |r| {
                Ok(EarlierSend {
                    draft_id: r.get(0)?,
                    internet_id: r.get(1)?,
                    sent_at: r.get(2)?,
                    unchanged: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn reminders(&self) -> Result<Vec<Reminder>> {
        Ok(self
            .db
            .prepare("SELECT draft,tid,due,state FROM reminders ORDER BY due")?
            .query_map([], |r| {
                Ok(Reminder {
                    draft_id: r.get(0)?,
                    thread_id: r.get(1)?,
                    due: r.get(2)?,
                    state: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn dismiss(&self, draft: &str) -> Result<()> {
        self.db.execute(
            "UPDATE reminders SET state='dismissed' WHERE draft=?1 AND state='active'",
            [draft],
        )?;
        Ok(())
    }
}
