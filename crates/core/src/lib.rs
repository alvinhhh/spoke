//! Application commands. Platform code schedules these on worker queues.
//! No network task may hold the local state mutex during I/O.
mod arrivals;
mod assistant;
#[cfg(feature = "benchmark")]
mod benchmark;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod chatgpt;
mod compose;
#[cfg(test)]
mod concurrent_reads;
mod device_model;
mod endpoint;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod handoff;
mod oauth;
mod online;
mod overview;
mod pairing;
mod reader_images;
mod request;
mod sample;
mod saved_searches;
mod snippets;

use online::SyncMode;
pub use request::{ComposeSource, Mode, ReplyAccess, Request, ServerPassword};
use serde::Serialize;
use serde_json::{Value, json};
pub use spoke_model as model;
use spoke_model::{Mutation, ThreadKey};
pub use spoke_store::open_diagnostic;
use spoke_store::open_diagnostic::{Step, at};
use spoke_store::{InboxReaders, Mailbox, Store};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[derive(Debug, thiserror::Error, PartialEq, Eq, Copy, Clone)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] spoke_store::Error),
    #[error("{0}")]
    Pairing(&'static str),
    #[error("invalid")]
    Invalid,
    #[error("unavailable")]
    Unavailable,
    #[error("wrongAccount")]
    WrongAccount,
    #[error("addressChanged")]
    AddressChanged,
    #[error("syncBusy")]
    SyncBusy,
    #[error("chooseSender")]
    ChooseSender,
    #[error("senderUnavailable")]
    SenderUnavailable,
    #[error("emptyReply")]
    EmptyReply,
    #[error("loadBeforeForward")]
    LoadBeforeForward,
    #[error("replyTargetChanged")]
    ReplyTargetChanged,
    #[error("conflict")]
    Conflict,
    #[error("uncertain")]
    Uncertain,
    #[error("certificate")]
    Certificate,
    #[error("offline")]
    Offline,
    #[error("smtpLogin")]
    SmtpLogin,
    #[error("smtpUnavailable")]
    SmtpUnavailable,
    #[error("unauthorized")]
    Unauthorized,
    #[error("denied")]
    Denied,
    #[error("rateLimited")]
    RateLimited,
    #[error("cancelled")]
    Cancelled,
    #[error("signInTimeout")]
    SignInTimeout,
    #[error("googleClient")]
    GoogleClient,
    #[error("googleRequest")]
    GoogleRequest,
    #[error("internal")]
    Internal,
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::Invalid
    }
}
impl From<spoke_sync::Error> for Error {
    fn from(e: spoke_sync::Error) -> Self {
        use spoke_sync::Error as S;
        match e {
            S::Certificate => Self::Certificate,
            S::WindowClosed => Self::Cancelled,
            S::AccountMismatch => Self::WrongAccount,
            S::SenderUnavailable => Self::SenderUnavailable,
            S::AddressChanged => Self::AddressChanged,
            S::Offline | S::Server => Self::Offline,
            S::Unauthorized | S::Expired => Self::Unauthorized,
            S::Forbidden => Self::Denied,
            S::RateLimited { .. } => Self::RateLimited,
            S::Ambiguous => Self::Uncertain,
            S::Conflict => Self::Conflict,
            S::Invalid | S::TooLarge => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub type Cancel = Arc<AtomicBool>;
pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
fn value(v: &impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(v)?)
}
// The composer can offer separate delivery again after reopening a draft.
// The stored origin is authoritative even if an old client sends the hint back.
fn editor_draft(m: &Mailbox, draft: &model::Draft) -> Result<Value> {
    let mut result = value(draft)?;
    if draft.thread_id.is_none() && m.is_new_composition(&draft.id)? {
        result["newComposition"] = Value::Bool(true);
    }
    if m.was_separate(&draft.id)? {
        result["wasSeparate"] = Value::Bool(true);
    }
    Ok(result)
}
fn check(cancel: &Cancel) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
fn key(m: &Mailbox, tid: &str) -> ThreadKey {
    ThreadKey {
        account_id: m.account.id.clone(),
        thread_id: tid.into(),
    }
}
struct ChangeBatch {
    version: u64,
    keys: Vec<ThreadKey>,
    draft_marker_only: bool,
}
struct ServerReconnect {
    generation: String,
    receipt: String,
    expires: std::time::Instant,
}
struct State {
    store: Store,
    reconnects: BTreeMap<String, ServerReconnect>,
    version: Arc<AtomicU64>,
    history: VecDeque<ChangeBatch>,
    arrivals: arrivals::Arrivals,
}
impl State {
    fn changed(&mut self, keys: Vec<ThreadKey>) {
        self.record_change(keys, false);
    }
    fn record_change(&mut self, keys: Vec<ThreadKey>, draft_marker_only: bool) {
        let version = self.version.fetch_add(1, Ordering::Release) + 1;
        if keys.is_empty() {
            self.history.clear();
        }
        self.history.push_back(ChangeBatch {
            version,
            keys,
            draft_marker_only,
        });
        if self.history.len() > 128 {
            self.history.pop_front();
        }
    }
    fn draft_changed(&mut self, draft: &model::Draft) {
        if let Some(thread_id) = &draft.thread_id {
            self.changed(vec![ThreadKey {
                account_id: draft.account_id.clone(),
                thread_id: thread_id.clone(),
            }]);
        }
    }

    fn save_draft(
        &mut self,
        draft: &model::Draft,
        now: i64,
        expected_revision: Option<i64>,
        allow_replay: bool,
    ) -> Result<()> {
        let m = self.store.mailbox(&draft.account_id)?;
        let first = draft.thread_id.is_some() && m.draft_thread(&draft.id)?.is_none();
        m.save_if_current(draft, now, expected_revision, allow_replay)?;
        // Typing changes the draft, but only the first save adds a mark to the inbox.
        if first && let Some(thread_id) = &draft.thread_id {
            self.record_change(
                vec![ThreadKey {
                    account_id: draft.account_id.clone(),
                    thread_id: thread_id.clone(),
                }],
                true,
            );
        }
        Ok(())
    }

    fn changes(&self, since: u64) -> Value {
        let version = self.version.load(Ordering::Acquire);
        let mut reset = since > version
            || self
                .history
                .front()
                .is_some_and(|batch| since.saturating_add(1) < batch.version);
        let mut rows = vec![];
        let mut seen = HashSet::new();
        // A typing autosave updates the draft badge, but cannot invalidate
        // an open conversation. Any other event in the interval wins, even
        // one for the same key that would be deduplicated below.
        let mut draft_markers_only = since < version;
        for batch in self.history.iter().filter(|batch| batch.version > since) {
            draft_markers_only &= batch.draft_marker_only;
            if batch.keys.is_empty() {
                reset = true;
            }
            for k in &batch.keys {
                if seen.insert((&k.account_id, &k.thread_id)) {
                    rows.push(k);
                }
            }
        }
        if rows.len() > 512 || reset {
            reset = true;
            rows.clear();
        }
        json!({"version":version,"reset":reset,"keys":rows,
            "draftMarkersOnly": !reset && draft_markers_only && !rows.is_empty()})
    }
    fn boxes(&self, id: Option<&str>) -> Result<Vec<&Mailbox>> {
        if let Some(i) = id {
            Ok(vec![self.store.mailbox(i)?])
        } else {
            Ok(self.store.iter().collect())
        }
    }
    // Each mailbox commits independently. On failure a preceding account
    // (or an earlier tick on this one) may already be durable.
    fn update_mailboxes(
        &mut self,
        mut action: impl FnMut(&mut Mailbox) -> Result<Vec<ThreadKey>>,
    ) -> Result<bool> {
        let mut keys = Vec::new();
        let outcome = self.store.iter_mut().try_for_each(|m| {
            keys.extend(action(m)?);
            Ok::<_, Error>(())
        });
        if let Err(error) = outcome {
            self.changed(vec![]);
            return Err(error);
        }
        let any = !keys.is_empty();
        if any {
            self.changed(keys);
        }
        Ok(any)
    }

    fn mutate(
        &mut self,
        keys: Vec<ThreadKey>,
        operation: Option<Mutation>,
        until: i64,
    ) -> Result<Value> {
        if keys.is_empty() || keys.len() > 500 {
            return Err(Error::Invalid);
        }
        let mut groups = BTreeMap::<String, Vec<String>>::new();
        for k in &keys {
            let m = self.store.mailbox(&k.account_id)?;
            if !m.contains(&k.thread_id)? {
                return Err(Error::Unavailable);
            }
            let list = groups.entry(k.account_id.clone()).or_default();
            if !list.contains(&k.thread_id) {
                list.push(k.thread_id.clone())
            }
        }
        let receipt = spoke_store::random_id();
        let mut changed_keys = Vec::new();
        for (id, tids) in groups {
            let m = self.store.mailbox_mut(&id)?;
            let changed = match &operation {
                Some(op) => m.mutate(&tids, op, &receipt),
                None => m.snooze(&tids, until, &receipt),
            };
            match changed.and_then(|_| m.check_undo(&receipt)) {
                Ok(threads) => {
                    changed_keys.extend(threads.into_iter().map(|thread_id| ThreadKey {
                        account_id: id.clone(),
                        thread_id,
                    }));
                    if (m.account.sample || m.account.provider == model::Provider::Pop3)
                        && matches!(
                            &operation,
                            Some(Mutation::Archive | Mutation::Trash | Mutation::Move { .. })
                        )
                    {
                        // Optional progress must never fail a committed mailbox action.
                        let _ = m.record_clearance(now());
                    }
                }
                Err(e) => {
                    // Readers may already have seen the first mailbox. A
                    // compensation is a change too, even if a later undo fails.
                    let mut failure = None;
                    for prior in self.store.iter_mut() {
                        if let Err(error) = prior.undo(&receipt) {
                            failure.get_or_insert(error);
                        }
                    }
                    self.changed(keys);
                    if let Some(error) = failure {
                        return Err(error.into());
                    }
                    return Err(e.into());
                }
            }
        }
        let count = changed_keys.len();
        let mut result = json!({"receipt":receipt,"changed":count});
        if count > 0 {
            // Only a partial batch needs to say which earlier Undo offers it supersedes.
            if count != keys.len() {
                result["changedKeys"] = json!(changed_keys);
            }
            self.changed(changed_keys)
        }
        Ok(result)
    }
}
pub struct Engine {
    readers: InboxReaders,
    arrivals: arrivals::Arrivals,
    version: Arc<AtomicU64>,
    local: Arc<Mutex<State>>,
    busy: Mutex<HashSet<String>>,
    // Only a sync page makes the saved Gmail cost provisional. Search,
    // message opens and other mailbox leases leave that cost unchanged.
    gmail_reservations: Mutex<HashSet<String>>,
    // Each claimed message holds a read guard until its outcome is durable.
    delivery_stopped: RwLock<bool>,
    oauth: oauth::Sessions,
    device_model: device_model::Service,
    pairing: pairing::Service,
    endpoint: endpoint::Service,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    chatgpt: chatgpt::Service,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    handoff: handoff::Service,
}
impl Engine {
    pub fn open(dir: &Path, key: &[u8; 32]) -> Result<Self> {
        let mut store = Store::open(dir, key)?;
        at(Step::Sample);
        sample::upgrade(&mut store)?;
        Self::start(store)
    }
    /// Open real mailboxes only. Sample mailboxes left in an older profile are
    /// neither opened nor changed, and `sample` cannot install them again.
    pub fn open_connected(dir: &Path, key: &[u8; 32]) -> Result<Self> {
        Self::start(Store::open_connected(dir, key)?)
    }
    fn start(mut store: Store) -> Result<Self> {
        at(Step::Startup);
        let clock = now();
        for m in store.iter() {
            m.prune_images(clock)?;
            m.expire_follow_ups(clock)?;
        }
        let _ = pairing::Service::finish_removal(&mut store);
        at(Step::Readers);
        let readers = store.inbox_readers()?;
        let version = Arc::new(AtomicU64::new(1));
        let arrivals = arrivals::Arrivals::default();
        Ok(Self {
            readers,
            arrivals: arrivals.clone(),
            version: version.clone(),
            local: Arc::new(Mutex::new(State {
                store,
                reconnects: BTreeMap::new(),
                version,
                history: VecDeque::new(),
                arrivals,
            })),
            busy: Mutex::default(),
            gmail_reservations: Mutex::default(),
            delivery_stopped: RwLock::default(),
            oauth: Default::default(),
            device_model: Default::default(),
            pairing: Default::default(),
            endpoint: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            chatgpt: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            handoff: handoff::Service::default(),
        })
    }
    /// Call only at the final decision to quit. A busy result leaves future
    /// sends enabled. Success stops new claims until the next engine opens.
    pub fn try_stop_delivery(&self) -> bool {
        let Ok(mut stopped) = self.delivery_stopped.try_write() else {
            return false;
        };
        *stopped = true;
        true
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.local.lock().map_err(|_| Error::Internal)
    }
    /// Whether a mailbox can go now. Asked again once its ChatGPT sign-in is erased.
    fn check_remove(&self, state: &State, account_id: &str, discard: bool) -> Result<()> {
        if self
            .busy
            .lock()
            .map_err(|_| Error::Internal)?
            .contains(account_id)
        {
            return Err(Error::Conflict);
        }
        if !discard && state.store.mailbox(account_id)?.has_unsent()? {
            return Err(spoke_store::Error::Unsent.into());
        }
        Ok(())
    }
    fn remove(&self, account_id: &str, discard: bool) -> Result<Value> {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let generation = {
            let state = self.lock()?;
            self.check_remove(&state, account_id, discard)?;
            let generation = state.store.mailbox(account_id)?.generation.clone();
            drop(state);
            // Can wait for the network, so never hold the state lock here.
            self.chatgpt.forget(self, account_id)?;
            generation
        };
        let mut state = self.lock()?;
        self.check_remove(&state, account_id, discard)?;
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if state.store.mailbox(account_id)?.generation != generation
            || chatgpt::connected(state.store.mailbox(account_id)?)?
        {
            // A newly added account with the same address owns a different
            // store. The earlier approval must never delete that store.
            return Err(Error::Conflict);
        }
        let result = state.store.remove(account_id, discard);
        // A catalogue deletion can commit before removal of an encrypted
        // sidecar fails. Invalidate outstanding grants at the commit point.
        if state.store.mailbox(account_id).is_err() {
            state.reconnects.remove(account_id);
            self.arrivals.forget(account_id);
            self.device_model.forget(account_id);
            self.pairing.forget(account_id);
            self.endpoint.forget(account_id);
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            self.handoff.forget(account_id);
            state.changed(vec![]);
        }
        result?;
        Ok(Value::Null)
    }
    pub fn execute(&self, r: Request) -> Result<Value> {
        self.run(r, Arc::new(AtomicBool::new(false)))
    }
    pub fn run(&self, r: Request, cancel: Cancel) -> Result<Value> {
        self.dispatch(r, cancel, |id, access, mode, cancel| match access {
            ReplyAccess::Provider { token } => self.online(id, token, None, mode, cancel),
            ReplyAccess::Standard { app_password } => {
                self.sync_servers(id, app_password, mode, cancel)
            }
        })
    }

    // Choose the write policy once, before selecting a transport. A reminder
    // check must remain read-only even when a regular refresh would flush mail.
    fn dispatch(
        &self,
        r: Request,
        cancel: Cancel,
        refresh: impl FnOnce(&str, ReplyAccess<ServerPassword>, SyncMode, &Cancel) -> Result<Value>,
    ) -> Result<Value> {
        use Request::*;
        check(&cancel)?;
        let (id, access, mode) = match r {
            CheckReplies { account_id, access } => {
                // A receive-only request has no field for a separate SMTP secret.
                let access = match access {
                    ReplyAccess::Provider { token } => ReplyAccess::Provider { token },
                    ReplyAccess::Standard { app_password } => ReplyAccess::Standard {
                        app_password: ServerPassword::Shared(zeroize::Zeroizing::new(app_password)),
                    },
                };
                (account_id, access, SyncMode::ReceiveOnly)
            }
            Sync {
                account_id,
                token,
                inbox_first,
            } => (
                account_id,
                ReplyAccess::Provider { token },
                if inbox_first {
                    SyncMode::InboxFirst
                } else {
                    SyncMode::Foreground
                },
            ),
            BackgroundSync {
                account_id,
                token,
                inbox_first,
            } => (
                account_id,
                ReplyAccess::Provider { token },
                if inbox_first {
                    SyncMode::BackgroundInboxFirst
                } else {
                    SyncMode::Background
                },
            ),
            SyncStandard {
                account_id,
                app_password,
                background,
            } => {
                let mode = if background {
                    SyncMode::Background
                } else {
                    SyncMode::Foreground
                };
                (account_id, ReplyAccess::Standard { app_password }, mode)
            }
            other => return self.command(other, cancel),
        };
        refresh(&id, access, mode, &cancel)
    }

    fn command(&self, r: Request, cancel: Cancel) -> Result<Value> {
        use Request::*;
        let prepare_only = matches!(&r, PrepareStandard { .. });
        match r {
            OpenActivity {
                account_id,
                refresh,
                status_only,
            } => return self.open_activity(account_id.as_deref(), refresh, status_only, &cancel),
            Tracking {
                account_id,
                command,
            } => return self.tracking(&account_id, command, &cancel),
            Pairing { command } => return self.pairing.execute(self, command, &cancel),
            ReaderImages {
                account_id,
                command,
            } => {
                return self.reader_images(
                    &account_id,
                    command,
                    &cancel,
                    spoke_sync::reader_image::fetch,
                );
            }
            Endpoint { command } => return self.endpoint.execute(self, command, &cancel),
            DeviceModel { command } => return self.device_model.execute(self, command, &cancel),
            GoogleStart {
                client_id,
                login_hint,
            } => return self.oauth.start(&client_id, login_hint.as_deref()),
            GoogleCancel { session } => return self.oauth.cancel(&session),
            GoogleFinish { session } => return self.oauth.finish(&session, &cancel),
            GoogleRefresh {
                client_id,
                refresh_token,
            } => return oauth::refresh(&client_id, refresh_token),
            MailSettings { email } => return value(&spoke_sync::standard::mail_settings(&email)?),
            ServerSettings { account_id } => return value(&self.server_settings(&account_id)?),
            ConnectStandard {
                settings,
                app_password,
                expected_id,
            }
            | PrepareStandard {
                settings,
                app_password,
                expected_id,
            } => {
                let server = app_password.server(
                    settings,
                    std::time::Instant::now() + std::time::Duration::from_secs(90),
                    cancel.clone(),
                )?;
                if prepare_only {
                    return self.prepare_servers(&server, expected_id.as_deref(), &cancel);
                }
                return self.connect_servers(&server, expected_id.as_deref(), &cancel);
            }
            ResumeStandard {
                account_id,
                receipt,
            } => {
                return self.resume_servers(&account_id, &receipt, &cancel);
            }
            ConfirmAddress {
                account_id,
                previous_address,
                new_address,
                challenge,
            } => {
                return self.confirm_address(
                    &account_id,
                    &previous_address,
                    &new_address,
                    &challenge,
                    &cancel,
                );
            }
            Connect {
                provider,
                token,
                expected_id,
            } => return self.connect(provider, token, expected_id, &cancel),
            #[cfg(feature = "benchmark")]
            BenchmarkSeed { per_account } => return self.seed_benchmark(per_account, &cancel),
            #[cfg(feature = "benchmark")]
            BenchmarkBackfill { account_id } => {
                return self.backfill_benchmark(&account_id, &cancel);
            }
            LoadMessage {
                account_id,
                thread_id,
                message_id,
                message_revision,
                access,
            } => {
                return self.load_message(
                    ThreadKey {
                        account_id,
                        thread_id,
                    },
                    &message_id,
                    &message_revision,
                    access,
                    &cancel,
                );
            }
            RemoteSearch {
                account_id,
                token,
                query,
            } => {
                return self.online(
                    &account_id,
                    token,
                    Some(query),
                    SyncMode::Foreground,
                    &cancel,
                );
            }
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            Chatgpt { command } => return self.chatgpt.execute(self, command, &cancel),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            Handoff { command } => return self.handoff.execute(self, command, &cancel),
            FolderBadges { account_id } => {
                let reader = self.readers.pages()?;
                check(&cancel)?;
                let counts = reader.folder_badges(account_id.as_deref())?;
                check(&cancel)?;
                return value(&counts);
            }
            InboxCounts { account_id } => {
                let reader = self.readers.pages()?;
                check(&cancel)?;
                let counts = reader.inbox_counts(account_id.as_deref(), now())?;
                check(&cancel)?;
                return value(&counts);
            }
            List {
                account_id,
                view,
                query,
                limit,
                offset,
            } => {
                let limit = limit.unwrap_or(60);
                let offset = offset.unwrap_or(0);
                if !(1..=200).contains(&limit) || offset > 1_000_000 {
                    return Err(Error::Invalid);
                }
                #[cfg(feature = "benchmark")]
                let requested = std::time::Instant::now();
                let reader = self.readers.pages()?;
                #[cfg(feature = "benchmark")]
                let acquired = benchmark::acquired(requested);
                check(&cancel)?;
                // Publish changes after commit and capture the version before
                // any snapshot. A racing write may cause an extra refresh, but
                // can never be hidden behind a newer change cursor.
                let version = self.version.load(Ordering::Acquire);
                let spoke_store::Matches {
                    mut rows,
                    more,
                    incomplete,
                    offline,
                    offline_accounts,
                    can_try_related,
                    shorter_query,
                } = reader.list(
                    account_id.as_deref(),
                    view.unwrap_or_default(),
                    query.as_deref().unwrap_or(""),
                    now(),
                    offset..offset + limit,
                    cancel.clone(),
                )?;
                check(&cancel)?;
                if view.unwrap_or_default() == spoke_store::View::Inbox
                    && query.as_deref().unwrap_or("").is_empty()
                {
                    self.arrivals.mark(&mut rows, version);
                }
                let mut page = json!({"rows":rows,"more":more,"incomplete":incomplete,"offline":offline,"version":version});
                if !offline_accounts.is_empty() {
                    page["offlineAccounts"] = json!(offline_accounts);
                }
                if can_try_related {
                    page["canTryRelated"] = json!(true);
                }
                if let Some(shorter) = shorter_query {
                    page["shorterQuery"] = json!(shorter);
                }
                #[cfg(feature = "benchmark")]
                let page = benchmark::list_times(page, requested, acquired);
                return Ok(page);
            }
            ContactContext {
                account_id,
                thread_id,
            } => {
                let reader = self.readers.threads()?;
                check(&cancel)?;
                let contact = reader.contact_context(&account_id, &thread_id)?;
                check(&cancel)?;
                return value(&contact);
            }
            ContactMessages {
                account_id,
                source_thread_id,
                thread_id,
                email,
            } => {
                let reader = self.readers.threads()?;
                check(&cancel)?;
                let messages =
                    reader.contact_messages(&account_id, &source_thread_id, &thread_id, &email)?;
                check(&cancel)?;
                return value(&messages);
            }
            FollowUp {
                account_id,
                command: request::FollowUpCommand::List { thread_id },
            } => {
                let reader = self.readers.threads()?;
                check(&cancel)?;
                let items = reader.thread_follow_ups(&account_id, &thread_id)?;
                check(&cancel)?;
                return value(&items);
            }
            Thread {
                account_id,
                thread_id,
            } => {
                #[cfg(feature = "benchmark")]
                let requested = std::time::Instant::now();
                let reader = self.readers.threads()?;
                #[cfg(feature = "benchmark")]
                benchmark::acquired(requested);
                check(&cancel)?;
                let thread =
                    reader.thread_with(&account_id, &thread_id, compose::reader_thread)??;
                check(&cancel)?;
                return value(&thread);
            }
            ReplySource {
                account_id,
                thread_id,
                draft_id,
            } => {
                let reader = self.readers.threads()?;
                check(&cancel)?;
                let (message, newer, earlier) =
                    reader.reply_source(&account_id, &thread_id, &draft_id)?;
                check(&cancel)?;
                return Ok(json!({"message":message,"newer":newer,"earlier":earlier}));
            }
            ReplyConversation {
                account_id,
                thread_id,
                draft_id,
                message_id,
            } => {
                let reader = self.readers.threads()?;
                check(&cancel)?;
                let (messages, more) = reader.reply_conversation(
                    &account_id,
                    &thread_id,
                    &draft_id,
                    message_id.as_deref(),
                )?;
                check(&cancel)?;
                return Ok(json!({"messages": messages, "more": more}));
            }
            Remove {
                account_id,
                discard_unsent,
            } => return self.remove(&account_id, discard_unsent.unwrap_or(false)),
            _ => {}
        }
        #[cfg(feature = "benchmark")]
        let requested = std::time::Instant::now();
        let mut state = self.lock()?;
        #[cfg(feature = "benchmark")]
        benchmark::acquired(requested);
        check(&cancel)?;
        let clock = now();
        let file_when_sent = matches!(r, QueueAndDone { .. });
        let acknowledge_group = matches!(
            r,
            Queue {
                acknowledge_group: true,
                ..
            } | QueueAndDone {
                acknowledge_group: true,
                ..
            }
        );
        let separate = match &r {
            QueueSeparately {
                recipient_count,
                delivery,
                ..
            } => Some((
                *recipient_count,
                spoke_store::tracking::Settings {
                    origin: delivery.origin.clone(),
                    pixel: delivery.pixel,
                    receipt: delivery.receipt,
                    spoke_footer: delivery.spoke_footer,
                },
            )),
            _ => None,
        };
        match r {
            Accounts => return value(&state.store.accounts()),
            Snippets { command } => return snippets::execute(&mut state, command),
            Signature { account_id, text } => {
                return value(&state.store.set_signature(&account_id, &text)?);
            }
            Sample => {
                let accounts = sample::install(&mut state.store, clock)?;
                state.changed(vec![]);
                return value(&accounts);
            }
            Attachment {
                account_id,
                message_id,
                index,
                file_version,
            } => {
                return value(&state.store.mailbox(&account_id)?.selected_attachment(
                    &message_id,
                    index,
                    &file_version,
                )?);
            }
            PreviewAttachment {
                account_id,
                message_id,
                index,
                file_version,
            } => {
                let text = state.store.mailbox(&account_id)?.preview_attachment(
                    &message_id,
                    index,
                    &file_version,
                )?;
                return Ok(json!({"text":text}));
            }
            Achievements {
                account_id,
                offset_minutes,
                action,
            } => {
                return value(&state.store.mailbox(&account_id)?.achievements(
                    action,
                    clock,
                    offset_minutes,
                )?);
            }
            Rules {
                account_id,
                command,
            } => {
                use spoke_store::rules::RulesCommand::*;
                let edited = matches!(
                    &command,
                    Apply { .. } | Undo { .. } | Remove { .. } | Restore { .. }
                );
                let response = state.store.mailbox(&account_id)?.rules(command, clock)?;
                if edited {
                    state.changed(vec![]);
                }
                return Ok(response);
            }
            CleanupArchive {
                account_id,
                sender,
                thread_ids,
            } => {
                if thread_ids.is_empty() || thread_ids.len() > 100 {
                    return Err(Error::Invalid);
                }
                let mailbox = state.store.mailbox(&account_id)?;
                // A preview can outlive a reply or a new draft. Check the full
                // selection again with the store lock held and fail as a unit.
                let mut allowed = mailbox
                    .cleanup_candidates(&sender, clock)?
                    .into_iter()
                    .collect::<HashSet<_>>();
                let mut keys = Vec::with_capacity(thread_ids.len());
                for tid in thread_ids {
                    if !allowed.remove(&tid) {
                        return Err(Error::Store(spoke_store::Error::Conflict));
                    }
                    keys.push(key(mailbox, &tid));
                }
                return state.mutate(keys, Some(Mutation::Archive), 0);
            }
            MarkViewedRead {
                account_id,
                thread_id,
                messages,
            } => {
                let mut versions = BTreeMap::new();
                for message in &messages {
                    if message.id.is_empty()
                        || versions
                            .insert(message.id.as_str(), message.revision.as_str())
                            .is_some()
                    {
                        return Err(Error::Invalid);
                    }
                }
                if versions.is_empty() || thread_id.is_empty() {
                    return Err(Error::Invalid);
                }
                let mailbox = state.store.mailbox_mut(&account_id)?;
                let (receipt, count) = mailbox.mark_viewed_read(&thread_id, &versions)?;
                let changed = count > 0;
                if changed {
                    state.changed(vec![ThreadKey {
                        account_id,
                        thread_id,
                    }]);
                }
                return Ok(json!({"receipt":receipt, "changed":u8::from(changed)}));
            }
            Mutate { keys, action } => return state.mutate(keys, Some(action), 0),
            Snooze { keys, until } => return state.mutate(keys, None, until),
            Undo { receipt } => {
                if receipt.is_empty() {
                    return Err(Error::Invalid);
                }
                for m in state.store.iter() {
                    m.check_undo(&receipt)?;
                }
                if !state.update_mailboxes(|m| {
                    Ok(m.undo(&receipt)?.iter().map(|tid| key(m, tid)).collect())
                })? {
                    return Err(Error::Unavailable);
                }
            }
            Compose {
                account_id,
                thread_id,
                mode,
                sender,
                expected_source,
            } => {
                let m = state.store.mailbox(&account_id)?;
                let draft = compose::compose_from(
                    m,
                    thread_id,
                    mode,
                    sender.as_deref(),
                    expected_source.as_ref(),
                    clock,
                )?;
                return editor_draft(m, &draft);
            }
            BeginReply {
                account_id,
                thread_id,
                mode,
                sender,
                expected_source,
            } => {
                return value(&compose::begin_reply(
                    state.store.mailbox(&account_id)?,
                    thread_id,
                    mode,
                    sender.as_deref(),
                    expected_source.as_ref(),
                    clock,
                )?);
            }
            SenderOptions {
                account_id,
                draft_id,
            } => {
                return value(
                    &state
                        .store
                        .mailbox(&account_id)?
                        .sender_options(draft_id.as_deref())?,
                );
            }
            CopyFromPrimary {
                account_id,
                draft_id,
                sender,
                expected_revision,
            } => {
                let copy = state.store.mailbox(&account_id)?.copy_from_primary(
                    &draft_id,
                    &sender,
                    expected_revision,
                    clock,
                )?;
                state.draft_changed(&copy);
                return editor_draft(state.store.mailbox(&account_id)?, &copy);
            }
            Identity { account_id, draft } => {
                return value(&state.store.mailbox(&account_id)?.sender(&draft)?);
            }
            Save {
                draft,
                expected_revision,
            } => {
                state.save_draft(&draft, clock, expected_revision, true)?;
                return editor_draft(state.store.mailbox(&draft.account_id)?, &draft);
            }
            RecoverDraft {
                draft,
                sender,
                recovery_id,
                restore_delivery,
                undo_discard,
            } => {
                let recovered = state
                    .store
                    .mailbox(&draft.account_id)?
                    .recover_with_options(
                        draft,
                        &sender,
                        clock,
                        recovery_id.as_deref(),
                        restore_delivery.as_ref(),
                        undo_discard,
                    )?;
                state.draft_changed(&recovered);
                return editor_draft(state.store.mailbox(&recovered.account_id)?, &recovered);
            }
            MailboxOverview {
                account_id,
                draft_account_id,
                include_saved_searches,
                include_preview,
                limit,
                offset,
            } => {
                let mut overview = state.overview(
                    account_id.as_deref(),
                    draft_account_id.as_deref(),
                    include_preview,
                    limit,
                    offset,
                    &cancel,
                )?;
                if include_saved_searches {
                    overview.include_saved_searches(&state, account_id.as_deref(), &cancel)?;
                }
                return value(&overview);
            }
            DraftRows {
                account_id,
                include_preview,
                limit,
                offset,
            } => {
                return value(&state.draft_page(
                    account_id.as_deref(),
                    include_preview,
                    limit,
                    offset,
                    &cancel,
                )?);
            }
            DraftCc {
                account_id,
                draft_id,
                expected_revision,
            } => {
                let mailbox = state.store.mailbox(&account_id)?;
                let cc = mailbox.draft_cc_preview(&draft_id, expected_revision)?;
                return Ok(json!({
                    "accountId": account_id, "draftId": draft_id,
                    "revision": expected_revision, "ccPreview": cc
                }));
            }
            ThreadDraftRows {
                account_id,
                thread_id,
                include_preview,
                limit,
                offset,
            } => {
                return value(&state.thread_draft_page(
                    &account_id,
                    &thread_id,
                    include_preview,
                    limit,
                    offset,
                    &cancel,
                )?);
            }
            OpenThreadDraft {
                account_id,
                thread_id,
                draft_id,
                expected_revision,
                require_single,
            } => {
                return value(&compose::open_thread_draft(
                    state.store.mailbox(&account_id)?,
                    &thread_id,
                    &draft_id,
                    expected_revision,
                    require_single,
                )?);
            }
            OpenDraft {
                account_id,
                draft_id,
            } => {
                let m = state.store.mailbox(&account_id)?;
                if m.outbox()?.iter().any(|o| o.draft_id == draft_id) {
                    return Err(Error::Conflict);
                }
                return editor_draft(m, &m.draft(&draft_id)?.ok_or(Error::Unavailable)?);
            }
            RetryDraft {
                account_id,
                draft_id,
            } => state.store.mailbox(&account_id)?.retry_draft(&draft_id)?,
            KeepLocal {
                account_id,
                draft_id,
            } => {
                let m = state.store.mailbox_mut(&account_id)?;
                let draft = m.keep_local(&draft_id)?;
                return editor_draft(m, &draft);
            }
            DeliveryIssues { account_id } => {
                return value(&overview::DeliveryIssues::read(
                    state.store.mailbox(&account_id)?,
                    &cancel,
                )?);
            }
            Abandon {
                account_id,
                draft_id,
                internet_id,
                confirmed,
            } => {
                let draft = state.store.mailbox_mut(&account_id)?.abandon(
                    &draft_id,
                    &internet_id,
                    confirmed,
                )?;
                state.draft_changed(&draft);
                return editor_draft(state.store.mailbox(&draft.account_id)?, &draft);
            }
            Drafts { account_id } => {
                let mut drafts = vec![];
                for m in state.boxes(account_id.as_deref())? {
                    drafts.extend(m.drafts()?)
                }
                return value(&drafts);
            }
            Discard {
                account_id,
                draft_id,
                expected_revision,
            } => {
                let m = state.store.mailbox_mut(&account_id)?;
                let thread = m.draft_thread(&draft_id)?;
                m.discard_if_current(&draft_id, expected_revision)?;
                if let Some(thread_id) = thread {
                    state.changed(vec![ThreadKey {
                        account_id,
                        thread_id,
                    }]);
                }
            }
            Queue {
                acknowledge_group: _,
                draft,
                sender,
                expected_revision,
                acknowledge_missing,
                undo_seconds,
            }
            | QueueSeparately {
                draft,
                sender,
                expected_revision,
                acknowledge_missing,
                undo_seconds,
                ..
            }
            | QueueAndDone {
                acknowledge_group: _,
                draft,
                sender,
                expected_revision,
                acknowledge_missing,
                undo_seconds,
            } => {
                let m = state.store.mailbox_mut(&draft.account_id)?;
                // A composer may have stayed open while the mailbox was renamed.
                // Bind the approval to the From address that was actually shown.
                match sender {
                    Some(displayed) if displayed.eq_ignore_ascii_case(&m.sender(&draft)?) => {}
                    None if m.account.sample => {}
                    _ => return Err(Error::WrongAccount),
                }
                compose::validate(m, &draft)?;
                let options = spoke_store::QueueOptions {
                    expected_revision,
                    acknowledge_missing,
                    acknowledge_group,
                    file_when_sent,
                    undo_seconds,
                };
                let queued = match separate {
                    Some((count, reviewed)) => {
                        m.queue_separately(&draft, clock, options, count, &reviewed)?
                    }
                    None => m.queue_with_options(&draft, clock, options)?,
                };
                state.draft_changed(&draft);
                return value(&queued);
            }
            DeliverySchedule => {
                let mut schedule = BTreeMap::new();
                for m in state.store.iter() {
                    if let Some(at) = online::next_send_at(m)? {
                        schedule.insert(&m.account.id, at);
                    }
                }
                return value(&schedule);
            }
            Outbox { account_id } => {
                let mut items = vec![];
                for m in state.boxes(account_id.as_deref())? {
                    items.extend(m.outbox()?)
                }
                return value(&items);
            }
            RescheduleSend {
                account_id,
                draft_id,
                ticket,
                until,
            } => {
                let item = state
                    .store
                    .mailbox_mut(&account_id)?
                    .reschedule_send(&draft_id, &ticket, until, clock)?;
                if let Some(thread_id) = &item.thread_id {
                    state.changed(vec![ThreadKey {
                        account_id,
                        thread_id: thread_id.clone(),
                    }]);
                }
                return value(&item);
            }
            CancelSend {
                account_id,
                draft_id,
                ticket,
                expected_revision,
            } => {
                let draft = state.store.mailbox_mut(&account_id)?.cancel_if_current(
                    &draft_id,
                    ticket.as_deref(),
                    expected_revision,
                )?;
                state.draft_changed(&draft);
                return editor_draft(state.store.mailbox(&draft.account_id)?, &draft);
            }
            SendState {
                account_id,
                draft_id,
                ticket,
            } => {
                let mailbox = state.store.mailbox(&account_id)?;
                return Ok(Value::String(mailbox.send_state(&draft_id, &ticket)?));
            }
            Tick => {
                state.update_mailboxes(|m| {
                    m.prune_images(clock)?;
                    sample::tick(m, clock)
                })?;
            }
            Changes { since } => return Ok(state.changes(since)),
            Status { account_id } => {
                let m = state.store.mailbox(&account_id)?;
                let (part, offline) = m.status()?;
                let (pending, failed) = m.pending_counts()?;
                let mut progress = online::mailbox_progress(m, clock)?;
                // Active reads reserve the worst-case cost before network I/O.
                // Only announce a pause once that estimate has settled.
                if progress.resume_at.is_some()
                    && self
                        .gmail_reservations
                        .lock()
                        .map_err(|_| Error::Internal)?
                        .contains(&account_id)
                {
                    progress.resume_at = None;
                }
                return Ok(json!({
                    "addressChange":online::address_offer(m)?,"incomplete":part,"offline":offline,
                    "pending":pending,"failed":failed,"lostEdits":m.lost_edits()?,"conflicts":m.conflicts()?,
                    "localAI":assistant::enabled(m)?,"deviceModel":device_model::enabled(m)?,
                    "retryAfter":m.get::<i64>("retryAfter")?,"outgoingError":m.get::<String>("outgoingError")?,
                    "lastSyncedAt":m.last_synced_at(clock)?,
                    "inboxCheckedAt":progress.inbox_checked_at,
                    "historyPending":progress.messages.is_some(),"historyMessages":progress.messages,
                    "historyTotal":progress.total,
                    "historyChecked":progress.rechecked,"historyStalled":progress.stalled,
                    "historyRetryAfter":progress.retry_after,"historyResumeAt":progress.resume_at,
                    "folderListPaused":progress.folder_list_paused,
                    "nextSendAt":online::next_send_at(m)?
                }));
            }
            DismissLostEdits { account_id } => {
                state.store.mailbox(&account_id)?.dismiss_lost()?;
                state.changed(vec![]);
            }
            Retry { account_id } => {
                state.store.mailbox(&account_id)?.retry_failed()?;
                state.changed(vec![]);
            }
            ReminderAlerts { command } => {
                use request::ReminderAlertsCommand;
                match command {
                    ReminderAlertsCommand::List {} => {
                        let mailboxes = state
                            .store
                            .iter()
                            .map(|m| online::alert_for_mailbox(m, clock))
                            .collect::<Result<Vec<_>>>()?;
                        return Ok(json!({"mailboxes": mailboxes}));
                    }
                    ReminderAlertsCommand::Set {
                        account_id,
                        enabled,
                    } => {
                        state
                            .store
                            .mailbox(&account_id)?
                            .set_reminder_alerts(enabled)?;
                    }
                    ReminderAlertsCommand::Acknowledge {
                        account_id,
                        id,
                        revision,
                    } => {
                        state
                            .store
                            .mailbox(&account_id)?
                            .acknowledge_reminder_alert(&id, &revision, clock)?;
                    }
                }
            }
            FollowUp {
                account_id,
                command,
            } => {
                use request::FollowUpCommand::*;
                let mailbox = state.store.mailbox(&account_id)?;
                let change = match command {
                    List { .. } => unreachable!("read on the thread connection"),
                    Dismiss {
                        thread_id,
                        draft_id,
                        revision,
                    } => mailbox.change_follow_up(&thread_id, &draft_id, &revision, None, clock)?,
                    Reschedule {
                        thread_id,
                        draft_id,
                        revision,
                        due,
                    } => mailbox.change_follow_up(
                        &thread_id,
                        &draft_id,
                        &revision,
                        Some(due),
                        clock,
                    )?,
                    Undo { receipt } => mailbox.undo_follow_up(&receipt, clock)?,
                };
                state.changed(vec![ThreadKey {
                    account_id,
                    thread_id: change.thread_id.clone(),
                }]);
                return value(&change);
            }
            Reminders { account_id } => {
                return value(&state.store.mailbox(&account_id)?.reminders()?);
            }
            Dismiss {
                account_id,
                draft_id,
            } => state.store.mailbox(&account_id)?.dismiss(&draft_id)?,
            Classify {
                account_id,
                thread_id,
                category,
            } => {
                state
                    .store
                    .mailbox(&account_id)?
                    .correct(&thread_id, category.as_deref())?;
                state.changed(vec![ThreadKey {
                    account_id,
                    thread_id,
                }]);
            }
            SaveSearch {
                account_id,
                name,
                query,
            } => {
                if name.trim().is_empty() || name.len() > 120 {
                    return Err(Error::Invalid);
                }
                let m = state.store.mailbox(&account_id)?;
                let mut saved = m
                    .get::<BTreeMap<String, String>>("searches")?
                    .unwrap_or_default();
                if let Some(q) = query {
                    spoke_store::Filter::parse(&q)?;
                    saved.insert(name, q);
                } else {
                    saved.remove(&name);
                }
                m.set("searches", &saved)?;
            }
            SavedSearches { account_id } => {
                return value(&state.saved_searches(account_id.as_deref(), &cancel)?);
            }
            EditSavedSearch {
                account_ids,
                name,
                query,
                remove,
            } => {
                state.edit_saved_search(&account_ids, &name, &query, remove)?;
            }
            Searches { account_id } => {
                return value(
                    &state
                        .store
                        .mailbox(&account_id)?
                        .get::<BTreeMap<String, String>>("searches")?
                        .unwrap_or_default(),
                );
            }
            other => {
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                let changed = match &other {
                    SetLocalAI { account_id, .. } | SetLocalAi { account_id, .. } => {
                        Some(account_id.clone())
                    }
                    _ => None,
                };
                let result = assistant::execute(&mut state, other, clock)?;
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                if let Some(account_id) = changed {
                    self.handoff.forget(&account_id);
                }
                return Ok(result);
            }
        }
        Ok(Value::Null)
    }
}
