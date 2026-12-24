//! Application commands. Platform code schedules these on worker queues.
//! No network task may hold the local state mutex during I/O.
mod assistant;
mod compose;
mod oauth;
mod online;
mod request;
mod sample;

pub use request::{Mode, Request};
use serde::Serialize;
use serde_json::{Value, json};
pub use spoke_model as model;
use spoke_model::{Mutation, ThreadKey};
use spoke_store::{Mailbox, Row, Store, View};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, thiserror::Error, PartialEq, Eq, Copy, Clone)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] spoke_store::Error),
    #[error("invalid")]
    Invalid,
    #[error("unavailable")]
    Unavailable,
    #[error("wrongAccount")]
    WrongAccount,
    #[error("chooseSender")]
    ChooseSender,
    #[error("conflict")]
    Conflict,
    #[error("uncertain")]
    Uncertain,
    #[error("offline")]
    Offline,
    #[error("unauthorized")]
    Unauthorized,
    #[error("denied")]
    Denied,
    #[error("rateLimited")]
    RateLimited,
    #[error("cancelled")]
    Cancelled,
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
            S::AccountMismatch => Self::WrongAccount,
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
struct State {
    store: Store,
    version: u64,
    history: VecDeque<(u64, Vec<ThreadKey>)>,
}
impl State {
    fn changed(&mut self, keys: Vec<ThreadKey>) {
        self.version += 1;
        if keys.is_empty() {
            self.history.clear();
        }
        self.history.push_back((self.version, keys));
        if self.history.len() > 128 {
            self.history.pop_front();
        }
    }
    fn changes(&self, since: u64) -> Value {
        let mut reset = since > self.version
            || self
                .history
                .front()
                .is_some_and(|(v, _)| since.saturating_add(1) < *v);
        let mut rows = vec![];
        let mut seen = HashSet::new();
        for (_, batch) in self.history.iter().filter(|(v, _)| *v > since) {
            if batch.is_empty() {
                reset = true;
            }
            for k in batch {
                if seen.insert((&k.account_id, &k.thread_id)) {
                    rows.push(k);
                }
            }
        }
        if rows.len() > 512 || reset {
            reset = true;
            rows.clear();
        }
        json!({"version":self.version,"reset":reset,"keys":rows})
    }
    fn boxes(&self, id: Option<&str>) -> Result<Vec<&Mailbox>> {
        if let Some(i) = id {
            Ok(vec![self.store.mailbox(i)?])
        } else {
            Ok(self.store.iter().collect())
        }
    }
    fn list(
        &self,
        id: Option<&str>,
        view: View,
        query: &str,
        limit: usize,
        offset: usize,
        cancel: Cancel,
    ) -> Result<Value> {
        if !(1..=200).contains(&limit) || offset > 1_000_000 {
            return Err(Error::Invalid);
        }
        let mut rows: Vec<Row> = vec![];
        let mut incomplete = false;
        let mut offline = false;
        let clock = now();
        for m in self.boxes(id)? {
            let (part, disconnected) = m.status()?;
            incomplete |= part;
            offline |= disconnected;
            if !query.trim().is_empty()
                && let Some(search) = m.get::<Value>("remoteSearch")?
                && search["query"].as_str() == Some(query)
            {
                incomplete |=
                    m.get::<bool>("searchLimited")?.unwrap_or(false) || !search["next"].is_null();
            }
            rows.extend(m.list(view, query, clock, offset + limit + 1, cancel.clone())?);
        }
        check(&cancel)?;
        rows.sort_unstable_by(|a, b| {
            b.at.cmp(&a.at)
                .then_with(|| a.account_id.cmp(&b.account_id))
                .then_with(|| a.thread_id.cmp(&b.thread_id))
        });
        let more = rows.len() > offset + limit;
        let window = &rows[offset.min(rows.len())..(offset + limit).min(rows.len())];
        Ok(
            json!({"rows":window,"more":more,"incomplete":incomplete,"offline":offline,"version":self.version}),
        )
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
        let mut n = 0;
        for (id, tids) in groups {
            let m = self.store.mailbox_mut(&id)?;
            let changed = match &operation {
                Some(op) => m.mutate(&tids, op, &receipt),
                None => m.snooze(&tids, until, &receipt),
            };
            match changed {
                Ok(_) => n += m.check_undo(&receipt)?.len(),
                Err(e) => {
                    for prior in self.store.iter_mut() {
                        prior.undo(&receipt)?;
                    }
                    return Err(e.into());
                }
            }
        }
        if n > 0 {
            self.changed(keys)
        }
        Ok(json!({"receipt":receipt,"changed":n}))
    }
}
pub struct Engine {
    local: Arc<Mutex<State>>,
    busy: Mutex<HashSet<String>>,
    oauth: oauth::Sessions,
}
impl Engine {
    pub fn open(dir: &Path, key: &[u8; 32]) -> Result<Self> {
        let store = Store::open(dir, key)?;
        Ok(Self {
            local: Arc::new(Mutex::new(State {
                store,
                version: 1,
                history: VecDeque::new(),
            })),
            busy: Mutex::default(),
            oauth: Default::default(),
        })
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.local.lock().map_err(|_| Error::Internal)
    }
    pub fn execute(&self, r: Request) -> Result<Value> {
        self.run(r, Arc::new(AtomicBool::new(false)))
    }
    pub fn run(&self, r: Request, cancel: Cancel) -> Result<Value> {
        use Request::*;
        check(&cancel)?;
        match r {
            GoogleStart { client_id } => return self.oauth.start(&client_id),
            GoogleFinish { session } => return self.oauth.finish(&session, &cancel),
            GoogleRefresh {
                client_id,
                refresh_token,
            } => return oauth::refresh(&client_id, refresh_token),
            Connect {
                provider,
                token,
                expected_id,
            } => return self.connect(provider, token, expected_id, &cancel),
            Sync { account_id, token } => return self.online(&account_id, token, None, &cancel),
            RemoteSearch {
                account_id,
                token,
                query,
            } => return self.online(&account_id, token, Some(query), &cancel),
            _ => {}
        }
        let mut state = self.lock()?;
        check(&cancel)?;
        let clock = now();
        match r {
            Accounts => return value(&state.store.accounts()),
            Signature { account_id, text } => {
                return value(&state.store.set_signature(&account_id, &text)?);
            }
            Sample => {
                let accounts = sample::install(&mut state.store, clock)?;
                state.changed(vec![]);
                return value(&accounts);
            }
            List {
                account_id,
                view,
                query,
                limit,
                offset,
            } => {
                return state.list(
                    account_id.as_deref(),
                    view.unwrap_or_default(),
                    query.as_deref().unwrap_or(""),
                    limit.unwrap_or(60),
                    offset.unwrap_or(0),
                    cancel,
                );
            }
            Thread {
                account_id,
                thread_id,
            } => return value(&state.store.mailbox(&account_id)?.thread(&thread_id)?),
            Attachment {
                account_id,
                message_id,
                index,
            } => {
                return value(
                    &state
                        .store
                        .mailbox(&account_id)?
                        .attachment(&message_id, index)?,
                );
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
                let mut keys = vec![];
                for m in state.store.iter_mut() {
                    for tid in m.undo(&receipt)? {
                        keys.push(key(m, &tid))
                    }
                }
                if keys.is_empty() {
                    return Err(Error::Unavailable);
                }
                state.changed(keys);
            }
            Compose {
                account_id,
                thread_id,
                mode,
                sender,
            } => {
                return value(&compose::compose(
                    state.store.mailbox(&account_id)?,
                    thread_id,
                    mode,
                    sender.as_deref(),
                    clock,
                )?);
            }
            Identity { account_id, draft } => {
                return value(&state.store.mailbox(&account_id)?.sender(&draft)?);
            }
            Save { draft } => {
                state
                    .store
                    .mailbox(&draft.account_id)?
                    .save(&draft, clock)?;
                return value(&draft);
            }
            DraftRows {
                account_id,
                limit,
                offset,
            } => {
                let limit = limit.unwrap_or(100);
                let offset = offset.unwrap_or(0);
                if !(1..=200).contains(&limit) || offset > 10_000 {
                    return Err(Error::Invalid);
                }
                let mut rows = vec![];
                for m in state.boxes(account_id.as_deref())? {
                    rows.extend(m.draft_rows(offset + limit + 1)?);
                    check(&cancel)?;
                }
                rows.sort_unstable_by(|a, b| {
                    b.updated
                        .cmp(&a.updated)
                        .then_with(|| a.account_id.cmp(&b.account_id))
                        .then_with(|| a.id.cmp(&b.id))
                });
                let window = &rows[offset.min(rows.len())..(offset + limit).min(rows.len())];
                return Ok(json!({"rows":window,"more":rows.len()>offset+limit}));
            }
            OpenDraft {
                account_id,
                draft_id,
            } => {
                let m = state.store.mailbox(&account_id)?;
                if m.outbox()?.iter().any(|o| o.draft_id == draft_id) {
                    return Err(Error::Conflict);
                }
                return value(&m.draft(&draft_id)?.ok_or(Error::Unavailable)?);
            }
            RetryDraft {
                account_id,
                draft_id,
            } => state.store.mailbox(&account_id)?.retry_draft(&draft_id)?,
            KeepLocal {
                account_id,
                draft_id,
            } => {
                return value(
                    &state
                        .store
                        .mailbox_mut(&account_id)?
                        .keep_local(&draft_id)?,
                );
            }
            DeliveryIssues { account_id } => {
                let m = state.store.mailbox(&account_id)?;
                return Ok(
                    json!({"drafts":m.draft_troubles()?,"uncertain":m.uncertain_sends()?,"earlier":m.earlier_sends()?}),
                );
            }
            Abandon {
                account_id,
                draft_id,
                internet_id,
                confirmed,
            } => {
                return value(&state.store.mailbox_mut(&account_id)?.abandon(
                    &draft_id,
                    &internet_id,
                    confirmed,
                )?);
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
            } => state.store.mailbox_mut(&account_id)?.discard(&draft_id)?,
            Queue { draft } => {
                let m = state.store.mailbox_mut(&draft.account_id)?;
                compose::validate(m, &draft)?;
                return value(&m.queue(&draft, clock)?);
            }
            Outbox { account_id } => {
                let mut items = vec![];
                for m in state.boxes(account_id.as_deref())? {
                    items.extend(m.outbox()?)
                }
                return value(&items);
            }
            CancelSend {
                account_id,
                draft_id,
            } => return value(&state.store.mailbox_mut(&account_id)?.cancel(&draft_id)?),
            Tick => {
                let mut keys = vec![];
                for m in state.store.iter_mut() {
                    keys.extend(sample::tick(m, clock)?);
                }
                if !keys.is_empty() {
                    state.changed(keys)
                }
            }
            Changes { since } => return Ok(state.changes(since)),
            Remove {
                account_id,
                discard_unsent,
            } => {
                if self
                    .busy
                    .lock()
                    .map_err(|_| Error::Internal)?
                    .contains(&account_id)
                {
                    return Err(Error::Conflict);
                }
                state
                    .store
                    .remove(&account_id, discard_unsent.unwrap_or(false))?;
                state.changed(vec![]);
            }
            Status { account_id } => {
                let m = state.store.mailbox(&account_id)?;
                let (part, offline) = m.status()?;
                let (pending, failed) = m.pending_counts()?;
                return Ok(
                    json!({"incomplete":part,"offline":offline,"pending":pending,"failed":failed,"conflicts":m.conflicts()?,"localAI":assistant::enabled(m)?,"retryAfter":m.get::<i64>("retryAfter")?}),
                );
            }
            Retry { account_id } => {
                state.store.mailbox(&account_id)?.retry_failed()?;
                state.changed(vec![]);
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
            Searches { account_id } => {
                return value(
                    &state
                        .store
                        .mailbox(&account_id)?
                        .get::<BTreeMap<String, String>>("searches")?
                        .unwrap_or_default(),
                );
            }
            other => return assistant::execute(&mut state, other, clock),
        }
        Ok(Value::Null)
    }
}
