//! Entry points: sign-in, stored connections, and sign-out.

use crate::{
    CancelToken, ConnectionId, ConnectionInfo, Error, ErrorKind, HostId, HttpTransport,
    LocalAccount, Result, Revocation, SecretStore, Session, Transport,
    callback::{self, Loopback},
    lock,
    oidc::{Ask, Attempt, Caller, Provider},
    secret::Secret,
    session::{Connection, Record, Tokens},
    transport::Io,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// OpenAI recommends allowing at least ten minutes to finish in the browser.
const SIGN_IN_SECS: i64 = 15 * 60;
const PROVIDER_SECS: i64 = 24 * 60 * 60;

/// Supplies the current time. Replaceable so expiry can be tested.
pub trait Clock: Send + Sync {
    /// Unix time in seconds.
    fn now(&self) -> i64;
}

/// The device clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
            .unwrap_or_default()
    }
}

pub(crate) struct Core {
    pub(crate) host_id: HostId,
    pub(crate) store: Arc<dyn SecretStore>,
    pub(crate) transport: Arc<dyn Transport>,
    pub(crate) clock: Arc<dyn Clock>,
    io: Arc<Io>,
    provider: Mutex<Option<Arc<Provider>>>,
    connections: Mutex<HashMap<ConnectionId, Arc<Connection>>>,
}

impl Core {
    /// Discovered endpoints and keys, fetched at most once a day.
    pub(crate) fn provider(&self, caller: Caller<'_>) -> Result<Arc<Provider>> {
        let now = self.clock.now();
        let known = lock(&self.provider)
            .as_ref()
            .filter(|known| (known.loaded_at..known.loaded_at + PROVIDER_SECS).contains(&now))
            .cloned();
        if let Some(known) = known {
            return Ok(known);
        }
        let found = Arc::new(Provider::discover(caller, now)?);
        *lock(&self.provider) = Some(Arc::clone(&found));
        Ok(found)
    }

    fn open(&self, account: &LocalAccount, id: &ConnectionId) -> Result<Arc<Connection>> {
        // Held while loading, so a record being removed is not loaded again.
        let mut connections = lock(&self.connections);
        if let Some(known) = connections.get(id) {
            return if known.belongs_to(account) {
                Ok(Arc::clone(known))
            } else {
                Err(Error::new(ErrorKind::BindingMismatch))
            };
        }
        let bytes = self
            .store
            .load(id.as_str())
            .map_err(|_| Error::because(ErrorKind::SecretStore, "load"))?
            .ok_or_else(|| Error::new(ErrorKind::UnknownConnection))?;
        let record = Record::open(&bytes, id, account, &self.host_id)?;
        let connection = Arc::new(Connection::new(record));
        connections.insert(id.clone(), Arc::clone(&connection));
        Ok(connection)
    }
}

/// How to sign in.
#[derive(Clone, Debug)]
pub struct SignIn {
    account: LocalAccount,
    connection: Option<ConnectionId>,
    consent: bool,
}

impl SignIn {
    /// Register a new ChatGPT account or workspace for this Spoke account.
    pub fn new(account: LocalAccount) -> Self {
        Self {
            account,
            connection: None,
            consent: false,
        }
    }

    /// Sign in again to the same ChatGPT account and workspace.
    pub fn again(account: LocalAccount, connection: ConnectionId) -> Self {
        Self {
            account,
            connection: Some(connection),
            consent: false,
        }
    }

    /// Ask again for plan use after it was declined. Use only when the user
    /// turns it on in settings, because it always shows the consent screen.
    pub fn enable_plan_use(account: LocalAccount, connection: ConnectionId) -> Self {
        Self {
            account,
            connection: Some(connection),
            consent: true,
        }
    }
}

/// The page to open in the system browser.
///
/// It can contain an ID token as a sign-in hint, so never log it.
pub struct AuthorizationUrl(Zeroizing<String>);

impl AuthorizationUrl {
    /// The URL, for the system browser only. Never use an embedded web view.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for AuthorizationUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// A completed sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Connected {
    /// The connection. Check `status`: identity can succeed without plan use.
    pub connection: ConnectionInfo,
    /// Show "You're using your ChatGPT plan" now. True only once.
    pub show_plan_welcome: bool,
}

/// The result of signing out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SignedOut {
    /// Whether OpenAI confirmed the revocation.
    pub revocation: Revocation,
}

/// Direct ChatGPT plan access for one installation.
///
/// Create one per process and share it. Cloning is cheap. Methods that take a
/// [`CancelToken`] block, so call them from a worker thread.
#[derive(Clone)]
pub struct PlanClient(Arc<Core>);

impl PlanClient {
    /// Connect to OpenAI over HTTPS.
    pub fn new(host_id: HostId, store: Arc<dyn SecretStore>) -> Result<Self> {
        let io = Io::start()?;
        let transport = Arc::new(HttpTransport::on(Arc::clone(&io))?);
        Ok(Self::build(
            host_id,
            store,
            transport,
            Arc::new(SystemClock),
            io,
        ))
    }

    /// Use another network stack or clock, mainly for tests.
    pub fn with_transport(
        host_id: HostId,
        store: Arc<dyn SecretStore>,
        transport: Arc<dyn Transport>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        Ok(Self::build(host_id, store, transport, clock, Io::start()?))
    }

    #[cfg(test)]
    pub(crate) fn core(&self) -> Arc<Core> {
        Arc::clone(&self.0)
    }

    fn build(
        host_id: HostId,
        store: Arc<dyn SecretStore>,
        transport: Arc<dyn Transport>,
        clock: Arc<dyn Clock>,
        io: Arc<Io>,
    ) -> Self {
        Self(Arc::new(Core {
            host_id,
            store,
            transport,
            clock,
            io,
            provider: Mutex::new(None),
            connections: Mutex::new(HashMap::new()),
        }))
    }

    /// Open the local callback and build the page to show.
    ///
    /// Existing credentials are untouched until
    /// [`finish`](PendingSignIn::finish) succeeds.
    pub fn begin_sign_in(&self, request: SignIn, cancel: &CancelToken) -> Result<PendingSignIn> {
        let core = &self.0;
        let known = request
            .connection
            .as_ref()
            .map(|id| core.open(&request.account, id))
            .transpose()?;
        let provider = core.provider(Caller {
            transport: core.transport.as_ref(),
            cancel,
        })?;
        let loopback = Loopback::bind()?;
        let record = known
            .as_ref()
            .map(|known| lock(&known.state).record.clone());
        let (url, attempt) = provider.authorize(Ask {
            host_id: &core.host_id,
            redirect: loopback.redirect_uri(),
            client_id: record.as_ref().map(|record| record.client_id.as_str()),
            // Cleared by sign-out, as the documentation asks.
            id_token_hint: record
                .as_ref()
                .and_then(|record| record.session.as_ref())
                .map(|tokens| tokens.id_token.expose()),
            login_hint: record
                .as_ref()
                .and_then(|record| record.identity.as_ref())
                .and_then(|identity| identity.email.as_deref()),
            consent: request.consent,
        })?;
        Ok(PendingSignIn {
            core: Arc::clone(core),
            provider,
            loopback,
            attempt,
            url: AuthorizationUrl(Zeroizing::new(url.into())),
            expires_at: core.clock.now().saturating_add(SIGN_IN_SECS),
            account: request.account,
            known,
        })
    }

    /// Read a stored connection without using the network.
    pub fn connection(&self, account: &LocalAccount, id: &ConnectionId) -> Result<ConnectionInfo> {
        self.0.open(account, id).map(|connection| connection.info())
    }

    /// Open a stored connection for requests.
    ///
    /// Fails if it belongs to another account. Drop it and open another when
    /// the user switches accounts.
    pub fn session(&self, account: &LocalAccount, id: &ConnectionId) -> Result<Session> {
        Ok(Session {
            connection: self.0.open(account, id)?,
            core: Arc::clone(&self.0),
        })
    }

    /// Stop requests, revoke the session, and erase its tokens.
    ///
    /// The registration stays, so signing in again does not create a second
    /// app in ChatGPT. Cancelling skips further revocation attempts but still
    /// erases the tokens.
    pub fn sign_out(
        &self,
        account: &LocalAccount,
        id: &ConnectionId,
        cancel: &CancelToken,
    ) -> Result<SignedOut> {
        let connection = self.0.open(account, id)?;
        let revocation = self.0.sign_out(&connection, cancel)?;
        Ok(SignedOut { revocation })
    }

    /// Drop a registration kept for a retry after sign-in failed before
    /// verification. A verified connection always needs regular forget.
    /// This operation never reads or changes the credential store.
    pub fn discard_unverified(&self, account: &LocalAccount, id: &ConnectionId) {
        let mut connections = lock(&self.0.connections);
        if connections
            .get(id)
            .is_some_and(|c| c.discard_unverified(account))
        {
            connections.remove(id);
        }
    }

    /// Sign out and delete the whole record. Use when the Spoke account is
    /// removed.
    pub fn forget(
        &self,
        account: &LocalAccount,
        id: &ConnectionId,
        cancel: &CancelToken,
    ) -> Result<SignedOut> {
        let connection = self.0.open(account, id)?;
        let revocation = self.0.end_session(&connection, cancel);
        self.0.remove(&connection)?;
        lock(&self.0.connections).remove(id);
        Ok(SignedOut { revocation })
    }
}

/// A sign-in waiting for the browser. Dropping it closes the callback.
pub struct PendingSignIn {
    core: Arc<Core>,
    provider: Arc<Provider>,
    loopback: Loopback,
    attempt: Attempt,
    url: AuthorizationUrl,
    expires_at: i64,
    account: LocalAccount,
    known: Option<Arc<Connection>>,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSignIn")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl PendingSignIn {
    /// Open this in the system browser.
    pub fn authorization_url(&self) -> &AuthorizationUrl {
        &self.url
    }

    /// Unix time after which the attempt fails.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Wait for the browser, then exchange, verify, and store the session.
    ///
    /// When the error carries a [`connection`](Error::connection), retry with
    /// [`SignIn::again`] so the issued registration is reused.
    pub fn finish(self, cancel: &CancelToken) -> Result<Connected> {
        let core = self.core;
        let left = self.expires_at.saturating_sub(core.clock.now());
        let limit = Duration::from_secs(u64::try_from(left).unwrap_or_default());
        let returned = self
            .loopback
            .wait(&core.io, self.attempt.state, limit, cancel)?;
        let now = core.clock.now();
        if now >= self.expires_at {
            return Err(Error::new(ErrorKind::SignInExpired));
        }
        let registered = self
            .known
            .as_ref()
            .map(|known| lock(&known.state).record.client_id.clone());
        let accepted = callback::accept(&returned, registered.as_deref())?;
        // The registration now exists at OpenAI. Hold it in memory so a retry
        // reuses it, but store nothing until the identity is verified.
        let connection = self.known.unwrap_or_else(|| {
            let id = ConnectionId::random();
            let record = Record::new(
                id.clone(),
                self.account,
                core.host_id.clone(),
                accepted.client_id.clone(),
            );
            let connection = Arc::new(Connection::new(record));
            lock(&core.connections).insert(id, Arc::clone(&connection));
            connection
        });
        let caller = Caller {
            transport: core.transport.as_ref(),
            cancel,
        };
        let client_id = accepted.client_id.as_str();
        let install = || {
            let issued = self.provider.exchange(
                caller,
                client_id,
                &accepted.code,
                self.attempt.verifier,
                self.attempt.redirect,
            )?;
            issued.check_registration(client_id)?;
            let id_token = issued
                .id_token
                .as_ref()
                .ok_or_else(|| Error::because(ErrorKind::IdentityRejected, "missing"))?;
            let identity = self.provider.verify(
                caller,
                id_token,
                client_id,
                &self.attempt.nonce,
                &issued.access,
                core.clock.now(),
            )?;
            let hint = Secret::new(id_token.to_string());
            cancel.check()?;
            core.install(&connection, identity, Tokens::new(issued, hint, now))
        };
        let show_plan_welcome = install().map_err(|error| match error.kind() {
            // The account was removed meanwhile, so there is nothing to reuse.
            ErrorKind::UnknownConnection => error,
            _ => error.on(&connection.id),
        })?;
        Ok(Connected {
            connection: connection.info(),
            show_plan_welcome,
        })
    }
}
