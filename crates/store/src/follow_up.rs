//! Mailbox-local follow-up actions. A pending dismissal leaves reply
//! detection running until the undo deadline.
use super::{Error, Mailbox, Result, hex, random_id};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FollowUp {
    pub draft_id: String,
    pub revision: String,
    pub due: i64,
    pub recipient: Option<String>,
    pub count: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpChange {
    pub thread_id: String,
    pub state: String,
    pub receipt: Option<String>,
}

pub(crate) fn revision(
    generation: &str,
    draft: &str,
    parent: &str,
    due: i64,
    version: Option<&str>,
) -> String {
    let mut hash = Sha256::new();
    for part in [generation, draft, parent, version.unwrap_or_default()] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(due.to_be_bytes());
    hex(&hash.finalize())
}

pub(crate) fn sweep(db: &Connection, now: i64) -> Result<()> {
    // A provisional answer can be rearmed by corrected Sent evidence.
    // Finalize Done even in that case. The trigger consumes the receipt.
    db.execute(
        "UPDATE reminders SET state='dismissed' WHERE (draft,parent) IN (
            SELECT draft,parent FROM follow_up_edits WHERE kind='dismiss' AND until_at<=?1
        )",
        [now],
    )?;
    db.execute("DELETE FROM follow_up_edits WHERE until_at<=?1", [now])?;
    Ok(())
}

// Delivery evidence can be replayed from any copy of the same revision.
fn apply(db: &Connection, draft: &str, parent: &str, due: Option<i64>) -> Result<()> {
    if let Some(at) = due {
        db.execute(
            "UPDATE attempts SET remind_at=?1 WHERE draft=?2 AND revision=(
                SELECT revision FROM attempts WHERE internet_id=?3 AND draft=?2
            )",
            params![at, draft, parent],
        )?;
        if db.execute(
            "UPDATE reminders SET due=?1 WHERE draft=?2 AND parent=?3 AND due<>?1",
            params![at, draft, parent],
        )? > 0
        {
            // The schedule change trigger already advanced the revision.
            return Ok(());
        }
    }
    // A dismissal or an edit to the same date also replaces the revision.
    db.execute(
        "INSERT OR REPLACE INTO follow_up_versions(draft,version) VALUES(?1,?2)",
        params![draft, random_id()],
    )?;
    Ok(())
}

impl Mailbox {
    pub fn expire_follow_ups(&self, now: i64) -> Result<()> {
        sweep(&self.db, now)
    }

    pub fn change_follow_up(
        &self,
        thread: &str,
        draft: &str,
        expected: &str,
        due: Option<i64>,
        now: i64,
    ) -> Result<FollowUpChange> {
        if due.is_some_and(|at| at <= now) {
            return Err(Error::Invalid);
        }
        sweep(&self.db, now)?;
        let tx = self.db.unchecked_transaction()?;
        let (parent, old_due, version): (String, i64, Option<String>) = tx
            .query_row(
                "SELECT parent,due,version FROM active_follow_ups WHERE draft=?1 AND tid=?2",
                params![draft, thread],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let current = revision(
            &self.generation,
            draft,
            &parent,
            old_due,
            version.as_deref(),
        );
        if expected != current {
            return Err(Error::Conflict);
        }
        apply(&tx, draft, &parent, due)?;
        let (kind, state) = if due.is_some() {
            ("later", "active")
        } else {
            ("dismiss", "dismissed")
        };
        let token = random_id();
        tx.execute(
            "INSERT OR REPLACE INTO follow_up_edits(draft,parent,token,kind,old_due,new_due,until_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![draft, parent, token, kind, old_due, due, now.saturating_add(30)],
        )?;
        tx.commit()?;
        Ok(FollowUpChange {
            thread_id: thread.into(),
            state: state.into(),
            receipt: Some(token),
        })
    }

    pub fn undo_follow_up(&self, receipt: &str, now: i64) -> Result<FollowUpChange> {
        sweep(&self.db, now)?;
        let tx = self.db.unchecked_transaction()?;
        let (draft, parent, restore, change) = tx
            .query_row(
                "SELECT r.draft,r.parent,CASE WHEN e.kind='later' THEN e.old_due END,r.tid,r.state
                 FROM follow_up_edits e JOIN reminders r USING(draft,parent)
                 WHERE e.token=?1 AND e.until_at>?2 AND r.due=coalesce(e.new_due,e.old_due)
                   AND r.state IN ('active','answered')",
                params![receipt, now],
                |r| {
                    let change = FollowUpChange {
                        thread_id: r.get(3)?,
                        state: r.get(4)?,
                        receipt: None,
                    };
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get(2)?,
                        change,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        apply(&tx, &draft, &parent, restore)?;
        tx.execute("DELETE FROM follow_up_edits WHERE token=?1", [receipt])?;
        tx.commit()?;
        Ok(change)
    }
}
