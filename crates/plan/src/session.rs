//! One stored ChatGPT connection: its credentials, models, and requests.

use crate::{
    AccountKind, ApprovedSample, CancelToken, ConnectionId, Draft, Error, ErrorKind, Event, HostId,
    LocalAccount, Result, SampleGoal, SamplePreview, SampleThread, SecretBytes, UsageControls,
    UsageSnapshot,
    client::Core,
    endpoints,
    error::{HttpDetail, api_error},
    host::random_id,
    lock,
    oidc::{Caller, Identity, Issued, grants_plan_use},
    sample::{DRAFT_OUTPUT_BYTES, PROBE_OUTPUT_BYTES, body, probe_body, sample_body},
    secret::Secret,
    stream::{self, Completed},
    transport::{Limits, Request, Response, read_all},
    usage::{TokenUsage, Usage},
};
use http::{
    HeaderMap, HeaderValue, Method,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, mpsc},
    thread,
};
use zeroize::Zeroizing;

const RECORD_VERSION: u32 = 1;
/// Renew this long before an access token expires.
const RENEW_EARLY_SECS: i64 = 5 * 60;
/// How long an unapproved preview stays valid.
const APPROVAL_SECS: i64 = 5 * 60;
const MAX_PREVIEWS: usize = 16;

/// What the secret store holds for one connection.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    version: u32,
    connection: ConnectionId,
    account: LocalAccount,
    host_id: HostId,
    pub(crate) client_id: String,
    /// Set by the first verified sign-in and never replaced by another account.
    pub(crate) identity: Option<Identity>,
    pub(crate) session: Option<Tokens>,
    /// The one-time "You're using your ChatGPT plan" message was due.
    plan_welcomed: bool,
}

/// One token set. Always replaced as a whole.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Tokens {
    access: Secret,
    refresh: Option<Secret>,
    /// The verified ID token, kept only as a later sign-in hint.
    pub(crate) id_token: Secret,
    scopes: Vec<String>,
    saved_at: i64,
    expires_at: i64,
    earliest_refresh_at: Option<i64>,
}

impl Tokens {
    pub(crate) fn new(issued: Issued, id_token: Secret, now: i64) -> Self {
        let expires_at = now.saturating_add(issued.expires_in);
        Self {
            access: issued.access,
            refresh: issued.refresh,
            id_token,
            // Missing scopes mean no plan use. Never assume a grant.
            scopes: issued.scopes.unwrap_or_default(),
            saved_at: now,
            expires_at,
            // The format is undocumented, so use it only when it can be a
            // Unix time inside this token's life.
            earliest_refresh_at: issued
                .earliest_refresh_at
                .filter(|at| (now..=expires_at).contains(at)),
        }
    }

    /// Replace everything a renewal returns. RFC 6749 says an omitted scope or
    /// refresh token is unchanged.
    fn rotated(&self, issued: Issued, now: i64) -> Self {
        let next = Issued {
            refresh: issued.refresh.or_else(|| self.refresh.clone()),
            scopes: issued.scopes.or_else(|| Some(self.scopes.clone())),
            ..issued
        };
        Self::new(next, self.id_token.clone(), now)
    }

    fn may_renew(&self, now: i64) -> bool {
        self.earliest_refresh_at.is_none_or(|at| now >= at)
    }

    fn should_renew(&self, now: i64) -> bool {
        now >= self.expires_at || (now >= self.expires_at - RENEW_EARLY_SECS && self.may_renew(now))
    }

    fn plan_use(&self) -> bool {
        grants_plan_use(&self.scopes)
    }
}

impl Record {
    pub(crate) fn new(
        connection: ConnectionId,
        account: LocalAccount,
        host_id: HostId,
        client_id: String,
    ) -> Self {
        Self {
            version: RECORD_VERSION,
            connection,
            account,
            host_id,
            client_id,
            identity: None,
            session: None,
            plan_welcomed: false,
        }
    }

    fn seal(&self) -> Result<SecretBytes> {
        serde_json::to_vec(self)
            .map(SecretBytes::new)
            .map_err(|_| Error::because(ErrorKind::SecretStore, "encode"))
    }

    /// Open a stored record for exactly this connection and account.
    pub(crate) fn open(
        bytes: &SecretBytes,
        connection: &ConnectionId,
        account: &LocalAccount,
        host_id: &HostId,
    ) -> Result<Self> {
        let mut record: Self = serde_json::from_slice(bytes.expose())
            .map_err(|_| Error::because(ErrorKind::SecretStore, "decode"))?;
        if record.version != RECORD_VERSION {
            return Err(Error::because(ErrorKind::SecretStore, "version"));
        }
        if record.connection != *connection || record.account != *account {
            return Err(Error::new(ErrorKind::BindingMismatch));
        }
        if record.host_id != *host_id {
            // The record was copied from another device. That device owns the
            // rotating session, so keep only the reusable registration.
            record.session = None;
            record.host_id = host_id.clone();
        }
        Ok(record)
    }
}

/// What a connection can do right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    /// Registered, without a usable session.
    SignedOut,
    /// Signed in, but plan use was not granted.
    PlanAccessMissing,
    /// Signed in with plan use granted. Model access still needs a check.
    Ready,
}

/// Display facts about a connection. Contains no credentials.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionInfo {
    /// Save this with the Spoke account.
    pub id: ConnectionId,
    /// Owning Spoke account.
    pub account: LocalAccount,
    /// Email, name, or a generic label.
    pub label: String,
    /// Four characters that tell apart registrations sharing one email, such
    /// as two workspaces.
    pub tag: String,
    /// Email from the verified ID token.
    pub email: Option<String>,
    /// Whether OpenAI verified that email.
    pub email_verified: bool,
    /// Display name from the verified ID token.
    pub name: Option<String>,
    /// What is possible now.
    pub status: ConnectionStatus,
}

impl std::fmt::Debug for ConnectionInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionInfo")
            .field("id", &self.id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// A model offered to this account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// Value to pass back to this crate.
    pub slug: String,
    /// Name to show.
    pub display_name: String,
}

/// An entry in the account's current model list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedModel {
    /// Requested model name.
    pub slug: String,
    /// Display label from the model list.
    pub name: String,
    /// Whether a test succeeded and still applies.
    pub verified: bool,
    /// Model that answered the test, if still verified.
    pub served_model: Option<String>,
}

/// Result of a successful access check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerifiedModel {
    /// The model that was requested.
    pub slug: String,
    /// The model the service reported, which may be a dated version.
    pub served_model: Option<String>,
    /// Unix time of the check.
    pub verified_at: i64,
    /// Reported token counts.
    pub tokens: Option<TokenUsage>,
}

pub(crate) fn is_slug(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
}

/// Read the catalog, keeping the service's order.
fn read_models(body: &[u8]) -> Result<Vec<Model>> {
    let invalid = || Error::because(ErrorKind::Protocol, "models");
    let body: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let mut seen = HashSet::new();
    let models = body["models"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|model| model["visibility"] == "list")
        // One malformed entry should not hide the rest.
        .filter_map(|model| {
            let slug = model["slug"].as_str().filter(|slug| is_slug(slug))?;
            let name = model["display_name"].as_str()?.trim();
            let shown =
                (1..=120).contains(&name.chars().count()) && !name.chars().any(char::is_control);
            (shown && seen.insert(slug.to_owned())).then(|| Model {
                slug: slug.to_owned(),
                display_name: name.to_owned(),
            })
        })
        .collect();
    Ok(models)
}

pub(crate) struct State {
    pub(crate) record: Record,
    /// The store does not have the newest record yet.
    unsaved: bool,
    /// The user removed this connection. It can never be written again.
    removed: bool,
    /// Sign-out has started.
    closing: bool,
    /// A model request is running.
    busy: bool,
    /// Cancels everything running on this connection.
    stop: CancelToken,
    models: Option<Vec<Model>>,
    // Each allocation belongs to one live connection and one uninterrupted
    // verification. Rechecking a removed slug cannot revive an old preview.
    verified: HashMap<String, Arc<str>>,
    previews: HashMap<String, SamplePreview>,
    usage: Usage,
}

pub(crate) struct Connection {
    pub(crate) id: ConnectionId,
    pub(crate) state: Mutex<State>,
    /// Held while tokens change, so two renewals cannot spend one refresh
    /// token.
    rotation: Mutex<()>,
    /// Held from reading the record until the store has it, so an older copy
    /// can never overwrite a newer one.
    writing: Mutex<()>,
}

impl Connection {
    pub(crate) fn new(record: Record) -> Self {
        Self {
            id: record.connection.clone(),
            state: Mutex::new(State {
                record,
                unsaved: false,
                removed: false,
                closing: false,
                busy: false,
                stop: CancelToken::new(),
                models: None,
                verified: HashMap::new(),
                previews: HashMap::new(),
                usage: Usage::default(),
            }),
            rotation: Mutex::new(()),
            writing: Mutex::new(()),
        }
    }

    pub(crate) fn belongs_to(&self, account: &LocalAccount) -> bool {
        lock(&self.state).record.account == *account
    }

    /// Invalidate only an unverified in-memory registration. Serializing
    /// with install prevents a late callback from recreating it after removal.
    pub(crate) fn discard_unverified(&self, account: &LocalAccount) -> bool {
        let _writing = lock(&self.writing);
        let mut state = lock(&self.state);
        if state.record.account != *account
            || state.record.identity.is_some()
            || state.record.session.is_some()
            || state.unsaved
            || state.closing
        {
            return false;
        }
        state.removed = true;
        true
    }

    pub(crate) fn info(&self) -> ConnectionInfo {
        self.info_from(&lock(&self.state))
    }

    fn info_from(&self, state: &State) -> ConnectionInfo {
        let record = &state.record;
        let identity = record.identity.as_ref();
        let email = identity.and_then(|identity| identity.email.clone());
        let name = identity.and_then(|identity| identity.name.clone());
        let skip = record.client_id.chars().count().saturating_sub(4);
        ConnectionInfo {
            id: self.id.clone(),
            account: record.account.clone(),
            label: email
                .clone()
                .or_else(|| name.clone())
                .unwrap_or_else(|| "ChatGPT account".into()),
            tag: record.client_id.chars().skip(skip).collect(),
            email,
            email_verified: identity.is_some_and(|identity| identity.email_verified),
            name,
            status: match &record.session {
                _ if state.closing => ConnectionStatus::SignedOut,
                None => ConnectionStatus::SignedOut,
                Some(tokens) if tokens.plan_use() => ConnectionStatus::Ready,
                Some(_) => ConnectionStatus::PlanAccessMissing,
            },
        }
    }

    fn sign_in_required(&self) -> Error {
        Error::new(ErrorKind::SignInRequired).on(&self.id)
    }

    /// Drop everything that belonged to the previous session.
    fn reset(state: &mut State) {
        state.models = None;
        state.invalidate_checks();
        state.usage.resume();
    }
}

impl State {
    /// A sign-in can replace the stop signal just before cancelling the old
    /// one. Never apply a late result to the replacement login.
    fn check_login(&self, stop: &CancelToken) -> Result<()> {
        if !self.stop.same_signal(stop) {
            return Err(Error::new(ErrorKind::Cancelled));
        }
        Ok(())
    }

    fn invalidate_checks(&mut self) {
        self.verified.clear();
        self.previews.clear();
    }
}

/// Whether OpenAI confirmed that the session was revoked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Revocation {
    /// OpenAI confirmed it.
    Confirmed,
    /// There was no renewable session to revoke.
    NotNeeded,
    /// Local tokens are gone, but OpenAI did not confirm. Tell the user, and
    /// point them to the app list in ChatGPT settings.
    Unconfirmed,
}

impl Core {
    fn save(&self, connection: &Connection) -> Result<()> {
        let _writing = lock(&connection.writing);
        let sealed = {
            let mut state = lock(&connection.state);
            if state.removed {
                return Err(Error::new(ErrorKind::UnknownConnection));
            }
            let sealed = state.record.seal()?;
            state.unsaved = false;
            sealed
        };
        self.store
            .save(connection.id.as_str(), &sealed)
            .map_err(|_| {
                lock(&connection.state).unsaved = true;
                Error::because(ErrorKind::SecretStore, "save")
            })
    }

    /// Delete the stored record for good.
    pub(crate) fn remove(&self, connection: &Connection) -> Result<()> {
        let _writing = lock(&connection.writing);
        self.store
            .remove(connection.id.as_str())
            .map_err(|_| Error::because(ErrorKind::SecretStore, "remove"))?;
        lock(&connection.state).removed = true;
        Ok(())
    }

    /// Finish a write that failed earlier before doing anything else.
    fn flush(&self, connection: &Connection) -> Result<()> {
        if lock(&connection.state).unsaved {
            self.save(connection)
        } else {
            Ok(())
        }
    }

    /// Put a verified sign-in into effect. Returns whether to show the
    /// one-time plan message. The previous session stays if this fails.
    pub(crate) fn install(
        &self,
        connection: &Connection,
        identity: Identity,
        tokens: Tokens,
    ) -> Result<bool> {
        // A rejected exchange must not revoke a grant shared with a valid
        // connection. Other mailboxes and processes may have it open.
        let _rotation = lock(&connection.rotation);
        let _writing = lock(&connection.writing);
        let mut next = {
            let state = lock(&connection.state);
            if state.removed {
                return Err(Error::new(ErrorKind::UnknownConnection));
            }
            state.record.clone()
        };
        if next
            .identity
            .as_ref()
            .is_some_and(|known| !known.is_same_account(&identity))
        {
            return Err(Error::because(ErrorKind::AccountMismatch, "subject"));
        }
        let welcome = tokens.plan_use() && !next.plan_welcomed;
        next.plan_welcomed |= welcome;
        next.identity = Some(identity);
        next.session = Some(tokens);
        self.store
            .save(connection.id.as_str(), &next.seal()?)
            .map_err(|_| Error::because(ErrorKind::SecretStore, "save"))?;
        let mut state = lock(&connection.state);
        state.record = next;
        state.unsaved = false;
        Connection::reset(&mut state);
        let previous = std::mem::take(&mut state.stop);
        drop(state);
        drop(_writing);
        drop(_rotation);
        previous.cancel();
        Ok(welcome)
    }

    /// A usable access token, renewed first if it is about to expire.
    ///
    /// Pass the token the API refused as `refused` to force a renewal.
    /// Returns `None` if the service does not allow one yet.
    fn access(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        refused: Option<&Secret>,
        cancel: &CancelToken,
    ) -> Result<Option<Secret>> {
        cancel.check()?;
        self.flush(connection)?;
        let now = self.clock.now();
        let observed = {
            let state = lock(&connection.state);
            let tokens = state
                .record
                .session
                .as_ref()
                .filter(|_| !state.closing)
                .ok_or_else(|| connection.sign_in_required())?;
            let renew = match refused {
                Some(refused) if refused.same(&tokens.access) => {
                    if !tokens.may_renew(now) {
                        return Ok(None);
                    }
                    true
                }
                Some(_) => false,
                None => tokens.should_renew(now),
            };
            if !renew {
                return Ok(Some(tokens.access.clone()));
            }
            tokens.access.clone()
        };
        // The service replaces the refresh token as soon as it answers.
        // Abandoning that answer would sign the user out, so renewal runs to
        // the end on its own thread even if the caller cancels.
        let (done, outcome) = mpsc::channel();
        let hook = {
            let done = done.clone();
            cancel.on_cancel(move || {
                let _ = done.send(Err(Error::new(ErrorKind::Cancelled)));
            })
        };
        let (core, target, forced) = (Arc::clone(self), Arc::clone(connection), refused.is_some());
        thread::Builder::new()
            .name("spoke-plan-renew".into())
            .spawn(move || {
                // The cancel hook keeps the channel open, so a panic in the
                // app's secret store must be reported or the caller would wait
                // forever.
                let renewal = AssertUnwindSafe(|| core.renew(&target, &observed, forced));
                let result = catch_unwind(renewal).unwrap_or_else(|_| {
                    Err(Error::because(ErrorKind::TemporarilyUnavailable, "renewal"))
                });
                let _ = done.send(result);
            })
            .map_err(|_| Error::because(ErrorKind::TemporarilyUnavailable, "thread"))?;
        let result = outcome
            .recv()
            .unwrap_or_else(|_| Err(Error::because(ErrorKind::TemporarilyUnavailable, "renewal")));
        drop(hook);
        cancel.check()?;
        result.map(Some)
    }

    fn renew(&self, connection: &Connection, observed: &Secret, forced: bool) -> Result<Secret> {
        let _rotation = lock(&connection.rotation);
        let now = self.clock.now();
        // While the old token still works, a failed renewal can wait.
        let fallback = |error: Error| {
            let state = lock(&connection.state);
            match &state.record.session {
                Some(tokens) if !forced && now < tokens.expires_at => Ok(tokens.access.clone()),
                _ => Err(error),
            }
        };
        // Reading first also proves the store is reachable. Never rotate a
        // token that could not be saved afterwards.
        match self.newest(connection, observed, now) {
            Ok(Some(current)) => return Ok(current),
            Ok(None) => {}
            Err(error) if error.kind() == ErrorKind::SecretStore => return fallback(error),
            Err(error) => return Err(error),
        }
        let (client_id, tokens, identity) = {
            let state = lock(&connection.state);
            let record = &state.record;
            let tokens = record.session.clone();
            (
                record.client_id.clone(),
                tokens.ok_or_else(|| connection.sign_in_required())?,
                record.identity.clone(),
            )
        };
        let Some(refresh) = &tokens.refresh else {
            return fallback(connection.sign_in_required());
        };
        // Not tied to the caller's token. The request limits still apply.
        let unstoppable = CancelToken::new();
        let caller = Caller {
            transport: self.transport.as_ref(),
            cancel: &unstoppable,
        };
        let issued = self.provider(caller).and_then(|provider| {
            let issued = provider.refresh(caller, &client_id, refresh)?;
            issued.check_registration(&client_id)?;
            if let (Some(id_token), Some(known)) = (&issued.id_token, &identity) {
                provider.check_same_account(id_token, &client_id, known)?;
            }
            Ok(issued)
        });
        match issued {
            Ok(issued) => {
                let next = tokens.rotated(issued, now);
                let access = next.access.clone();
                {
                    let mut state = lock(&connection.state);
                    if !next.plan_use() {
                        Connection::reset(&mut state);
                    }
                    state.record.session = Some(next);
                }
                // On failure the new tokens stay in memory, and `flush`
                // retries before the next request.
                self.save(connection)?;
                Ok(access)
            }
            Err(error) => match error.kind() {
                ErrorKind::SignInRequired => {
                    // Another process may have rotated this token first.
                    if let Some(current) = self.newest(connection, observed, now)? {
                        return Ok(current);
                    }
                    self.drop_session(connection);
                    Err(error.on(&connection.id))
                }
                ErrorKind::AccountMismatch => {
                    self.drop_session(connection);
                    Err(error.on(&connection.id))
                }
                _ => fallback(error),
            },
        }
    }

    /// Pick up tokens that another thread or process already renewed. Call
    /// with `rotation` held.
    fn newest(
        &self,
        connection: &Connection,
        observed: &Secret,
        now: i64,
    ) -> Result<Option<Secret>> {
        let usable = |tokens: &Tokens| !tokens.access.same(observed) && now < tokens.expires_at;
        let (account, known) = {
            let state = lock(&connection.state);
            // Signed out while this waited its turn. The store may still hold
            // the old tokens for a moment, so do not look there.
            let known = state.record.session.clone();
            let known = known.ok_or_else(|| connection.sign_in_required())?;
            if usable(&known) {
                return Ok(Some(known.access));
            }
            (state.record.account.clone(), known)
        };
        let stored = self
            .store
            .load(connection.id.as_str())
            .map_err(|_| Error::because(ErrorKind::SecretStore, "load"))?;
        let stored = stored
            .map(|bytes| Record::open(&bytes, &connection.id, &account, &self.host_id))
            .transpose()?;
        let mut state = lock(&connection.state);
        let Some(stored) = stored.and_then(|record| record.session) else {
            // Removed or signed out elsewhere. Do not bring it back.
            state.record.session = None;
            Connection::reset(&mut state);
            return Err(connection.sign_in_required());
        };
        if stored.access.same(&known.access) || stored.saved_at < known.saved_at {
            return Ok(None);
        }
        let current = usable(&stored).then(|| stored.access.clone());
        // A replacement from another process may be a fresh sign-in.
        Connection::reset(&mut state);
        state.record.session = Some(stored);
        Ok(current)
    }

    /// Forget tokens that can no longer work. Keeps the registration.
    fn drop_session(&self, connection: &Connection) {
        {
            let mut state = lock(&connection.state);
            state.record.session = None;
            Connection::reset(&mut state);
        }
        // `unsaved` is set if this fails, and the next call retries.
        let _ = self.save(connection);
    }

    /// Stop requests, revoke the session, and clear tokens from memory.
    pub(crate) fn end_session(&self, connection: &Connection, cancel: &CancelToken) -> Revocation {
        let stop = {
            let mut state = lock(&connection.state);
            state.closing = true;
            std::mem::take(&mut state.stop)
        };
        stop.cancel();
        // Wait for a renewal in progress so the newest token is revoked.
        let _rotation = lock(&connection.rotation);
        let (client_id, refresh) = {
            let state = lock(&connection.state);
            let session = state.record.session.as_ref();
            (
                state.record.client_id.clone(),
                session.and_then(|tokens| tokens.refresh.clone()),
            )
        };
        let revocation = match refresh {
            Some(refresh) => self.revoke(&client_id, &refresh, cancel),
            None => Revocation::NotNeeded,
        };
        let mut state = lock(&connection.state);
        state.record.session = None;
        state.unsaved = true;
        state.closing = false;
        Connection::reset(&mut state);
        revocation
    }

    pub(crate) fn sign_out(
        &self,
        connection: &Connection,
        cancel: &CancelToken,
    ) -> Result<Revocation> {
        let revocation = self.end_session(connection, cancel);
        self.save(connection)?;
        Ok(revocation)
    }

    fn revoke(&self, client_id: &str, refresh: &Secret, cancel: &CancelToken) -> Revocation {
        for wait_ms in [500, 1500, 0] {
            let caller = Caller {
                transport: self.transport.as_ref(),
                cancel,
            };
            let result = self
                .provider(caller)
                .and_then(|provider| provider.revoke(caller, client_id, refresh));
            match result.map_err(|error| error.kind()) {
                Ok(()) => return Revocation::Confirmed,
                Err(
                    ErrorKind::Network
                    | ErrorKind::Timeout
                    | ErrorKind::TemporarilyUnavailable
                    | ErrorKind::RateLimited,
                ) if wait_ms > 0 && !cancelled_within(cancel, wait_ms) => {}
                Err(_) => break,
            }
        }
        Revocation::Unconfirmed
    }

    /// Only catalog and synthetic requests may be retried after a 401.
    fn send_authorized(
        self: &Arc<Self>,
        connection: &Arc<Connection>,
        cancel: &CancelToken,
        retry_401: bool,
        build: &dyn Fn(&Secret) -> Result<Request>,
    ) -> Result<Response> {
        let access = self
            .access(connection, None, cancel)?
            .ok_or_else(|| connection.sign_in_required())?;
        let refused = match accept(self.transport.send(build(&access)?, cancel)?) {
            Err(error) if error.kind() == ErrorKind::CredentialRejected => {
                if !retry_401 {
                    return Err(error.on(&connection.id));
                }
                error
            }
            other => return other,
        };
        match self.access(connection, Some(&access), cancel)? {
            Some(renewed) => accept(self.transport.send(build(&renewed)?, cancel)?),
            None => Err(refused),
        }
        .map_err(|error| match error.kind() {
            ErrorKind::CredentialRejected => error.on(&connection.id),
            _ => error,
        })
    }
}

/// Wait, returning `true` early if cancelled.
fn cancelled_within(cancel: &CancelToken, millis: u64) -> bool {
    let (wake, woken) = mpsc::channel();
    let _hook = cancel.on_cancel(move || {
        let _ = wake.send(());
    });
    woken
        .recv_timeout(std::time::Duration::from_millis(millis))
        .is_ok()
}

/// Pass a 200 through and turn anything else into a classified error.
fn accept(response: Response) -> Result<Response> {
    if response.status == 200 {
        return Ok(response);
    }
    // The status alone is enough if the body cannot be read.
    let body = read_all(response.body, 64 * 1024).unwrap_or_default();
    Err(api_error(HttpDetail::read(
        response.status,
        &response.headers,
        &body,
    )))
}

fn api_request(access: &Secret, method: Method, url: &str, body: Vec<u8>) -> Result<Request> {
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", access.expose()))
        .map_err(|_| Error::because(ErrorKind::Protocol, "access_token"))?;
    bearer.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, bearer);
    let streaming = method == Method::POST;
    if streaming {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    } else {
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    }
    Ok(Request {
        method,
        url: url.to_owned(),
        headers,
        body: Zeroizing::new(body),
        limits: if streaming {
            Limits::STREAM
        } else {
            Limits::SHORT
        },
    })
}

/// A signed-in connection.
///
/// Calls block, so use a worker thread. Every request goes to OpenAI's public
/// API with the user's own plan token. There is no API-key fallback.
#[derive(Clone)]
pub struct Session {
    pub(crate) core: Arc<Core>,
    pub(crate) connection: Arc<Connection>,
}

/// An in-memory request for one connected mailbox. Keep it only while
/// reviewing the text. Dropping it discards the request without sending.
///
/// ```compile_fail
/// fn duplicate(preview: spoke_plan::MailPreview) { let _ = preview.clone(); }
/// ```
/// ```compile_fail
/// fn persist(preview: &spoke_plan::MailPreview) { let _ = serde_json::to_vec(preview); }
/// ```
pub struct MailPreview {
    account: LocalAccount,
    model: String,
    served_model: Arc<str>,
    instructions: &'static str,
    input: Zeroizing<String>,
    expires_at: i64,
}

impl std::fmt::Debug for MailPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MailPreview([redacted])")
    }
}

impl MailPreview {
    /// Check the original login, mailbox, verified model and five-minute
    /// deadline without I/O. This neither approves nor sends the request.
    pub fn is_current(&self, session: &Session) -> bool {
        let state = lock(&session.connection.state);
        session.check_access(&state).is_ok()
            && self.matches(&state)
            && session.core.clock.now() < self.expires_at
    }

    fn matches(&self, state: &State) -> bool {
        self.account.kind() == AccountKind::Real
            && self.account == state.record.account
            && state
                .verified
                .get(&self.model)
                .is_some_and(|served| Arc::ptr_eq(served, &self.served_model))
    }
}

enum Inference<'a> {
    Probe(&'a str),
    Sample(&'a ApprovedSample),
    Mail(&'a MailPreview),
}

impl Inference<'_> {
    fn check(&self, state: &State, now: i64) -> Result<()> {
        let allowed = match self {
            Self::Probe(slug) => {
                if !state
                    .models
                    .iter()
                    .flatten()
                    .any(|model| model.slug == *slug)
                {
                    return Err(Error::new(ErrorKind::UnknownModel));
                }
                true
            }
            Self::Sample(approved) => {
                let preview = &approved.preview;
                preview.connection == state.record.connection
                    && preview.account == state.record.account
                    && preview.account.kind() == AccountKind::Sample
                    && now < preview.expires_at
                    && state
                        .verified
                        .get(&preview.model)
                        .is_some_and(|served| Arc::ptr_eq(served, &approved.served_model))
            }
            Self::Mail(mail) => mail.matches(state) && now < mail.expires_at,
        };
        if !allowed {
            return Err(Error::new(ErrorKind::ApprovalInvalid));
        }
        Ok(())
    }
}

/// Clears the busy flag however the request ends.
struct Slot<'a>(&'a Connection);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).busy = false;
    }
}

impl Session {
    /// Current display facts.
    pub fn info(&self) -> ConnectionInfo {
        self.connection.info()
    }

    /// Read the identity and usage of one session together. A reconnect
    /// can replace both while the account screen is polling.
    pub fn display_snapshot(&self) -> (ConnectionInfo, UsageSnapshot) {
        let now = self.core.clock.now();
        let state = lock(&self.connection.state);
        (self.connection.info_from(&state), state.usage.snapshot(now))
    }

    /// Current usage state.
    pub fn usage(&self) -> UsageSnapshot {
        lock(&self.connection.state)
            .usage
            .snapshot(self.core.clock.now())
    }

    /// Apply the user's pause switch and request cap.
    pub fn set_usage_controls(&self, controls: UsageControls) {
        lock(&self.connection.state).usage.controls = controls;
    }

    /// Allow requests again after a limit or eligibility error. Call only when
    /// the user asks to try again.
    pub fn resume_after_limit(&self) {
        lock(&self.connection.state).usage.resume();
    }

    /// Fetch the models this account can choose from, in the service's order.
    ///
    /// Appearing here does not prove access. Use
    /// [`verify_model`](Self::verify_model).
    pub fn models(&self, cancel: &CancelToken) -> Result<Vec<Model>> {
        let stop = self.usable()?;
        let running = CancelToken::new();
        let _links = (cancel.link(&running), stop.link(&running));
        let response = self
            .core
            .send_authorized(&self.connection, &running, true, &|access| {
                let state = lock(&self.connection.state);
                state.check_login(&stop)?;
                self.check_access(&state)?;
                api_request(access, Method::GET, endpoints::MODELS, Vec::new())
            })
            .inspect_err(|error| {
                if error.kind() == ErrorKind::CredentialRejected {
                    let mut state = lock(&self.connection.state);
                    if state.stop.same_signal(&stop) {
                        state.invalidate_checks();
                    }
                }
            })?;
        let models = read_models(&read_all(response.body, Limits::SHORT.body_bytes)?)?;
        let mut state = lock(&self.connection.state);
        running.check()?;
        state.check_login(&stop)?;
        state
            .verified
            .retain(|slug, _| models.iter().any(|model| model.slug == *slug));
        let State {
            previews, verified, ..
        } = &mut *state;
        previews.retain(|_, preview| verified.contains_key(&preview.model));
        state.models = Some(models.clone());
        Ok(models)
    }

    /// Read the model list and its current access checks together. A failed
    /// draft can invalidate a check without fetching a new list.
    pub fn listed_models(&self) -> Option<Vec<ListedModel>> {
        let state = lock(&self.connection.state);
        let models = state.models.as_ref()?;
        Some(
            models
                .iter()
                .map(|model| {
                    let served_model = state.verified.get(&model.slug).map(ToString::to_string);
                    ListedModel {
                        slug: model.slug.clone(),
                        name: model.display_name.clone(),
                        verified: served_model.is_some(),
                        served_model,
                    }
                })
                .collect(),
        )
    }

    /// Check that this account can really use a listed model.
    ///
    /// Sends one fixed request that contains no user content. It uses a little
    /// of the user's plan, so run it only from a user action. Both sample
    /// and connected accounts use the same fixed check.
    pub fn verify_model(&self, slug: &str, cancel: &CancelToken) -> Result<VerifiedModel> {
        let done = self.infer(Inference::Probe(slug), cancel, &mut |_| {})?;
        Ok(VerifiedModel {
            slug: slug.to_owned(),
            served_model: done.served_model,
            verified_at: self.core.clock.now(),
            tokens: done.tokens,
        })
    }

    /// Prepare the exact content the user must approve. Sends nothing.
    ///
    /// Works only for a [`LocalAccount::sample`] account and a verified model.
    pub fn preview_sample(
        &self,
        thread: SampleThread,
        goal: SampleGoal,
        slug: &str,
    ) -> Result<SamplePreview> {
        self.usable()?;
        let now = self.core.clock.now();
        let mut state = lock(&self.connection.state);
        if state.record.account.kind() != AccountKind::Sample {
            return Err(Error::new(ErrorKind::BindingMismatch));
        }
        if !state.verified.contains_key(slug) {
            return Err(Error::new(ErrorKind::ModelNotVerified));
        }
        state.previews.retain(|_, preview| now < preview.expires_at);
        if state.previews.len() >= MAX_PREVIEWS {
            return Err(Error::because(ErrorKind::Busy, "previews"));
        }
        let preview = SamplePreview::new(
            random_id("preview_"),
            self.connection.id.clone(),
            state.record.account.clone(),
            slug.to_owned(),
            thread,
            goal,
            now.saturating_add(APPROVAL_SECS),
        );
        state.previews.insert(preview.id.clone(), preview.clone());
        Ok(preview)
    }

    /// A preview may have been invalidated by a failed check on another
    /// screen. Reading this flag does not approve or issue a request.
    pub fn preview_pending(&self, id: &str) -> bool {
        let now = self.core.clock.now();
        lock(&self.connection.state)
            .previews
            .get(id)
            .is_some_and(|preview| now < preview.expires_at)
    }

    /// Record that the user approved a preview.
    ///
    /// Call this only from the button that approves the text on screen. Each
    /// preview can be approved once, within five minutes.
    pub fn approve(&self, preview_id: &str) -> Result<ApprovedSample> {
        let now = self.core.clock.now();
        let mut state = lock(&self.connection.state);
        let preview = state
            .previews
            .remove(preview_id)
            .filter(|preview| now < preview.expires_at)
            .ok_or_else(|| Error::new(ErrorKind::ApprovalInvalid))?;
        let served_model = state
            .verified
            .get(&preview.model)
            .cloned()
            .ok_or_else(|| Error::new(ErrorKind::ApprovalInvalid))?;
        Ok(ApprovedSample {
            preview,
            served_model,
        })
    }

    /// Draft a reply to an approved sample.
    ///
    /// `on_event` runs on the calling thread. Text is provisional until this
    /// returns `Ok`; on an error, discard it. The approval is spent either way.
    pub fn draft(
        &self,
        approved: ApprovedSample,
        cancel: &CancelToken,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Draft> {
        let done = self.infer(Inference::Sample(&approved), cancel, on_event)?;
        let preview = approved.preview;
        Ok(Draft {
            connection: preview.connection,
            account: preview.account,
            model: preview.model,
            thread: preview.thread,
            text: done.text,
            tokens: done.tokens,
        })
    }

    /// Capture the exact text for a connected mailbox without I/O. The host
    /// must check mailbox opt-in and show both strings in full for approval.
    pub fn preview_mail(
        &self,
        model: &str,
        instructions: &'static str,
        input: &str,
    ) -> Result<MailPreview> {
        let state = lock(&self.connection.state);
        self.check_access(&state)?;
        if state.record.account.kind() != AccountKind::Real {
            return Err(Error::new(ErrorKind::BindingMismatch));
        }
        let served_model = state
            .verified
            .get(model)
            .ok_or_else(|| Error::new(ErrorKind::ModelNotVerified))?;
        if instructions.trim().is_empty() || input.trim().is_empty() {
            return Err(Error::because(ErrorKind::InvalidInput, "mail"));
        }
        Ok(MailPreview {
            account: state.record.account.clone(),
            model: model.to_owned(),
            served_model: Arc::clone(served_model),
            instructions,
            input: Zeroizing::new(input.to_owned()),
            expires_at: self.core.clock.now().saturating_add(APPROVAL_SECS),
        })
    }

    /// Submit one reviewed request only after explicit user approval. Even
    /// an error consumes the preview. Returns untrusted plain text only after
    /// the stream and served model have both been checked.
    pub fn draft_mail(&self, preview: MailPreview, cancel: &CancelToken) -> Result<String> {
        self.infer(Inference::Mail(&preview), cancel, &mut |_| {})
            .map(|done| done.text)
    }

    /// Confirm there is a session with plan use, and return its stop signal.
    fn usable(&self) -> Result<CancelToken> {
        self.check_access(&lock(&self.connection.state))
    }

    fn check_access(&self, state: &State) -> Result<CancelToken> {
        match &state.record.session {
            Some(tokens) if !state.closing && !state.removed => {
                if tokens.plan_use() {
                    Ok(state.stop.clone())
                } else {
                    Err(Error::new(ErrorKind::PlanAccessNotGranted).on(&self.connection.id))
                }
            }
            _ => Err(self.connection.sign_in_required()),
        }
    }

    /// The only path to the Responses endpoint.
    fn infer(
        &self,
        request: Inference<'_>,
        cancel: &CancelToken,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Completed> {
        cancel.check()?;
        let (model, verified_model, cap) = match request {
            Inference::Probe(slug) => (slug, None, PROBE_OUTPUT_BYTES),
            Inference::Sample(sample) => (
                sample.preview.model.as_str(),
                Some(sample.served_model.as_ref()),
                DRAFT_OUTPUT_BYTES,
            ),
            Inference::Mail(mail) => (
                mail.model.as_str(),
                Some(mail.served_model.as_ref()),
                DRAFT_OUTPUT_BYTES,
            ),
        };
        let (stop, _slot) = {
            let mut state = lock(&self.connection.state);
            let stop = self.check_access(&state)?;
            request.check(&state, self.core.clock.now())?;
            if state.busy {
                return Err(Error::new(ErrorKind::Busy));
            }
            state.usage.admit(self.core.clock.now())?;
            state.busy = true;
            (stop, Slot(&self.connection))
        };
        let running = CancelToken::new();
        let _links = (cancel.link(&running), stop.link(&running));
        let result = self
            .core
            .send_authorized(
                &self.connection,
                &running,
                !matches!(request, Inference::Mail(_)),
                &|access| {
                    // Token renewal can block, narrow the grant or load a different login.
                    let payload = match request {
                        Inference::Probe(slug) => probe_body(slug),
                        Inference::Sample(sample) => sample_body(sample),
                        Inference::Mail(mail) => {
                            body(&mail.model, Some(mail.instructions), &mail.input)
                        }
                    };
                    let outgoing =
                        api_request(access, Method::POST, endpoints::RESPONSES, payload)?;
                    let state = lock(&self.connection.state);
                    state.check_login(&stop)?;
                    self.check_access(&state)?;
                    request.check(&state, self.core.clock.now())?;
                    running.check()?;
                    Ok(outgoing)
                },
            )
            .and_then(|response| {
                let detail = HttpDetail::read(response.status, &response.headers, b"");
                let media_type = response
                    .headers
                    .get(CONTENT_TYPE)
                    .map(|value| {
                        value
                            .to_str()
                            .map_err(|_| Error::because(ErrorKind::Protocol, "content_type"))
                    })
                    .transpose()?;
                stream::read(
                    response.body,
                    media_type,
                    detail.request_id,
                    model,
                    cap,
                    on_event,
                )
            })
            .and_then(|done| {
                if done.served_model.is_none()
                    || verified_model
                        .is_some_and(|checked| done.served_model.as_deref() != Some(checked))
                {
                    return Err(Error::because(ErrorKind::Protocol, "served_model"));
                }
                Ok(done)
            })
            // Cancelling wins over whatever the closing socket reported.
            .and_then(|done| running.check().map(|()| done))
            .map_err(|error| running.check().err().unwrap_or(error));
        let mut state = lock(&self.connection.state);
        running.check()?;
        state.check_login(&stop)?;
        if result.is_ok()
            && let Inference::Mail(mail) = request
        {
            // Expiry limits submission time. A slow response must still
            // belong to the same live login and verification.
            self.check_access(&state)?;
            if !mail.matches(&state) {
                return Err(Error::new(ErrorKind::ApprovalInvalid));
            }
        }
        match &result {
            Ok(done) => {
                if verified_model.is_none()
                    && let Some(served) = &done.served_model
                    && state
                        .models
                        .iter()
                        .flatten()
                        .any(|listed| listed.slug == model)
                    && state.verified.get(model).map(AsRef::as_ref) != Some(served.as_str())
                {
                    state
                        .verified
                        .insert(model.to_owned(), Arc::from(served.as_str()));
                    state.previews.retain(|_, preview| preview.model != model);
                }
                state.usage.succeeded(done.tokens);
            }
            Err(error) => {
                if error.kind() == ErrorKind::CredentialRejected {
                    state.invalidate_checks();
                } else if error.reason() == Some("served_model")
                    || error.kind() == ErrorKind::ModelUnavailable
                {
                    state.verified.remove(model);
                    state.previews.retain(|_, preview| preview.model != model);
                }
                state.usage.failed(self.core.clock.now(), error);
            }
        }
        drop(state);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlanClient, SecretStore, StoreError, SystemClock, Transport, TransportError};

    /// A read-only store. Any network use panics, without printing a report.
    struct Offline(SecretBytes);

    impl SecretStore for Offline {
        fn load(&self, _: &str) -> std::result::Result<Option<SecretBytes>, StoreError> {
            Ok(Some(self.0.clone()))
        }
        fn save(&self, _: &str, _: &SecretBytes) -> std::result::Result<(), StoreError> {
            Err(StoreError::Failed)
        }
        fn remove(&self, _: &str) -> std::result::Result<(), StoreError> {
            Ok(())
        }
    }

    impl Transport for Offline {
        fn send(
            &self,
            _: Request,
            _: &CancelToken,
        ) -> std::result::Result<Response, TransportError> {
            std::panic::resume_unwind(Box::new("network use"))
        }
    }

    fn sample_record() -> Record {
        let host = HostId::parse("urn:uuid:3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f").unwrap();
        let account = LocalAccount::sample("sample").unwrap();
        let mut record = Record::new(ConnectionId::random(), account, host, "oaiapp_a".into());
        record.session = Some(Tokens {
            access: Secret::new("old-access"),
            refresh: Some(Secret::new("old-refresh")),
            id_token: Secret::new("id"),
            scopes: vec!["resource.invoke".into(), "chatgpt.tokens.use.direct".into()],
            saved_at: 0,
            expires_at: 0,
            earliest_refresh_at: None,
        });
        record
    }

    /// An expired session, both in the store and in memory.
    fn expired() -> Session {
        let record = sample_record();
        let host = record.host_id.clone();
        let store = Arc::new(Offline(record.seal().unwrap()));
        let client =
            PlanClient::with_transport(host, store.clone(), store, Arc::new(SystemClock)).unwrap();
        Session {
            core: client.core(),
            connection: Arc::new(Connection::new(record)),
        }
    }

    struct Bytes(Option<Vec<u8>>);

    impl crate::Body for Bytes {
        fn chunk(&mut self) -> std::result::Result<Option<Vec<u8>>, TransportError> {
            Ok(self.0.take())
        }
    }

    #[derive(Default)]
    struct Mock {
        models: Mutex<std::collections::VecDeque<&'static str>>,
    }

    impl Transport for Mock {
        fn send(
            &self,
            request: Request,
            _: &CancelToken,
        ) -> std::result::Result<Response, TransportError> {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            let status = 200;
            let body = match request.url.as_str() {
                endpoints::RESPONSES => {
                    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
                    let model = lock(&self.models).pop_front().unwrap();
                    let event = serde_json::json!({"type":"response.completed", "response":{
                        "id":"r", "status":"completed", "model":model,
                        "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"OK"}]}]
                    }});
                    format!("data: {event}\n\n")
                }
                _ => panic!("unexpected request"),
            };
            Ok(Response {
                status,
                headers,
                body: Box::new(Bytes(Some(body.into_bytes()))),
            })
        }
    }

    fn mock_session(record: Record, api: &Arc<Mock>) -> Session {
        let store = Arc::new(Offline(record.seal().unwrap()));
        PlanClient::with_transport(
            record.host_id.clone(),
            store,
            api.clone(),
            Arc::new(SystemClock),
        )
        .unwrap()
        .session(&record.account, &record.connection)
        .unwrap()
    }

    #[test]
    fn a_substitution_fails_both_verification_and_an_approved_draft() {
        let api = Arc::new(Mock::default());
        lock(&api.models).extend(["model-b", "model-a-2026-12-01", "model-b"]);
        let mut record = sample_record();
        record.session.as_mut().unwrap().expires_at = i64::MAX;
        let session = mock_session(record, &api);
        lock(&session.connection.state)
            .models
            .get_or_insert_default()
            .push(Model {
                slug: "model-a".into(),
                display_name: "A".into(),
            });
        let cancel = CancelToken::new();
        let preview =
            || session.preview_sample(SampleThread::VenueBooking, SampleGoal::Accept, "model-a");
        assert_eq!(
            session
                .verify_model("model-a", &cancel)
                .unwrap_err()
                .reason(),
            Some("served_model")
        );
        assert_eq!(preview().unwrap_err().kind(), ErrorKind::ModelNotVerified);
        let checked = session.verify_model("model-a", &cancel).unwrap();
        assert_eq!(checked.served_model.as_deref(), Some("model-a-2026-12-01"));
        let approval = session.approve(&preview().unwrap().id).unwrap();
        let pending = preview().unwrap();
        let error = session.draft(approval, &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(error.reason(), Some("served_model"));
        assert_eq!(preview().unwrap_err().kind(), ErrorKind::ModelNotVerified);
        assert!(session.approve(&pending.id).is_err());
        assert_eq!(session.usage().requests_started, 3);
    }

    #[test]
    fn a_failed_exchange_preserves_the_previous_session_without_revoking_a_shared_grant() {
        let identity = |subject: &str| Identity {
            issuer: endpoints::ISSUER.into(),
            subject: subject.into(),
            email: None,
            email_verified: false,
            name: None,
        };
        let new = Some("new-refresh");
        for (live, subject, refresh, kind) in [
            (true, "other", new, ErrorKind::AccountMismatch),
            (
                true,
                "other",
                Some("old-refresh"),
                ErrorKind::AccountMismatch,
            ),
            (true, "same", new, ErrorKind::SecretStore),
            (false, "same", new, ErrorKind::SecretStore),
            (false, "same", None, ErrorKind::SecretStore),
        ] {
            // This transport refuses all credential and revocation requests.
            let api = Arc::new(Mock::default());
            let mut record = sample_record();
            let mut issued = record.session.take().unwrap();
            if live {
                record.session = Some(issued.clone());
                record.identity = Some(identity("same"));
            }
            issued.refresh = refresh.map(Secret::new);
            issued.access = Secret::new("new-access");
            let session = mock_session(record, &api);
            let error = session
                .core
                .install(&session.connection, identity(subject), issued)
                .unwrap_err();
            assert_eq!(error.kind(), kind);
            let state = lock(&session.connection.state);
            assert_eq!(state.record.session.is_some(), live);
            if let Some(old) = &state.record.session {
                assert!(
                    old.refresh
                        .as_ref()
                        .unwrap()
                        .same(&Secret::new("old-refresh"))
                );
            }
        }
    }

    #[test]
    fn a_renewal_scheduled_before_sign_out_does_not_reload_old_tokens() {
        let Session { core, connection } = expired();
        // Sign-out has cleared memory, but its write has not landed yet.
        lock(&connection.state).record.session = None;
        let observed = Secret::new("old-access");
        let error = core.renew(&connection, &observed, false).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SignInRequired);
        assert!(lock(&connection.state).record.session.is_none());
    }

    #[test]
    fn a_panic_during_renewal_is_reported() {
        let error = expired().models(&CancelToken::new()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TemporarilyUnavailable);
        assert_eq!(error.reason(), Some("renewal"));
    }

    #[test]
    fn catalog_keeps_order_and_skips_hidden_or_malformed_entries() {
        let body = br#"{"models":[
            {"slug":"model-b","display_name":"Model B","visibility":"list","extra":1},
            {"slug":"hidden","display_name":"Hidden","visibility":"hide"},
            {"slug":"bad slug\r\nX: 1","display_name":"Bad","visibility":"list"},
            {"slug":"nameless","visibility":"list"},
            {"slug":"model-a","display_name":"Model A","visibility":"list"},
            {"slug":"model-b","display_name":"Repeat","visibility":"list"}]}"#;
        let slugs: Vec<_> = read_models(body)
            .unwrap()
            .into_iter()
            .map(|model| (model.slug, model.display_name))
            .collect();
        assert_eq!(
            slugs,
            [
                ("model-b".into(), "Model B".into()),
                ("model-a".into(), "Model A".into())
            ]
        );
        // The ordinary API list has `data`, not `models`.
        for wrong in [&br#"{"data":[]}"#[..], b"[]", b"<html>"] {
            assert_eq!(read_models(wrong).unwrap_err().kind(), ErrorKind::Protocol);
        }
    }
}
