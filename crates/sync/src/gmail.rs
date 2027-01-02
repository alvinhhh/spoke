#[cfg(test)]
mod arrival_tests;
mod history;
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
use std::time::{Duration, Instant};

const FOLDERS: [(&str, &str); 5] = [
    ("TRASH", "trash"),
    ("SPAM", "spam"),
    ("DRAFT", "drafts"),
    ("INBOX", "inbox"),
    ("SENT", "sent"),
];
/// Enough to list, search and thread a message without its content.
const ENVELOPE: [&str; 13] = [
    "Auto-Submitted",
    "X-Mailer",
    "User-Agent",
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
    if next.is_some_and(|token| token.chars().any(char::is_control) || Some(token) == current) {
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

fn decoded_body(item: &Value) -> Option<Message> {
    source(item).and_then(|raw| parse_mime(&raw).ok())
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
    Ok(Message {
        sent_with: mime::listed_sending_app(array(&message["payload"], "headers")?),
        ..parse_mime(head.as_bytes()).unwrap_or_default()
    })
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

/// Keep sync reads short enough for the next message to get a turn.
/// Opening a specific message still uses the normal client timeout.
struct ReadWindow {
    end: Option<Instant>,
    slots: Option<u32>,
}

impl ReadWindow {
    fn new(wake: Option<Instant>, mode: ContentRetry, count: usize, now: Instant) -> Self {
        // A full page of timeouts forces a reconnect for the final
        // profile check. Reserve time for that even on a long list.
        let short_batch =
            count <= 2 && matches!(mode, ContentRetry::Headers | ContentRetry::DeferPage);
        if (mode == ContentRetry::DeferPage || short_batch)
            && let Some(end) = wake
        {
            let reserve = (end.saturating_duration_since(now) / 3).min(Duration::from_secs(4));
            let mut end = end - reserve;
            if short_batch {
                // Two slow history IDs should leave time for the listing,
                // even when both their body and header reads time out.
                end = end.min(now + Duration::from_secs(4) * count as u32);
            }
            return Self {
                end: Some(end),
                slots: Some(count as u32),
            };
        }
        Self {
            end: wake,
            slots: None,
        }
    }

    fn next(&mut self, now: Instant) -> (Option<Instant>, Option<Instant>) {
        let Some(end) = self.end else {
            return (
                Some(now + IMPORT_BODY),
                Some(now + IMPORT_BODY + Duration::from_secs(4)),
            );
        };
        let mut left = end.saturating_duration_since(now);
        let mut headers = None;
        if let Some(slots) = &mut self.slots {
            // Reclaim time left over from earlier reads on the same page.
            left /= *slots;
            *slots -= 1;
            headers = Some(now + left);
        }
        let reserve = if headers.is_some() {
            (left / 3).min(Duration::from_secs(2))
        } else {
            left / 2
        };
        (Some(now + left - reserve), headers)
    }
}

pub(super) const IMPORT_BODY: Duration = Duration::from_secs(12);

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
        self.gmail_summary_until(kind, id, format, None)
    }

    fn gmail_summary_until(
        &self,
        kind: &str,
        id: &str,
        format: &str,
        deadline: Option<Instant>,
    ) -> Result<Value> {
        let mut req = self
            .request(Method::GET, &[kind, id])?
            .query("format", format);
        req.content_deadline = deadline;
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
        self.gmail_body(id, self.transport.read_content(self.raw_request(id)?))
    }

    pub(super) fn gmail_recheck(&self, id: &str) -> Result<Message> {
        self.gmail_recheck_until(id, self.transport.background_deadline())
    }

    pub(super) fn gmail_recheck_until(
        &self,
        id: &str,
        deadline: Option<Instant>,
    ) -> Result<Message> {
        let mut raw = self.raw_request(id)?;
        // An optional import repair has just two seconds. After the import
        // allow a longer transfer and a full reconnect for the envelope.
        raw.content_deadline = deadline.map(|end| {
            let left = end.saturating_duration_since(Instant::now());
            let reserve = if left <= Duration::from_secs(2) {
                Duration::from_millis(500)
            } else {
                (left / 3).min(Duration::from_secs(2))
            };
            end - reserve
        });
        let item = match self.transport.read_content(raw) {
            Ok(Some(reply)) => serde_json::from_slice::<Value>(&reply).ok(),
            Ok(None)
            | Err(
                Error::Server
                | Error::Offline
                | Error::Forbidden
                | Error::Protocol
                | Error::Invalid
                | Error::TooLarge,
            ) => None,
            Err(e) => return Err(e),
        };
        if let Some(item) = item
            && let Ok(actual) = required(&item, "id")
        {
            if actual != id {
                return Err(Error::Protocol);
            }
            if let Some(message) = decoded_body(&item) {
                match self.gmail_state(message, &item) {
                    Err(Error::Protocol) => {}
                    result => return result,
                }
            }
        }
        // A truncated reply can still have readable metadata. The reservation
        // covers only one fallback, even if that response is also damaged.
        match self.gmail_recheck_headers_until(id, deadline) {
            // The body was attempted. Rotate this ID behind other due
            // repairs if its fallback ran out of time after the transfer.
            Err(Error::WindowClosed) if deadline.is_some() => Err(Error::Offline),
            result => result,
        }
    }

    pub(super) fn gmail_recheck_headers_until(
        &self,
        id: &str,
        deadline: Option<Instant>,
    ) -> Result<Message> {
        let summary = self.gmail_summary_until("messages", id, "metadata", deadline);
        self.gmail_body_with_summary(id, Ok(None), Some(summary), None)
    }

    fn raw_request(&self, id: &str) -> Result<Request> {
        Ok(self
            .request(Method::GET, &["messages", id])?
            .query("format", "raw"))
    }

    fn imported_body(
        &self,
        id: &str,
        body: Result<Option<Vec<u8>>>,
        summary: Option<Result<Value>>,
    ) -> Result<Message> {
        // Never let the metadata fallback take a second full transfer window.
        self.gmail_body_with_summary(
            id,
            body,
            summary,
            Some(Instant::now() + Duration::from_secs(4)),
        )
    }

    fn gmail_body(&self, id: &str, result: Result<Option<Vec<u8>>>) -> Result<Message> {
        self.gmail_body_with_summary(id, self.usable_body(result), None, None)
    }

    fn gmail_body_with_summary(
        &self,
        id: &str,
        result: Result<Option<Vec<u8>>>,
        summary: Option<Result<Value>>,
        deadline: Option<Instant>,
    ) -> Result<Message> {
        let mut loaded = None;
        if let Some(reply) = result? {
            let item: Value = serde_json::from_slice(&reply).map_err(|_| Error::Protocol)?;
            if required(&item, "id")? != id {
                return Err(Error::Protocol);
            }
            // The reply is sound, so mail that cannot be read now never will be.
            loaded = decoded_body(&item).map(|m| (m, item));
        }
        if let Some((m, item)) = loaded {
            if let Some(Ok(probe)) = &summary
                && let Ok(revision) = required(probe, "historyId").and_then(history_number)
                && history_number(required(&item, "historyId")?)? < revision
            {
                return Err(Error::Protocol);
            }
            return self.gmail_state(m, &item);
        }
        // A probe and a raw GET have already used this item's reservation.
        let item = summary
            .unwrap_or_else(|| self.gmail_summary_until("messages", id, "metadata", deadline))?;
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

    fn gmail_load(
        &self,
        page: &mut Page,
        ids: Vec<&str>,
        sync: Option<ContentRetry>,
    ) -> Result<()> {
        let mut seen = HashSet::new();
        let mut ids = ids;
        ids.retain(|id| seen.insert(*id));
        let Some(mode) = sync.filter(|_| self.window.is_none()) else {
            return self.load_ids(page, &ids, |id| self.gmail_message(id));
        };
        if mode.allows_headers() {
            let mut retry = coverage::ImportRetry::new(mode);
            let wake = self.transport.background_deadline();
            let mut window = ReadWindow::new(wake, mode, ids.len(), Instant::now());
            let prepare = |id: &str| {
                let mut raw = self.raw_request(id)?;
                let (body, headers) = window.next(Instant::now());
                raw.content_deadline = body;
                Ok(Some((raw, headers)))
            };
            self.read_gmail_page(page, &ids, mode, prepare, |id, headers, body| {
                retry.message(id, body, |body| {
                    self.gmail_body_with_summary(id, mode.usable_body(body), None, headers)
                })
            })?;
            return retry.finish(page, ids.len(), self);
        }
        self.read_gmail_page(
            page,
            &ids,
            mode,
            |id| Ok(Some((self.raw_request(id)?, ()))),
            |id, (), body| self.imported_body(id, body, None).map(Some),
        )
    }

    // An interrupted page must count toward the next retry tier if it
    // started reading messages. Otherwise it can consume every wake.
    fn gmail_read_result(&self, result: Result<()>, attempted: bool) -> Result<()> {
        if matches!(result, Err(Error::WindowClosed))
            && attempted
            && self.transport.background_deadline().is_some()
        {
            return Err(Error::Offline);
        }
        result
    }

    fn read_gmail_page<C>(
        &self,
        page: &mut Page,
        ids: &[&str],
        mode: ContentRetry,
        mut prepare: impl FnMut(&str) -> Result<Option<(Request, C)>>,
        mut finish: impl FnMut(&str, C, Result<Option<Vec<u8>>>) -> Result<Option<Message>>,
    ) -> Result<()> {
        let mut attempted = false;
        let mut complete = |id: &str, context, body| {
            attempted |= !matches!(body, Err(Error::WindowClosed));
            finish(id, context, body)
        };
        let loaded = if matches!(mode, ContentRetry::Strict | ContentRetry::Arrivals)
            && self.can_pair_reads(ids.len())
        {
            self.download_page(page, ids, prepare, complete)
        } else {
            self.load_page_ids(page, ids, |id, _| {
                let Some((request, context)) = prepare(id)? else {
                    return Ok(None);
                };
                let body = if mode == ContentRetry::Strict {
                    self.read_page_body(request)
                } else {
                    self.transport.read_content(request)
                };
                complete(id, context, body)
            })
        };
        self.gmail_read_result(loaded, attempted)
    }

    pub(super) fn gmail_list(
        &self,
        query: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<Page> {
        self.gmail_list_with_cache(query, next, limit, None)
    }

    /// Recheck only complete messages covered by a lost listing or history token.
    pub fn gmail_backfill_cached(
        &self,
        next: Option<&str>,
        limit: u16,
        rechecks: Rechecks<'_>,
    ) -> Result<Page> {
        if self.account.provider != Provider::Gmail || self.window.is_some() {
            return Err(Error::Unsupported);
        }
        self.gmail_list_with_cache(None, next, limit.clamp(1, 100), Some(rechecks))
    }

    fn gmail_list_with_cache(
        &self,
        query: Option<&str>,
        next: Option<&str>,
        limit: u16,
        rechecks: Option<Rechecks<'_>>,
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
        let mut ids = array(&v, "messages")?
            .iter()
            .map(|m| required(m, "id"))
            .collect::<Result<Vec<_>>>()?;
        if let Some(rechecks) = rechecks {
            if ids.len() > usize::from(limit) {
                return Err(Error::Protocol);
            }
            // Repeated failures use the existing raw-first, deferrable import.
            if !self.retry.allows_headers() {
                let cached = rechecks(&ids);
                if !cached.is_empty() {
                    let mut seen = HashSet::new();
                    ids.retain(|id| seen.insert(*id));
                    self.gmail_relist(&mut page, &ids, &cached)?;
                    return Ok(page);
                }
            }
        }
        self.gmail_load(&mut page, ids, query.is_none().then_some(self.retry))?;
        Ok(page)
    }

    fn gmail_revision(&self, item: &Value) -> Result<CachedRevision> {
        // Start with no MIME date. Only Gmail's internalDate can verify it.
        let mut state = self.gmail_state(Message::default(), item)?;
        history_number(&state.revision)?;
        if state.at <= 0 || state.labels.iter().any(|label| label == "DRAFT") {
            return Err(Error::Protocol);
        }
        state.labels.sort_unstable();
        Ok(CachedRevision {
            account_id: state.account_id,
            id: state.id,
            thread_id: state.thread_id,
            revision: state.revision,
            at: state.at,
            folder: state.folder,
            unread: state.unread,
            starred: state.starred,
            labels: state.labels,
        })
    }

    fn gmail_relist(
        &self,
        page: &mut Page,
        ids: &[&str],
        cached: &HashMap<String, CachedRevision>,
    ) -> Result<()> {
        let mut verified = Vec::new();
        let mut probed = false;
        let prepare = |id: &str| {
            let Some(previous) = cached.get(id) else {
                return Ok(Some((self.raw_request(id)?, None)));
            };
            let summary = self.gmail_summary("messages", id, "metadata");
            probed |= !matches!(summary, Err(Error::WindowClosed));
            if let Ok(item) = &summary
                && let Ok(revision) = self.gmail_revision(item)
                && &revision == previous
            {
                verified.push(revision);
                return Ok(None);
            }
            // A malformed reply still allows a raw read. A refusal, deletion
            // or provider pause must reach the normal page handler.
            if let Err(e) = &summary
                && *e != Error::Protocol
            {
                return Err(*e);
            }
            Ok(Some((self.raw_request(id)?, Some(summary))))
        };
        let loaded = self.read_gmail_page(
            page,
            ids,
            ContentRetry::Strict,
            prepare,
            |id, summary, body| self.imported_body(id, body, summary).map(Some),
        );
        // A page of unchanged mail can spend the entire wake verifying
        // revisions without needing a single body.
        self.gmail_read_result(loaded, probed)?;
        page.revalidated = verified;
        // Removals and placeholders already include a metadata read.
        page.gmail_extra_metadata = page
            .messages
            .iter()
            .filter(|m| cached.contains_key(&m.id) && !body_unavailable(m))
            .count();
        Ok(())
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
        let mut unidentified = false;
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
                    // A recent draft can disappear before we know its Message-ID.
                    // Keep looking for our draft, but don't infer it was absent.
                    Err(Error::NotFound) if query.is_none() => {
                        unidentified = true;
                        continue;
                    }
                    other => other?,
                };
                if identified(&draft["message"], id)? {
                    found.push(gmail_draft(&draft)?);
                }
            }
        }
        if unidentified && found.is_empty() {
            return Err(Error::NotFound);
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
