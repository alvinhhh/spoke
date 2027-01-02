use super::*;
use crate::{
    coverage::{BODY_UNAVAILABLE, placeholder},
    transport::gone,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use url::Url;

#[cfg(test)]
mod tests;

/// Typed Graph predicates. The caller never supplies an OData expression.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct MessageFilter {
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub files: bool,
    pub unread: bool,
    pub starred: bool,
    pub folder: Option<String>,
}

impl MessageFilter {
    fn predicates(&self) -> Result<String> {
        let mut terms = Vec::new();
        for (field, time) in [("ge", self.after), ("lt", self.before)] {
            if let Some(seconds) = time {
                let stamp = OffsetDateTime::from_unix_timestamp(seconds)
                    .map_err(|_| Error::Invalid)?
                    .format(&Rfc3339)
                    .map_err(|_| Error::Invalid)?;
                terms.push(format!("receivedDateTime {field} {stamp}"));
            }
        }
        if self.files {
            terms.push("hasAttachments eq true".to_owned());
        }
        if self.unread {
            terms.push("isRead eq false".to_owned());
        }
        if self.starred {
            terms.push("flag/flagStatus eq 'flagged'".to_owned());
        }
        Ok(terms.join(" and "))
    }
}

const WELL_KNOWN: [(&str, &str); 6] = [
    ("inbox", "inbox"),
    ("archive", "archive"),
    ("trash", "deleteditems"),
    ("sent", "sentitems"),
    ("drafts", "drafts"),
    ("spam", "junkemail"),
];
const FIELDS: &str = "id,conversationId,parentFolderId,internetMessageId,receivedDateTime,isRead,flag,categories,changeKey,bccRecipients";
/// Delta items can be partial. Without all of these an item is loaded by its ID.
const STATE: [&str; 7] = [
    "conversationId",
    "parentFolderId",
    "isRead",
    "flag",
    "categories",
    "changeKey",
    "bccRecipients",
];
/// Search includes these with state so skipped bodies need no extra request.
const ENVELOPE: &str =
    "subject,from,sender,toRecipients,ccRecipients,replyTo,internetMessageHeaders";
const DRAFT: &str = "id,isDraft,changeKey,parentFolderId";
const DRAFT_CONTENT: &str = "id,isDraft,changeKey,parentFolderId,conversationId,from,sender,replyTo,subject,body,toRecipients,ccRecipients,bccRecipients";
/// Mail emptied from Deleted Items stays readable by ID in this hidden folder.
const RECOVERABLE: &str = "recoverableitemsdeletions";
/// Message searches end here without telling that there are more matches.
/// https://learn.microsoft.com/en-us/graph/search-query-parameter
const SEARCH_LIMIT: usize = 1000;
/// Retain the first page of IDs as the boundary for the next Inbox check.
const INBOX_HEAD_ROWS: u16 = 32;
const MAX_GRAPH: usize = 4 * 1024 * 1024;

/// A separate, short-lived walk from the front of Inbox to its last known
/// messages. Never substitute this continuation for the older mail import.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct InboxScan {
    #[serde(flatten)]
    current: InboxWindow,
    /// A later group of arrivals can itself take several batches. Keep its
    /// progress separate until the gap in the original check has closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    arrivals: Option<InboxWindow>,
    /// If both walks are paging into the past, remember bodies read at the
    /// front without treating them as proof that the gap below is complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prefetched: Vec<String>,
    rechecked: bool,
}

impl InboxScan {
    /// A fresh poll can look past an unchanged group of equally dated rows.
    /// A saved continuation already carries its own cutoff.
    pub fn check_ties(oldest: Option<i64>) -> Self {
        Self {
            current: InboxWindow {
                oldest,
                check_unchanged: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub fn checked_ties(&self) -> bool {
        self.current.tie_at.is_some()
    }

    pub fn at_front(&self) -> bool {
        self.current.at_front()
    }

    /// Alternate new arrivals with progress on the saved continuation.
    pub fn needs_front(&self, due: bool) -> bool {
        !self.at_front() && !self.rechecked && (due || self.arrivals.is_some())
    }

    /// A saved arrivals walk can itself be resuming a link. Only count
    /// retries against the page that will actually be read.
    pub fn reads_front(&self, due: bool) -> bool {
        self.at_front()
            || (self.needs_front(due)
                && (due || self.arrivals.as_ref().is_some_and(InboxWindow::at_front)))
    }

    pub fn yield_to_gap(&mut self) {
        self.rechecked = !self.at_front();
    }

    pub fn pending(&self) -> bool {
        self.current.pending()
    }

    /// A page of cached mail can end an unanchored check, but only after
    /// we have passed the gap that prompted a replay. Rows with the same
    /// receive time can appear on either side of a page break.
    pub fn advanced_past_replay(&self) -> bool {
        let walk = &self.current;
        !self.rechecked
            && walk.oldest.is_none()
            && walk.next.is_some()
            && walk.read.is_empty()
            && match (walk.replay_before, walk.reached) {
                (Some(edge), Some(at)) => at < edge,
                _ => walk.pages > walk.replay_through,
            }
    }

    pub fn take_arrivals(&mut self) -> Option<Self> {
        self.arrivals.take().map(|current| {
            let mut scan = Self {
                current,
                ..Default::default()
            };
            scan.resume_front(std::mem::take(&mut self.prefetched));
            scan
        })
    }

    fn resume_front(&mut self, read: Vec<String>) {
        if !read.is_empty() {
            self.arrivals = Some(InboxWindow {
                read,
                ..self.current.above()
            });
        }
    }

    pub fn boundary(self) -> (Vec<String>, Option<i64>) {
        (
            self.current.newest,
            self.current.front_oldest.or(self.current.oldest),
        )
    }

    /// Re-list after a lost continuation. Skip committed bodies, but don't
    /// use them as a stopping point: pages below them are still missing.
    pub fn restart(&mut self) {
        let mut read = self.current.committed_front();
        if let Some(mut newer) = self.arrivals.take() {
            read.extend(newer.committed_front());
        }
        read.append(&mut self.prefetched);
        self.current.read = read;
        // New mail can push the same gap several pages deeper during a
        // replay. Keep the oldest point reached even across repeated resets.
        self.current.replay_before = self.current.reached;
        // Scans saved before we counted pages still have their first link.
        let covered = self
            .current
            .pages
            .max(u32::from(self.current.next.is_some()));
        self.current.replay_through = self.current.replay_through.max(covered);
        self.current.pages = 0;
        self.current.next = None;
        self.current.checkpoint = None;
        self.rechecked = false;
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct InboxWindow {
    newest: Vec<String>,
    // Keep the top page separate from the older boundary that this walk
    // still has to reach. A new check can stop here even after a mass archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    front_oldest: Option<i64>,
    oldest: Option<i64>,
    // Temporary limit for the current tied group. The next independent
    // check must still accept older messages restored to a short Inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tie_at: Option<i64>,
    #[serde(skip)]
    check_unchanged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reached: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replay_before: Option<i64>,
    // Fall back to page depth for undated rows and older saved walks.
    #[serde(default)]
    pages: u32,
    #[serde(default)]
    replay_through: u32,
    read: Vec<String>,
    next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint: Option<PageCheckpoint>,
}

/// Cached bodies are an optimization, not a boundary for the listing.
/// Only IDs in the previous window can tell us where to stop.
type InboxCache<'a> = &'a dyn Fn(&[&str]) -> HashSet<String>;

enum GraphRead<'a> {
    Head(InboxPage<'a>),
    Changes(Rechecks<'a>),
    Relist(&'a str, Rechecks<'a>),
}

struct InboxPage<'a> {
    known: &'a [String],
    window: &'a mut InboxWindow,
    cached: InboxCache<'a>,
}

impl InboxWindow {
    fn update_front(&mut self, completed: Self) {
        if !completed.newest.is_empty() {
            self.newest = completed.newest;
            self.front_oldest = completed.front_oldest;
        }
    }

    fn above(&self) -> Self {
        Self {
            oldest: self.front_oldest.or(self.oldest),
            ..Self::default()
        }
    }

    fn at_front(&self) -> bool {
        self.next.is_none()
    }

    fn pending(&self) -> bool {
        !self.at_front() || !self.read.is_empty()
    }

    fn committed_front(&mut self) -> Vec<String> {
        if self.at_front() {
            std::mem::take(&mut self.read)
        } else {
            std::mem::take(&mut self.newest)
        }
    }

    // New arrivals can push the previous page edge past the first page.
    // During a periodic check, cover that earlier boundary as well.
    fn probe_floor(&self, edge: i64) -> i64 {
        if self.check_unchanged {
            self.oldest.map_or(edge, |at| at.min(edge))
        } else {
            edge
        }
    }

    fn select(
        &mut self,
        ids: &mut Vec<&str>,
        listed: &HashMap<&str, Option<&Value>>,
        known: &[String],
        next: Option<&str>,
        limit: usize,
        cached: InboxCache<'_>,
    ) -> Result<()> {
        let previous: HashSet<_> = known.iter().map(String::as_str).collect();
        let date = |id: &str| listed[id].and_then(received_at);
        let width = usize::from(INBOX_HEAD_ROWS);
        let mut overlap = false;
        // Once a tied group is open, only an older row or the end of
        // the listing can close it. This also holds after a link expires.
        if self.tie_at.is_none()
            && let Some(index) = ids.iter().position(|id| previous.contains(id))
        {
            // Graph orders by receive time without a tie breaker. A known
            // row at the page edge can precede an unseen row at the same
            // time. Graph can return fewer or more rows than requested.
            let edge = ids.len().min(width.max(index + 1));
            if (next.is_some() || ids.len() > edge)
                && let Some(at) = date(ids[edge - 1])
                && (self.check_unchanged
                    || (date(ids[index]) == Some(at)
                        && (!self.at_front()
                            || ids[..edge].iter().any(|id| !previous.contains(id)))))
                && at <= OffsetDateTime::now_utc().unix_timestamp()
            {
                self.tie_at = Some(self.probe_floor(at));
            } else {
                overlap = true;
                // Don't download history on every unchanged front check.
                if index < width {
                    ids.truncate(width);
                }
            }
        }
        // A user can file every message from the previous check. In that
        // case, leave rows older than that window to the original import.
        // Ties are still candidates, as are entries without a reliable date.
        if let Some(oldest) = self.oldest.max(self.tie_at) {
            ids.retain(|id| {
                let older = date(id).is_some_and(|at| at < oldest);
                overlap |= older;
                !older
            });
        }
        if self.at_front() {
            self.newest = ids
                .iter()
                .take(usize::from(INBOX_HEAD_ROWS))
                .map(|id| id.to_string())
                .collect();
            // Unknown dates and future timestamps cannot establish a cutoff.
            // Equal timestamps are always eligible, even across page breaks.
            let now = OffsetDateTime::now_utc().unix_timestamp();
            self.front_oldest = self
                .newest
                .iter()
                .try_fold(i64::MAX, |min, id| Some(min.min(date(id)?)))
                .filter(|&at| at <= now);
            // A short page may hold only one recent message after filing
            // everything else. Raising the cutoff to its date would hide
            // older mail moved back to Inbox before the import finishes.
            if self.newest.len() < usize::from(INBOX_HEAD_ROWS) && self.front_oldest.is_some() {
                self.front_oldest = self.oldest;
            }
        }
        // Record the listing edge before filtering committed bodies.
        // Only an unanchored walk needs this extra stop condition.
        if self.oldest.is_none()
            && let Some(at) = ids.last().and_then(|id| date(id))
            && at > 0
            && at <= OffsetDateTime::now_utc().unix_timestamp()
        {
            self.reached = Some(self.reached.map_or(at, |previous| previous.min(at)));
        }
        // Bound the skip list even when the front keeps changing.
        if !self.read.is_empty() {
            let current: HashSet<_> = ids.iter().copied().collect();
            self.read.retain(|id| current.contains(id.as_str()));
        }
        let read: HashSet<_> = self.read.iter().map(String::as_str).collect();
        ids.retain(|id| !previous.contains(id) && !read.contains(id));
        // An established feed drops its listing boundary between rounds.
        // Do not download the entire first page again to find one arrival.
        if (self.tie_at.is_some() || previous.is_empty()) && !ids.is_empty() {
            let stored = cached(ids);
            ids.retain(|id| !stored.contains(*id));
        }
        if ids.len() > limit {
            // Read the same listing again, skipping committed bodies.
            ids.truncate(limit);
            self.read.extend(ids.iter().map(|id| id.to_string()));
        } else {
            self.read.clear();
            // A fresh scan without a prior boundary can still have unseen
            // arrivals on the next page. Only an actual overlap ends the walk.
            let follow = if overlap { None } else { next };
            self.checkpoint =
                PageCheckpoint::advance(self.checkpoint, self.next.as_deref(), follow)?;
            self.next = follow.map(str::to_owned);
            if self.next.is_some() {
                self.pages = self.pages.saturating_add(1);
            }
            // A fast check can stop at a known row on a later page. Until
            // then, a concurrent arrival check must use the actual front,
            // leaving the intervening messages for this walk to read.
            if self.next.is_none()
                && let (Some(previous), Some(front)) = (self.oldest, self.front_oldest)
                && self
                    .tie_at
                    .map_or(next.is_some() && overlap, |at| at > previous)
            {
                self.front_oldest = Some(previous.min(front));
            }
        }
        Ok(())
    }
}

fn same_revision(item: &Value, cached: &CachedRevision) -> bool {
    item["id"] == cached.id
        && !cached.revision.is_empty()
        && item["changeKey"] == cached.revision
        && item["conversationId"] == cached.thread_id
        && received_at(item) == Some(cached.at)
        && item["isRead"].as_bool() == Some(!cached.unread)
        && match item["flag"]["flagStatus"].as_str() {
            Some("flagged") => cached.starred,
            Some("notFlagged" | "complete") => !cached.starred,
            _ => false,
        }
        && item["bccRecipients"].as_array().is_some_and(Vec::is_empty)
        && !cached.labels.iter().any(|label| label == BODY_UNAVAILABLE)
        && categories(item).is_ok_and(|mut labels| {
            labels.sort_unstable();
            labels == cached.labels
        })
}

fn received_at(item: &Value) -> Option<i64> {
    item["receivedDateTime"]
        .as_str()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .map(OffsetDateTime::unix_timestamp)
        // Graph shows an unset date as the year 1.
        .filter(|&at| at > 0)
}

fn collection_fields() -> String {
    format!("{FIELDS},{ENVELOPE}")
}

fn values(v: &Value) -> Result<&[Value]> {
    v["value"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Protocol)
}

// Graph can return mailFolders('id') or mailFolders/id for the same collection.
// Compare only structural segments without case, preserving the case of IDs.
fn continuation(s: &str, expected: &Url) -> Result<Url> {
    checked_link(s, expected, false)
}

fn checked_link(s: &str, expected: &Url, stored_delta: bool) -> Result<Url> {
    if s.len() > 32768
        || s.contains(char::is_control)
        || !s.starts_with("https://graph.microsoft.com/v1.0/me/")
    {
        return Err(Error::Protocol);
    }
    let url = Url::parse(s).map_err(|_| Error::Protocol)?;
    if url.origin() != expected.origin()
        || url.fragment().is_some()
        || url.query().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Protocol);
    }
    fn segments(url: &Url) -> Result<Vec<String>> {
        let mut out = vec![];
        for (index, s) in url.path_segments().ok_or(Error::Protocol)?.enumerate() {
            let s = percent_decode_str(s)
                .decode_utf8()
                .map_err(|_| Error::Protocol)?;
            if index == 2
                && s.to_ascii_lowercase().starts_with("mailfolders('")
                && s.ends_with("')")
            {
                out.push("mailfolders".into());
                out.push(s.get(13..s.len() - 2).ok_or(Error::Protocol)?.to_string());
            } else if index == 3 && out.last().is_some_and(|s| s == "mailfolders") {
                out.push(s.into_owned());
            } else {
                out.push(s.to_ascii_lowercase());
            }
        }
        Ok(out)
    }
    let actual = segments(&url)?;
    let wanted = segments(expected)?;
    if actual != wanted {
        // Only a previously persisted delta may refer to a folder that
        // changed identity. Never follow its link. Start a new listing.
        if stored_delta
            && actual.len() == 6
            && wanted.len() == 6
            && actual[..3] == wanted[..3]
            && actual[2] == "mailfolders"
            && actual[4..] == ["messages", "delta"]
            && actual[4..] == wanted[4..]
            && !actual[3].is_empty()
            && actual[3]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_=".contains(&b))
        {
            return Err(Error::Expired);
        }
        return Err(Error::Protocol);
    }
    Ok(url)
}

fn page_link(v: &Value, key: &str, expected: &Url) -> Result<Option<Url>> {
    v.get(key)
        .map(|_| continuation(required(v, key)?, expected))
        .transpose()
}

fn next_link(v: &Value, current: &Url, expected: &Url) -> Result<Option<Url>> {
    let next = page_link(v, "@odata.nextLink", expected)?;
    // A page that leads to itself would never end.
    if next.as_ref() == Some(current) {
        return Err(Error::Protocol);
    }
    Ok(next)
}

/// Selected properties can be null, but a reply without them is not usable.
fn present<'a>(item: &'a Value, key: &str) -> Result<&'a Value> {
    item.get(key).ok_or(Error::Protocol)
}

fn categories(item: &Value) -> Result<Vec<String>> {
    match present(item, "categories")? {
        Value::Null => Ok(vec![]),
        list => strings(list),
    }
}

fn mailboxes(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["emailAddress"]["address"].as_str())
        .filter(|address| !address.is_empty())
        .map(str::to_owned)
        .collect()
}

fn etag(v: &Value) -> Result<&str> {
    required(v, "@odata.etag")
}

fn graph_draft(v: &Value) -> Result<RemoteDraft> {
    if v["isDraft"] != true {
        return Err(Error::Conflict);
    }
    Ok(RemoteDraft {
        id: required(v, "id")?.into(),
        revision: etag(v)?.into(),
    })
}

/// A sendMail request has its own ID. Finding it in a pending
/// draft is a reason to wait. The original of a recovered draft,
/// on the other hand, can legitimately remain in Drafts.
#[derive(Clone, Copy)]
pub(super) enum Lookup<'a> {
    Draft,
    Observe,
    Submission(&'a str),
    Original(&'a str),
}

fn graph_sent_copy(item: &Value, sender: &str) -> Result<bool> {
    if item["isDraft"] == true {
        return Ok(false);
    }
    // A moved or incoming copy can share the Message-ID. Sender can
    // contradict From but cannot stand in for a missing From.
    let own = |field: &str| {
        item[field]["emailAddress"]["address"]
            .as_str()
            .is_some_and(|address| address.eq_ignore_ascii_case(sender))
    };
    if item["isDraft"] != false
        || required(item, "id").is_err()
        || !own("from")
        || (!item["sender"].is_null() && !own("sender"))
    {
        return Err(Error::Ambiguous);
    }
    Ok(true)
}

fn graph_mime(req: Request, raw: Vec<u8>) -> Result<Request> {
    let encoded = STANDARD.encode(raw);
    if encoded.len() > MAX_GRAPH {
        return Err(Error::TooLarge);
    }
    Ok(req.mime(encoded))
}

fn addresses(s: &str) -> Result<Value> {
    Ok(Value::Array(
        mime::recipients(s)?
            .into_iter()
            .map(|a| json!({"emailAddress":{"address":a}}))
            .collect(),
    ))
}

enum Listing {
    Collection,
    FolderCollection,
    Delta(String),
    DeltaContinuation,
}

enum Hydration {
    Item,
    Collection,
    Delta,
}

impl<T: Transport> Client<T> {
    /// Returns a remembered folder. An empty ID stands for a missing one.
    fn cached_folder(&self, key: &str) -> Result<Option<String>> {
        let ids = self.folder_ids.lock().map_err(|_| Error::Protocol)?;
        Ok(ids.get(key).cloned())
    }

    fn cache_folder(&self, key: &str, id: &str) -> Result<()> {
        let mut ids = self.folder_ids.lock().map_err(|_| Error::Protocol)?;
        ids.insert(key.into(), id.into());
        Ok(())
    }

    fn resolve_folder(&self, key: &str) -> Result<String> {
        let Some((_, name)) = WELL_KNOWN.iter().find(|(k, _)| *k == key) else {
            // Apply the same segment validation even for destinations in JSON.
            self.request(Method::GET, &["mailFolders", key])?;
            return Ok(key.to_string());
        };
        let id = match self.cached_folder(key)? {
            Some(id) => id,
            None => {
                let id = match self.folder_item(name) {
                    Ok(v) => required(&v, "id")?.to_string(),
                    Err(Error::NotFound) => String::new(),
                    Err(e) => return Err(e),
                };
                self.cache_folder(key, &id)?;
                id
            }
        };
        if id.is_empty() {
            Err(Error::NotFound)
        } else {
            Ok(id)
        }
    }

    fn folder_item(&self, id: &str) -> Result<Value> {
        self.json(
            self.request(Method::GET, &["mailFolders", id])?
                .query("$select", "id,parentFolderId"),
        )
        .map_err(gone)
    }

    fn folder_key(&self, id: &str) -> Result<String> {
        // An Archive page already resolved Archive. Don't make every message
        // on that page depend on unrelated folders being reachable as well.
        // Only use a positive match from this client's own folder lookups.
        if !id.is_empty() {
            let ids = self.folder_ids.lock().map_err(|_| Error::Protocol)?;
            if let Some((key, _)) = WELL_KNOWN
                .into_iter()
                .find(|(key, _)| *key != id && ids.get(*key).is_some_and(|known| known == id))
            {
                return Ok(key.into());
            }
        }
        for (key, _) in WELL_KNOWN {
            match self.resolve_folder(key) {
                Ok(value) if value == id => return Ok(key.into()),
                Ok(_) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(id.into())
    }

    /// Maps the folder of a message that was loaded by ID, which also works for
    /// deleted mail. Returns `NotFound` for folders that users cannot open.
    fn visible_folder(&self, id: &str) -> Result<String> {
        let key = self.folder_key(id)?;
        if key != id {
            return Ok(key);
        }
        let visible = match self.cached_folder(id)? {
            Some(known) => !known.is_empty(),
            None => {
                let visible = !self.hidden_folder(id)?;
                self.cache_folder(id, if visible { id } else { "" })?;
                visible
            }
        };
        if visible {
            Ok(key)
        } else {
            Err(Error::NotFound)
        }
    }

    fn hidden_folder(&self, id: &str) -> Result<bool> {
        let deletions = match self.folder_item(RECOVERABLE) {
            Ok(v) => v,
            // Without this folder there is nothing to compare. Keep the message.
            Err(Error::NotFound | Error::Forbidden | Error::Invalid) => return Ok(false),
            Err(e) => return Err(e),
        };
        if required(&deletions, "id")? == id {
            return Ok(true);
        }
        match self.folder_item(id) {
            // Purged mail is kept beside it, under the same hidden parent.
            Ok(v) => {
                let parent = &v["parentFolderId"];
                Ok(parent.is_string() && *parent == deletions["parentFolderId"])
            }
            Err(Error::NotFound) => Ok(true),
            Err(Error::Forbidden | Error::Invalid) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(super) fn graph_folders(&self) -> Result<Vec<Folder>> {
        let mut queue = VecDeque::from([None::<String>]);
        let mut seen = HashSet::new();
        let mut out = vec![];
        let mut pages = 0;
        while let Some(parent) = queue.pop_front() {
            let mut req = match &parent {
                None => self.request(Method::GET, &["mailFolders"])?,
                Some(id) => self.request(Method::GET, &["mailFolders", id, "childFolders"])?,
            }
            .query("$select", "id,displayName,childFolderCount")
            .query("$top", "100");
            let expected = req.url.clone();
            let mut checkpoint = None;
            loop {
                pages += 1;
                if pages > 10000 {
                    return Err(Error::Protocol);
                }
                let current = req.url.clone();
                let v = self.json(req)?;
                for item in values(&v)? {
                    let id = required(item, "id")?;
                    if !seen.insert(id.to_string()) {
                        continue;
                    }
                    // Search folders repeat mail that is stored in other folders.
                    if item["@odata.type"] == "#microsoft.graph.mailSearchFolder" {
                        continue;
                    }
                    if item["childFolderCount"].as_u64() != Some(0) {
                        queue.push_back(Some(id.into()));
                    }
                    self.cache_folder(id, id)?;
                    out.push(Folder {
                        id: self.folder_key(id)?,
                        name: item["displayName"].as_str().unwrap_or(id).into(),
                    });
                }
                let Some(link) = next_link(&v, &current, &expected)? else {
                    break;
                };
                checkpoint = PageCheckpoint::advance(
                    checkpoint,
                    Some(current.as_str()),
                    Some(link.as_str()),
                )?;
                req = Request::from_url(Method::GET, link);
            }
        }
        Ok(out)
    }

    fn graph_meta(&self, id: &str, fields: &str) -> Result<Value> {
        let v = self
            .json(
                self.request(Method::GET, &["messages", id])?
                    .query("$select", fields),
            )
            .map_err(gone)?;
        if required(&v, "id")? != id {
            return Err(Error::Protocol);
        }
        Ok(v)
    }

    fn graph_source(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.content(self.request(Method::GET, &["messages", id, "$value"])?)
    }

    /// Loads headers from JSON for a message whose content is unavailable.
    /// `NotFound` here is what confirms that the message itself is gone.
    fn graph_envelope(&self, id: &str) -> Result<Message> {
        let req = self
            .request(Method::GET, &["messages", id])?
            .query("$select", &format!("id,{ENVELOPE}"));
        // A damaged item can refuse even this. Its state was already listed.
        let Some(reply) = transport::content(self.transport.execute(req))? else {
            return Ok(Message::default());
        };
        let v: Value = serde_json::from_slice(&reply).map_err(|_| Error::Protocol)?;
        if required(&v, "id")? != id {
            return Err(Error::Protocol);
        }
        Ok(Self::envelope(&v))
    }

    fn envelope(v: &Value) -> Message {
        let from = if v["from"].is_null() {
            &v["sender"]
        } else {
            &v["from"]
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let mut auto_submitted = false;
        let mut reply = String::new();
        for header in v["internetMessageHeaders"].as_array().into_iter().flatten() {
            let (Some(name), Some(value)) = (header["name"].as_str(), header["value"].as_str())
            else {
                continue;
            };
            if name.eq_ignore_ascii_case("Auto-Submitted") {
                auto_submitted |= crate::mime::automatic(value.as_bytes());
            } else if name.eq_ignore_ascii_case("In-Reply-To")
                || name.eq_ignore_ascii_case("References")
            {
                // Use the same ID parsing as MIME without letting a value start another field.
                let value = value.replace(char::is_control, " ");
                reply.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        let ids = if reply.is_empty() {
            Message::default()
        } else {
            reply.push_str("\r\n");
            parse_mime(reply.as_bytes()).unwrap_or_default()
        };
        Message {
            from: text(&from["emailAddress"]["address"]),
            sender_name: text(&from["emailAddress"]["name"]),
            to: mailboxes(&v["toRecipients"]),
            cc: mailboxes(&v["ccRecipients"]),
            reply_to: mailboxes(&v["replyTo"])
                .into_iter()
                .next()
                .unwrap_or_default(),
            subject: text(&v["subject"]),
            auto_submitted,
            sent_with: v["internetMessageHeaders"]
                .as_array()
                .and_then(|fields| crate::mime::listed_sending_app(fields)),
            in_reply_to: ids.in_reply_to,
            references: ids.references,
            ..Default::default()
        }
    }

    fn hydrate(&self, item: &Value, folder: String, source: Hydration) -> Result<Message> {
        let id = required(item, "id")?;
        let body = self
            .transport
            .read_content(self.request(Method::GET, &["messages", id, "$value"])?);
        self.hydrate_body(item, folder, source, body)
    }

    fn hydrate_body(
        &self,
        item: &Value,
        folder: String,
        source: Hydration,
        body: Result<Option<Vec<u8>>>,
    ) -> Result<Message> {
        let id = required(item, "id")?;
        // A refusal still needs an envelope check before using a placeholder.
        let mut inline = matches!(source, Hydration::Collection)
            && !matches!(body, Err(Error::Forbidden))
            && ENVELOPE.split(',').any(|key| item.get(key).is_some());
        let loaded = match self.usable_body(body) {
            Ok(raw) => raw.and_then(|raw| parse_mime(&raw).ok()),
            // Missing content alone is no proof that the message was deleted.
            Err(Error::NotFound) => {
                inline = false;
                None
            }
            Err(e) => return Err(e),
        };
        let complete = loaded.is_some();
        let msg = match loaded {
            Some(msg) => msg,
            None if inline => Self::envelope(item),
            // A delta may replace a good cached copy. Require actual metadata
            // before writing a placeholder, even for a permanent MIME refusal.
            None if matches!(source, Hydration::Delta) => {
                Self::envelope(&self.graph_meta(id, &format!("id,{ENVELOPE}"))?)
            }
            None => self.graph_envelope(id)?,
        };
        self.assemble_message(item, folder, msg, complete)
    }

    fn assemble_message(
        &self,
        item: &Value,
        folder: String,
        mut msg: Message,
        complete: bool,
    ) -> Result<Message> {
        let id = required(item, "id")?;
        msg.id = id.into();
        msg.account_id = self.account.id.clone();
        // Mail outside any conversation is a thread of its own.
        msg.thread_id = present(item, "conversationId")?
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .into();
        msg.revision = required(item, "changeKey")?.into();
        msg.folder = folder;
        msg.unread = present(item, "isRead")? == false;
        msg.starred = item["flag"]["flagStatus"] == "flagged";
        msg.labels = categories(item)?;
        msg.labels.retain(|l| l != BODY_UNAVAILABLE);
        if let Some(at) = received_at(item) {
            msg.at = at;
        }
        if msg.internet_id.is_empty()
            && let Some(mid) = item["internetMessageId"].as_str()
        {
            msg.internet_id = mid.trim_matches(['<', '>']).into();
        }
        // Generated MIME need not include hidden recipients.
        let bcc = mailboxes(&item["bccRecipients"]);
        if !bcc.is_empty() {
            msg.bcc = bcc;
        }
        Ok(if complete { msg } else { placeholder(msg) })
    }

    /// The immutable ID still names a sent draft after a rule moves it.
    /// Check isDraft and the actual sender, never an Outlook category.
    pub(super) fn graph_sent_item(
        &self,
        uid: &str,
        expected: Option<&str>,
        sender: &str,
    ) -> Result<Option<Message>> {
        let fields = format!("{FIELDS},isDraft,from,sender");
        let item = match self.graph_meta(uid, &fields) {
            Err(Error::NotFound) if expected.is_none() => return Ok(None),
            Err(Error::NotFound) => return Err(Error::Ambiguous),
            result => result?,
        };
        if !graph_sent_copy(&item, sender)? {
            // A recovered editor can have a live sibling in Drafts. Its
            // immutable ID alone does not imply the sibling was sent.
            // A prior positive Sent query contradicting this flag still
            // requires review, as does a draft in an unexpected folder.
            if expected.is_none()
                && let Some(folder) = item["parentFolderId"].as_str()
            {
                match self.resolve_folder("drafts") {
                    Ok(id) if id == folder => return Ok(None),
                    Ok(_) | Err(Error::NotFound) => {}
                    Err(e) => return Err(e),
                }
                if self.discarded(&item)? {
                    return Ok(None);
                }
            }
            return Err(Error::Ambiguous);
        }
        if let Some(id) = expected
            && item["internetMessageId"] != format!("<{id}>")
        {
            return Err(Error::Ambiguous);
        }
        // Once we have seen a sent copy, losing access to its folder or
        // content cannot establish that the send failed.
        let after_hit = |error| match error {
            Error::NotFound => Error::Ambiguous,
            other => other,
        };
        let folder = self
            .visible_folder(required(&item, "parentFolderId")?)
            .map_err(after_hit)?;
        if folder == "drafts" {
            return Err(Error::Ambiguous);
        }
        self.hydrate(&item, folder, Hydration::Item)
            .map(Some)
            .map_err(after_hit)
    }

    /// The comparison may have needed a separate MIME or folder request.
    /// Read only this item one last time, without doing further lookups.
    pub(super) fn graph_still_draft(&self, expected: &RemoteDraft) -> Result<()> {
        let item = self.graph_meta(&expected.id, DRAFT)?;
        if item["isDraft"] == false {
            return Err(Error::NotFound);
        }
        if graph_draft(&item)? != *expected {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn graph_message(&self, id: &str) -> Result<Message> {
        self.message_by_id(id, false)
    }

    pub(super) fn graph_recheck(&self, id: &str) -> Result<Message> {
        let item = self.graph_meta(id, FIELDS)?;
        let folder = self.visible_folder(required(&item, "parentFolderId")?)?;
        let request = self.request(Method::GET, &["messages", id, "$value"])?;
        let body = match self.transport.read_content(request) {
            // Keep the verified state and require a separate envelope. A
            // missing MIME part alone does not prove deletion.
            Err(
                Error::NotFound
                | Error::Server
                | Error::Offline
                | Error::Forbidden
                | Error::Protocol
                | Error::Invalid
                | Error::TooLarge,
            ) => None,
            other => other?,
        };
        self.hydrate_body(&item, folder, Hydration::Delta, Ok(body))
    }

    pub(super) fn message_by_id(&self, id: &str, collection: bool) -> Result<Message> {
        let item = if collection {
            // A single damaged header can make the combined projection fail.
            // Fall back to state only for an item-level refusal. Backoff and
            // authorization still fail the page without moving its cursor.
            let req = self
                .request(Method::GET, &["messages", id])?
                .query("$select", &collection_fields());
            let Some(bytes) = transport::content(self.response(req))? else {
                return self.graph_message(id);
            };
            let item: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
            if required(&item, "id")? != id {
                return Err(Error::Protocol);
            }
            item
        } else {
            self.graph_meta(id, FIELDS)?
        };
        let folder = self.visible_folder(required(&item, "parentFolderId")?)?;
        let source = if collection {
            Hydration::Collection
        } else {
            Hydration::Item
        };
        self.hydrate(&item, folder, source)
    }

    /// Also returns the number of entries that the provider sent, with repeated ones.
    fn graph_page(
        &self,
        base: Request,
        next: Option<&str>,
        listing: Listing,
        limit: u16,
        read: Option<GraphRead<'_>>,
    ) -> Result<(Page, usize)> {
        let (head_cache, revisions, relist) = match read {
            Some(GraphRead::Head(cache)) => (Some(cache), None, None),
            Some(GraphRead::Changes(cache)) => (None, Some(cache), None),
            Some(GraphRead::Relist(folder, cache)) => (None, Some(cache), Some(folder)),
            None => (None, None, None),
        };
        let delta = matches!(listing, Listing::Delta(_) | Listing::DeltaContinuation);
        let head_rows = head_cache.as_ref().map(|_| INBOX_HEAD_ROWS);
        // Later pages can repeat an ID with state from before a move or deletion.
        // A move can also appear on the first page, including after a reset.
        // Check the immutable ID if the row belongs to another folder.
        let use_listed_state = |item: &Value| match &listing {
            Listing::Collection | Listing::FolderCollection => next.is_none(),
            Listing::Delta(folder) => item["parentFolderId"].as_str() == Some(folder.as_str()),
            Listing::DeltaContinuation => false,
        };
        let expected = base.url.clone();
        let req = match next {
            None => base,
            Some(link) => Request::from_url(Method::GET, checked_link(link, &expected, delta)?),
        }
        .page_size(head_rows.unwrap_or(limit));
        let current = req.url.clone();
        let v = if next.is_none() && matches!(listing, Listing::FolderCollection) {
            // Some mailboxes have no Archive. Only a 404 from the initial
            // collection GET means an empty folder, never a transport error.
            let reply = self.response(req)?;
            if reply.status == 404 {
                return Ok((Page::default(), 0));
            }
            serde_json::from_slice(&transport::checked(reply)?).map_err(|_| Error::Protocol)?
        } else {
            self.json(req).map_err(|e| {
                if next.is_some() && matches!(e, Error::Invalid | Error::NotFound) {
                    Error::Expired
                } else {
                    e
                }
            })?
        };
        let next = next_link(&v, &current, &expected)?.map(String::from);
        let cursor = page_link(&v, "@odata.deltaLink", &expected)?.map(String::from);
        if (delta && next.is_some() == cursor.is_some()) || (!delta && cursor.is_some()) {
            return Err(Error::Protocol);
        }
        let mut page = Page {
            next,
            cursor,
            ..Default::default()
        };
        let items = values(&v)?;
        let mut listed = HashMap::new();
        let mut ids = Vec::new();
        // Resolve duplicate revisions before looking for a boundary.
        let mut rows = items.iter();
        let mut stable_at = head_cache.as_ref().and_then(|cache| cache.window.tie_at);
        let reverse = delta && head_cache.is_none();
        while let Some(item) = if reverse {
            rows.next_back()
        } else {
            rows.next()
        } {
            if let Some(at) = stable_at
                && received_at(item).is_some_and(|time| time < at)
            {
                page.next = None;
                break;
            }
            let id = required(item, "id")?;
            // Page order cannot settle conflicting revisions or removals.
            listed
                .entry(id)
                .and_modify(|state| {
                    if *state != Some(item) {
                        *state = None;
                    }
                })
                .or_insert_with(|| {
                    ids.push(id);
                    Some(item)
                });
            // Count distinct IDs, since repeated revisions can move the page
            // edge. Ignore unrelated history beyond an unchanged window.
            if ids.len() == usize::from(INBOX_HEAD_ROWS)
                && !rows.as_slice().is_empty()
                && let Some(cache) = &head_cache
                && cache.window.at_front()
                && cache.window.tie_at.is_none()
                && ids.iter().all(|id| cache.known.iter().any(|old| id == old))
            {
                if !cache.window.check_unchanged {
                    break;
                }
                stable_at = ids
                    .last()
                    .and_then(|id| listed[id].and_then(received_at))
                    .map(|at| cache.window.probe_floor(at));
                if stable_at.is_none() {
                    break;
                }
            }
        }
        if let Some(cache) = head_cache {
            cache.window.select(
                &mut ids,
                &listed,
                cache.known,
                page.next.as_deref(),
                usize::from(limit),
                cache.cached,
            )?;
        }
        let current_item = |id: &str| {
            // A delta removal is scoped to a folder. A move may already have
            // arrived via its destination. Never erase it on the old folder's word.
            listed[id].filter(|item| {
                use_listed_state(item)
                    && item.get("@removed").is_none()
                    && STATE.iter().all(|field| item.get(field).is_some())
            })
        };
        // Read the local state once per page. A move, conflicting duplicate
        // or continuation must still be resolved by immutable ID *before*
        // comparing versions. The earlier listing might be out of date.
        let mut cached = revisions
            .filter(|_| !ids.is_empty())
            .map(|read| read(&ids))
            .unwrap_or_default();
        let mut verified = Vec::new();
        let mut resolve = |id: &str, retry: Option<&mut coverage::ImportRetry>| {
            use std::borrow::Cow;
            let item = match current_item(id) {
                Some(item) => Cow::Borrowed(item),
                None => {
                    let result = self.graph_meta(id, FIELDS);
                    let Some(item) = (match retry {
                        Some(retry) => retry.item(id, result)?,
                        None => Some(result?),
                    }) else {
                        return Ok(None);
                    };
                    Cow::Owned(item)
                }
            };
            let folder = self.visible_folder(required(&item, "parentFolderId")?)?;
            if folder == relist.unwrap_or("inbox")
                && let Some(old) = cached.remove(id)
                && old.account_id == self.account.id
                && old.folder == folder
                && same_revision(&item, &old)
            {
                if relist.is_some() {
                    verified.push(old);
                }
                return Ok(None);
            }
            Ok(Some((item, folder)))
        };
        if delta && self.retry.allows_headers() && self.window.is_none() {
            let mut retry = coverage::ImportRetry::new(self.retry);
            self.load_page_ids(&mut page, &ids, |id, _| {
                let Some((item, folder)) = resolve(id, Some(&mut retry))? else {
                    return Ok(None);
                };
                let request = self.request(Method::GET, &["messages", id, "$value"])?;
                retry.message(id, self.transport.read_content(request), |body| {
                    self.hydrate_body(&item, folder, Hydration::Delta, body)
                })
            })?;
            retry.finish(&mut page, ids.len(), self)?;
        } else if delta && self.can_pair_reads(ids.len()) {
            self.download_page(
                &mut page,
                &ids,
                |id| {
                    let Some(context) = resolve(id, None)? else {
                        return Ok(None);
                    };
                    let request = self.request(Method::GET, &["messages", id, "$value"])?;
                    Ok(Some((request, context)))
                },
                |_, (item, folder), body| self.hydrate_body(&item, folder, Hydration::Delta, body),
            )?;
        } else {
            let mut resolved = HashMap::<&str, String>::new();
            self.load_page_ids(&mut page, &ids, |id, allow_request| {
                if delta {
                    if !allow_request {
                        return Err(Error::WindowClosed);
                    }
                    return resolve(id, None)?
                        .map(|(item, folder)| self.hydrate(&item, folder, Hydration::Delta))
                        .transpose();
                }
                if let Some(item) = current_item(id) {
                    let parent = required(item, "parentFolderId")?;
                    if !allow_request {
                        // The response already holds the envelope. Only reuse a
                        // folder we've checked for visibility on this very page.
                        if ENVELOPE.split(',').any(|key| item.get(key).is_some())
                            && let Some(folder) = resolved.get(parent)
                        {
                            return self
                                .assemble_message(item, folder.clone(), Self::envelope(item), false)
                                .map(Some);
                        }
                        return Err(Error::WindowClosed);
                    }
                    let folder = self.visible_folder(parent)?;
                    resolved.insert(parent, folder.clone());
                    self.hydrate(item, folder, Hydration::Collection).map(Some)
                } else if allow_request {
                    self.message_by_id(id, true).map(Some)
                } else {
                    Err(Error::WindowClosed)
                }
            })?;
        }
        if delta {
            page.messages.reverse();
            page.revalidated = verified;
        }
        Ok((page, items.len()))
    }

    pub(super) fn graph_delta(
        &self,
        folder: &str,
        cursor: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<Page> {
        self.graph_delta_page(folder, cursor, next, limit, None)
    }

    /// Check the newest Inbox page during import without advancing its delta stream.
    /// Ordinary sync handles changes and removals for IDs already in `known`.
    pub fn graph_inbox_head(&self, known: &[String], limit: u16) -> Result<Page> {
        self.graph_inbox_batch(known, None, None, limit)
            .map(|(page, _)| page)
    }

    /// Resume a burst without re-downloading bodies from previous batches.
    pub fn graph_inbox_batch(
        &self,
        known: &[String],
        oldest: Option<i64>,
        resume: Option<&InboxScan>,
        limit: u16,
    ) -> Result<(Page, InboxScan)> {
        self.graph_inbox_batch_cached(known, oldest, resume, limit, &|_| HashSet::new())
    }

    pub fn graph_inbox_batch_cached(
        &self,
        known: &[String],
        oldest: Option<i64>,
        resume: Option<&InboxScan>,
        limit: u16,
        cached: InboxCache<'_>,
    ) -> Result<(Page, InboxScan)> {
        if self.account.provider != Provider::Graph {
            return Err(Error::Unsupported);
        }
        let mut scan = resume.cloned().unwrap_or_else(|| InboxScan {
            current: InboxWindow {
                oldest,
                ..Default::default()
            },
            ..Default::default()
        });
        let page = self.inbox_window(known, &mut scan.current, limit, cached)?;
        scan.rechecked = false;
        Ok((page, scan))
    }

    /// Check the front during a long catch-up, without losing the next link.
    pub fn graph_inbox_arrivals(
        &self,
        saved: &InboxScan,
        due: bool,
        limit: u16,
    ) -> Result<(Page, InboxScan)> {
        self.graph_inbox_arrivals_cached(saved, due, limit, &|_| HashSet::new())
    }

    pub fn graph_inbox_arrivals_cached(
        &self,
        saved: &InboxScan,
        due: bool,
        limit: u16,
        cached: InboxCache<'_>,
    ) -> Result<(Page, InboxScan)> {
        let mut scan = saved.clone();
        let mut front = scan.arrivals.take().unwrap_or_else(|| scan.current.above());
        // A second burst can itself span pages. A due check must still see
        // new mail. Keep at most one page of IDs until a walk is available.
        let page = if due && !front.at_front() {
            let mut latest = front.above();
            latest.read = std::mem::take(&mut scan.prefetched);
            let page = self.inbox_window(&front.newest, &mut latest, limit, cached)?;
            if latest.pending() {
                scan.prefetched = latest.committed_front();
            } else {
                front.update_front(latest);
            }
            page
        } else {
            self.inbox_window(&scan.current.newest, &mut front, limit, cached)?
        };
        if front.pending() {
            scan.arrivals = Some(front);
        } else {
            scan.current.update_front(front);
            let read = std::mem::take(&mut scan.prefetched);
            scan.resume_front(read);
        }
        scan.rechecked = true;
        Ok((page, scan))
    }

    fn inbox_window(
        &self,
        known: &[String],
        window: &mut InboxWindow,
        limit: u16,
        cached: InboxCache<'_>,
    ) -> Result<Page> {
        let next = window.next.clone();
        let mut page = self.graph_delta_page(
            "inbox",
            None,
            next.as_deref(),
            limit.clamp(1, 100),
            Some(GraphRead::Head(InboxPage {
                known,
                window,
                cached,
            })),
        )?;
        page.next = None;
        page.cursor = None;
        Ok(page)
    }

    /// A new change round can replay recent arrivals already saved by a front check.
    pub fn graph_inbox_changes_cached(
        &self,
        anchor: &str,
        next: Option<&str>,
        limit: u16,
        cached: Rechecks<'_>,
    ) -> Result<Page> {
        if self.account.provider != Provider::Graph {
            return Err(Error::Unsupported);
        }
        self.graph_delta_page(
            "inbox",
            Some(anchor),
            next,
            limit.clamp(1, 100),
            Some(GraphRead::Changes(cached)),
        )
    }

    /// The first page establishes the Inbox boundary. Later pages must check
    /// current metadata by immutable ID before reusing any previously saved body.
    pub fn graph_listing_continuation(
        &self,
        folder: &str,
        next: &str,
        limit: u16,
        cached: Rechecks<'_>,
    ) -> Result<Page> {
        if self.account.provider != Provider::Graph {
            return Err(Error::Unsupported);
        }
        self.graph_delta_page(
            folder,
            None,
            Some(next),
            limit.clamp(1, 100),
            Some(GraphRead::Relist(folder, cached)),
        )
    }

    fn graph_delta_page(
        &self,
        folder: &str,
        cursor: Option<&str>,
        next: Option<&str>,
        limit: u16,
        read: Option<GraphRead<'_>>,
    ) -> Result<Page> {
        let id = self.resolve_folder(folder)?;
        self.cache_folder(&id, &id)?;
        let req = self
            .request(Method::GET, &["mailFolders", &id, "messages", "delta"])?
            .query("$select", FIELDS)
            .query("$orderby", "receivedDateTime desc");
        let listing = if next.is_some() {
            Listing::DeltaContinuation
        } else {
            Listing::Delta(id)
        };
        let (page, _) = self.graph_page(req, next.or(cursor), listing, limit, read)?;
        Ok(page)
    }

    fn message_collection(&self, folder: Option<&str>) -> Result<(Request, Listing)> {
        if let Some(folder) = folder {
            let (_, key) = WELL_KNOWN
                .iter()
                .find(|(name, _)| *name == folder)
                .ok_or(Error::Invalid)?;
            let req = self.request(Method::GET, &["mailFolders", key, "messages"])?;
            Ok((req, Listing::FolderCollection))
        } else {
            let req = self.request(Method::GET, &["messages"])?;
            Ok((req, Listing::Collection))
        }
    }

    /// A message collection can be filtered without forwarding raw query
    /// text. In this mode the provider returns an ordinary continuation URL.
    pub fn filtered(
        &self,
        filter: &MessageFilter,
        next: Option<&str>,
        limit: u16,
    ) -> Result<(Page, Coverage)> {
        if self.account.provider != Provider::Graph {
            return Err(Error::Unsupported);
        }
        let predicates = filter.predicates()?;
        let limit = limit.clamp(1, 100);
        if filter.folder.is_none() && predicates.is_empty() {
            return Err(Error::Invalid);
        }
        let (mut req, listing) = self.message_collection(filter.folder.as_deref())?;
        if !predicates.is_empty() {
            req = req.query("$filter", &predicates);
        }
        let req = req
            .query("$select", &collection_fields())
            .query("$top", &limit.to_string());
        let (page, _) = self.graph_page(req, next, listing, limit, None)?;
        let coverage = Coverage::of(&page);
        Ok((page, coverage))
    }

    /// Also reports whether the search ended at the provider's limit. The count of
    /// results travels in `next`, because a page does not reveal its position.
    pub(super) fn graph_search(
        &self,
        query: &str,
        folder: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<(Page, bool)> {
        let (req, listing) = self.message_collection(folder)?;
        let req = req
            .query("$select", &collection_fields())
            .query("$search", &json!(query).to_string())
            .query("$top", &limit.to_string());
        let (seen, link) = match next.map(|s| (s, serde_json::from_str::<(usize, String)>(s))) {
            None => (0, None),
            Some((_, Ok((seen, link)))) => (seen, Some(link)),
            // A bare link has no count. Assume the limit was reached.
            Some((link, Err(_))) => (SEARCH_LIMIT, Some(link.to_owned())),
        };
        let (mut page, count) = self.graph_page(req, link.as_deref(), listing, limit, None)?;
        let seen = seen.saturating_add(count);
        page.next = page.next.map(|link| json!([seen, link]).to_string());
        let limited = page.next.is_none() && seen >= SEARCH_LIMIT;
        Ok((page, limited))
    }

    pub(super) fn graph_mutate(&self, id: &str, op: &Mutation) -> Result<()> {
        let patch = self.request(Method::PATCH, &["messages", id])?;
        let req = match op {
            Mutation::Read { value } => patch.json(json!({"isRead":value})),
            Mutation::Star { value } => {
                patch.json(json!({"flag":{"flagStatus":if *value {"flagged"} else {"notFlagged"}}}))
            }
            Mutation::Label { label, value } => {
                if label.trim().is_empty()
                    || label.len() > 255
                    || label.contains(char::is_control)
                    || label == BODY_UNAVAILABLE
                {
                    return Err(Error::Invalid);
                }
                let meta = self.graph_meta(id, "id,categories")?;
                let mut categories = categories(&meta)?;
                if categories.contains(label) == *value {
                    return Ok(());
                }
                if *value {
                    categories.push(label.clone());
                } else {
                    categories.retain(|x| x != label);
                }
                patch
                    .condition(etag(&meta)?)?
                    .json(json!({"categories":categories}))
            }
            Mutation::Archive | Mutation::Trash | Mutation::Move { .. } => {
                let key = match op {
                    Mutation::Archive => "archive",
                    Mutation::Trash => "trash",
                    Mutation::Move { folder } => folder,
                    _ => unreachable!(),
                };
                let target = self.resolve_folder(key)?;
                let meta = self.graph_meta(id, "id,parentFolderId")?;
                if required(&meta, "parentFolderId")? == target {
                    return Ok(());
                }
                self.request(Method::POST, &["messages", id, "move"])?
                    .condition(etag(&meta)?)?
                    .json(json!({"destinationId":target}))
            }
        };
        self.bytes(req)?;
        Ok(())
    }

    /// Reports whether a draft was deleted. It stays readable by ID until purged.
    fn discarded(&self, item: &Value) -> Result<bool> {
        let Some(folder) = item["parentFolderId"].as_str() else {
            return Ok(false);
        };
        match self.resolve_folder("drafts") {
            Ok(id) if id == folder => return Ok(false),
            Ok(_) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        match self.visible_folder(folder) {
            Ok(key) => Ok(key == "trash"),
            Err(Error::NotFound) => Ok(true),
            Err(e) => Err(e),
        }
    }

    pub(super) fn graph_refresh(&self, id: &str, before_send: bool) -> Result<Option<RemoteDraft>> {
        let item = match self.graph_meta(id, DRAFT) {
            Err(Error::NotFound) => return Ok(None),
            other => other?,
        };
        // A sent message keeps the ID of its draft. Even if the user reviewed
        // an earlier disappearance, this is new evidence of a possible send.
        if item["isDraft"] == false {
            return if before_send {
                Err(Error::NotFound)
            } else {
                Ok(None)
            };
        }
        if self.discarded(&item)? {
            return Ok(None);
        }
        graph_draft(&item).map(Some)
    }

    fn graph_check(&self, prev: &RemoteDraft) -> Result<()> {
        let item = self.graph_meta(&prev.id, DRAFT)?;
        let current = graph_draft(&item)?;
        if self.discarded(&item)? {
            return Err(Error::NotFound);
        }
        if &current != prev {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn graph_save(
        &self,
        draft: &Draft,
        internet_id: &str,
        raw: Vec<u8>,
        previous: Option<&RemoteDraft>,
    ) -> Result<RemoteDraft> {
        let internet_id = format!("<{}>", mime::message_id(internet_id)?);
        let Some(prev) = previous else {
            return self.graph_create(draft, &internet_id, raw);
        };
        self.graph_check(prev).map_err(vanished)?;
        // PATCH cannot replace MIME parts. Never silently discard local edits
        // or send stale attachments by treating a text-only update as complete.
        let remote = self.graph_source(&prev.id).map_err(vanished)?;
        let remote = remote
            .and_then(|raw| parse_mime(&raw).ok())
            .ok_or(Error::Unsupported)?;
        let local = parse_mime(&raw)?;
        if !drafts::same_files(&remote.attachments, &local.attachments)
            || remote.in_reply_to != local.in_reply_to
            || remote.references != local.references
        {
            return Err(Error::Unsupported);
        }
        let patch = json!({
            "subject": draft.subject,
            "body": {"contentType": "Text", "content": draft.body},
            "toRecipients": addresses(&draft.to)?,
            "ccRecipients": addresses(&draft.cc)?,
            "bccRecipients": addresses(&draft.bcc)?,
            "internetMessageId": internet_id
        });
        self.graph_patch(prev, patch).map_err(vanished)
    }

    fn graph_patch(&self, prev: &RemoteDraft, patch: Value) -> Result<RemoteDraft> {
        let req = self
            .request(Method::PATCH, &["messages", &prev.id])?
            .condition(&prev.revision)?
            .json(patch);
        if req.body.len() > MAX_GRAPH {
            return Err(Error::TooLarge);
        }
        Ok(written(&self.submit(req)?, Some(prev), graph_draft)?.0)
    }

    fn graph_create(&self, draft: &Draft, internet_id: &str, raw: Vec<u8>) -> Result<RemoteDraft> {
        let bcc = drafts::folded(mime::recipients(&draft.bcc)?);
        let req = graph_mime(self.request(Method::POST, &["messages"])?, raw)?;
        let reply = self.submit(req).map_err(undecided)?;
        let (saved, item) = written(&reply, None, graph_draft)?;
        let complete = drafts::folded(mailboxes(&item["bccRecipients"])) == bcc;
        let renamed = item["internetMessageId"]
            .as_str()
            .is_some_and(|id| id != internet_id);
        if complete && !renamed {
            return Ok(saved);
        }
        // Exchange stores properties, not the MIME it was given. Hidden recipients
        // must not be lost, and `find_draft` needs the ID that the caller chose.
        let patch = json!({
            "bccRecipients": addresses(&draft.bcc)?,
            "internetMessageId": internet_id
        });
        match self.graph_patch(&saved, patch) {
            Ok(repaired) => Ok(repaired),
            Err(_) if complete => Ok(saved),
            Err(_) => Err(Error::Ambiguous),
        }
    }

    pub(super) fn graph_delete(&self, prev: &RemoteDraft) -> Result<()> {
        self.graph_check(prev)?;
        self.submit(
            self.request(Method::DELETE, &["messages", &prev.id])?
                .condition(&prev.revision)?,
        )?;
        Ok(())
    }

    pub(super) fn graph_get(
        &self,
        reference: &RemoteDraft,
        purpose: drafts::Purpose<'_>,
    ) -> Result<Draft> {
        // Revision and content come from the same reply and cannot diverge.
        let req = self
            .request(Method::GET, &["messages", &reference.id])?
            .query("$select", DRAFT_CONTENT)
            .query("$expand", "attachments")
            .text_body();
        let item = self.json(req).map_err(gone)?;
        let current = graph_draft(&item)?;
        if self.discarded(&item)? {
            return Err(Error::NotFound);
        }
        if &current != reference {
            return Err(Error::Conflict);
        }
        let mut draft = drafts::from_graph(&item)?;
        // Only the MIME form shows reply headers. Edits do not change them.
        let raw = self
            .graph_source(&reference.id)?
            .ok_or(Error::Unsupported)?;
        if let drafts::Purpose::Compare(stamp, sender) = purpose {
            // The JSON body was requested as text and cannot prove that a
            // second client did not add formatting or an HTML alternative.
            drafts::check_graph_envelope(&item, &self.account)?;
            drafts::check_source(&raw, sender, stamp)?;
        }
        let source = parse_mime(&raw).map_err(|_| Error::Unsupported)?;
        if drafts::is_reply(&source) {
            draft.thread_id = Some(required(&item, "conversationId")?.into());
        }
        Ok(draft)
    }

    pub(super) fn graph_find(&self, id: &str) -> Result<Vec<RemoteDraft>> {
        self.graph_matches(&["mailFolders", "drafts", "messages"], id, Lookup::Draft)?
            .iter()
            .map(graph_draft)
            .collect()
    }

    pub(super) fn graph_send_request(&self, raw: Vec<u8>) -> Result<Request> {
        graph_mime(self.request(Method::POST, &["sendMail"])?, raw)
    }

    pub(super) fn graph_reconcile(&self, id: &str, lookup: Lookup<'_>) -> Result<Option<String>> {
        let resubmitting = matches!(lookup, Lookup::Submission(_) | Lookup::Original(_));
        // Rules and other clients move sent mail, so then look in every folder.
        for path in [&["mailFolders", "sentitems", "messages"][..], &["messages"]] {
            let found = match self.graph_matches(path, id, lookup) {
                // An incomplete lookup can leave a pending send unresolved,
                // but cannot authorize another submission.
                Err(Error::Invalid) if path.len() == 1 && resubmitting => {
                    return Err(Error::Ambiguous);
                }
                Err(Error::Invalid) if path.len() == 1 => return Ok(None),
                other => other?,
            };
            if let Some(item) = found.first() {
                return required(item, "id").map(|id| Some(id.to_owned()));
            }
        }
        Ok(None)
    }

    /// Lists drafts or other messages whose Message-ID matches exactly.
    fn graph_matches(&self, path: &[&str], id: &str, lookup: Lookup<'_>) -> Result<Vec<Value>> {
        let draft = matches!(lookup, Lookup::Draft);
        let resubmitting = matches!(lookup, Lookup::Submission(_) | Lookup::Original(_));
        let expected = format!("<{id}>");
        let fields = if draft {
            "id,internetMessageId,isDraft"
        } else {
            "id,internetMessageId,isDraft,from,sender"
        };
        let mut req = self
            .request(Method::GET, path)?
            .query(
                "$filter",
                &format!("internetMessageId eq '{}'", expected.replace('\'', "''")),
            )
            .query("$select", fields);
        let base = req.url.clone();
        let mut found = Vec::new();
        for page in 0..10 {
            let current = req.url.clone();
            let v = match self.json(req) {
                // A mailbox can lack a Sent folder. A disappearing page
                // is different from a missing folder.
                Err(Error::NotFound) if page == 0 && path.len() > 1 => return Ok(found),
                Err(Error::NotFound) => break,
                other => other?,
            };
            for item in values(&v)? {
                if item["internetMessageId"] != expected {
                    // An exact filter with inconsistent metadata cannot
                    // authorize a second submission.
                    if resubmitting {
                        return Err(Error::Ambiguous);
                    }
                    continue;
                }
                let matches = match lookup {
                    Lookup::Draft => item["isDraft"] == true,
                    Lookup::Observe => graph_sent_copy(item, &self.account.email)?,
                    Lookup::Original(_) if item["isDraft"] == true && path.len() == 1 => false,
                    Lookup::Submission(sender) | Lookup::Original(sender) => {
                        if !graph_sent_copy(item, sender)? {
                            return Err(Error::Ambiguous);
                        }
                        true
                    }
                };
                if matches {
                    found.push(item.clone());
                }
            }
            let Some(link) = next_link(&v, &current, &base)? else {
                return Ok(found);
            };
            req = Request::from_url(Method::GET, link);
        }
        // An unseen page could contradict even a positive sender match.
        if resubmitting || (matches!(lookup, Lookup::Observe) && !found.is_empty()) {
            return Err(Error::Ambiguous);
        }
        Ok(found)
    }
}
