//! Device-local follow-up alerts. A notification represents a group of due
//! reminders in one mailbox. The OS sees only a random replacement identifier.
use crate::{Error, Mailbox, Result, random_id};
use rusqlite::{Connection, OptionalExtension, params};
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

// The OS may accept a post while Done or Later is still undoable.
#[derive(Deserialize, Serialize)]
struct PendingPost {
    id: String,
    revision: String,
    entry: Entry,
}

// Stored only in this mailbox's encrypted settings. No row means disabled.
#[derive(Default, Deserialize, Serialize)]
struct Delivery {
    id: String,
    revision: String,
    due: BTreeSet<Entry>,
    delivered: BTreeSet<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<PendingPost>,
}

/// Move the existing alert and any in-flight acknowledgment with a verified
/// copy of the same send. This runs in the transaction that moves the reminder.
pub(crate) fn move_receipts(db: &Connection, draft: &str, from: &str, to: &str) -> Result<()> {
    let Some(raw) = db
        .query_row("SELECT v FROM settings WHERE k=?1", [KEY], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let mut state: Delivery = crate::parse(&raw)?;
    let replace = |entry: &mut Entry| {
        if entry.draft == draft && entry.parent == from {
            to.clone_into(&mut entry.parent);
        }
    };
    for set in [&mut state.due, &mut state.delivered] {
        *set = std::mem::take(set)
            .into_iter()
            .map(|mut entry| {
                replace(&mut entry);
                entry
            })
            .collect();
    }
    for pending in &mut state.pending {
        replace(&mut pending.entry);
    }
    crate::put_setting(db, KEY, &crate::json(&state)?)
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
            // Retain the delivered identity while Undo could restore the old
            // date. Only the currently visible date can produce a new banner.
            "SELECT r.draft,r.parent,r.due,t.newest IS NOT NULL,0
             FROM active_follow_ups r LEFT JOIN threads t ON t.tid=r.tid
             UNION ALL
             SELECT draft,parent,old_due,0,1 FROM follow_up_edits WHERE until_at>?1",
        )?;
        let entries = query.query_map([now], |r| {
            Ok((
                Entry {
                    draft: r.get(0)?,
                    parent: r.get(1)?,
                    due: r.get(2)?,
                },
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?;
        let mut retained = BTreeSet::new();
        let mut due = BTreeSet::new();
        let mut undoable = BTreeSet::new();
        for entry in entries {
            let (key, visible, edited) = entry?;
            if visible && key.due <= now {
                due.insert(key.clone());
            }
            if edited {
                undoable.insert(key.clone());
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
        let pending = delivery.pending.len();
        delivery
            .pending
            .retain(|post| undoable.contains(&post.entry) && !due.contains(&post.entry));
        if due != delivery.due {
            // Only save entries leaving the group, once per live edit. Never
            // carry the rest of a stale notification into a new group.
            for key in delivery.due.intersection(&undoable) {
                if !due.contains(key) && !delivery.delivered.contains(key) {
                    delivery.pending.push(PendingPost {
                        id: delivery.id.clone(),
                        revision: delivery.revision.clone(),
                        entry: key.clone(),
                    });
                }
            }
            // A posted ID must never stand for newly due work. A retry after
            // interruption can recognize the same ID already held by the OS.
            if !due.is_subset(&delivery.due) {
                delivery.id = random_id();
            }
            delivery.revision = random_id();
            delivery.due = due;
            self.set(KEY, &delivery)?;
        } else if previous != delivery.delivered.len() || pending != delivery.pending.len() {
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
            // The client must withdraw this banner even when its delivery
            // counts for an old date that Undo can still restore.
            let pending = state.pending.len();
            state.pending.retain(|post| {
                let matches = post.id == id && post.revision == revision;
                if matches {
                    state.delivered.insert(post.entry.clone());
                }
                !matches
            });
            if pending != state.pending.len() {
                self.set(KEY, &state)?;
            }
            return Err(Error::Conflict);
        }
        if !state.due.is_subset(&state.delivered) {
            state.delivered.extend(state.due.iter().cloned());
            self.set(KEY, &state)?;
        }
        Ok(())
    }
}
