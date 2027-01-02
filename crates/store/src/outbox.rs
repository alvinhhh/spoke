//! Drafts, the send queue and reply reminders of one mailbox.
//!
//! A Message-ID stands for one exact content of a draft, so proof that it was sent never consumes
//! a later edit. Work handed out carries a claim. When the owner of a claim disappears nobody knows
//! what was done, and that is what gets recorded: such a send waits for proof or for a person.
pub(crate) mod address;
mod checks;
mod drafts;
mod evidence;
mod filing;
mod fingerprint;
pub(crate) mod local_sent;
mod parents;
mod recover;
mod replies;
mod senders;
mod separate;
pub use recover::ReplyHeaderCheck;
pub use senders::SenderOptions;
#[cfg(test)]
mod tests;

use super::*;
use drafts::DraftCopy;
pub use drafts::{DraftOutcome, DraftSync, DraftTrouble};
use serde::{Deserialize, Serialize};
use spoke_model::{Draft, Message};

/// Longer than any request. A claim held for this many seconds has lost its owner.
const LEASE: i64 = 900;

const DEFAULT_UNDO_SECONDS: i64 = 10;

/// Choices approved for one send. The outbox persists the resulting due time,
/// so changing a preference never alters an existing ticket.
#[derive(Clone, Copy, Debug, Default)]
pub struct QueueOptions {
    pub expected_revision: Option<i64>,
    pub acknowledge_missing: bool,
    pub acknowledge_group: bool,
    pub file_when_sent: bool,
    pub undo_seconds: Option<u8>,
}

impl QueueOptions {
    fn due(self, now: i64, scheduled: Option<i64>) -> Result<i64> {
        let seconds = match self.undo_seconds {
            Some(n @ (5 | 10 | 20 | 30)) => i64::from(n),
            None => DEFAULT_UNDO_SECONDS,
            _ => return Err(Error::Invalid),
        };
        // An explicit delivery time is independent of the delay for Send now.
        Ok(match scheduled {
            Some(at) => at.max(now.saturating_add(DEFAULT_UNDO_SECONDS)),
            None => now.saturating_add(seconds),
        })
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Outbox {
    pub account_id: String,
    pub draft_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub done_after_send: bool,
    /// Number of individual messages approved under this Undo ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separate_count: Option<u32>,
    pub ticket: String,
    pub subject: String,
    /// For display in the outbox only. Never used to address or identify a send.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to_preview: String,
    /// The sender captured for this attempt. Older queues may have no recorded sender.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from_preview: String,
    /// The mailbox currently needs credentials. A reconnect keeps the same ticket.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_sign_in: bool,
    pub due: i64,
    pub state: String,
}

#[derive(PartialEq, Eq)]
pub struct MissingCopy {
    pub internet_id: String,
    pub item: Option<String>,
    pub sender: String,
    pub created: i64,
    /// A linked draft was live when this replacement was made. If
    /// it has disappeared since then, require a decision before sending.
    pub check_source: bool,
    /// The person explicitly accepted uncertainty about this copy. A
    /// later positive result still takes precedence.
    pub reviewed: bool,
    source: String,
}

pub struct Delivery {
    separate: bool,
    separate_sources_checked: bool,
    group_review: separate::Review,
    pub draft: Draft,
    pub internet_id: String,
    pub sender: String,
    /// The ID of the message that it answers, unless that is known to be gone. `Mailbox::parent` has
    /// what the reply says about it.
    pub parent: Option<String>,
    headers: Option<parents::Headers>,
    /// The provider's copy of the draft, which any other client can send or change. Look at it right
    /// before the message is submitted, and report `Missing` or `Conflict` instead if that happened.
    pub copy: Option<DraftCopy>,
    /// Message-ID, From and pickup time for matching attempts on related
    /// drafts or before a sender change, even after a draft was deleted.
    pub earlier_submissions: Vec<(String, String, i64)>,
    /// Lost provider copies that may have been sent by another client.
    /// Each has a Message-ID and, on Graph, possibly an immutable item ID.
    pub missing_copies: Vec<MissingCopy>,
    pub(crate) generation: String,
    pub(crate) claim: String,
    /// The pickup before this one.
    previous: Option<i64>,
    lookup_start: Option<i64>,
    checks: checks::Checks,
    history: checks::History,
    /// A refusal only clears the risk when every earlier pickup was refused too.
    prior_refused: bool,
}

impl Delivery {
    pub fn is_separate(&self) -> bool {
        self.separate
    }

    fn owner(&self) -> String {
        separate::owner(&self.generation, self.separate)
    }

    /// Keep an acknowledged absence across Sent search pages and offline retries.
    /// A new disappearance interrupts a group claim inside drafts::lose.
    fn watching_copy(&self) -> bool {
        self.copy
            .as_ref()
            .is_some_and(|copy| !copy.reviewed_missing)
    }

    fn hold_before_send(&self, tx: &Connection) -> Result<bool> {
        if self.checks.submission_authorized() {
            return Ok(false);
        }
        let held = tx.execute(
            "UPDATE outbox SET state='failed' WHERE id=?1 AND internet_id=?2 AND owner=?3
             AND state IN ('sending','uncertain') AND EXISTS (
                SELECT 1 FROM attempts WHERE internet_id=?2 AND draft=?1 AND claim=?4 AND sent_at IS NULL
             )",
            params![self.draft.id, self.internet_id, self.owner(), self.claim],
        )? == 1;
        if held {
            tx.execute(
                "UPDATE attempts SET claim=NULL,started=?1 WHERE internet_id=?2",
                params![self.previous, self.internet_id],
            )?;
        }
        Ok(held)
    }
    /// A freshly generated ID has not left this device. A preflight
    /// search can only find this message after a previous pickup.
    pub fn previous_attempt(&self) -> Option<i64> {
        self.lookup_start
    }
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
    /// Not submitted, because the copy of its draft is gone. Another client may have sent it. Held
    /// until that is found or a person decides.
    Missing,
    /// Not submitted, because another client changed the copy of its draft. Held until the user has
    /// taken it back and chosen a version.
    Conflict,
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
    /// False if it never left this device, and only waits because the copy of its draft may have been
    /// sent. A lookup of `internet_id` finds nothing then.
    #[serde(skip)]
    pub submitted: bool,
    #[serde(skip)]
    pub expected_sender: Option<String>,
    #[serde(skip)]
    pub gmail_history: Option<String>,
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
pub(super) fn migrate_and_recover(db: &Connection, account: &Account) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(include_str!("outbox/reminder_schedule.sql"))?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS draft_references ON drafts(remote,id) WHERE remote IS NOT NULL",
    )?;
    recover::adopt(&tx, account)?;
    separate::recover(&tx, i64::MAX)?;
    // Nothing leaves a sample mailbox, so an interrupted send can simply go again.
    tx.execute_batch(if account.sample {
        "UPDATE outbox SET state='queued' WHERE state IN ('sending','uncertain')"
    } else {
        "UPDATE outbox SET state='uncertain' WHERE state='sending';
        UPDATE outbox SET state='failed' WHERE state='queued' AND id IN (SELECT id FROM drafts WHERE conflict=4)"
    })?;
    tx.execute("UPDATE attempts SET claim=NULL WHERE claim IS NOT NULL", [])?;
    drafts::interrupted(&tx, i64::MAX)?;
    parents::recover(&tx)?;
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

/// An editor can make several changes between writes. Its new counter alone
/// cannot show whether another window saved a different version in between.
/// Check the last acknowledged version inside the mutation transaction.
fn check_revision(
    db: &Connection,
    id: &str,
    expected: Option<i64>,
    retry: Option<i64>,
) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    if expected < -1 {
        return Err(Error::Invalid);
    }
    let current: Option<i64> = db
        .query_row("SELECT revision FROM drafts WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    if current.unwrap_or(-1) == expected {
        return Ok(());
    }
    // Only a lost save acknowledgement can be retried. The upsert in store
    // accepts a repeated revision only if its entire payload matches.
    if retry.is_some_and(|revision| revision > expected && current == Some(revision)) {
        return Ok(());
    }
    Err(Error::Conflict)
}

// Once an editor has saved with a known base, an older editor must not
// replace, send a different version of, or discard that draft. A retry with
// the same revision still has to match the complete payload in store().
fn protected_edit(db: &Connection, id: &str, revision: Option<i64>) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_revision_guards g JOIN drafts d ON d.id=g.draft
         WHERE g.draft=?1 AND d.revision IS NOT ?2)",
        params![id, revision],
        |row| row.get(0),
    )?)
}

fn store_edit(
    db: &Connection,
    account: &Account,
    d: &Draft,
    now: i64,
    expected: Option<i64>,
    allow_replay: bool,
) -> Result<()> {
    check_revision(db, &d.id, expected, allow_replay.then_some(d.revision))?;
    if expected.is_none() && protected_edit(db, &d.id, Some(d.revision))? {
        return Err(Error::Conflict);
    }
    store(db, account, d, now)?;
    // Confirming an existing copy for delivery is not an edit. Older
    // clients can also supply that exact revision to approve a missing copy.
    if expected.is_some_and(|base| d.revision > base) {
        db.execute(
            "INSERT INTO draft_revision_guards(draft) VALUES(?1) ON CONFLICT DO NOTHING",
            [&d.id],
        )?;
    }
    Ok(())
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
        || d.format_ranges().is_none()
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
    parents::capture(db, &d.id)
}
/// Equal for the recipient. Schedule and reminder may differ.
fn same_message(a: &Draft, b: &Draft) -> bool {
    (
        &a.to,
        &a.cc,
        &a.bcc,
        &a.subject,
        &a.body,
        &a.formatting,
        &a.attachments,
        &a.thread_id,
    ) == (
        &b.to,
        &b.cc,
        &b.bcc,
        &b.subject,
        &b.body,
        &b.formatting,
        &b.attachments,
        &b.thread_id,
    )
}

impl Mailbox {
    /// The configured spelling of one of the account's own addresses.
    pub fn own_address(&self, address: &str) -> Option<&str> {
        address::own(&self.account, address)
    }
    pub fn origin(&self, d: &Draft, sender: &str, parent: Option<&str>, now: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        self.bind_origin(&tx, d, sender, parent, now)?;
        Ok(tx.commit()?)
    }
    fn bind_origin(
        &self,
        tx: &Connection,
        d: &Draft,
        sender: &str,
        parent: Option<&str>,
        now: i64,
    ) -> Result<()> {
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let sender = self.canonical_sender(sender)?;
        if retired(tx, &d.id)? {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO origins(id,tid,sender,parent,created) VALUES(?1,?2,?3,?4,?5)",
            params![d.id, d.thread_id, sender, parent, now],
        )?;
        parents::capture(tx, &d.id)
    }
    pub fn sender(&self, d: &Draft) -> Result<String> {
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        Ok(valid_origin(&self.db, d)?.0)
    }
    pub fn save(&self, d: &Draft, now: i64) -> Result<()> {
        self.save_if_current(d, now, None, false)
    }
    pub fn save_if_current(
        &self,
        d: &Draft,
        now: i64,
        expected: Option<i64>,
        allow_replay: bool,
    ) -> Result<()> {
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.unchecked_transaction()?;
        store_edit(&tx, &self.account, d, now, expected, allow_replay)?;
        Ok(tx.commit()?)
    }
    /// Check only the editable text from this conversation. Preparing one
    /// reply should not decode unrelated drafts or their attachments.
    pub fn has_written_reply(&self, tid: &str, written: impl Fn(&str) -> bool) -> Result<bool> {
        let mut statement = self.db.prepare_cached(
            "SELECT json_extract(d.payload,'$.body') FROM origins o JOIN drafts d ON d.id=o.id
             WHERE o.tid=?1 AND d.conflict<>3 AND NOT EXISTS(SELECT 1 FROM outbox q WHERE q.id=d.id)"
        )?;
        let mut rows = statement.query([tid])?;
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            if written(&text) {
                return Ok(true);
            }
        }
        Ok(false)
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
        self.discard_if_current(id, None)
    }
    pub fn discard_if_current(&mut self, id: &str, expected: Option<i64>) -> Result<()> {
        let tx = self.db.transaction()?;
        let queued = tx
            .query_row("SELECT state FROM outbox WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        // A lost discard acknowledgement may be retried after the draft
        // and its revision are gone. Never discard a pending send.
        if matches!(queued.as_deref(), None | Some("submitted")) && retired(&tx, id)? {
            return Ok(());
        }
        if queued.is_some() {
            return Err(Error::Conflict);
        }
        check_revision(&tx, id, expected, None)?;
        if expected.is_none() && protected_edit(&tx, id, None)? {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT OR IGNORE INTO retired(draft) SELECT id FROM origins WHERE id=?1",
            [id],
        )?;
        tracking::remember_discard(&tx, id)?;
        replies::remember_discard(&tx, id)?;
        if self.account.provider == spoke_model::Provider::Gmail && !self.account.sample {
            tx.execute(
                "INSERT OR IGNORE INTO retired_senders(draft,sender)
                SELECT id,sender FROM origins WHERE id=?1",
                [id],
            )?;
        }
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
        self.queue_if_current(d, now, None, false)
    }
    pub fn queue_if_current(
        &mut self,
        d: &Draft,
        now: i64,
        expected: Option<i64>,
        acknowledge_missing: bool,
    ) -> Result<Outbox> {
        self.queue_with_options(
            d,
            now,
            QueueOptions {
                expected_revision: expected,
                acknowledge_missing,
                ..QueueOptions::default()
            },
        )
    }
    /// File the inbox messages present in this reply's conversation only after this queued
    /// version is known to have been delivered. Withdrawing the send withdraws that approval.
    pub fn queue_and_done(
        &mut self,
        d: &Draft,
        now: i64,
        expected: Option<i64>,
        acknowledge_missing: bool,
    ) -> Result<Outbox> {
        self.queue_with_options(
            d,
            now,
            QueueOptions {
                expected_revision: expected,
                acknowledge_missing,
                file_when_sent: true,
                ..QueueOptions::default()
            },
        )
    }
    pub fn queue_with_options(
        &mut self,
        d: &Draft,
        now: i64,
        options: QueueOptions,
    ) -> Result<Outbox> {
        self.queue_reviewed(d, now, options, None)
    }

    fn queue_reviewed(
        &mut self,
        d: &Draft,
        now: i64,
        options: QueueOptions,
        separate: Option<(u32, &tracking::Settings)>,
    ) -> Result<Outbox> {
        let QueueOptions {
            expected_revision: expected,
            acknowledge_missing,
            file_when_sent: done,
            ..
        } = options;
        if d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        if d.to.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let due = options.due(now, d.send_at)?;
        if d.remind_at.is_some_and(|at| at <= due) {
            return Err(Error::Invalid);
        }
        let needs_sign_in = self.delivery_needs_sign_in()?;
        let tx = self.db.transaction()?;
        store_edit(&tx, &self.account, d, now, expected, false)?;
        if senders::copy_already_sent(&tx, d)? {
            return Err(Error::Uncertain);
        }
        if drafts::state(&tx, &d.id)? == drafts::CONFLICT {
            return Err(Error::Conflict);
        }
        // A copy may disappear while a confirmation dialog is open. That
        // changes provider state without changing the local draft revision.
        if drafts::needs_missing_review(&tx, &d.id)?
            && !(acknowledge_missing && expected == Some(d.revision))
        {
            return Err(Error::DraftMissing);
        }
        if let Some((count, reviewed)) = separate {
            separate::validate(&tx, d, count, reviewed)?;
        } else if separate::was_separate(&tx, &d.id)?
            && (!d.cc.trim().is_empty()
                || !d.bcc.trim().is_empty()
                || address::strict(&d.to).is_none_or(|to| to.len() != 1))
            && !(options.acknowledge_group && expected == Some(d.revision))
        {
            return Err(Error::GroupConfirmationRequired);
        }
        let internet_id = evidence::previous(&tx, d)?.unwrap_or_else(evidence::message_id);
        evidence::prepare(&tx, &internet_id, d, &address::all_own(&self.account))?;
        tracking::capture(&tx, &d.id, &internet_id)?;
        // Replaying the original draft must keep any Later choice made after delivery.
        let remind_at = tx
            .query_row(
                "SELECT r.due FROM reminders r JOIN reminder_schedule s USING(parent)
                 WHERE r.draft=?1 AND r.parent=?2 AND s.original_due=?3",
                params![d.id, internet_id, d.remind_at],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .or(d.remind_at);
        // Another client may have sent the same content too. There is one reminder for both.
        tx.execute(
            "UPDATE attempts SET remind_at=?1 WHERE draft=?2 AND revision=?3",
            params![remind_at, d.id, d.revision],
        )?;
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
                separate::owner(&self.generation, separate.is_some())
            ],
        )?;
        let separate_count = separate.map(|(count, _)| count);
        if let Some(count) = separate_count {
            tx.execute(
                "INSERT OR IGNORE INTO separate_intent(draft) VALUES(?1)",
                [&d.id],
            )?;
            tx.execute(
                "INSERT INTO separate_sends(draft,recipients) VALUES(?1,?2)",
                params![d.id, count],
            )?;
        }
        let recipient = d.to.chars().take(501).collect::<String>();
        tx.execute(
            "INSERT INTO outbox_recipients(draft,recipient) VALUES(?1,?2)",
            params![d.id, recipient],
        )?;
        if done {
            filing::capture(&tx, d, &internet_id, self.account.sample)?;
        }
        let mut state = "queued";
        if let Some(a) = evidence::attempt(&tx, &internet_id)?
            && a.sent_at.is_some()
        {
            // Only a fresh scheduling choice can rearm a dismissed follow-up.
            // Replayed delivery evidence and an unchanged date must leave it dismissed.
            if let Some(next) = remind_at {
                tx.execute(
                    "UPDATE reminders SET state='active' WHERE draft=?1 AND parent=?2
                        AND state='dismissed' AND due<>?3",
                    params![d.id, internet_id, next],
                )?;
            }
            evidence::deliver(&tx, self.account.provider, &a, None)?;
            state = "submitted";
        }
        let ticket = tx.query_row(
            "SELECT ticket FROM outbox_tickets WHERE draft=?1",
            [&d.id],
            |r| r.get(0),
        )?;
        let from_preview = overview::address_preview(evidence::sender(&tx, &internet_id)?);
        tx.commit()?;
        Ok(Outbox {
            from_preview,
            account_id: self.account.id.clone(),
            draft_id: d.id.clone(),
            thread_id: d.thread_id.clone(),
            separate_count,
            done_after_send: done && state == "queued",
            needs_sign_in: needs_sign_in && state == "queued",
            ticket,
            subject: d.subject.clone(),
            to_preview: overview::address_preview(Some(recipient)),
            due,
            state: state.into(),
        })
    }
    /// Move one queued send without replacing its delivery attempt or recapturing the inbox.
    pub fn reschedule_send(
        &mut self,
        id: &str,
        ticket: &str,
        until: i64,
        now: i64,
    ) -> Result<Outbox> {
        if until < now.saturating_add(DEFAULT_UNDO_SECONDS) || until > 253_402_300_799 {
            return Err(Error::Invalid);
        }
        let needs_sign_in = self.delivery_needs_sign_in()?;
        let tx = self.db.transaction()?;
        let next = random_id();
        if tx.execute(
            "UPDATE outbox_tickets SET ticket=?3 WHERE draft=?1 AND ticket=?2",
            params![id, ticket, next],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        let (raw, internet_id, reminder): (String, String, Option<i64>) = tx
            .query_row(
                "SELECT q.payload,q.internet_id,a.remind_at FROM outbox q
                 JOIN attempts a ON a.internet_id=q.internet_id AND a.draft=q.id
                 WHERE q.id=?1 AND q.owner IN (?2,'separate:'||?2) AND q.state='queued'
                 AND a.claim IS NULL AND a.sent_at IS NULL",
                params![id, self.generation],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Uncertain)?;
        let mut d: Draft = parse(&raw)?;
        drop(raw);
        if d.id != id || d.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        if d.remind_at.is_some_and(|at| at <= until) || reminder.is_some_and(|at| at <= until) {
            return Err(Error::Invalid);
        }
        if senders::copy_already_sent(&tx, &d)? || checks::unreviewed_send(&tx, id)?.is_some() {
            return Err(Error::Uncertain);
        }
        // Cancellation returns the queue payload, while reopening reads the saved draft.
        // Keep their content revision and the provider's retry deadline intact.
        d.send_at = Some(until);
        let payload = json(&d)?;
        if tx.execute(
            "UPDATE drafts SET payload=?1 WHERE id=?2 AND revision=?3 AND conflict=0
             AND payload=(SELECT payload FROM outbox WHERE id=?2)",
            params![payload, id, d.revision],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.execute(
            "UPDATE outbox SET due=?1,payload=?2 WHERE id=?3",
            params![until, payload, id],
        )?;
        let done_after_send = tx.execute(
            "UPDATE outbox_filing SET ticket=?1
             WHERE draft=?2 AND ticket=?3 AND internet_id=?4 AND revision=?5 AND tid=?6",
            params![next, id, ticket, internet_id, d.revision, d.thread_id],
        )? == 1;
        let from_preview = overview::address_preview(evidence::sender(&tx, &internet_id)?);
        let separate_count = tx
            .query_row(
                "SELECT recipients FROM separate_sends WHERE draft=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(Outbox {
            from_preview,
            account_id: d.account_id,
            separate_count,
            draft_id: d.id,
            thread_id: d.thread_id,
            done_after_send,
            needs_sign_in,
            ticket: next,
            subject: d.subject,
            to_preview: overview::address_preview(Some(d.to)),
            due: until,
            state: "queued".into(),
        })
    }
    pub fn delivery_needs_sign_in(&self) -> Result<bool> {
        Ok(self.get("loginRequired")?.unwrap_or(false)
            || self.get::<String>("outgoingError")?.as_deref() == Some("smtpLogin"))
    }

    /// Earliest queued attempt this mailbox can claim, including preflight backoff.
    /// Only claim() may actually start delivery.
    pub fn next_send_at(&self) -> Result<Option<i64>> {
        Ok(self.db.query_row(
            "SELECT min(max(o.due,coalesce(a.retry_at,0))) FROM outbox o
             JOIN origins s ON s.id=o.id LEFT JOIN attempts a ON a.internet_id=o.internet_id
             WHERE o.state='queued' AND o.owner IN (?1,'separate:'||?1)",
            [&self.generation],
            |row| row.get(0),
        )?)
    }

    pub fn outbox(&self) -> Result<Vec<Outbox>> {
        // Match filing to this queue ticket and revision. A new attempt can reuse the draft ID.
        // Keep message bodies and attachments out of the mailbox overview.
        let mut s = self.db.prepare(
            "SELECT q.id,q.subject,q.due,q.state,t.ticket,q.tid,
                    q.state='queued' AND EXISTS(
                        SELECT 1 FROM outbox_filing f JOIN drafts d ON d.id=f.draft AND d.revision=f.revision
                        WHERE f.draft=q.id AND f.ticket=t.ticket AND f.internet_id=q.internet_id AND f.tid=q.tid
                    ),r.recipient,s.sender,b.recipients
             FROM outbox q LEFT JOIN outbox_tickets t ON t.draft=q.id
             LEFT JOIN outbox_recipients r ON r.draft=q.id
             LEFT JOIN separate_sends b ON b.draft=q.id
             LEFT JOIN attempt_content s ON s.internet_id=q.internet_id
             WHERE q.state<>'submitted' ORDER BY q.due,q.id",
        )?;
        let rows = s.query_map([], |r| {
            Ok(Outbox {
                account_id: self.account.id.clone(),
                draft_id: r.get(0)?,
                subject: r.get(1)?,
                due: r.get(2)?,
                state: r.get(3)?,
                ticket: r.get(4)?,
                thread_id: r.get(5)?,
                done_after_send: r.get(6)?,
                to_preview: overview::address_preview(r.get(7)?),
                from_preview: overview::address_preview(r.get(8)?),
                separate_count: r.get(9)?,
                needs_sign_in: false,
            })
        })?;
        let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if !items.is_empty() && self.delivery_needs_sign_in()? {
            for item in &mut items {
                item.needs_sign_in = item.state == "queued";
            }
        }
        Ok(items)
    }
    /// Only a matching outbox record can confirm submission. A draft may
    /// have been withdrawn and queued again, even with the same Message-ID.
    pub fn send_state(&self, id: &str, ticket: &str) -> Result<String> {
        let state = self
            .db
            .query_row(
                "SELECT state FROM outbox JOIN outbox_tickets ON draft=id
                 WHERE id=?1 AND ticket=?2",
                params![id, ticket],
                |r| r.get(0),
            )
            .optional()?;
        match state {
            Some(state) => Ok(state),
            None => separate::state(&self.db, id, ticket),
        }
    }
    /// Takes a message back that is certainly not under way. `Uncertain` if that cannot be said.
    pub fn cancel(&mut self, id: &str) -> Result<Draft> {
        self.cancel_if_current(id, None, None)
    }
    pub fn cancel_if_current(
        &mut self,
        id: &str,
        ticket: Option<&str>,
        expected: Option<i64>,
    ) -> Result<Draft> {
        self.withdraw(id, None, ticket, expected)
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
        self.withdraw(id, Some(internet_id), None, None)
            .and_then(|d| d.ok_or(Error::Conflict))
    }
    fn withdraw(
        &mut self,
        id: &str,
        uncertain: Option<&str>,
        ticket: Option<&str>,
        expected: Option<i64>,
    ) -> Result<Option<Draft>> {
        let tx = self.db.transaction()?;
        check_revision(&tx, id, expected, None)?;
        if let Some(ticket) = ticket
            && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox_tickets WHERE draft=?1 AND ticket=?2)",
                params![id, ticket],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Error::Conflict);
        }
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
        if uncertain.is_some() {
            // Removing the uncertain row would let a scheduled relative
            // escape the guard in claim() before its provider copy arrives.
            evidence::hold_copies(&tx, id, &internet_id)?;
            tx.execute(
                "UPDATE copy_reviews SET acknowledged=1 WHERE draft=?1",
                [id],
            )?;
        }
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
        separate::recover(&tx, now.saturating_sub(LEASE))?;
        tx.execute(
            "UPDATE outbox SET state=?1 WHERE state='sending' AND internet_id IN (SELECT internet_id FROM attempts WHERE started<?2)",
            params![
                if self.account.sample { "queued" } else { "uncertain" },
                now.saturating_sub(LEASE)
            ],
        )?;
        senders::hold_duplicates(&tx, &self.generation, now)?;
        let row = tx
            .query_row(
                "SELECT o.payload,o.internet_id,s.sender,s.parent,a.started,o.owner<>?2 FROM outbox o JOIN origins s ON s.id=o.id
                LEFT JOIN attempts a ON a.internet_id=o.internet_id
                WHERE o.state='queued' AND o.due<=?1 AND o.owner IN (?2,'separate:'||?2) AND coalesce(a.retry_at,0)<=?1
                ORDER BY coalesce(a.retry_at,0),o.due,o.id LIMIT 1",
                params![now, self.generation],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((payload, internet_id, sender, parent, previous, separate)) = row else {
            tx.commit()?;
            return Ok(None);
        };
        let draft: Draft = parse(&payload)?;
        if evidence::attempt(&tx, &internet_id)?.is_none() {
            evidence::prepare(&tx, &internet_id, &draft, &address::all_own(&self.account))?;
        }
        if previous.is_none() && self.account.provider == spoke_model::Provider::Gmail {
            tx.execute(
                "INSERT OR IGNORE INTO gmail_send_history(internet_id,cursor)
                 SELECT ?1,json_extract(v,'$') FROM settings WHERE k='gmailHistory'",
                [&internet_id],
            )?;
        }
        // A process can die midway through preflight. Save the original
        // lower bound before advancing the lease, even on a failed lookup.
        let lookup_start = previous.map(|started| {
            tx.query_row(
                "INSERT INTO delivery_windows(internet_id,first_pickup) VALUES(?1,?2)
                 ON CONFLICT(internet_id) DO UPDATE SET first_pickup=min(first_pickup,excluded.first_pickup)
                 RETURNING first_pickup",
                params![internet_id, started],
                |row| row.get::<_, i64>(0),
            )
        }).transpose()?;
        let claim = random_id();
        let prior_refused = tx
            .query_row(
                "DELETE FROM refused_replies WHERE internet_id=?1 RETURNING started",
                [&internet_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            == previous;
        tx.execute(
            "UPDATE outbox SET state='sending' WHERE internet_id=?1",
            [&internet_id],
        )?;
        tx.execute(
            "UPDATE attempts SET claim=?1,started=?2 WHERE internet_id=?3",
            params![claim, now, internet_id],
        )?;
        let copy = drafts::copy(&tx, &self.account, &draft.id, separate)?;
        let checks = checks::load(&tx, &draft.id)?;
        senders::remember_sources(&tx, &draft.id, now)?;
        let missing_copies = drafts::missing_copies(&tx, &self.account, &draft.id)?;
        let mut history = checks::prior_history(&tx, &draft.id)?;
        let earlier_submissions =
            senders::matching_sources(&tx, &draft, false, Some(&mut history))?;
        let (parent, headers) = parents::find(&tx, &draft.id, parent)?;
        tx.commit()?;
        Ok(Some(Delivery {
            separate,
            separate_sources_checked: false,
            group_review: separate::Review::None,
            draft,
            internet_id,
            sender,
            parent,
            headers,
            copy,
            earlier_submissions,
            missing_copies,
            generation: self.generation.clone(),
            claim,
            previous,
            lookup_start,
            checks,
            history,
            prior_refused,
        }))
    }
    /// A positive result permits one provider request. Further checks
    /// cannot tell whether that request reached the provider.
    pub fn may_submit(&mut self, job: &Delivery, now: i64) -> Result<bool> {
        Ok(!job.is_separate()
            && self.check_preflight(job, now, None)?
            && job.checks.authorize_once())
    }

    /// The provider lookup can yield to sync, lease expiry and a user
    /// taking a message back. Check the live claim at the last local step,
    /// without holding the store open over any network operation.
    fn check_preflight(
        &mut self,
        job: &Delivery,
        now: i64,
        continuation: Option<(&str, &spoke_model::SentProgress)>,
    ) -> Result<bool> {
        if job.generation != self.generation || job.draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        if job.checks.submission_authorized() {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        let claim: Option<(bool, bool, bool)> = tx
            .query_row(
                &format!(
                    "SELECT o.state='sending',a.started<?5,EXISTS (
                        SELECT 1 FROM attempts proof JOIN attempt_content original USING(internet_id)
                        JOIN attempt_content pending ON pending.content=original.content
                        WHERE pending.internet_id=o.internet_id AND proof.sent_at IS NOT NULL
                        AND proof.draft IN ({})
                     ) FROM outbox o JOIN attempts a USING(internet_id)
                     WHERE o.id=?1 AND o.internet_id=?2 AND o.owner=?3 AND a.claim=?4
                     AND a.draft=o.id AND o.state IN ('sending','uncertain')
                     AND a.sent_at IS NULL AND a.started IS NOT NULL",
                    senders::family("?1")
                ),
                params![
                    job.draft.id,
                    job.internet_id,
                    job.owner(),
                    job.claim,
                    now.saturating_sub(LEASE)
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((sending, expired, duplicate)) = claim else {
            return Ok(false);
        };
        // Draft sync can discover an edit after pickup. It holds queued sends
        // directly, but only this worker knows whether submission has begun.
        if duplicate
            || separate::matches_group(&tx, &job.draft)?
            || drafts::state(&tx, &job.draft.id)? == drafts::CONFLICT
        {
            job.hold_before_send(&tx)?;
        } else if let Some(candidate) = checks::review_needed(&tx, job)? {
            checks::warn(&tx, job, &candidate, true)?;
        } else if let Some((candidate, progress)) = continuation {
            // Save the search slice with the retry even if the machine slept
            // during the lookup. Only the owner of the live claim gets here.
            job.defer_before_send(&tx, now.saturating_add(15))?;
            checks::remember(&tx, &job.draft.id, candidate, progress)?;
        } else if expired || !sending {
            // A sweep can mark this claim uncertain before a wall-clock
            // correction makes it look young again. The claim is still in
            // preflight and has not authorized a send.
            job.defer_before_send(&tx, now)?;
        } else {
            // An offline original can acquire a provider identity or another
            // submission while this worker is checking the replacement.
            // Repeat the lookups with a new claim instead of submitting a
            // request prepared against an obsolete set of possible copies.
            senders::remember_sources(&tx, &job.draft.id, now)?;
            let copies = drafts::missing_copies(&tx, &self.account, &job.draft.id)?;
            let attempts = senders::matching_sources(&tx, &job.draft, false, None)?;
            if copies.iter().all(|item| job.missing_copies.contains(item))
                && attempts
                    .iter()
                    .all(|item| job.earlier_submissions.contains(item))
            {
                tx.commit()?;
                return Ok(true);
            }
            job.defer_before_send(&tx, now)?;
        }
        tx.commit()?;
        Ok(false)
    }
    /// Another client submitted a missing provider draft. The adapter has
    /// verified the identity of this item, including provider-specific IDs
    /// that may not survive in its MIME headers. Import it and settle the
    /// matching content in one transaction. Preserve any different edit.
    pub fn settle_found_copy(
        &mut self,
        job: &Delivery,
        copy: &str,
        message: &Message,
    ) -> Result<Vec<String>> {
        let reference = job
            .missing_copies
            .iter()
            .find(|r| r.internet_id == copy)
            .ok_or(Error::Conflict)?;
        if job.generation != self.generation
            || message.account_id != self.account.id
            || job.draft.account_id != self.account.id
            || address::addresses(&message.from) != [reference.sender.to_ascii_lowercase()]
            || drafts::local_only(&self.account)
        {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.transaction()?;
        let old = evidence::attempt(&tx, copy)?.ok_or(Error::Conflict)?;
        if old.draft != reference.source || !job.hold_before_send(&tx)? {
            return Err(Error::Conflict);
        }
        // Sync may have processed this exact proof while the lookup was
        // in flight. Keep that result, and release only our own claim.
        if old.revision >= 0 || old.sent_at.is_some() {
            if let Some(candidate) = checks::review_needed(&tx, job)? {
                checks::warn_held(&tx, job, &candidate, true)?;
            }
            tx.commit()?;
            return Ok(Vec::new());
        }
        let previous: Option<Message> = tx
            .query_row(
                "SELECT payload FROM messages WHERE uid=?1",
                [&message.id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|raw| parse(&raw))
            .transpose()?;
        if self.account.provider == spoke_model::Provider::Gmail
            && let Some(prior) = &previous
            && let (Ok(earlier), Ok(later)) = (
                message.revision.parse::<u64>(),
                prior.revision.parse::<u64>(),
            )
            && earlier < later
        {
            // Gmail can rewrite Message-ID. The adapter verified this UID
            // against the original header, even if sync has since seen it
            // outside Sent. Keep the newer labels and files intact.
            let draft = |m: &Message| {
                m.folder == "drafts" || m.labels.iter().any(|l| l.eq_ignore_ascii_case("DRAFT"))
            };
            let verified = !message.id.is_empty()
                && (message.folder == "sent" || message.labels.iter().any(|l| l == "SENT"))
                && !draft(message)
                && !draft(prior)
                && prior.account_id == message.account_id
                && prior.id == message.id
                && prior.internet_id == message.internet_id
                && address::addresses(&prior.from) == [reference.sender.to_ascii_lowercase()]
                // copy_sent reads attachment bytes from the cache by position.
                && prior.attachments.len() == message.attachments.len()
                && (message.attachments.is_empty()
                    || evidence::content(&tx, prior)?
                        .is_some_and(|d| d.attachments == message.attachments));
            if verified {
                evidence::copy_sent(&tx, &self.account, &old, message)?;
            }
            if let Some(candidate) = checks::review_needed(&tx, job)? {
                checks::warn_held(&tx, job, &candidate, true)?;
            } else if !verified || evidence::attempt(&tx, copy)?.is_none_or(|a| a.sent_at.is_none())
            {
                checks::warn_held(&tx, job, copy, false)?;
            }
            tx.commit()?;
            return Ok(Vec::new());
        }
        let tid = crate::mail::insert(&tx, &self.account, message, previous.as_ref())?;
        // Normal feed rules handle items still filed in Sent. A moved or
        // renamed item may only be identifiable by the adapter's proof.
        if let Some(pending) = evidence::attempt(&tx, copy)?
            && pending.sent_at.is_none()
        {
            evidence::copy_sent(&tx, &self.account, &pending, message)?;
        }
        if let Some(candidate) = checks::review_needed(&tx, job)? {
            checks::warn_held(&tx, job, &candidate, true)?;
        }
        let mut touched = vec![tid.clone()];
        if let Some(prior) = previous
            && prior.thread_id != tid
        {
            touched.push(prior.thread_id);
        }
        for thread in &touched {
            crate::mail::rebuild(&tx, thread)?;
        }
        tx.commit()?;
        Ok(touched)
    }
    /// Reports what became of a claimed send. `Conflict` means the claim no longer counts, because
    /// the app was restarted, or the message was taken back or picked up again. After that only
    /// proof or a person decides about the message: see `confirm_sent` and `abandon`.
    pub fn settle(&mut self, job: &Delivery, outcome: SendOutcome) -> Result<()> {
        self.settle_delivery(job, outcome, false)
    }

    /// A reserved image is active only when a submitted MIME body actually
    /// included it. Finding an earlier copy during preflight is no such proof.
    pub fn settle_delivery(
        &mut self,
        job: &Delivery,
        outcome: SendOutcome,
        included_image: bool,
    ) -> Result<()> {
        self.settle_delivery_with_item(job, outcome, included_image, None)
    }

    /// Record a provider item returned by successful submission or Sent lookup.
    pub fn settle_delivery_with_item(
        &mut self,
        job: &Delivery,
        outcome: SendOutcome,
        included_image: bool,
        provider_id: Option<&str>,
    ) -> Result<()> {
        if job.generation != self.generation {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.transaction()?;
        if job.is_separate()
            && (outcome == SendOutcome::Submitted || included_image || provider_id.is_some())
        {
            return Err(Error::Invalid);
        }
        let attempt = evidence::attempt(&tx, &job.internet_id)?.ok_or(Error::Conflict)?;
        let draft = &job.draft.id;
        let outcome = match outcome {
            // The version that it saw was found in Sent while the request was open.
            // A previously missing group draft can reappear with new edits.
            // That conflict was observed after the user reviewed its absence.
            SendOutcome::Conflict
                if !job.copy.as_ref().is_some_and(|copy| copy.reviewed_missing)
                    && drafts::missing(&tx, draft)? =>
            {
                SendOutcome::Missing
            }
            outcome => outcome,
        };
        if included_image
            && matches!(outcome, SendOutcome::Submitted | SendOutcome::Unknown)
            && attempt.claim.as_ref() == Some(&job.claim)
            && attempt.draft == job.draft.id
        {
            tx.execute(
                "UPDATE image_events SET state='active' WHERE internet_id=?1 AND state='reserved'",
                [&job.internet_id],
            )?;
        }
        let (state, retry_at) = match outcome {
            // Proof counts whoever holds the claim by now.
            SendOutcome::Submitted => {
                // A provider copy may already have settled the same lease. Its
                // time and thread are authoritative, even after a late response.
                if attempt.draft != job.draft.id {
                    return Err(Error::WrongAccount);
                }
                if attempt.sent_at.is_some() {
                    evidence::bind_item(&tx, &self.account, &job.internet_id, provider_id)?;
                    return Ok(tx.commit()?);
                }
                if self.account.provider.is_standard() && !self.account.sample {
                    local_sent::save(
                        &tx,
                        &self.account,
                        job,
                        attempt.started.ok_or(Error::Conflict)?,
                    )?;
                    parents::cite(&tx, job)?;
                }
                evidence::deliver(&tx, self.account.provider, &attempt, None)?;
                evidence::bind_item(&tx, &self.account, &job.internet_id, provider_id)?;
                return Ok(tx.commit()?);
            }
            // The Sent copy arrived while the request was still open.
            _ if attempt.sent_at.is_some() => return Ok(()),
            SendOutcome::Unknown | SendOutcome::Missing => ("uncertain", 0),
            SendOutcome::Retry { at } => ("queued", at),
            SendOutcome::Failed | SendOutcome::Conflict => ("failed", 0),
        };
        // A claim that ran out is `uncertain` by now. Nobody has sent the message since, so its owner
        // still knows what became of it.
        if attempt.claim.as_ref() != Some(&job.claim)
            || tx.execute(
                "UPDATE outbox SET state=?1 WHERE internet_id=?2 AND state IN ('sending','uncertain')",
                params![state, job.internet_id],
            )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.execute(
            "UPDATE attempts SET claim=NULL,retry_at=?1,started=CASE WHEN ?3 THEN NULL ELSE started END WHERE internet_id=?2",
            params![retry_at, job.internet_id, job.is_separate()],
        )?;
        match outcome {
            SendOutcome::Missing => {
                drafts::lose(&tx, draft, attempt.started.unwrap_or(0))?;
                // Disappearance and an incomplete Sent item for this same
                // copy are one decision. Don't ask again on the next pickup.
                if let Some(candidate) = checks::review_needed(&tx, job)?
                    && job
                        .copy
                        .as_ref()
                        .is_some_and(|copy| copy.internet_id == candidate)
                {
                    checks::warn_held(&tx, job, &candidate, true)?;
                }
            }
            SendOutcome::Conflict => drafts::dispute(&tx, draft)?,
            SendOutcome::Retry { .. } if checks::unreviewed_send(&tx, draft)?.is_some() => {
                tx.execute("UPDATE outbox SET state='uncertain' WHERE id=?1", [draft])?;
            }
            // Something may have been found out about the copy while the request was open.
            _ => drafts::hold(&tx, draft, job.watching_copy())?,
        }
        if job.prior_refused
            && job.draft.thread_id.is_some()
            && matches!(outcome, SendOutcome::Failed | SendOutcome::Retry { .. })
        {
            tx.execute(
                "INSERT INTO refused_replies(internet_id,started) VALUES(?1,?2)",
                params![job.internet_id, attempt.started.ok_or(Error::Conflict)?],
            )?;
        }
        if matches!(outcome, SendOutcome::Missing | SendOutcome::Conflict) {
            tx.execute(
                "UPDATE attempts SET started=?1 WHERE internet_id=?2",
                params![job.previous, job.internet_id],
            )?;
        }
        Ok(tx.commit()?)
    }
    /// Records that a lookup, or a person, found a message at the provider. False if it was never
    /// handed over from here.
    pub fn confirm_sent(&mut self, internet_id: &str) -> Result<bool> {
        self.confirm_sent_item(internet_id, None)
    }

    /// Record a provider item returned by successful submission or Sent lookup.
    pub fn confirm_sent_item(
        &mut self,
        internet_id: &str,
        provider_id: Option<&str>,
    ) -> Result<bool> {
        let tx = self.db.transaction()?;
        let Some(a) = evidence::attempt(&tx, internet_id)?.filter(|a| a.started.is_some()) else {
            return Ok(false);
        };
        evidence::deliver(&tx, self.account.provider, &a, None)?;
        evidence::bind_item(&tx, &self.account, internet_id, provider_id)?;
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
                "SELECT o.id,o.internet_id,o.subject,coalesce(w.first_pickup,a.started,o.due),coalesce(a.replied,0),a.started IS NOT NULL,s.sender,h.cursor
                FROM outbox o LEFT JOIN attempts a ON a.internet_id=o.internet_id
                LEFT JOIN attempt_content s ON s.internet_id=o.internet_id
                LEFT JOIN delivery_windows w ON w.internet_id=o.internet_id
                LEFT JOIN gmail_send_history h ON h.internet_id=o.internet_id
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
                    submitted: r.get(5)?,
                    expected_sender: r.get(6)?,
                    gmail_history: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Drafts to warn about before they are sent again.
    pub fn earlier_sends(&self) -> Result<Vec<EarlierSend>> {
        self.earlier_sends_until(|| false)
    }

    /// Do not load and fingerprint the rest of the drafts after leaving a mailbox.
    /// An interrupted read must never stand in for the complete list of warnings.
    pub fn earlier_sends_until(
        &self,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Vec<EarlierSend>> {
        let mut stmt = self.db.prepare(&format!(
            "SELECT d.id,a.internet_id,a.sent_at,a.draft=d.id AND a.revision=d.revision,f.content
             FROM drafts d JOIN attempts a ON a.draft IN ({})
             LEFT JOIN attempt_content f ON f.internet_id=a.internet_id
             WHERE a.sent_at IS NOT NULL AND d.conflict<>3 ORDER BY 3,2",
            senders::family("d.id")
        ))?;
        let mut rows = stmt.query([])?;
        let mut found = Vec::new();
        let mut fingerprints = std::collections::HashMap::new();
        while let Some(row) = rows.next()? {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let draft_id: String = row.get(0)?;
            let unchanged = if let Some(expected) = row.get::<_, Option<String>>(4)? {
                let actual = match fingerprints.entry(draft_id.clone()) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let d = self.draft(&draft_id)?.ok_or(Error::Unavailable)?;
                        if cancelled() {
                            return Err(Error::Cancelled);
                        }
                        e.insert(fingerprint::of(&d))
                    }
                };
                *actual == expected
            } else {
                row.get(3)?
            };
            found.push(EarlierSend {
                draft_id,
                internet_id: row.get(1)?,
                sent_at: row.get(2)?,
                unchanged,
            });
        }
        Ok(found)
    }
    /// Link a synthetic Sent message to the normal reply and reminder logic.
    /// This creates no outbox work or local draft.
    pub fn sample_follow_up(&self, id: &str, due: i64) -> Result<()> {
        if !self.account.sample {
            return Err(Error::Invalid);
        }
        let sent = self.message(id)?;
        if sent.folder != "sent"
            || sent.internet_id.is_empty()
            || sent.from != self.account.email
            || sent.to.is_empty()
            || due <= sent.at
        {
            return Err(Error::Invalid);
        }
        let tx = self.db.unchecked_transaction()?;
        let local_id = evidence::message_id();
        tx.execute(
            "INSERT INTO attempts(internet_id,draft,revision,tid,participants,remind_at,started)
             VALUES(?1,?2,1,?3,?4,?5,?6)",
            params![
                local_id,
                format!("sample-{id}"),
                sent.thread_id,
                json(&sent.to)?,
                due,
                sent.at
            ],
        )?;
        let attempt = evidence::attempt(&tx, &local_id)?.ok_or(Error::Invalid)?;
        evidence::sent_copy(&tx, &self.account, &attempt, &sent)?;
        tx.commit()?;
        Ok(())
    }

    pub fn reminders(&self) -> Result<Vec<Reminder>> {
        Ok(self
            .db
            .prepare("SELECT r.draft,r.tid,r.due,
                      CASE WHEN e.kind='dismiss' AND r.state='active' THEN 'dismissed' ELSE r.state END
                      FROM reminders r LEFT JOIN follow_up_edits e USING(draft,parent) ORDER BY r.due,r.draft")?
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
