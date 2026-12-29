//! ChatGPT sign-in and plan use. Connected mail uses the composer's reviewed request.
//!
//! `spoke_plan` talks to OpenAI and `spoke_plan_vault` protects the sign-in. This module ties both
//! to one mailbox. Sign-ins and drafts run on their own threads and never keep the engine open.
//!
//! Never call `spoke_plan` or the credential store while holding the engine lock or
//! `Shared::live`. Storing a credential takes the engine lock from inside `spoke_plan`.
mod failure;
mod jobs;
mod ledger;
pub(super) mod mail;

use self::{
    failure::{Failure, Problem, camel},
    jobs::{DraftJob, Phase, SignInJob, Slot, tokens, watched},
    ledger::{Ending, Ledger, Owner, Saved},
};
use super::{Cancel, Engine, Error, State, check};
use serde::Deserialize;
use serde_json::{Value, json};
use spoke_plan::{
    CancelToken, Connected, ConnectionId, ConnectionStatus, ErrorKind, HostId, LocalAccount,
    PendingSignIn, PlanClient, Revocation, SampleGoal, SamplePreview, SampleThread, SecretStore,
    Session, SignIn, StoreError, UsageControls, UsageSnapshot, UsageStatus,
};
// Test builds never call it. Naming it keeps Cargo from reporting an unused dependency.
#[cfg(feature = "synthetic-chatgpt")]
use spoke_plan_vault as _;
use spoke_store::Mailbox;
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, atomic::AtomicBool},
    thread,
    time::Duration,
};

/// Most model requests a mailbox can allow until Spoke restarts.
const MAX_REQUESTS: u32 = 100;
/// How long signing out waits for OpenAI. The tokens are erased here either way.
const REVOKE_LIMIT: Duration = Duration::from_secs(10);
pub(super) const COST: &str = "One ChatGPT plan request. It may use credits if your personal or workspace settings allow it. \
    No API key is used.";

/// `{"op":"chatgpt","accountId":…,"action":…}`
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    account_id: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Action {
    Status,
    Unlock,
    Connect {
        enable_plan: Option<bool>,
    },
    Cancel {
        id: String,
    },
    Models,
    Verify {
        model: String,
        consent: Option<bool>,
    },
    SetUsage {
        paused: bool,
        max_requests: u32,
    },
    ResumeUsage,
    Preview {
        #[serde(with = "ThreadName")]
        thread: SampleThread,
        #[serde(with = "GoalName")]
        goal: SampleGoal,
        model: String,
    },
    Approve {
        preview_id: String,
    },
    Poll {
        id: String,
        cursor: Option<usize>,
    },
    Disconnect,
    Forget,
}

#[derive(Deserialize)]
#[serde(remote = "SampleThread", rename_all = "camelCase")]
enum ThreadName {
    VenueBooking,
    InvoiceQuestion,
    HostileRequest,
}

#[derive(Deserialize)]
#[serde(remote = "SampleGoal", rename_all = "camelCase")]
enum GoalName {
    Accept,
    Decline,
    AskForDetails,
}

/// Lock without spreading a panic from another thread.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a mailbox still names a credential.
///
/// Check this under the same engine lock that removes the mailbox. A sign-in needs that lock to
/// name what it stores, so nothing can be left behind.
pub(super) fn connected(mailbox: &Mailbox) -> super::Result<bool> {
    let saved = mailbox.get::<Saved>(ledger::SETTING)?;
    Ok(saved.is_some_and(|saved| saved.connection.is_some()))
}

/// ChatGPT for one engine. It does nothing until the first request, so it can't slow a launch.
#[derive(Default)]
pub struct Service(Arc<Shared>);

#[derive(Default)]
struct Shared {
    /// `None` inside where the platform has no protected store.
    vault: OnceLock<Option<Arc<dyn SecretStore>>>,
    #[cfg(feature = "synthetic-chatgpt")]
    openai: OnceLock<(Arc<dyn spoke_plan::Transport>, Arc<dyn spoke_plan::Clock>)>,
    ledger: OnceLock<Arc<Ledger>>,
    plan: Mutex<Option<Plan>>,
    /// By mailbox generation.
    live: Mutex<HashMap<String, Live>>,
}

/// What this process knows about one mailbox. A restart begins with nothing.
#[derive(Default)]
struct Live {
    sign_in: Option<SignInJob>,
    /// Registered with ChatGPT by a sign-in that failed afterwards. The next one reuses it.
    unfinished: Option<ConnectionId>,
    preview: Option<SamplePreview>,
    draft: Option<Arc<DraftJob>>,
    /// Set while a model request runs.
    busy: Arc<AtomicBool>,
    /// Held while signing out or deleting, so another request waits for the outcome.
    leaving: Arc<Mutex<()>>,
    revocation: Option<Revocation>,
    /// Why the credential store could not be used. Asking again can show an OS prompt, so
    /// polling repeats this instead.
    blocked: Option<Failure>,
}

#[derive(Clone)]
struct Plan {
    client: PlanClient,
    ledger: Arc<Ledger>,
}

impl Plan {
    /// Call `spoke_plan`. A panic counts as a failure, so a job always ends.
    fn run<T>(&self, work: impl FnOnce() -> spoke_plan::Result<T>) -> Result<T, Failure> {
        let error = match catch_unwind(AssertUnwindSafe(work)) {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(error)) => error,
            Err(_) => return Err(Failure::Internal),
        };
        Err(match (error.kind(), error.reason()) {
            (ErrorKind::BindingMismatch, _)
            | (ErrorKind::SecretStore, Some("decode" | "version")) => Failure::Unreadable,
            (ErrorKind::SecretStore, _) if self.ledger.is_locked() => Failure::Locked,
            _ => Failure::Plan(error),
        })
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Locked => Self::Locked,
            StoreError::Failed => Self::Refused(ErrorKind::SecretStore),
        }
    }
}

#[cfg(feature = "synthetic-chatgpt")]
impl Engine {
    /// Use a synthetic OpenAI and credential store. `None` acts like a platform without one.
    pub fn with_synthetic_chatgpt(
        self,
        store: Option<Arc<dyn SecretStore>>,
        transport: Arc<dyn spoke_plan::Transport>,
        clock: Arc<dyn spoke_plan::Clock>,
    ) -> Self {
        let _ = self.chatgpt.0.vault.set(store);
        let _ = self.chatgpt.0.openai.set((transport, clock));
        self
    }
}

impl Shared {
    #[cfg(not(feature = "synthetic-chatgpt"))]
    fn vault(&self) -> Option<Arc<dyn SecretStore>> {
        self.vault.get_or_init(spoke_plan_vault::open).clone()
    }

    #[cfg(not(feature = "synthetic-chatgpt"))]
    fn client(&self, host: HostId, store: Arc<dyn SecretStore>) -> spoke_plan::Result<PlanClient> {
        PlanClient::new(host, store)
    }

    /// Only what a test supplied. The real store and service can't be reached in this build.
    #[cfg(feature = "synthetic-chatgpt")]
    fn vault(&self) -> Option<Arc<dyn SecretStore>> {
        self.vault.get().cloned().flatten()
    }

    #[cfg(feature = "synthetic-chatgpt")]
    fn client(&self, host: HostId, store: Arc<dyn SecretStore>) -> spoke_plan::Result<PlanClient> {
        let (transport, clock) = self.openai.get().cloned().expect("set with the store");
        PlanClient::with_transport(host, store, transport, clock)
    }

    /// Reading a connection can touch the protected store. Never hold
    /// the job lock across it. If the callback finished in the meantime,
    /// read again before publishing its result alongside the session.
    fn status_snapshot<T, R>(
        &self,
        generation: &str,
        mut read: impl FnMut(Option<Failure>) -> super::Result<T>,
        render: impl FnOnce(&Live, T) -> super::Result<R>,
    ) -> super::Result<R> {
        let stamp = |live: &Live| {
            (
                live.sign_in.as_ref().map(|job| (job.id.clone(), job.phase)),
                live.revocation,
            )
        };
        for _ in 0..4 {
            let (before, blocked) = {
                let mut all = lock(&self.live);
                let live = all.entry(generation.to_owned()).or_default();
                (stamp(live), live.blocked.clone())
            };
            let snapshot = read(blocked)?;
            let all = lock(&self.live);
            let live = all.get(generation).ok_or(Error::Unavailable)?;
            if stamp(live) == before {
                return render(live, snapshot);
            }
        }
        // Multiple concurrent changes. Let the host's next poll retry.
        Err(Error::Unavailable)
    }

    /// Record how a sign-in ended.
    fn signed_in(&self, generation: &str, id: &str, result: Result<Connected, Failure>) {
        let mut all = lock(&self.live);
        // Gone when the mailbox was removed meanwhile.
        let Some(live) = all.get_mut(generation) else {
            return;
        };
        if result.is_ok() {
            // `spoke_plan` dropped these together with the previous session.
            live.preview = None;
            live.unfinished = None;
            live.revocation = None;
            live.blocked = None;
        }
        let Some(job) = live.sign_in.as_mut().filter(|job| job.id == id) else {
            return;
        };
        // A replaced or forgotten attempt cannot supply the registration
        // for a future sign-in when its callback eventually returns.
        if let Err(Failure::Plan(error)) = &result
            && job.is_running()
            && let Some(connection) = error.connection()
        {
            live.unfinished = Some(connection.clone());
        }
        match result {
            Ok(connected) => {
                job.phase = Phase::Completed;
                job.show_plan_welcome = connected.show_plan_welcome;
            }
            Err(failure) => job.fail(failure),
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let all = std::mem::take(&mut *lock(&self.0.live));
        for live in all.into_values() {
            live.stop();
        }
    }
}

impl Live {
    fn stop(self) {
        if let Some(job) = self.sign_in {
            job.stop.cancel();
        }
        if let Some(job) = self.draft {
            job.cancel();
        }
    }
}

impl Service {
    pub fn execute(
        &self,
        engine: &Engine,
        command: Command,
        cancel: &Cancel,
    ) -> super::Result<Value> {
        let (call, eligible) = self.call(engine, command.account_id, cancel)?;
        match command.action {
            _ if !eligible => Ok(call.unavailable("localOnly")),
            _ if self.0.vault().is_none() => Ok(call.unavailable("unsupportedPlatform")),
            Action::Preview { .. } | Action::Approve { .. } | Action::Poll { .. }
                if call.account.kind() != spoke_plan::AccountKind::Sample =>
            {
                Err(Error::Denied)
            }
            Action::Poll { id, cursor } => call.poll(&id, cursor.unwrap_or(0)),
            action => call.run(action),
        }
    }

    /// Revoke and erase what ChatGPT stored for a mailbox that is about to be removed.
    ///
    /// Call it without the engine lock. If it fails, keep the mailbox so the user can try again.
    pub fn forget(&self, engine: &Engine, account_id: &str) -> super::Result<()> {
        let cancel = Cancel::default();
        let (call, _) = self.call(engine, account_id.into(), &cancel)?;
        match call.leave(Ending::Forget) {
            Ok(()) => {
                lock(&self.0.live).remove(&call.owner.generation);
                Ok(())
            }
            Err(Problem::Host(error)) => Err(error),
            Err(Problem::Chat(_)) => Err(Error::Unavailable),
        }
    }

    fn call<'a>(
        &'a self,
        engine: &'a Engine,
        account_id: String,
        host: &'a Cancel,
    ) -> super::Result<(Call<'a>, bool)> {
        let state = engine.lock()?;
        let mailbox = state.store.mailbox(&account_id)?;
        let call = Call {
            shared: &self.0,
            state: &engine.local,
            endpoint: &engine.endpoint,
            // Sealed to the mailbox, so its successor under the same ID can't open the record.
            account: if mailbox.account.sample {
                LocalAccount::sample(&mailbox.generation)
            } else {
                LocalAccount::real(&mailbox.generation)
            }
            .map_err(|_| Error::Internal)?,
            owner: Owner {
                generation: mailbox.generation.clone(),
                account_id,
            },
            host,
        };
        Ok((call, mailbox.account.sample || mail::supported(mailbox)))
    }
}

/// One request for one mailbox.
struct Call<'a> {
    shared: &'a Arc<Shared>,
    state: &'a Arc<Mutex<State>>,
    endpoint: &'a crate::endpoint::Service,
    owner: Owner,
    account: LocalAccount,
    host: &'a Cancel,
}

type Opened = (Plan, Session);

/// The sign-in page of one attempt.
struct Page {
    sign_in: String,
    url: String,
}

impl Call<'_> {
    fn run(&self, action: Action) -> super::Result<Value> {
        let mut page = None;
        let result = match action {
            Action::Status | Action::Poll { .. } => Ok(()),
            Action::Unlock => self.open(true).map(drop),
            Action::Connect { enable_plan } => self
                .connect(enable_plan == Some(true))
                .map(|opened| page = Some(opened)),
            Action::Cancel { id } => {
                self.cancel(&id);
                Ok(())
            }
            Action::Models => self.models(),
            Action::Verify { model, consent } => self.verify(&model, consent == Some(true)),
            Action::SetUsage {
                paused,
                max_requests,
            } => self.set_usage(paused, max_requests),
            Action::ResumeUsage => self
                .session()
                .map(|(_, session)| session.resume_after_limit()),
            Action::Preview {
                thread,
                goal,
                model,
            } => self.preview(thread, goal, &model),
            Action::Approve { preview_id } => self.approve(&preview_id),
            Action::Disconnect => self.leave(Ending::SignOut),
            Action::Forget => self.leave(Ending::Forget),
        };
        let failure = match result {
            Ok(()) => None,
            Err(Problem::Host(error)) => return Err(error),
            Err(Problem::Chat(failure)) => {
                check(self.host)?;
                Some(failure)
            }
        };
        self.view(failure, page)
    }

    /// Change what is known about this mailbox. Do nothing slow inside.
    fn live<T>(&self, change: impl FnOnce(&mut Live) -> T) -> T {
        let mut all = lock(&self.shared.live);
        change(all.entry(self.owner.generation.clone()).or_default())
    }

    fn saved(&self) -> super::Result<Saved> {
        self.owner.update(self.state, |saved| saved.clone())
    }

    /// The credential store. Making it reads nothing.
    fn ledger(&self) -> Result<Arc<Ledger>, Failure> {
        let vault = self.shared.vault().ok_or(Failure::Internal)?;
        let made = self
            .shared
            .ledger
            .get_or_init(|| Arc::new(Ledger::new(vault, Arc::downgrade(self.state))));
        Ok(Arc::clone(made))
    }

    /// The ChatGPT client, made on first use.
    fn plan(&self) -> Result<Plan, Failure> {
        let mut made = lock(&self.shared.plan);
        if let Some(plan) = &*made {
            return Ok(plan.clone());
        }
        let ledger = self.ledger()?;
        let host = ledger.installation()?;
        let store = Arc::clone(&ledger) as Arc<dyn SecretStore>;
        let client = self.shared.client(host, store).map_err(Failure::Plan)?;
        Ok(made.insert(Plan { client, ledger }).clone())
    }

    /// Wait for one request to OpenAI.
    fn ask<T>(
        &self,
        plan: &Plan,
        stop: &CancelToken,
        request: impl FnOnce() -> spoke_plan::Result<T>,
    ) -> Result<T, Failure> {
        watched(self.host, stop, None, || plan.run(request))
    }

    /// The stored connection, if there is one. Finishes an interrupted sign-out or deletion
    /// first, and tells OpenAI only when `online`.
    fn open(&self, online: bool) -> Result<Option<Opened>, Problem> {
        let opened = self.try_open(online);
        self.remember(&opened);
        opened
    }

    fn try_open(&self, online: bool) -> Result<Option<Opened>, Problem> {
        if self.saved()?.ending.is_some() {
            self.end(None, online)?;
        }
        let saved = self.saved()?;
        let Some(id) = saved.connection else {
            return Ok(None);
        };
        let plan = self.plan()?;
        match plan.run(|| plan.client.session(&self.account, &id)) {
            Ok(session) => {
                session.set_usage_controls(saved.controls);
                Ok(Some((plan, session)))
            }
            // Spoke stopped after naming the record and before storing it.
            Err(failure) if failure.kind() == Some(ErrorKind::UnknownConnection) => {
                self.owner.update(self.state, |saved| {
                    saved.connection.take_if(|known| *known == id);
                })?;
                Ok(None)
            }
            Err(failure) => Err(failure.into()),
        }
    }

    fn remember<T>(&self, result: &Result<T, Problem>) {
        let blocked = match result {
            Err(Problem::Chat(failure)) => Some(failure.clone()),
            _ => None,
        };
        self.live(|live| live.blocked = blocked);
    }

    /// The connection an action needs.
    fn session(&self) -> Result<Opened, Problem> {
        let opened = self.open(true)?;
        opened.ok_or(Failure::Refused(ErrorKind::UnknownConnection).into())
    }

    /// Start a sign-in and return its page to open. A worker does the rest.
    fn connect(&self, enable_plan: bool) -> Result<Page, Problem> {
        let (id, stop) = (spoke_store::random_id(), CancelToken::new());
        let job = SignInJob::new(id.clone(), stop.clone());
        // Stop an earlier attempt before reading what it saved. Either it already named its
        // connection and this attempt continues with that one, or it never will.
        if let Some(earlier) = self.live(|live| live.sign_in.replace(job)) {
            earlier.stop.cancel();
        }
        let begun = self
            .begin(enable_plan, &stop)
            .and_then(|(plan, pending)| self.finish_later(&id, stop, plan, pending));
        if let Err(problem) = &begun {
            let failure = match problem {
                Problem::Chat(failure) => failure.clone(),
                Problem::Host(_) => Failure::Internal,
            };
            self.live(|live| {
                if let Some(job) = live.sign_in.as_mut().filter(|job| job.id == id) {
                    job.fail(failure);
                }
            });
        }
        begun
    }

    fn begin(
        &self,
        enable_plan: bool,
        stop: &CancelToken,
    ) -> Result<(Plan, PendingSignIn), Problem> {
        // Read the store now, so a locked one fails here and not after the user has signed in.
        self.open(true)?;
        let plan = self.plan()?;
        plan.ledger.installation().map_err(Failure::from)?;
        let unfinished = self.live(|live| live.unfinished.clone());
        let account = self.account.clone();
        let connection = self.owner.update(self.state, |saved| {
            self.endpoint.cancel_plan(&self.owner.account_id);
            saved.connection.clone()
        })?;
        let request = match connection.or(unfinished) {
            Some(id) if enable_plan => SignIn::enable_plan_use(account, id),
            Some(id) => SignIn::again(account, id),
            None => SignIn::new(account),
        };
        let pending = self.ask(&plan, stop, || plan.client.begin_sign_in(request, stop))?;
        Ok((plan, pending))
    }

    fn finish_later(
        &self,
        id: &str,
        stop: CancelToken,
        plan: Plan,
        pending: PendingSignIn,
    ) -> Result<Page, Problem> {
        let page = Page {
            sign_in: id.to_owned(),
            url: pending.authorization_url().expose().to_owned(),
        };
        let expires_at = pending.expires_at();
        self.live(|live| {
            let job = live.sign_in.as_mut().filter(|job| job.id == id);
            if let Some(job) = job.filter(|job| job.is_running()) {
                job.phase = Phase::Waiting;
                job.expires_at = Some(expires_at);
            }
        });
        let shared = Arc::downgrade(self.shared);
        let (owner, id) = (self.owner.clone(), id.to_owned());
        spawn("spoke-chatgpt-sign-in", move || {
            ledger::claim(owner.clone(), stop.clone());
            let result = plan.run(|| pending.finish(&stop));
            if let Some(shared) = shared.upgrade() {
                shared.signed_in(&owner.generation, &id, result);
            }
        })?;
        Ok(page)
    }

    /// Stop a running job, or dismiss a finished one.
    fn cancel(&self, id: &str) {
        let stop = self.live(|live| {
            if let Some(job) = live.sign_in.as_mut().filter(|job| job.id == id) {
                if job.is_running() {
                    job.phase = Phase::Cancelled;
                    return Some(job.stop.clone());
                }
                live.sign_in = None;
            }
            if let Some(job) = live.draft.as_ref().filter(|job| job.id == id) {
                if job.finish(Err(Failure::Refused(ErrorKind::Cancelled))) {
                    return Some(job.stop.clone());
                }
                live.draft = None;
            }
            None
        });
        // Cancelling runs hooks, so it happens outside the lock.
        if let Some(stop) = stop {
            stop.cancel();
        }
    }

    fn models(&self) -> Result<(), Problem> {
        let (plan, session) = self.session()?;
        let stop = CancelToken::new();
        self.ask(&plan, &stop, || session.models(&stop))?;
        Ok(())
    }

    /// Send the fixed test request. It uses the plan, so the user must have agreed.
    fn verify(&self, model: &str, consent: bool) -> Result<(), Problem> {
        if !consent {
            return Err(Error::Denied.into());
        }
        let (plan, session) = self.session()?;
        let _slot = self.slot()?;
        let stop = CancelToken::new();
        self.ask(&plan, &stop, || session.verify_model(model, &stop))?;
        Ok(())
    }

    fn slot(&self) -> Result<Slot, Failure> {
        let busy = self.live(|live| Arc::clone(&live.busy));
        Slot::take(busy).ok_or(Failure::Refused(ErrorKind::Busy))
    }

    /// Opening the connection for the next request or reply applies these.
    fn set_usage(&self, paused: bool, max_requests: u32) -> Result<(), Problem> {
        if !(1..=MAX_REQUESTS).contains(&max_requests) {
            return Err(Error::Invalid.into());
        }
        self.owner.update(self.state, |saved| {
            // Revoke under the engine lock, including transitions from preview to call
            // and from call to proposal. Neither transition may restore a revoked ticket.
            self.endpoint.cancel_plan(&self.owner.account_id);
            saved.controls = UsageControls {
                paused,
                max_requests: Some(max_requests),
            };
        })?;
        Ok(())
    }

    /// Prepare the exact text to approve. Sends nothing.
    fn preview(&self, thread: SampleThread, goal: SampleGoal, model: &str) -> Result<(), Problem> {
        let (plan, session) = self.session()?;
        let preview = plan.run(|| session.preview_sample(thread, goal, model))?;
        if let Some(old) = self.live(|live| live.preview.replace(preview)) {
            // `spoke_plan` holds only a few unapproved previews. This frees the old one's place.
            let _ = session.approve(&old.id);
        }
        Ok(())
    }

    /// Spend one approval on one request.
    fn approve(&self, preview_id: &str) -> Result<(), Problem> {
        let (plan, session) = self.session()?;
        // Find reasons to refuse first, so the user doesn't have to approve the same text twice.
        admit(&session.usage())?;
        let slot = self.slot()?;
        let preview = self
            .live(|live| live.preview.take_if(|preview| preview.id == preview_id))
            .ok_or(Failure::Refused(ErrorKind::ApprovalInvalid))?;
        let approved = plan.run(|| session.approve(&preview.id))?;
        let job = Arc::new(DraftJob::new(&preview));
        self.live(|live| live.draft = Some(Arc::clone(&job)));
        let worker = Arc::clone(&job);
        let started = spawn("spoke-chatgpt-draft", move || {
            let _slot = slot;
            let result =
                plan.run(|| session.draft(approved, &worker.stop, &mut |event| worker.push(event)));
            worker.finish(result);
        });
        if let Err(failure) = started {
            job.finish(Err(failure));
        }
        Ok(())
    }

    fn poll(&self, id: &str, cursor: usize) -> super::Result<Value> {
        self.live(|live| live.draft.clone().filter(|job| job.id == id))
            .ok_or(Error::Unavailable)?
            .view(Some(cursor))
    }

    /// Sign out or delete, stopping everything that still runs.
    fn leave(&self, ending: Ending) -> Result<(), Problem> {
        let running = self.live(|live| Live {
            sign_in: live.sign_in.take(),
            draft: live.draft.take(),
            ..Live::default()
        });
        running.stop();
        let ended = self.end(Some(ending), true);
        self.remember(&ended);
        ended
    }

    /// Revoke the session and erase it here. With `None`, only finish an attempt that a locked
    /// store or a crash interrupted.
    fn end(&self, wanted: Option<Ending>, online: bool) -> Result<(), Problem> {
        let leaving = self.live(|live| Arc::clone(&live.leaving));
        let _leaving = lock(&leaving);
        let begun = self.owner.update(self.state, |saved| {
            self.endpoint.cancel_plan(&self.owner.account_id);
            let id = saved.connection.clone()?;
            let interrupted = saved.ending.is_some();
            // Deleting outranks signing out, and both outrank nothing.
            saved.ending = saved.ending.max(wanted);
            Some((id, saved.ending?, interrupted))
        })?;
        if wanted == Some(Ending::Forget)
            && let Some(id) = self.live(|live| live.unfinished.take())
            && begun.as_ref().is_none_or(|(saved, _, _)| *saved != id)
            && let Some(plan) = lock(&self.shared.plan).clone()
        {
            plan.client.discard_unverified(&self.account, &id);
        }
        let Some((id, ending, interrupted)) = begun else {
            return Ok(());
        };
        let (mut revocation, erased) = self.erase(&id, ending, online)?;
        if interrupted && revocation == Revocation::NotNeeded {
            // The first attempt may have dropped the tokens, and its answer is lost.
            revocation = Revocation::Unconfirmed;
        }
        self.owner.update(self.state, |saved| {
            saved.ending = None;
            if erased {
                saved.connection = None;
            }
        })?;
        self.live(|live| {
            live.preview = None;
            live.draft = None;
            live.unfinished.take_if(|known| *known == id);
            live.revocation = Some(revocation);
        });
        Ok(())
    }

    /// Returns what OpenAI said, and whether the whole record is gone.
    fn erase(
        &self,
        id: &ConnectionId,
        ending: Ending,
        online: bool,
    ) -> Result<(Revocation, bool), Problem> {
        let stop = CancelToken::new();
        if !online {
            // `spoke_plan` still erases the tokens, without calling OpenAI.
            stop.cancel();
        }
        let done = self.plan().and_then(|plan| {
            watched(self.host, &stop, Some(REVOKE_LIMIT), || {
                plan.run(|| match ending {
                    Ending::SignOut => plan.client.sign_out(&self.account, id, &stop),
                    Ending::Forget => plan.client.forget(&self.account, id, &stop),
                })
            })
        });
        match done {
            Ok(done) => Ok((done.revocation, ending == Ending::Forget)),
            Err(failure) if failure.kind() == Some(ErrorKind::UnknownConnection) => {
                Ok((Revocation::NotNeeded, true))
            }
            // Deleting a record doesn't take permission to read it. Its tokens can't be revoked
            // that way, but nothing can use them either.
            Err(failure) if ending == Ending::Forget || matches!(failure, Failure::Unreadable) => {
                self.ledger()?.remove(id.as_str()).map_err(Failure::from)?;
                Ok((Revocation::Unconfirmed, true))
            }
            Err(failure) => Err(failure.into()),
        }
    }

    fn blank(&self, status: &str) -> Value {
        json!({
            "accountId": self.owner.account_id,
            "status": status,
            "unavailable": null,
            "identity": null,
            "signIn": null,
            "models": null,
            "usage": null,
            "preview": null,
            "draft": null,
            "revocation": null,
            "error": null,
        })
    }

    fn unavailable(&self, reason: &str) -> Value {
        let mut view = self.blank("unavailable");
        view["unavailable"] = json!({ "reason": reason, "pending": [] });
        view
    }

    fn connection_view(
        &self,
        failure: Option<Failure>,
        blocked: Option<Failure>,
    ) -> super::Result<(Value, Option<(UsageSnapshot, Session)>)> {
        let mut view = self.blank("notConnected");
        // Never ask the OS again just to draw the page.
        let opened = match blocked {
            Some(blocked) => Err(blocked),
            None => match self.open(false) {
                Ok(opened) => Ok(opened),
                Err(Problem::Host(error)) => return Err(error),
                Err(Problem::Chat(failure)) => Err(failure),
            },
        };
        let mut failure = failure;
        let mut usage = None;
        match opened {
            Ok(None) => {}
            Ok(Some((_, session))) => {
                let (info, snapshot) = session.display_snapshot();
                view["status"] = camel(info.status).into();
                view["identity"] = json!({
                    "label": info.label,
                    "tag": info.tag,
                    "email": info.email,
                    "emailVerified": info.email_verified,
                    "name": info.name,
                });
                view["usage"] = usage_view(&snapshot);
                if info.status == ConnectionStatus::Ready {
                    view["models"] = json!(session.listed_models());
                    usage = Some((snapshot, session));
                }
            }
            Err(blocked) => {
                let unreadable = matches!(blocked, Failure::Unreadable);
                view["status"] = if unreadable { "unreadable" } else { "locked" }.into();
                failure = failure.or(Some(blocked));
            }
        }
        view["error"] = failure.as_ref().map(Failure::view).into();
        Ok((view, usage))
    }

    fn view(&self, failure: Option<Failure>, page: Option<Page>) -> super::Result<Value> {
        self.shared.status_snapshot(
            &self.owner.generation,
            |blocked| self.connection_view(failure.clone(), blocked),
            |live, (mut view, usage)| {
                if let Some((usage, session)) = &usage {
                    view["preview"] = live
                        .preview
                        .as_ref()
                        .filter(|preview| session.preview_pending(&preview.id))
                        .map(|preview| preview_view(preview, usage))
                        .into();
                }
                if let Some(job) = &live.sign_in {
                    // Another request may have replaced the attempt this page belongs to.
                    let page = page.as_ref().filter(|page| page.sign_in == job.id);
                    view["signIn"] = job.view(page.map(|page| page.url.as_str()));
                }
                view["revocation"] = live.revocation.map(camel).into();
                if let Some(job) = &live.draft {
                    view["draft"] = job.view(None)?;
                }
                Ok(view)
            },
        )
    }
}

/// Run a job on its own thread.
fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), Failure> {
    thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .map(drop)
        .map_err(|_| Failure::Refused(ErrorKind::TemporarilyUnavailable))
}

/// Refuse a request that `spoke_plan` would refuse, before it spends an approval.
fn admit(usage: &UsageSnapshot) -> Result<(), Failure> {
    Err(Failure::Refused(match usage.status {
        UsageStatus::Ready => return Ok(()),
        UsageStatus::Paused => ErrorKind::UsagePaused,
        UsageStatus::CapReached => ErrorKind::LocalCapReached,
        UsageStatus::LimitReached => ErrorKind::UsageLimitReached,
        UsageStatus::NotEligible => ErrorKind::NotEligible,
        UsageStatus::WaitUntil { .. } => ErrorKind::TemporarilyUnavailable,
    }))
}

fn usage_view(usage: &UsageSnapshot) -> Value {
    let (state, wait_until) = match usage.status {
        UsageStatus::Ready => ("ready", None),
        UsageStatus::Paused => ("paused", None),
        UsageStatus::CapReached => ("capReached", None),
        UsageStatus::LimitReached => ("limitReached", None),
        UsageStatus::NotEligible => ("notEligible", None),
        UsageStatus::WaitUntil { unix } => ("waitUntil", Some(unix)),
    };
    json!({
        "state": state,
        "waitUntil": wait_until,
        "paused": usage.controls.paused,
        "maxRequests": usage.controls.max_requests,
        "requestsStarted": usage.requests_started,
        "lastRequest": tokens(usage.last_request),
        "manageUrl": usage.manage_usage_url,
    })
}

fn preview_view(preview: &SamplePreview, usage: &UsageSnapshot) -> Value {
    let allowed = usage.controls.max_requests.unwrap_or(MAX_REQUESTS);
    json!({
        "id": preview.id,
        "expiresAt": preview.expires_at,
        "thread": camel(preview.thread),
        "goal": camel(preview.goal),
        "model": preview.model,
        "destination": preview.destination,
        "instructions": preview.instructions,
        "input": preview.input,
        "cost": {
            "billing": "chatgptPlan",
            "requests": 1,
            "requestsLeft": allowed.saturating_sub(usage.requests_started),
            "inputCharacters": preview.instructions.chars().count() + preview.input.chars().count(),
            "summary": COST,
        },
    })
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn a_completed_callback_cannot_be_paired_with_the_preceding_signed_out_session() {
        let shared = Shared::default();
        let mut job = SignInJob::new("signed-in".into(), CancelToken::new());
        job.phase = Phase::Waiting;
        lock(&shared.live).entry("work".into()).or_default().sign_in = Some(job);
        let mut reads = 0;
        let view = shared
            .status_snapshot(
                "work",
                |_| {
                    reads += 1;
                    if reads == 1 {
                        // The browser callback completes just after the first read.
                        let mut all = shared
                            .live
                            .try_lock()
                            .expect("reading the store must not block the callback");
                        all.get_mut("work").unwrap().sign_in.as_mut().unwrap().phase =
                            Phase::Completed;
                        Ok("signedOut")
                    } else {
                        Ok("ready")
                    }
                },
                |live, status| {
                    assert!(
                        live.sign_in
                            .as_ref()
                            .is_some_and(|job| job.phase == Phase::Completed)
                    );
                    Ok(status)
                },
            )
            .unwrap();
        assert_eq!(view, "ready");
        assert_eq!(reads, 2);
    }
}
