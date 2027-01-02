//! A second can span more than one sync page. Keep evidence of live Inbox
//! insertions only for this engine session, without changing message identity
//! or making the list wait for the mailbox writer.
use spoke_store::{InboxDelivery, Row};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

struct Arrival {
    account: String,
    message: InboxDelivery,
    // Preserve the first observation even if Gmail confirms it later.
    version: u64,
    confirmed: Option<u64>,
}

const RECENT: usize = 512;

#[derive(Default)]
struct Recent {
    events: VecDeque<Arrival>,
    removed: VecDeque<(String, String)>,
}

impl Recent {
    fn was_removed(&self, account: &str, id: &str) -> bool {
        self.removed
            .iter()
            .any(|(owner, removed)| owner == account && removed == id)
    }

    fn insert(
        &mut self,
        account: &str,
        version: u64,
        message: InboxDelivery,
        confirmed: Option<u64>,
    ) {
        if self.events.len() == RECENT {
            self.events.pop_front();
        }
        self.events.push_back(Arrival {
            account: account.into(),
            message,
            version,
            confirmed,
        });
    }
}

#[derive(Clone, Default)]
pub(crate) struct Arrivals(Arc<Mutex<Recent>>);

impl Arrivals {
    pub(crate) fn record(
        &self,
        account: &str,
        version: u64,
        entries: Vec<InboxDelivery>,
        removed: &[String],
    ) {
        if entries.is_empty() && removed.is_empty() {
            return;
        }
        let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Outlook can restore a message with its original immutable ID
        // after the folder sync has removed it from the local cache.
        for id in removed {
            if recent.removed.len() == RECENT {
                recent.removed.pop_front();
            }
            recent.removed.push_back((account.into(), id.clone()));
        }
        for entry in entries {
            if !recent.was_removed(account, &entry.id) {
                recent.insert(account, version, entry, Some(version));
            }
        }
    }

    // Search can retrieve a message that history already identified as new.
    // A search hit by itself still cannot distinguish mail from a label change.
    pub(crate) fn await_history(&self, account: &str, version: u64, entries: Vec<InboxDelivery>) {
        if entries.is_empty() {
            return;
        }
        let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for entry in entries {
            if !recent.was_removed(account, &entry.id) {
                let confirmed = entry.confirmed_by_history.then_some(version);
                recent.insert(account, version, entry, confirmed);
            }
        }
    }

    pub(crate) fn confirm_history(
        &self,
        account: &str,
        version: u64,
        page: &spoke_model::Page,
        qualifies: &dyn Fn(&spoke_model::Message) -> bool,
    ) {
        for message in &page.messages {
            if message.folder == "inbox" && qualifies(message) {
                let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(hit) = recent
                    .events
                    .iter_mut()
                    .rev()
                    .find(|hit| hit.account == account && hit.message.id == message.id)
                    && hit.confirmed.is_none()
                    && hit.message.thread_id == message.thread_id
                    && hit.message.at == message.at
                {
                    hit.confirmed = Some(version);
                }
            }
        }
    }

    // A search may already have the Inbox copy when history reports the
    // addition but its own GET fails. Publish that change just once, keeping
    // the original search version so readers can compare it to their baseline.
    pub(crate) fn confirm_cached(
        &self,
        account: &str,
        version: u64,
        ids: &HashSet<String>,
        touched: &mut Vec<String>,
    ) {
        let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            if let Some(hit) = recent
                .events
                .iter_mut()
                .rev()
                .find(|hit| hit.account == account && hit.message.id == *id)
                && hit.confirmed.is_none()
            {
                hit.confirmed = Some(version);
                touched.push(hit.message.thread_id.clone());
            }
        }
        touched.sort_unstable();
        touched.dedup();
    }

    pub(crate) fn forget(&self, account: &str) {
        let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        recent.events.retain(|event| event.account != account);
        recent.removed.retain(|(owner, _)| owner != account);
    }

    pub(crate) fn mark(&self, rows: &mut [Row], version: u64) {
        let recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let events = &recent.events;
        if events.is_empty() || rows.is_empty() {
            return;
        }
        // The preview may belong to a different message in the same
        // conversation. A delivery only breaks a tie at its own timestamp.
        let mut messages = HashMap::with_capacity(events.len());
        let mut latest = HashMap::with_capacity(events.len());
        let mut candidates = HashMap::new();
        for event in events.iter().take_while(|e| e.version <= version) {
            let account = event.account.as_str();
            let key = (account, event.message.thread_id.as_str(), event.message.at);
            if event.confirmed.is_some_and(|v| v <= version) {
                messages.insert(key, event.version);
                latest.insert((account, event.message.at), event.version);
            } else {
                candidates.insert(key, event.version);
            }
        }
        for row in rows.iter_mut().filter(|row| row.folder == "inbox") {
            let account = row.account_id.as_str();
            let key = (account, row.thread_id.as_str(), row.at);
            row.inbox_arrival = messages.get(&key).copied();
            row.inbox_candidate = candidates.get(&key).copied();
            // Another thread at this second may be on a later page. Record
            // what was known at the read, never as evidence for this row.
            row.inbox_through = latest
                .get(&(account, row.at))
                .copied()
                .filter(|&version| version > row.inbox_arrival.unwrap_or(0));
        }
    }
}
