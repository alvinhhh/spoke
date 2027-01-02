//! Blocking direct-to-provider mail adapters. See the crate README for persistence semantics.
#![forbid(unsafe_code)]
mod coverage;
mod downloads;
mod drafts;
mod gmail;
mod graph;
pub mod inference;
mod mime;
pub mod opens;
pub mod reader_image;
mod search;
pub mod standard;
mod transport;

pub use coverage::{BODY_UNAVAILABLE, Coverage, PageCheckpoint, body_unavailable};
pub use drafts::{reply_stamp, same_draft, same_envelope};
pub use graph::{InboxScan, MessageFilter};
pub use mime::{
    DeliveryOptions, html_to_text, outgoing, outgoing_from, outgoing_with_options, parse_mime,
    recipient_entries, with_spoke_footer,
};
pub use search::MAX_SEARCH_IDS;
pub use transport::{Http, Method, Request, Response, Transport};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use spoke_model::{
    Account, CachedRevision, Draft, Message, Mutation, Page, Provider, SentProgress,
};
use std::{collections::HashMap, sync::Mutex};
use thiserror::Error;

/// A provider may accept a message without returning its mailbox item ID.
/// Missing identity never authorizes a second submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submission<R> {
    Held(R),
    Accepted { provider_id: Option<String> },
}

/// Evidence for one earlier submission or provider copy in this mailbox.
/// The history ID must precede its first write. Without one, Gmail walks
/// Sent without relying on the device clock or the search index.
#[derive(Default, Clone, Copy)]
pub struct SentSearch<'a> {
    pub gmail_history: Option<&'a str>,
    pub progress: Option<&'a SentProgress>,
}

/// A missing result never authorizes an automatic retry. A partial or
/// inconclusive scan must not be interpreted as a complete negative.
#[derive(Debug, PartialEq, Eq)]
pub enum SentLookup<T> {
    Found(T),
    Missing(SentProgress),
    Inconclusive(SentProgress),
    Continue(SentProgress),
}

impl<T> SentLookup<T> {
    fn complete(self) -> Result<Option<T>> {
        match self {
            Self::Found(hit) => Ok(Some(hit)),
            Self::Missing(_) => Ok(None),
            Self::Continue(_) | Self::Inconclusive(_) => Err(Error::Ambiguous),
        }
    }
}

impl<T> From<Option<T>> for SentLookup<T> {
    fn from(hit: Option<T>) -> Self {
        hit.map_or_else(|| Self::Missing(SentProgress::default()), Self::Found)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

type Rechecks<'a> = &'a dyn Fn(&[&str]) -> HashMap<String, CachedRevision>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum Error {
    #[error("Sign in again")]
    Unauthorized,
    #[error("Mail access denied")]
    Forbidden,
    #[error("Server certificate could not be verified")]
    Certificate,
    #[error("Mail provider unreachable")]
    Offline,
    /// The transport could not establish a connection. No HTTP request was sent.
    #[error("Mail provider unreachable")]
    NotConnected,
    /// A local background window closed before a request was dispatched.
    #[error("Background refresh paused")]
    WindowClosed,
    #[error("Mail provider rate limit")]
    RateLimited { retry_after: u64 },
    #[error("Sync cursor expired")]
    Expired,
    #[error("Mail resource missing")]
    NotFound,
    #[error("Mail changed on another device")]
    Conflict,
    #[error("Invalid mail request")]
    Invalid,
    #[error("Message exceeds size limit")]
    TooLarge,
    #[error("Mail service unavailable")]
    Server,
    #[error("Unexpected mail response")]
    Protocol,
    #[error("Submission outcome unknown")]
    Ambiguous,
    #[error("Mail account mismatch")]
    AccountMismatch,
    #[error("Sender no longer available")]
    SenderUnavailable,
    #[error("Cannot verify sender")]
    SenderCheckFailed,
    #[error("Mail address changed")]
    AddressChanged,
    #[error("Unsupported mail operation")]
    Unsupported,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub email: String,
    pub name: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDraft {
    pub id: String,
    pub revision: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentRetry {
    Strict,
    Arrivals,
    Headers,
    DeferPage,
}

impl ContentRetry {
    fn usable_body(self, result: Result<Option<Vec<u8>>>) -> Result<Option<Vec<u8>>> {
        match result {
            Err(e) if self.allows_headers() => match e {
                // A broken transfer can still have readable headers.
                Error::Server
                | Error::Protocol
                | Error::Forbidden
                | Error::Offline
                | Error::Invalid => Ok(None),
                _ => Err(e),
            },
            other => other,
        }
    }

    fn allows_headers(self) -> bool {
        self != Self::Strict
    }
}

pub struct Client<T = Http> {
    account: Account,
    transport: T,
    gmail_total: Option<u32>,
    // Graph folder IDs are mailbox-specific, including well-known folders. Custom
    // folders map to themselves once seen. Missing or hidden folders map to "".
    folder_ids: Mutex<HashMap<String, String>>,
    retry: ContentRetry,
    window: Option<search::Window>,
}

fn required<'a>(item: &'a Value, name: &str) -> Result<&'a str> {
    item.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Protocol)
}

fn gmail_submission_id(reply: &[u8]) -> Option<String> {
    // A typed response rejects duplicate IDs. Require an object because
    // serde also accepts a positional array for a struct.
    #[derive(Deserialize)]
    struct SentItem {
        id: String,
    }
    if !reply.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let item: SentItem = serde_json::from_slice(reply).ok()?;
    transport::valid_path_segment(&item.id).then_some(item.id)
}

fn strings(value: &Value) -> Result<Vec<String>> {
    value
        .as_array()
        .ok_or(Error::Protocol)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or(Error::Protocol))
        .collect()
}

/// Reads the reference to a stored draft. The write has already happened, so a
/// reply that makes no sense leaves its outcome open.
fn written(
    reply: &[u8],
    previous: Option<&RemoteDraft>,
    read: fn(&Value) -> Result<RemoteDraft>,
) -> Result<(RemoteDraft, Value)> {
    let item: Value = serde_json::from_slice(reply).map_err(|_| Error::Ambiguous)?;
    match read(&item) {
        Ok(saved) if previous.is_none_or(|p| p.id == saved.id) => Ok((saved, item)),
        _ => Err(Error::Ambiguous),
    }
}

/// A draft that vanished cannot be updated. Creating it again needs a decision.
fn vanished(e: Error) -> Error {
    if e == Error::NotFound {
        Error::Conflict
    } else {
        e
    }
}

/// Without a revision to compare, a conflict does not say what happened.
fn undecided(e: Error) -> Error {
    if e == Error::Conflict {
        Error::Ambiguous
    } else {
        e
    }
}

fn profile_with(
    t: &impl Transport,
    p: Provider,
    bind_subject: bool,
    known: Option<&str>,
) -> Result<(Profile, Option<u32>)> {
    let request = match p {
        Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
        Provider::Gmail => Request::endpoint(p, Method::GET, &["profile"])?,
        Provider::Graph => Request::endpoint(p, Method::GET, &[])?
            .query("$select", "id,displayName,mail,userPrincipalName"),
    };
    let v: Value = serde_json::from_slice(&transport::checked(t.execute(request)?)?)
        .map_err(|_| Error::Protocol)?;
    let profile = match p {
        Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
        Provider::Gmail => {
            let email = required(&v, "emailAddress")?.to_owned();
            // Workspace addresses can be reassigned. Get the immutable
            // subject from Google with exactly the same access token as
            // users.getProfile, never from an unverified local token.
            let id = if bind_subject {
                let url =
                    url::Url::parse(transport::GOOGLE_USERINFO).map_err(|_| Error::Invalid)?;
                let data = transport::checked(t.execute(Request::from_url(Method::GET, url))?)?;
                let info: Value = serde_json::from_slice(&data).map_err(|_| Error::Protocol)?;
                let id = required(&info, "sub")?;
                if id.len() > 255 || !id.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Error::Protocol);
                }
                id.into()
            } else {
                email.clone()
            };
            Profile {
                id,
                name: email.clone(),
                email,
            }
        }
        Provider::Graph => Profile {
            id: required(&v, "id")?.into(),
            email: required(&v, "mail")
                .or_else(|_| {
                    // A sign-in name alone cannot establish an SMTP address or
                    // authorize a rename. Only tolerate a match on an existing
                    // mailbox with an independently verified subject.
                    let upn = required(&v, "userPrincipalName")?;
                    if bind_subject && known.is_some_and(|old| old.eq_ignore_ascii_case(upn)) {
                        Ok(upn)
                    } else {
                        Err(Error::AccountMismatch)
                    }
                })?
                .into(),
            name: v["displayName"].as_str().unwrap_or("").into(),
        },
    };
    // External tenant guest UPNs are sign-in identifiers, not mailbox addresses.
    if p == Provider::Graph && profile.email.to_ascii_lowercase().contains("#ext#@") {
        return Err(Error::AccountMismatch);
    }
    mime::address(&profile.email).map_err(|_| Error::Protocol)?;
    // The Gmail profile is already fetched to check account identity.
    // A missing or malformed count must never prevent that check.
    let total = if p == Provider::Gmail {
        v.get("messagesTotal")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
    } else {
        None
    };
    Ok((profile, total))
}

impl Client<Http> {
    pub fn profile(provider: Provider, access_token: String) -> Result<Profile> {
        profile_with(&Http::new(provider, access_token)?, provider, true, None)
            .map(|(profile, _)| profile)
    }
    /// Checks the address only. Use `new_bound` once the profile ID is known.
    pub fn new(account: Account, access_token: String) -> Result<Self> {
        let http = Http::new(account.provider, access_token)?;
        Self::with_transport(account, http)
    }
    /// Limit every HTTP call, including profile checks, to a single wake window.
    pub fn background(
        account: Account,
        access_token: String,
        expected_profile_id: &str,
        deadline: std::time::Instant,
    ) -> Result<Self> {
        let mut http = Http::new(account.provider, access_token)?;
        http.deadline = Some(deadline);
        Self::with_transport_bound(account, http, expected_profile_id)
    }
    /// Bound the optional sender lookup without extending a wake deadline.
    pub fn discover_gmail_senders(&mut self, until: std::time::Instant) -> Result<Vec<String>> {
        let original = self.transport.deadline;
        self.transport.deadline = Some(original.map_or(until, |limit| limit.min(until)));
        let result = self.verified_gmail_aliases();
        self.transport.deadline = original;
        result
    }
    /// Loads the profile for this token and requires the stored profile ID as well as
    /// the account address. An address can be reassigned to another mailbox.
    pub fn new_bound(
        account: Account,
        access_token: String,
        expected_profile_id: &str,
    ) -> Result<Self> {
        let http = Http::new(account.provider, access_token)?;
        Self::with_transport_bound(account, http, expected_profile_id)
    }
}

impl<T: Transport> Client<T> {
    pub fn with_transport(account: Account, transport: T) -> Result<Self> {
        Self::connect(account, transport, None)
    }

    pub fn with_transport_bound(
        account: Account,
        transport: T,
        expected_profile_id: &str,
    ) -> Result<Self> {
        Self::connect(account, transport, Some(expected_profile_id))
    }

    fn connect(account: Account, transport: T, expected: Option<&str>) -> Result<Self> {
        if account.sample || account.id.is_empty() || expected.is_some_and(str::is_empty) {
            return Err(Error::AccountMismatch);
        }
        let (profile, gmail_total) = profile_with(
            &transport,
            account.provider,
            expected.is_some(),
            Some(&account.email),
        )?;
        let bound = expected.is_none_or(|id| profile.id == id);
        if !bound {
            return Err(Error::AccountMismatch);
        }
        if !profile.email.eq_ignore_ascii_case(&account.email) {
            return Err(if expected.is_some() {
                Error::AddressChanged
            } else {
                Error::AccountMismatch
            });
        }
        Ok(Self {
            account,
            transport,
            gmail_total,
            folder_ids: Mutex::default(),
            retry: ContentRetry::Strict,
            window: None,
        })
    }

    /// Number of messages reported by Gmail at the last account check.
    /// Only the listing and change cursors can establish coverage.
    pub fn gmail_message_total(&self) -> Option<u32> {
        self.gmail_total
    }

    /// Retry a repeatedly failed page. Keep verified headers when possible.
    /// Imports can also return IDs in Page.deferred for durable rechecking.
    pub fn skip_failing_content(mut self) -> Self {
        self.set_content_retry(true);
        self
    }

    /// Read one interactive search page. Each page gets a fresh budget for
    /// message bodies and can fall back to verified headers. After a successful
    /// call, save deferred_search_ids alongside the provider continuation.
    /// Resume those IDs before asking for the next page.
    pub fn for_search<'a>(
        &'a self,
        cancel: &'a std::sync::atomic::AtomicBool,
    ) -> Client<impl Transport + 'a> {
        Client {
            account: self.account.clone(),
            transport: transport::SearchTransport::new(&self.transport, cancel),
            gmail_total: self.gmail_total,
            folder_ids: Mutex::default(),
            retry: ContentRetry::Headers,
            window: Some(search::Window::new()),
        }
    }

    /// A client can serve multiple folders within one background refresh.
    pub fn set_content_retry(&mut self, repeated_failure: bool) {
        self.retry = if repeated_failure {
            ContentRetry::Headers
        } else {
            ContentRetry::Strict
        };
    }

    /// Use verified headers after two failures on this stream. If two more
    /// attempts fail, a successful list can advance even if every item on
    /// the page needs a separate, durable retry.
    pub fn set_import_attempt(&mut self, failures: u8) {
        self.retry = match failures {
            0..=1 => ContentRetry::Strict,
            2..=3 => ContentRetry::Headers,
            _ => ContentRetry::DeferPage,
        };
    }

    /// During an initial Gmail import, the next live changes check may be
    /// several pages away. Keep readable siblings on the first attempt.
    pub fn set_arrival_attempt(&mut self, failures: u8) {
        self.set_import_attempt(failures);
        if self.retry == ContentRetry::Strict && self.account.provider == Provider::Gmail {
            self.retry = ContentRetry::Arrivals;
        }
    }

    fn request(&self, method: Method, path: &[&str]) -> Result<Request> {
        Request::endpoint(self.account.provider, method, path)
    }

    fn response(&self, req: Request) -> Result<Response> {
        let read = req.method() == Method::GET;
        let reply = self.transport.execute(req).map_err(|error| match error {
            // Outside submission there is no delivery doubt to preserve.
            Error::NotConnected => Error::Offline,
            other => other,
        })?;
        // A 503 on one metadata read need not stop the entire mailbox,
        // unless the service explicitly asked us to back off. Never turn
        // an uncertain POST into permission to repeat it.
        if read
            && reply.status == 503
            && let Some(after) = reply.retry_after
        {
            return Err(Error::RateLimited {
                retry_after: after.max(1),
            });
        }
        Ok(reply)
    }

    fn bytes(&self, req: Request) -> Result<Vec<u8>> {
        transport::checked(self.response(req)?)
    }

    fn json(&self, req: Request) -> Result<Value> {
        serde_json::from_slice(&self.bytes(req)?).map_err(|_| Error::Protocol)
    }

    /// Loads the content of one message, or `None` if it has to be given up. Callers
    /// then load its metadata, which shows whether the message still exists.
    fn content(&self, req: Request) -> Result<Option<Vec<u8>>> {
        self.usable_body(self.transport.read_content(req))
    }

    fn usable_body(&self, result: Result<Option<Vec<u8>>>) -> Result<Option<Vec<u8>>> {
        self.retry.usable_body(result)
    }

    /// Retry a write only after an explicit refusal or proof it never left the device.
    fn submit(&self, req: Request) -> Result<Vec<u8>> {
        let response = self.transport.execute(req).map_err(|e| match e {
            Error::NotConnected => Error::Offline,
            Error::WindowClosed => e,
            _ => Error::Ambiguous,
        })?;
        transport::checked(response).map_err(|e| match e {
            Error::Unauthorized
            | Error::Forbidden
            | Error::RateLimited { .. }
            | Error::NotFound
            | Error::Conflict
            | Error::Invalid
            | Error::TooLarge => e,
            _ => Error::Ambiguous,
        })
    }

    pub fn folders(&self) -> Result<Vec<Folder>> {
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_folders(),
            Provider::Graph => self.graph_folders(),
        }
    }

    pub fn backfill(&self, folder: &str, next: Option<&str>, limit: u16) -> Result<Page> {
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => self.receive(next, limit).map(|pair| pair.0),
            Provider::Gmail => self.gmail_list(None, next, limit.clamp(1, 100)),
            Provider::Graph => self.graph_delta(folder, None, next, limit.clamp(1, 100)),
        }
    }

    pub fn changes(
        &self,
        folder: &str,
        cursor: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<Page> {
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => {
                self.receive(next.or(cursor), limit).map(|pair| pair.0)
            }
            Provider::Gmail => self
                .gmail_history(cursor.ok_or(Error::Expired)?, next, limit)
                .map(|(page, _)| page),
            Provider::Graph => self.graph_delta(folder, cursor, next, limit.clamp(1, 100)),
        }
    }

    pub fn search(&self, query: &str, next: Option<&str>, limit: u16) -> Result<Page> {
        Ok(self.search_with_coverage(query, next, limit)?.0)
    }

    /// Searches like `search` and reports what the results leave out. `limited` is
    /// decided on the last page. Pass `next` back unchanged, it carries the count.
    pub fn search_with_coverage(
        &self,
        query: &str,
        next: Option<&str>,
        limit: u16,
    ) -> Result<(Page, Coverage)> {
        self.search_collection(query, None, next, limit)
    }

    /// For a mixed Graph query, restrict the message collection before the
    /// service applies its result ceiling. Other providers encode the folder
    /// in their search syntax and must leave this parameter empty.
    pub fn search_collection(
        &self,
        query: &str,
        folder: Option<&str>,
        next: Option<&str>,
        limit: u16,
    ) -> Result<(Page, Coverage)> {
        if query.trim().is_empty() || query.len() > 4096 || query.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        if folder.is_some() && self.account.provider != Provider::Graph {
            return Err(Error::Unsupported);
        }
        let limit = limit.clamp(1, 100);
        let (page, limited) = match self.account.provider {
            Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
            Provider::Gmail => (self.gmail_list(Some(query), next, limit)?, false),
            Provider::Graph => self.graph_search(query, folder, next, limit)?,
        };
        let coverage = Coverage {
            limited,
            ..Coverage::of(&page)
        };
        Ok((page, coverage))
    }

    /// Loads one message. A placeholder means that its content is still unavailable.
    pub fn message(&self, id: &str) -> Result<Message> {
        let mut message = match self.account.provider {
            Provider::Imap | Provider::Pop3 => self.protocol()?.find(&self.account.id, id),
            Provider::Gmail => self.gmail_message(id),
            Provider::Graph => self.graph_message(id),
        }?;
        if self.account.provider.is_standard() {
            // Match the normal page path. A provider-local UID is not a thread.
            message.thread_id.clear();
        }
        Ok(coverage::Budget::default().admit(message))
    }

    /// Repair a queued provider ID independently of the preceding page's
    /// retry mode. A failed transfer stays queued until a later attempt.
    pub fn recheck_message(&self, id: &str) -> Result<Message> {
        let message = match self.account.provider {
            Provider::Gmail => self.gmail_recheck(id)?,
            Provider::Graph => self.graph_recheck(id)?,
            Provider::Imap | Provider::Pop3 => return self.message(id),
        };
        Ok(coverage::Budget::default().admit(message))
    }

    /// Check before selecting an optional repair after a Gmail history page.
    pub fn can_recheck_during_import(&self) -> bool {
        self.import_retry_deadline(std::time::Instant::now())
            .is_ok()
    }

    fn import_retry_deadline(&self, now: std::time::Instant) -> Result<std::time::Instant> {
        use std::time::Duration;

        if self.account.provider != Provider::Gmail || self.window.is_some() {
            return Err(Error::Unsupported);
        }
        // Leave at least a second of the wake for work after the repair.
        if self
            .transport
            .background_deadline()
            .is_some_and(|end| end.saturating_duration_since(now) < Duration::from_secs(3))
        {
            return Err(Error::WindowClosed);
        }
        Ok(now + Duration::from_secs(2))
    }

    /// Recheck one missing Gmail message during import. The wake may have become too short
    /// since selection, in which case no GET is sent.
    pub fn recheck_during_import(&self, id: &str) -> Result<Message> {
        let deadline = self.import_retry_deadline(std::time::Instant::now())?;
        let message = self.gmail_recheck_until(id, Some(deadline))?;
        Ok(coverage::Budget::default().admit(message))
    }

    /// Spend the entire import retry window on one Gmail metadata GET.
    pub fn recheck_headers_during_import(&self, id: &str) -> Result<Message> {
        let deadline = self.import_retry_deadline(std::time::Instant::now())?;
        let message = self.gmail_recheck_headers_until(id, Some(deadline))?;
        Ok(coverage::Budget::default().admit(message))
    }

    pub fn mutate(&self, id: &str, op: &Mutation) -> Result<()> {
        self.mutate_with_id(id, op).map(drop)
    }

    /// Moving a message between IMAP folders changes the server's UID.
    pub fn mutate_with_id(&self, id: &str, op: &Mutation) -> Result<Option<String>> {
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => self.protocol()?.change(id, op),
            Provider::Gmail => self.gmail_mutate(id, op).map(|()| None),
            Provider::Graph => self.graph_mutate(id, op).map(|()| None),
        }
    }

    /// Creates a draft, or replaces the revision in `previous`. After `Ambiguous` the
    /// draft may exist. Look for it with `find_draft` before creating another one.
    pub fn save_draft(
        &self,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        previous: Option<&RemoteDraft>,
    ) -> Result<RemoteDraft> {
        self.save_draft_from(&self.account.email, draft, parent, internet_id, previous)
    }

    pub fn save_draft_from(
        &self,
        sender: &str,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        previous: Option<&RemoteDraft>,
    ) -> Result<RemoteDraft> {
        // Provider draft reconciliation requires a single editable text part.
        // Keep formatting locally and include link targets in the provider copy.
        let mirror;
        let draft = if draft.formatting.is_empty() {
            draft
        } else {
            mirror = Draft {
                body: draft.plain_body().ok_or(Error::Invalid)?.into_owned(),
                formatting: vec![],
                ..draft.clone()
            };
            &mirror
        };
        let raw = outgoing_from(
            &self.account,
            sender,
            draft,
            parent,
            internet_id,
            &DeliveryOptions::default(),
        )?;
        self.check_sender(sender)?;
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_save(draft, parent, raw, previous),
            Provider::Graph => self.graph_save(draft, internet_id, raw, previous),
        }
    }

    /// Finds the draft saved with this Message-ID. `Conflict` means that several exist.
    /// `None` does not prove that a write failed. A message that is being sent can
    /// look like a draft, so finish or reconcile a send with the same ID first.
    pub fn find_draft(&self, internet_id: &str) -> Result<Option<RemoteDraft>> {
        let mut found = self.find_drafts(internet_id)?;
        if found.len() > 1 {
            return Err(Error::Conflict);
        }
        Ok(found.pop())
    }

    /// Lists every draft with this Message-ID, to compare and remove duplicates.
    pub fn find_drafts(&self, internet_id: &str) -> Result<Vec<RemoteDraft>> {
        let id = mime::message_id(internet_id)?;
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_find(id),
            Provider::Graph => self.graph_find(id),
        }
    }

    /// Returns the current revision of a known draft, even if its Message-ID changed.
    /// `None` means that it was sent, moved to trash or deleted.
    pub fn refresh_draft(&self, reference: &RemoteDraft) -> Result<Option<RemoteDraft>> {
        self.draft_by_id(&reference.id)
    }

    /// Like refresh_draft, but a known draft that has become a sent message
    /// must interrupt delivery, even after a previously reviewed deletion.
    pub fn refresh_before_send(&self, reference: &RemoteDraft) -> Result<Option<RemoteDraft>> {
        if self.account.provider == Provider::Graph {
            return self.graph_refresh(&reference.id, true);
        }
        self.refresh_draft(reference)
    }

    pub fn draft_by_id(&self, id: &str) -> Result<Option<RemoteDraft>> {
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_refresh(id),
            Provider::Graph => self.graph_refresh(id, false),
        }
    }

    /// Loads exactly the referenced revision, or fails with `Conflict`. Recipients
    /// without an address and files that cannot be copied byte for byte are
    /// `Unsupported`. The local ID, revision and schedule are left for the caller.
    /// HTML becomes text, so saving the result removes its formatting.
    pub fn get_draft(&self, reference: &RemoteDraft) -> Result<Draft> {
        self.read_draft(reference, drafts::Purpose::Import)
    }

    /// Read a changed revision before adopting it as our own. Changes outside
    /// the plain editor's representation are conflicts, even if its text is the same.
    pub fn draft_for_comparison(
        &self,
        reference: &RemoteDraft,
        parent: Option<&Message>,
    ) -> Result<Draft> {
        self.compare_draft_copy(reference, reply_stamp(parent)?)
    }

    /// As above, using only a fingerprint once the original reply is gone.
    pub fn compare_draft_copy(&self, reference: &RemoteDraft, stamp: [u8; 32]) -> Result<Draft> {
        self.compare_draft_from(reference, stamp, &self.account.email)
    }

    /// Compare against the original sender, even after its grant was revoked.
    /// Reading a revision never gives permission to submit it.
    pub fn compare_draft_from(
        &self,
        reference: &RemoteDraft,
        stamp: [u8; 32],
        sender: &str,
    ) -> Result<Draft> {
        if self.account.provider != Provider::Gmail
            && !self.account.email.eq_ignore_ascii_case(sender)
        {
            return Err(Error::AccountMismatch);
        }
        mime::address(sender)?;
        self.read_draft(reference, drafts::Purpose::Compare(stamp, sender))
    }

    fn read_draft(&self, reference: &RemoteDraft, purpose: drafts::Purpose<'_>) -> Result<Draft> {
        let draft = match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_get(reference, purpose),
            Provider::Graph => self.graph_get(reference, purpose),
        }?;
        drafts::checked(&self.account, draft)
    }

    /// Deletes the referenced revision. This can be repeated after `Ambiguous`,
    /// because a changed draft is kept and a missing one counts as deleted.
    pub fn delete_draft(&self, previous: &RemoteDraft) -> Result<()> {
        self.delete_existing_draft(previous).map(|_| ())
    }

    /// True only for a successful DELETE. Absence on lookup may instead
    /// mean another client already submitted the draft.
    pub fn delete_existing_draft(&self, previous: &RemoteDraft) -> Result<bool> {
        let result = match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_delete(previous),
            Provider::Graph => self.graph_delete(previous),
        };
        match result {
            Err(Error::NotFound) => Ok(false),
            other => other.map(|()| true),
        }
    }

    /// Submits once. After `Ambiguous` the message may be on its way.
    pub fn send(&self, draft: &Draft, parent: Option<&Message>, internet_id: &str) -> Result<()> {
        self.send_with_options(draft, parent, internet_id, &DeliveryOptions::default())
    }

    pub fn send_with_options(
        &self,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
    ) -> Result<()> {
        self.send_from(&self.account.email, draft, parent, internet_id, options)
    }

    pub fn send_from(
        &self,
        sender: &str,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
    ) -> Result<()> {
        self.send_from_checked(sender, draft, parent, internet_id, options, || {
            Ok(None::<()>)
        })
        .map(drop)
    }

    /// Finish preparing the request, including any send-as lookup, before
    /// the caller checks the remote draft. Some(reason) prevents submission.
    /// No other provider request comes between the check and the send.
    pub fn send_from_checked<R>(
        &self,
        sender: &str,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
        before_submit: impl FnOnce() -> Result<Option<R>>,
    ) -> Result<Option<R>> {
        self.submit_from_checked(sender, draft, parent, internet_id, options, before_submit)
            .map(|outcome| match outcome {
                Submission::Held(reason) => Some(reason),
                Submission::Accepted { .. } => None,
            })
    }

    /// Like [`Self::send_from_checked`], retaining Gmail's message ID when
    /// supplied. The ID alone does not verify the contents of a Sent copy.
    pub fn submit_from_checked<R>(
        &self,
        sender: &str,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
        before_submit: impl FnOnce() -> Result<Option<R>>,
    ) -> Result<Submission<R>> {
        if [&draft.to, &draft.cc, &draft.bcc]
            .iter()
            .all(|s| s.trim().is_empty())
        {
            return Err(Error::Invalid);
        }
        if self.account.provider.is_standard() {
            if draft.account_id != self.account.id
                || !sender.eq_ignore_ascii_case(&self.account.email)
                || parent.is_some_and(|p| p.account_id != self.account.id)
            {
                return Err(Error::AccountMismatch);
            }
            let protocol = self.protocol()?;
            if let Some(reason) = before_submit()? {
                return Ok(Submission::Held(reason));
            }
            protocol.submit(&self.account, draft, parent, internet_id, options)?;
            return Ok(Submission::Accepted { provider_id: None });
        }
        let raw = outgoing_from(&self.account, sender, draft, parent, internet_id, options)?;
        self.check_sender(sender)?;
        let req = match self.account.provider {
            Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
            Provider::Gmail => self.gmail_send_request(draft, parent, raw)?,
            Provider::Graph => self.graph_send_request(raw)?,
        };
        if let Some(reason) = before_submit()? {
            return Ok(Submission::Held(reason));
        }
        let reply = self.submit(req).map_err(undecided)?;
        let provider_id = if self.account.provider == Provider::Gmail {
            gmail_submission_id(&reply)
        } else {
            None
        };
        Ok(Submission::Accepted { provider_id })
    }

    /// Check what became of a missing draft, including a copy already moved
    /// out of Sent. An unavailable or inconsistent hit must stop submission.
    pub fn sent_draft_copy(
        &self,
        internet_id: &str,
        sender: &str,
        immutable: Option<&str>,
        search: SentSearch<'_>,
    ) -> Result<SentLookup<Message>> {
        let hit = if self.account.provider == Provider::Graph {
            self.graph_reconcile(
                mime::message_id(internet_id)?,
                graph::Lookup::Original(sender),
            )?
        } else {
            match self.locate_submission(internet_id, sender, Some(search))? {
                SentLookup::Continue(more) => return Ok(SentLookup::Continue(more)),
                SentLookup::Found(hit) => Some(hit),
                SentLookup::Inconclusive(p) => return Ok(SentLookup::Inconclusive(p)),
                SentLookup::Missing(p) => return Ok(SentLookup::Missing(p)),
            }
        };
        // Only Graph uses the same provider ID for a draft and its sent copy.
        let immutable = immutable.filter(|_| self.account.provider == Provider::Graph);
        let Some(uid) = hit.as_deref().or(immutable) else {
            return Ok(SentLookup::Missing(SentProgress::default()));
        };
        let message = match self.account.provider {
            Provider::Graph => {
                let Some(found) =
                    self.graph_sent_item(uid, hit.as_ref().map(|_| internet_id), sender)?
                else {
                    return Ok(SentLookup::Missing(SentProgress::default()));
                };
                coverage::Budget::default().admit(found)
            }
            Provider::Gmail if hit.is_some() => {
                // Reconciliation verified Message-ID or X-Google-Original-Message-ID
                // against this exact Gmail ID. The raw MIME may only show the new one.
                let found = self.message(uid).map_err(|e| {
                    if e == Error::NotFound {
                        Error::Ambiguous
                    } else {
                        e
                    }
                })?;
                if !found.labels.iter().any(|label| label == "SENT")
                    || found.labels.iter().any(|label| label == "DRAFT")
                {
                    return Err(Error::Ambiguous);
                }
                found
            }
            _ => return Err(Error::Unsupported),
        };
        if message.id != uid || message.account_id != self.account.id {
            return Err(Error::AccountMismatch);
        }
        if !message.from.eq_ignore_ascii_case(sender) {
            return Err(Error::Ambiguous);
        }
        Ok(SentLookup::Found(message))
    }

    /// Graph draft inspection can involve MIME and folder requests after
    /// the metadata read. Recheck the revision immediately before POST.
    pub fn verify_before_send(&self, latest: &RemoteDraft) -> Result<()> {
        match self.account.provider {
            Provider::Graph => self.graph_still_draft(latest),
            Provider::Gmail => Ok(()),
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
        }
    }

    /// Looks for a sent message. `None` never proves that it was not sent.
    pub fn reconcile(&self, internet_id: &str) -> Result<Option<String>> {
        self.reconcile_from(internet_id, &self.account.email)
    }

    /// A matching message sent as another address is a reason to stop.
    /// It cannot confirm delivery or justify a second submission.
    pub fn reconcile_from(&self, internet_id: &str, sender: &str) -> Result<Option<String>> {
        self.locate_submission(internet_id, sender, None)?
            .complete()
    }

    /// A user is about to submit again. A partial search cannot safely
    /// rule out a rewritten Message-ID from the earlier attempt.
    pub fn reconcile_before_retry(
        &self,
        internet_id: &str,
        sender: &str,
    ) -> Result<Option<String>> {
        self.locate_submission(internet_id, sender, Some(SentSearch::default()))?
            .complete()
    }

    /// Uses the historical From address recorded with a durable attempt.
    /// A primary address change never authorizes sending as the old address.
    /// All lookups still use the current mailbox connection.
    pub fn reconcile_attempt(
        &self,
        internet_id: &str,
        sender: &str,
        search: SentSearch<'_>,
    ) -> Result<SentLookup<String>> {
        if self.account.provider == Provider::Graph {
            return self
                .graph_reconcile(
                    mime::message_id(internet_id)?,
                    graph::Lookup::Submission(sender),
                )
                .map(SentLookup::from);
        }
        self.locate_submission(internet_id, sender, Some(search))
    }

    fn locate_submission(
        &self,
        internet_id: &str,
        sender: &str,
        search: Option<SentSearch<'_>>,
    ) -> Result<SentLookup<String>> {
        let id = mime::message_id(internet_id)?;
        let alias = (!sender.eq_ignore_ascii_case(&self.account.email)).then_some(sender);
        if alias.is_some() && self.account.provider != Provider::Gmail {
            return Err(Error::AccountMismatch);
        }
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Ok(SentLookup::Missing(SentProgress::default())),
            Provider::Gmail => self.gmail_reconcile(id, sender, search),
            Provider::Graph => self
                .graph_reconcile(
                    id,
                    search.map_or(graph::Lookup::Observe, |_| {
                        graph::Lookup::Submission(sender)
                    }),
                )
                .map(SentLookup::from),
        }
    }
}
