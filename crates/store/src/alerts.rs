//! Device-local follow-up alerts. A notification represents a group of due
//! reminders in one mailbox. The OS sees only a random replacement identifier.
use crate::{Error, Mailbox, Result, random_id};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

const KEY: &str = "reminderAlerts.v1";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    pub account_id: String,
    pub enabled: bool,
    pub id: Option<String>,
    pub revision: Option<String>,
    pub notify: bool,
}

// A later send from the same draft is a separate reminder. Thread IDs may
// change when a sent copy arrives, so they are not part of its identity.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    draft: String,
    parent: String,
    due: i64,
}

// Stored only in this mailbox's encrypted settings. No row means disabled.
#[derive(Default, Deserialize, Serialize)]
struct Delivery {
    id: String,
    revision: String,
    due: BTreeSet<Entry>,
    delivered: BTreeSet<Entry>,
}

impl Mailbox {
    pub fn set_reminder_alerts(&self, enabled: bool) -> Result<()> {
        if enabled {
            if self.get::<Delivery>(KEY)?.is_none() {
                self.set(KEY, &Delivery::default())?;
            }
        } else {
            self.clear(KEY)?;
        }
        Ok(())
    }

    fn current_alert(&self, now: i64) -> Result<Option<Delivery>> {
        let Some(mut delivery) = self.get::<Delivery>(KEY)? else {
            return Ok(None);
        };
        // Match the Reminders view. A provider may have accepted a new
        // message without returning a readable thread yet.
        let mut query = self.db.prepare_cached(
            "SELECT r.draft,r.parent,r.due,t.newest IS NOT NULL
             FROM reminders r LEFT JOIN threads t ON t.tid=r.tid
             WHERE r.state='active'",
        )?;
        let entries = query.query_map([], |r| {
            Ok((
                Entry {
                    draft: r.get(0)?,
                    parent: r.get(1)?,
                    due: r.get(2)?,
                },
                r.get::<_, bool>(3)?,
            ))
        })?;
        let mut retained = BTreeSet::new();
        let mut due = BTreeSet::new();
        for entry in entries {
            let (key, visible) = entry?;
            if visible && key.due <= now {
                due.insert(key.clone());
            }
            retained.insert(key);
        }
        // A corrected Sent time can rearm a headerless answer. Retain an
        // existing receipt for that send so it cannot post the same alert twice.
        let mut provisional = self.db.prepare_cached(
            "SELECT 1 FROM reminders r JOIN attempts a ON a.internet_id=r.parent
             WHERE r.draft=?1 AND r.parent=?2 AND r.due=?3 AND r.state='answered'
             AND a.replied=0 AND (a.confirmed=0 OR EXISTS (
                SELECT 1 FROM thread_reply_times p WHERE p.parent=r.parent AND p.tid=r.tid
             ))",
        )?;
        for key in &delivery.delivered {
            if !retained.contains(key)
                && provisional.exists(params![key.draft, key.parent, key.due])?
            {
                retained.insert(key.clone());
            }
        }
        let previous = delivery.delivered.len();
        delivery.delivered.retain(|key| retained.contains(key));
        if due != delivery.due {
            // A posted ID must never stand for newly due work. A retry after
            // interruption can recognize the same ID already held by the OS.
            if !due.is_subset(&delivery.due) {
                delivery.id = random_id();
            }
            delivery.revision = random_id();
            delivery.due = due;
            self.set(KEY, &delivery)?;
        } else if previous != delivery.delivered.len() {
            self.set(KEY, &delivery)?;
        }
        Ok(Some(delivery))
    }

    pub fn reminder_alert(&self, now: i64) -> Result<Alert> {
        let state = self.current_alert(now)?;
        let mut alert = Alert {
            account_id: self.account.id.clone(),
            enabled: state.is_some(),
            id: None,
            revision: None,
            notify: false,
        };
        if let Some(state) = state.filter(|s| !s.due.is_empty()) {
            alert.notify = !state.due.is_subset(&state.delivered);
            alert.id = Some(state.id);
            alert.revision = Some(state.revision);
        }
        Ok(alert)
    }

    /// Called only after the OS accepts a post. Re-read the reminder rows to
    /// protect against a concurrent sync, dismissal, clock change or opt-out.
    pub fn acknowledge_reminder_alert(&self, id: &str, revision: &str, now: i64) -> Result<()> {
        let mut state = self.current_alert(now)?.ok_or(Error::Conflict)?;
        if state.due.is_empty() || id != state.id || revision != state.revision {
            return Err(Error::Conflict);
        }
        if !state.due.is_subset(&state.delivered) {
            state.delivered.extend(state.due.iter().cloned());
            self.set(KEY, &state)?;
        }
        Ok(())
    }
}
