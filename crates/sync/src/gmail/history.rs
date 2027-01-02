use super::*;

// A single history record can name thousands of messages. Gmail's maxResults
// limits records, not messages. Save the unfinished part with the encrypted
// page cursor so a restart never has to download all those bodies again.
// A control character is forbidden in provider tokens.
const LOCAL: &str = "\u{1}gmail:";

#[derive(Serialize, Deserialize)]
struct Pending {
    start: u64,
    checkpoint: String,
    next: Option<String>,
    changes: Vec<Change>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    slow: bool,
}

#[derive(Serialize, Deserialize)]
struct Change {
    id: String,
    revision: u64,
    #[serde(default)]
    added: bool,
    labels: Vec<(String, bool)>,
}

impl<T: Transport> Client<T> {
    /// Return the IDs Gmail reported as newly added alongside this page.
    /// An uncached message fetched for a label change is not a delivery.
    pub fn gmail_history(
        &self,
        cursor: &str,
        next: Option<&str>,
        limit: u16,
    ) -> Result<(Page, HashSet<String>)> {
        if self.account.provider != Provider::Gmail {
            return Err(Error::AccountMismatch);
        }
        let limit = limit.clamp(1, 100);
        let start = history_number(cursor).map_err(|_| Error::Expired)?;
        if let Some(local) = next.and_then(|n| n.strip_prefix(LOCAL)) {
            let pending: Pending = serde_json::from_str(local).map_err(|_| Error::Expired)?;
            if pending.start != start
                || pending.changes.is_empty()
                || pending
                    .next
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.contains(char::is_control))
                || !history_number(&pending.checkpoint).is_ok_and(|end| end >= start)
            {
                return Err(Error::Expired);
            }
            return self.load_history(pending, limit);
        }
        if next.is_some_and(|s| s.is_empty() || s.contains(char::is_control)) {
            return Err(Error::Expired);
        }
        let mut req = self
            .request(Method::GET, &["history"])?
            .query("startHistoryId", cursor)
            .query("maxResults", &limit.to_string());
        if let Some(token) = next {
            req = req.query("pageToken", token);
        }
        let v = self.json(req).map_err(page_error)?;
        let next = gmail_token(&v, next)?;
        let checkpoint = required(&v, "historyId")?;
        let end = history_number(checkpoint)?;
        if end < start {
            return Err(Error::Protocol);
        }
        let mut ids = Vec::new();
        let mut latest = HashMap::<&str, u64>::new();
        let mut added = HashSet::new();
        let mut label_changes = HashMap::<(&str, u64), Vec<(&str, bool)>>::new();
        for entry in array(&v, "history")? {
            // A checkpoint can cover many changes. Without the event's
            // own history ID a stale message can look newer than the cursor.
            let at = history_number(required(entry, "id")?)?;
            if at <= start || at > end {
                return Err(Error::Protocol);
            }
            for change in array(entry, "messagesAdded")? {
                added.insert(required(&change["message"], "id")?);
            }
            for id in history_ids(entry)? {
                let required = latest.entry(id).or_insert_with(|| {
                    ids.push(id);
                    0
                });
                *required = (*required).max(at);
            }
            for (key, added) in [("labelsAdded", true), ("labelsRemoved", false)] {
                for change in array(entry, key)? {
                    let id = required(&change["message"], "id")?;
                    for label in array(change, "labelIds")? {
                        let label = label.as_str().ok_or(Error::Protocol)?;
                        label_changes
                            .entry((id, at))
                            .or_default()
                            .push((label, added));
                    }
                }
            }
        }
        let changes = ids
            .into_iter()
            .map(|id| {
                let revision = latest[id];
                let labels = label_changes
                    .remove(&(id, revision))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, added)| (name.to_owned(), added))
                    .collect();
                Change {
                    id: id.to_owned(),
                    revision,
                    added: added.contains(id),
                    labels,
                }
            })
            .collect();
        let pending = Pending {
            start,
            checkpoint: checkpoint.into(),
            next,
            changes,
            slow: false,
        };
        self.load_history(pending, limit)
    }

    fn load_history(&self, mut pending: Pending, limit: u16) -> Result<(Page, HashSet<String>)> {
        // Reduce only the locally checkpointed batch. Keep the provider's
        // page size and continuation intact. A restart should not spend four
        // more wakes on the remaining IDs of this same slow history record.
        let slow = self.transport.background_deadline().is_some()
            && (pending.slow
                || matches!(self.retry, ContentRetry::Headers | ContentRetry::DeferPage));
        let mode = if slow && self.retry != ContentRetry::DeferPage {
            ContentRetry::Headers
        } else {
            self.retry
        };
        let count = pending
            .changes
            .len()
            .min(usize::from(if slow { limit.min(2) } else { limit }));
        let batch: Vec<_> = pending.changes.drain(..count).collect();
        let mut page = Page::default();
        self.gmail_load(
            &mut page,
            batch.iter().map(|c| c.id.as_str()).collect(),
            Some(mode),
        )?;
        // A more recent read may have superseded this change. A matching
        // revision must include all the label changes at that revision.
        for message in &page.messages {
            let change = batch
                .iter()
                .find(|c| c.id == message.id)
                .ok_or(Error::Protocol)?;
            let revision = history_number(&message.revision)?;
            if revision < change.revision
                || (revision == change.revision
                    && change
                        .labels
                        .iter()
                        .any(|(label, added)| message.labels.contains(label) != *added))
            {
                return Err(Error::Protocol);
            }
        }
        if pending.changes.is_empty() {
            page.next = pending.next;
            page.cursor = page.next.is_none().then_some(pending.checkpoint);
        } else {
            pending.slow =
                slow && (!page.deferred.is_empty() || page.messages.iter().any(body_unavailable));
            let tail = serde_json::to_string(&pending).map_err(|_| Error::Protocol)?;
            page.next = Some(format!("{LOCAL}{tail}"));
        }
        let added = batch
            .into_iter()
            .filter(|c| c.added)
            .map(|c| c.id)
            .collect();
        Ok((page, added))
    }
}
