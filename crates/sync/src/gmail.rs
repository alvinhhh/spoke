#[cfg(test)]
mod history_tests;
mod sendas;
mod sent;
use super::*;
use crate::{coverage::placeholder, transport::gone};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::json;
use std::collections::HashSet;

const FOLDERS: [(&str, &str); 5] = [
    ("TRASH", "trash"),
    ("SPAM", "spam"),
    ("DRAFT", "drafts"),
    ("INBOX", "inbox"),
    ("SENT", "sent"),
];
/// Enough to list, search and thread a message without its content.
const ENVELOPE: [&str; 11] = [
    "Auto-Submitted",
    "From",
    "To",
    "Cc",
    "Bcc",
    "Reply-To",
    "Subject",
    "Date",
    "Message-ID",
    "In-Reply-To",
    "References",
];
/// Gmail can replace a supplied Message-ID and keep the original separately.
const IDENTIFIERS: [&str; 2] = ["Message-ID", "X-Google-Original-Message-ID"];

fn gmail_raw(raw: Vec<u8>, draft: &Draft, parent: Option<&Message>) -> Result<Value> {
    let mut data = json!({"raw":URL_SAFE_NO_PAD.encode(raw)});
    if let Some(thread) = parent.map(|p| &p.thread_id).or(draft.thread_id.as_ref()) {
        if thread.is_empty()
            || !thread
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid);
        }
        data["threadId"] = json!(thread);
    }
    Ok(data)
}

fn array<'a>(v: &'a Value, key: &str) -> Result<&'a [Value]> {
    match v.as_object().ok_or(Error::Protocol)?.get(key) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        _ => Err(Error::Protocol),
    }
}

fn history_number(id: &str) -> Result<u64> {
    id.parse().ok().filter(|n| *n > 0).ok_or(Error::Protocol)
}

fn history_ids(entry: &Value) -> Result<Vec<&str>> {
    let mut ids = vec![];
    for msg in array(entry, "messages")? {
        ids.push(required(msg, "id")?);
    }
    for k in [
        "messagesAdded",
        "messagesDeleted",
        "labelsAdded",
        "labelsRemoved",
    ] {
        for item in array(entry, k)? {
            ids.push(required(&item["message"], "id")?);
        }
    }
    if ids.is_empty() {
        return Err(Error::Protocol);
    }
    Ok(ids)
}

fn gmail_token(v: &Value, current: Option<&str>) -> Result<Option<String>> {
    let next = v
        .get("nextPageToken")
        .map(|_| required(v, "nextPageToken"))
        .transpose()?;
    // A page that leads to itself would never end.
    if next.is_some() && next == current {
        return Err(Error::Protocol);
    }
    Ok(next.map(str::to_owned))
}

/// Gmail omits the list for archived mail that has no labels at all.
fn labels(message: &Value) -> Result<Vec<String>> {
    message.get("labelIds").map_or(Ok(vec![]), strings)
}

fn labelled(message: &Value, label: &str) -> Result<bool> {
    Ok(labels(message)?.iter().any(|l| l == label))
}

fn source(message: &Value) -> Option<Vec<u8>> {
    let encoded = message["raw"].as_str()?;
    let engine = if encoded.ends_with('=') {
        URL_SAFE
    } else {
        URL_SAFE_NO_PAD
    };
    engine.decode(encoded).ok()
}

fn headers<'a>(message: &'a Value, name: &str) -> Result<Vec<&'a str>> {
    Ok(array(&message["payload"], "headers")?
        .iter()
        .filter(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .filter_map(|h| h["value"].as_str())
        .collect())
}

/// Rebuilds a header, so that a placeholder is read like any other message.
fn envelope(message: &Value) -> Result<Message> {
    let mut head = String::new();
    for name in ENVELOPE {
        for value in headers(message, name)? {
            // A line break in a value must not start another field.
            let value = value.replace(char::is_control, " ");
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    Ok(parse_mime(head.as_bytes()).unwrap_or_default())
}

fn identified(message: &Value, id: &str) -> Result<bool> {
    for name in IDENTIFIERS {
        // Repeated IDs are ambiguous evidence.
        if let [value] = headers(message, name)?[..]
            && mime::message_id(value.trim()) == Ok(id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn gmail_draft(v: &Value) -> Result<RemoteDraft> {
    if labelled(&v["message"], "SENT")? {
        return Err(Error::Conflict);
    }
    Ok(RemoteDraft {
        id: required(v, "id")?.into(),
        revision: required(&v["message"], "id")?.into(),
    })
}

fn page_error(e: Error) -> Error {
    match e {
        Error::NotFound | Error::Invalid => Error::Expired,
        other => other,
    }
}

impl<T: Transport> Client<T> {
    pub(super) fn gmail_folders(&self) -> Result<Vec<Folder>> {
        let v = self.json(self.request(Method::GET, &["labels"])?)?;
        let mut out = vec![Folder {
            id: "archive".into(),
            name: "Archive".into(),
        }];
        for item in array(&v, "labels")? {
            let id = required(item, "id")?;
            let key = match FOLDERS.iter().find(|(s, _)| *s == id) {
                Some((_, folder)) => folder,
                None if item["type"] == "user" => id,
                _ => continue,
            };
            out.push(Folder {
                id: key.to_string(),
                name: item["name"].as_str().unwrap_or(id).into(),
            });
        }
        Ok(out)
    }

    /// Loads a message or draft in a format that leaves out its content.
    fn gmail_summary(&self, kind: &str, id: &str, format: &str) -> Result<Value> {
        let mut req = self
            .request(Method::GET, &[kind, id])?
            .query("format", format);
        if kind == "messages" && format == "metadata" {
            for name in ENVELOPE.iter().chain(&IDENTIFIERS[1..]) {
                req = req.query("metadataHeaders", name);
            }
        }
        let item = self.json(req).map_err(gone)?;
        if required(&item, "id")? != id {
            return Err(Error::Protocol);
        }
        Ok(item)
    }

    pub(super) fn gmail_message(&self, id: &str) -> Result<Message> {
        let req = self
            .request(Method::GET, &["messages", id])?
            .query("format", "raw");
        let mut loaded = None;
        if let Some(reply) = self.content(req)? {
            let item: Value = serde_json::from_slice(&reply).map_err(|_| Error::Protocol)?;
            if required(&item, "id")? != id {
                return Err(Error::Protocol);
            }
            // The reply is sound, so mail that cannot be read now never will be.
            loaded = source(&item)
                .and_then(|raw| parse_mime(&raw).ok())
                .map(|m| (m, item));
        }
        if let Some((m, item)) = loaded {
            return self.gmail_state(m, &item);
        }
        let item = self.gmail_summary("messages", id, "metadata")?;
        self.gmail_state(envelope(&item)?, &item).map(placeholder)
    }

    /// Sets identity and state, which do not depend on the content.
    fn gmail_state(&self, mut m: Message, item: &Value) -> Result<Message> {
        m.account_id = self.account.id.clone();
        m.id = required(item, "id")?.into();
        m.thread_id = required(item, "threadId")?.into();
        m.revision = required(item, "historyId")?.into();
        if let Some(date) = item.get("internalDate") {
            m.at = date
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or(Error::Protocol)?
                / 1000;
        }
        m.labels = labels(item)?;
        let has = |name: &str| m.labels.iter().any(|s| s == name);
        m.folder = FOLDERS
            .iter()
            .find(|(s, _)| has(s))
            .map_or("archive", |(_, name)| *name)
            .into();
        m.unread = has("UNREAD");
        m.starred = has("STARRED");
        Ok(m)
    }

    fn gmail_load(&self, page: &mut Page, ids: Vec<&str>) -> Result<()> {
        let mut seen = HashSet::new();
        let mut ids = ids;
        ids.retain(|id| seen.insert(*id));
        self.load_ids(page, &ids, |id| self.gmail_message(id))
    }

    pub(super) fn gmail_list(
        &self,
        query: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<Page> {
        // Snapshot before the first list. Carry this exact anchor across pagination,
        // so changes during a long initial sync are replayed by history.list.
        let (cursor, token) = match (query, next) {
            (None, None) => {
                let profile = self.json(self.request(Method::GET, &["profile"])?)?;
                (Some(required(&profile, "historyId")?.to_string()), None)
            }
            (None, Some(s)) => {
                let (anchor, token): (String, String) =
                    serde_json::from_str(s).map_err(|_| Error::Expired)?;
                (Some(anchor), Some(token))
            }
            (Some(_), n) => (None, n.map(str::to_owned)),
        };
        let mut req = self
            .request(Method::GET, &["messages"])?
            .query("includeSpamTrash", "true")
            .query("maxResults", &limit.to_string());
        if let Some(q) = query {
            req = req.query("q", q);
        }
        if let Some(t) = &token {
            req = req.query("pageToken", t);
        }
        let v = self
            .json(req)
            .map_err(|e| if next.is_some() { page_error(e) } else { e })?;
        let next = gmail_token(&v, token.as_deref())?.map(|s| {
            if let Some(anchor) = &cursor {
                json!([anchor, s]).to_string()
            } else {
                s
            }
        });
        let mut page = Page {
            cursor,
            next,
            ..Default::default()
        };
        self.gmail_load(
            &mut page,
            array(&v, "messages")?
                .iter()
                .map(|m| required(m, "id"))
                .collect::<Result<_>>()?,
        )?;
        Ok(page)
    }

    pub(super) fn gmail_history(
        &self,
        cursor: &str,
        next: Option<&str>,
        limit: u16,
    ) -> Result<Page> {
        let start = history_number(cursor).map_err(|_| Error::Expired)?;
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
        let mut label_changes = HashMap::<(&str, u64), Vec<(&str, bool)>>::new();
        for entry in array(&v, "history")? {
            // A checkpoint can cover many changes. Without the event's
            // own history ID a stale message can look newer than the cursor.
            let at = history_number(required(entry, "id")?)?;
            if at <= start || at > end {
                return Err(Error::Protocol);
            }
            for id in history_ids(entry)? {
                let required = latest.entry(id).or_default();
                *required = (*required).max(at);
                ids.push(id);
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
        let mut page = Page {
            cursor: next.is_none().then(|| checkpoint.into()),
            next,
            ..Default::default()
        };
        self.gmail_load(&mut page, ids)?;
        // An older read would permanently skip the change on the next poll.
        // Newer reads are fine, including changes made after this page.
        for message in &page.messages {
            let id = message.id.as_str();
            let revision = history_number(&message.revision)?;
            if revision < latest[id] {
                return Err(Error::Protocol);
            }
            // A matching revision must reflect its explicit label changes.
            // A later revision may already have undone them.
            if let Some(changes) = label_changes.get(&(id, revision)) {
                for &(label, added) in changes {
                    if message.labels.iter().any(|l| l == label) != added {
                        return Err(Error::Protocol);
                    }
                }
            }
        }
        Ok(page)
    }

    pub(super) fn gmail_mutate(&self, id: &str, op: &Mutation) -> Result<()> {
        let mut add = Vec::new();
        let mut remove = Vec::new();
        let mut set = |label: &str, on: bool| {
            if on { &mut add } else { &mut remove }.push(label.to_string());
        };
        match op {
            Mutation::Archive => set("INBOX", false),
            Mutation::Trash => set("TRASH", true),
            Mutation::Read { value } => set("UNREAD", !*value),
            Mutation::Star { value } => set("STARRED", *value),
            Mutation::Label { label, value } => {
                if !valid_label(label) {
                    return Err(Error::Invalid);
                }
                set(label, *value);
            }
            Mutation::Move { folder } => {
                let key = folder.as_str();
                match key {
                    "drafts" => return Err(Error::Unsupported),
                    // SENT cannot be assigned, but sent mail returns there from Trash.
                    "sent" => {
                        let current = self.gmail_summary("messages", id, "minimal")?;
                        if !labelled(&current, "SENT")? {
                            return Err(Error::Unsupported);
                        }
                    }
                    "archive" | "inbox" | "trash" | "spam" => {}
                    custom if valid_label(custom) => set(custom, true),
                    _ => return Err(Error::Invalid),
                }
                for (label, name) in [("TRASH", "trash"), ("SPAM", "spam"), ("INBOX", "inbox")] {
                    set(label, key == name);
                }
            }
        }
        self.bytes(
            self.request(Method::POST, &["messages", id, "modify"])?
                .json(json!({"addLabelIds":add,"removeLabelIds":remove})),
        )?;
        Ok(())
    }

    /// Reads a draft's current revision. Trashed drafts are gone for the user.
    fn gmail_current(&self, id: &str) -> Result<RemoteDraft> {
        let draft = self.gmail_summary("drafts", id, "minimal")?;
        if labelled(&draft["message"], "TRASH")? {
            return Err(Error::NotFound);
        }
        gmail_draft(&draft)
    }

    pub(super) fn gmail_refresh(&self, id: &str) -> Result<Option<RemoteDraft>> {
        match self.gmail_current(id) {
            Err(Error::NotFound) => Ok(None),
            other => other.map(Some),
        }
    }

    fn gmail_check(&self, prev: &RemoteDraft) -> Result<()> {
        if &self.gmail_current(&prev.id)? != prev {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Gmail has no conditional writes. An edit made elsewhere between the check
    /// and the replacement is overwritten.
    pub(super) fn gmail_save(
        &self,
        draft: &Draft,
        parent: Option<&Message>,
        raw: Vec<u8>,
        previous: Option<&RemoteDraft>,
    ) -> Result<RemoteDraft> {
        let body = json!({"message":gmail_raw(raw,draft,parent)?});
        let reply = if let Some(prev) = previous {
            self.gmail_check(prev).map_err(vanished)?;
            let req = self.request(Method::PUT, &["drafts", &prev.id])?;
            self.submit(req.json(body)).map_err(vanished)?
        } else {
            let req = self.request(Method::POST, &["drafts"])?;
            self.submit(req.json(body)).map_err(undecided)?
        };
        Ok(written(&reply, previous, gmail_draft)?.0)
    }

    pub(super) fn gmail_delete(&self, prev: &RemoteDraft) -> Result<()> {
        self.gmail_check(prev)?;
        self.submit(self.request(Method::DELETE, &["drafts", &prev.id])?)?;
        Ok(())
    }

    pub(super) fn gmail_get(
        &self,
        reference: &RemoteDraft,
        purpose: drafts::Purpose<'_>,
    ) -> Result<Draft> {
        // Revision and content come from the same reply and cannot diverge.
        let req = self
            .request(Method::GET, &["drafts", &reference.id])?
            .query("format", "raw");
        let item = self.json(req).map_err(gone)?;
        let message = &item["message"];
        if labelled(message, "TRASH")? {
            return Err(Error::NotFound);
        }
        if &gmail_draft(&item)? != reference {
            return Err(Error::Conflict);
        }
        let raw = source(message).ok_or(Error::Unsupported)?;
        if let drafts::Purpose::Compare(stamp, sender) = purpose {
            drafts::check_source(&raw, sender, stamp)?;
        }
        let (mut draft, reply) = drafts::from_mime(&raw)?;
        if reply {
            draft.thread_id = Some(required(message, "threadId")?.into());
        }
        Ok(draft)
    }

    pub(super) fn gmail_find(&self, id: &str) -> Result<Vec<RemoteDraft>> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        // The search index lags behind writes, so recent drafts are also compared.
        for query in [Some(format!("rfc822msgid:<{id}>")), None] {
            let mut req = self
                .request(Method::GET, &["drafts"])?
                .query("maxResults", "20");
            if let Some(q) = &query {
                req = req.query("q", q);
            }
            let page = self.json(req)?;
            for hit in array(&page, "drafts")? {
                let key = required(hit, "id")?;
                if !seen.insert(key.to_owned()) {
                    continue;
                }
                let draft = match self.gmail_summary("drafts", key, "metadata") {
                    Err(Error::NotFound) => continue,
                    other => other?,
                };
                if identified(&draft["message"], id)? {
                    found.push(gmail_draft(&draft)?);
                }
            }
        }
        Ok(found)
    }

    pub(super) fn gmail_send_request(
        &self,
        draft: &Draft,
        parent: Option<&Message>,
        raw: Vec<u8>,
    ) -> Result<Request> {
        Ok(self
            .request(Method::POST, &["messages", "send"])?
            .json(gmail_raw(raw, draft, parent)?))
    }
}

fn valid_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        && !matches!(s, "SENT" | "DRAFT" | "TRASH" | "SPAM" | "INBOX")
}
