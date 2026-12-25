//! Blocking direct-to-provider mail adapters. See the crate README for persistence semantics.
#![forbid(unsafe_code)]
mod coverage;
mod drafts;
mod gmail;
mod graph;
pub mod inference;
mod mime;
pub mod opens;
pub mod standard;
mod transport;

pub use coverage::{BODY_UNAVAILABLE, Coverage, body_unavailable};
pub use drafts::{reply_stamp, same_draft, same_envelope};
pub use graph::MessageFilter;
pub use mime::{
    DeliveryOptions, html_to_text, outgoing, outgoing_from, outgoing_with_options, parse_mime,
};
pub use transport::{Http, Method, Request, Response, Transport};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use spoke_model::{Account, Draft, Message, Mutation, Page, Provider};
use std::{collections::HashMap, sync::Mutex};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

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

pub struct Client<T = Http> {
    account: Account,
    transport: T,
    // Graph folder IDs are mailbox-specific, including well-known folders. Custom
    // folders map to themselves once seen. Missing or hidden folders map to "".
    folder_ids: Mutex<HashMap<String, String>>,
    skip_failing: bool,
}

fn required<'a>(item: &'a Value, name: &str) -> Result<&'a str> {
    item.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Protocol)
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
) -> Result<Profile> {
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
    Ok(profile)
}

impl Client<Http> {
    pub fn profile(provider: Provider, access_token: String) -> Result<Profile> {
        profile_with(&Http::new(provider, access_token)?, provider, true, None)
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
        let profile = profile_with(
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
            folder_ids: Mutex::default(),
            skip_failing: false,
        })
    }

    /// Also returns a placeholder when the content of one message keeps failing for
    /// an unknown reason while its metadata loads. The provider may still recover,
    /// so use this for a single page that has failed repeatedly, not by default.
    pub fn skip_failing_content(mut self) -> Self {
        self.set_content_retry(true);
        self
    }

    /// A client can serve multiple folders within one background refresh.
    pub fn set_content_retry(&mut self, repeated_failure: bool) {
        self.skip_failing = repeated_failure;
    }

    fn request(&self, method: Method, path: &[&str]) -> Result<Request> {
        Request::endpoint(self.account.provider, method, path)
    }

    fn bytes(&self, req: Request) -> Result<Vec<u8>> {
        let reply = self.transport.execute(req).map_err(|error| match error {
            // Outside submission there is no delivery doubt to preserve.
            Error::NotConnected => Error::Offline,
            other => other,
        })?;
        transport::checked(reply)
    }

    fn json(&self, req: Request) -> Result<Value> {
        serde_json::from_slice(&self.bytes(req)?).map_err(|_| Error::Protocol)
    }

    /// Loads the content of one message, or `None` if it has to be given up. Callers
    /// then load its metadata, which shows whether the message still exists.
    fn content(&self, req: Request) -> Result<Option<Vec<u8>>> {
        match transport::content(self.transport.execute(req)) {
            Err(e) if self.skip_failing => match e {
                // A broken transfer can still have readable headers. The
                // metadata request must succeed before advancing the cursor.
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
            Provider::Graph => self.graph_delta(folder, next, limit.clamp(1, 100)),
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
            Provider::Gmail => {
                self.gmail_history(cursor.ok_or(Error::Expired)?, next, limit.clamp(1, 100))
            }
            Provider::Graph => self.graph_delta(folder, next.or(cursor), limit.clamp(1, 100)),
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
        if query.trim().is_empty() || query.len() > 4096 || query.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        let limit = limit.clamp(1, 100);
        let (page, limited) = match self.account.provider {
            Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
            Provider::Gmail => (self.gmail_list(Some(query), next, limit)?, false),
            Provider::Graph => self.graph_search(query, next, limit)?,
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
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_refresh(&reference.id),
            Provider::Graph => self.graph_refresh(&reference.id),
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
        let result = match self.account.provider {
            Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
            Provider::Gmail => self.gmail_delete(previous),
            Provider::Graph => self.graph_delete(previous),
        };
        match result {
            Err(Error::NotFound) => Ok(()),
            other => other,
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
            return self
                .protocol()?
                .submit(&self.account, draft, parent, internet_id, options);
        }
        let raw = outgoing_from(&self.account, sender, draft, parent, internet_id, options)?;
        self.check_sender(sender)?;
        let req = match self.account.provider {
            Provider::Imap | Provider::Pop3 => return Err(Error::Unsupported),
            Provider::Gmail => self.gmail_send_request(draft, parent, raw)?,
            Provider::Graph => self.graph_send_request(raw)?,
        };
        self.submit(req).map(drop).map_err(undecided)
    }

    /// Looks for a sent message. `None` never proves that it was not sent.
    pub fn reconcile(&self, internet_id: &str) -> Result<Option<String>> {
        self.reconcile_from(internet_id, &self.account.email)
    }

    /// A matching message sent as another address is a reason to stop.
    /// It cannot confirm delivery or justify a second submission.
    pub fn reconcile_from(&self, internet_id: &str, sender: &str) -> Result<Option<String>> {
        let id = mime::message_id(internet_id)?;
        let alias = (!sender.eq_ignore_ascii_case(&self.account.email)).then_some(sender);
        if alias.is_some() && self.account.provider != Provider::Gmail {
            return Err(Error::AccountMismatch);
        }
        match self.account.provider {
            Provider::Imap | Provider::Pop3 => Ok(None),
            Provider::Gmail => self.gmail_reconcile(id, sender),
            Provider::Graph => self.graph_reconcile(id),
        }
    }
}
