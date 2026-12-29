//! Hands one approved conversation to a Claude Code session the user runs themselves, and
//! takes its draft back for review. docs/handoff-api.md describes the commands.
//!
//! Locks are taken in one order: the mailboxes, then `Service::pending`, then the host's own.
//! Nothing here waits for the mailboxes while it holds `pending`, because `forget` may run with
//! them locked.
use super::{Cancel, Engine, Error, Mailbox, Result, State, check, value};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spoke_handoff::{App, Host, Live, Phase, Proposal, Route, Settings, Status, Target};
use spoke_model::Provider;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
};

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    /// The command that adds the connector to Claude Code, for the user to run once.
    Setup {
        connector: String,
    },
    /// Save or withdraw the user's choice for one mailbox.
    Consent {
        account_id: String,
        enabled: bool,
    },
    Status {
        account_id: String,
    },
    /// Show what a session would receive. `revision` is the draft the user sees.
    Preview {
        account_id: String,
        draft_id: String,
        revision: i64,
        message_ids: Option<Vec<String>>,
    },
    /// The user accepted the latest preview.
    Approve {
        account_id: String,
        preview_id: u64,
    },
    /// Get the returned text, to show beside the user's draft.
    Take {
        account_id: String,
        draft_id: String,
    },
    /// The user accepted the text, edited or not. `body` replaces the whole body of the draft.
    Check {
        account_id: String,
        proposal_id: String,
        body: String,
    },
    Revoke {
        account_id: String,
    },
}

impl From<spoke_handoff::Error> for Error {
    fn from(e: spoke_handoff::Error) -> Self {
        use spoke_ai::Error as Refusal;
        use spoke_handoff::Error::Refused;
        match e {
            Refused(Refusal::Denied | Refusal::Stale | Refusal::Expired) => Self::Conflict,
            // Unreadable recipients, a message that can't be shared, or too much text.
            Refused(Refusal::Scope | Refusal::Limited) => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
}

/// Where [`Consent`] is saved. The other AI settings have their own place, so neither changes the
/// other.
const CONSENT: &str = "handoff";

/// Legacy records only covered samples. Bind a connected approval to this registration,
/// even if a later account reuses the same local ID.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Consent {
    account_id: String,
    sample_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connected: Option<Connection>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Connection {
    provider: Provider,
    generation: String,
}

impl Consent {
    fn for_mailbox(m: &Mailbox) -> Option<Self> {
        let connected = match (m.account.sample, m.account.provider) {
            (true, _) => None,
            (false, Provider::Gmail) => return None,
            (false, provider @ (Provider::Graph | Provider::Imap | Provider::Pop3)) => {
                Some(Connection {
                    provider,
                    generation: m.generation.clone(),
                })
            }
        };
        Some(Self {
            account_id: m.account.id.clone(),
            sample_only: m.account.sample,
            connected,
        })
    }
}

fn allowed(m: &Mailbox) -> Result<bool> {
    let Some(expected) = Consent::for_mailbox(m) else {
        return Ok(false);
    };
    Ok(m.get::<Consent>(CONSENT)?.as_ref() == Some(&expected))
}

/// Everything an approval depends on, as saved now.
fn records(state: &State, account_id: &str, draft_id: &str) -> Result<Live> {
    let m = state.store.mailbox(account_id)?;
    if !allowed(m)? {
        return Err(Error::Denied);
    }
    // A message in the outbox still has its draft record, but it is on its way out.
    if m.outbox()?.iter().any(|item| item.draft_id == draft_id) {
        return Err(Error::Conflict);
    }
    let draft = m.draft(draft_id)?.ok_or(Error::Conflict)?;
    let thread_id = draft.thread_id.as_deref().ok_or(Error::Unavailable)?;
    Ok(Live {
        settings: Settings {
            route: Route::ClaudeCode,
            ..Settings::new(account_id)
        },
        account: m.account.clone(),
        sender: m.sender(&draft)?,
        messages: m.thread(thread_id)?,
        draft,
    })
}

/// Reads the mailboxes for the host. The reference is weak, so an approval never keeps them open.
struct Records(Weak<Mutex<State>>);

impl App for Records {
    fn live(&self, target: &Target) -> Option<Live> {
        let state = self.0.upgrade()?;
        let state = state.lock().ok()?;
        records(&state, &target.account_id, &target.draft_id).ok()
    }
}

/// One handoff at a time. No thread or channel exists until the user approves something.
#[derive(Default)]
pub struct Service {
    host: OnceLock<Host>,
    pending: Mutex<Pending>,
}

/// What the user has yet to decide about.
#[derive(Default)]
struct Pending {
    /// ID and target of the latest preview, until it is approved or dropped.
    preview: Option<(u64, Target)>,
    /// Text from a session, until it is replaced or dropped.
    returned: Option<Arc<Returned>>,
}

struct Returned {
    id: String,
    target: Target,
    proposal: Proposal,
}

impl Service {
    pub fn execute(&self, engine: &Engine, command: Command, cancel: &Cancel) -> Result<Value> {
        match command {
            Command::Setup { connector } => {
                let command = spoke_handoff::setup_command(Path::new(&connector));
                Ok(json!({"command": command.ok_or(Error::Invalid)?}))
            }
            Command::Consent {
                account_id,
                enabled,
            } => self.consent(engine, &account_id, enabled, cancel),
            Command::Status { account_id } => self.status(engine, &account_id),
            Command::Preview {
                account_id,
                draft_id,
                revision,
                message_ids,
            } => {
                let live = records(&*engine.lock()?, &account_id, &draft_id)?;
                // The user approves what they see, so their latest edit has to be saved.
                if live.draft.revision != revision {
                    return Err(Error::Conflict);
                }
                let mut pending = self.pending();
                let preview = self.host(engine).preview(&live, message_ids.as_deref())?;
                pending.preview = Some((preview.id, preview.target.clone()));
                value(&preview)
            }
            Command::Approve {
                account_id,
                preview_id,
            } => self.approve(engine, &account_id, preview_id, cancel),
            Command::Take {
                account_id,
                draft_id,
            } => {
                let (returned, _) = self.current(engine, |r| {
                    r.target.account_id == account_id && r.target.draft_id == draft_id
                })?;
                let mut proposal = value(&returned.proposal)?;
                proposal["proposalId"] = returned.id.as_str().into();
                Ok(proposal)
            }
            Command::Check {
                account_id,
                proposal_id,
                body,
            } => {
                if body.trim().is_empty() {
                    return Err(Error::Invalid);
                }
                let (_, live) = self.current(engine, |r| {
                    r.target.account_id == account_id && r.id == proposal_id
                })?;
                let mut draft = live.draft;
                draft.revision = draft.revision.checked_add(1).ok_or(Error::Conflict)?;
                draft.body = body;
                value(&draft)
            }
            Command::Revoke { account_id } => {
                self.forget(&account_id);
                self.status(engine, &account_id)
            }
        }
    }

    /// End everything open for one account: a preview, an approval and returned text. Call it when
    /// the account is removed or its AI choices change. It never waits for the mailboxes, so the
    /// caller may have them locked.
    pub fn forget(&self, account_id: &str) {
        let mut pending = self.pending();
        let shown = pending
            .preview
            .take_if(|(_, target)| target.account_id == account_id);
        pending
            .returned
            .take_if(|r| r.target.account_id == account_id);
        if let Some(host) = self.host.get() {
            // The host keeps one approval. It may belong to another account.
            let target = host.status().target;
            if target.map_or(shown.is_some(), |t| t.account_id == account_id) {
                host.revoke();
            }
        }
    }

    fn host(&self, engine: &Engine) -> &Host {
        self.host
            .get_or_init(|| Host::new(Records(Arc::downgrade(&engine.local))))
    }

    fn pending(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn consent(
        &self,
        engine: &Engine,
        account_id: &str,
        enabled: bool,
        cancel: &Cancel,
    ) -> Result<Value> {
        let state = engine.lock()?;
        check(cancel)?;
        let m = state.store.mailbox(account_id)?;
        if !enabled {
            m.clear(CONSENT)?;
            self.forget(account_id);
        } else if let Some(consent) = Consent::for_mailbox(m) {
            m.set(CONSENT, &consent)?;
        } else {
            return Err(Error::Unavailable);
        }
        drop(state);
        self.status(engine, account_id)
    }

    fn approve(
        &self,
        engine: &Engine,
        account_id: &str,
        preview_id: u64,
        cancel: &Cancel,
    ) -> Result<Value> {
        let shown = self.pending().preview.clone();
        let (_, target) = shown
            .filter(|(id, _)| *id == preview_id)
            .ok_or(Error::Conflict)?;
        if target.account_id != account_id {
            return Err(Error::WrongAccount);
        }
        let live = records(&*engine.lock()?, account_id, &target.draft_id)?;
        check(cancel)?;
        // Hold no lock here. This may wait for the last approval's thread, which may in turn wait
        // for the mailboxes.
        let host = self.host(engine);
        host.approve(preview_id, &live)?;

        let mut pending = self.pending();
        let shown = pending.preview.take_if(|(id, _)| *id == preview_id);
        if shown.is_none() || check(cancel).is_err() {
            // The user changed their mind while the channel opened.
            host.revoke();
            return Err(Error::Cancelled);
        }
        pending.returned = None;
        drop(pending);
        self.status(engine, account_id)
    }

    fn status(&self, engine: &Engine, account_id: &str) -> Result<Value> {
        let enabled = allowed(engine.lock()?.store.mailbox(account_id)?)?;
        let status = match self.returned() {
            Some(returned) => Some(Status {
                phase: Phase::Proposed,
                read: true,
                expires_in: 0,
                target: Some(returned.target.clone()),
            }),
            None => self.host.get().map(Host::status),
        };
        let mine = |s: &Status| {
            s.target
                .as_ref()
                .is_some_and(|t| t.account_id == account_id)
        };
        let mut status = value(&status.filter(mine).unwrap_or(Status {
            phase: Phase::Idle,
            read: false,
            expires_in: 0,
            target: None,
        }))?;
        status["enabled"] = enabled.into();
        Ok(status)
    }

    /// Text from a session. The host gives it out once, so it stays here in case the app asks
    /// again.
    fn returned(&self) -> Option<Arc<Returned>> {
        let mut pending = self.pending();
        if let Some(host) = self.host.get()
            && let Some(target) = host.status().target
            && let Some(proposal) = host.take()
        {
            pending.returned = Some(Arc::new(Returned {
                id: spoke_store::random_id(),
                target,
                proposal,
            }));
        }
        pending.returned.clone()
    }

    /// The returned text and the records it was written for. It is dropped if they have changed
    /// since the user approved them.
    fn current(
        &self,
        engine: &Engine,
        wanted: impl Fn(&Returned) -> bool,
    ) -> Result<(Arc<Returned>, Live)> {
        let returned = self
            .returned()
            .filter(|r| wanted(r))
            .ok_or(Error::Unavailable)?;
        let target = &returned.target;
        let live = records(&*engine.lock()?, &target.account_id, &target.draft_id)
            .and_then(|live| Ok(returned.proposal.check(&live).map(|()| live)?));
        if matches!(live, Err(Error::Conflict)) {
            let mut pending = self.pending();
            pending.returned.take_if(|r| Arc::ptr_eq(r, &returned));
        }
        Ok((returned, live?))
    }
}
