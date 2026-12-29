//! Explicit, foreground-only desktop assistance. No sign-in or mail provider
//! token is shared with the peer. Only the phone can read a conversation.
use super::{Cancel, Engine, Error, Result, check};
use serde::Deserialize;
use serde_json::{Value, json};
use spoke_model::Draft;
use spoke_pair::{Desktop, Phone, listener::Listener};
use spoke_store::{Store, pairing::Vault};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex, MutexGuard, RwLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

mod consent;
#[cfg(test)]
mod tests;
mod writing;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    Status,
    Enable,
    Disable,
    Pause,
    Permission {
        account_id: String,
        enabled: Option<bool>,
        device_id: Option<String>,
    },
    Remove {
        device_id: String,
    },
    Listen {
        address: SocketAddr,
        trusted: bool,
    },
    Invite,
    CancelInvite,
    Scan {
        invitation: String,
    },
    Poll,
    ApprovePhone {
        prompt_id: String,
        code: String,
    },
    ApproveDesktop {
        prompt_id: String,
    },
    Decline {
        prompt_id: String,
    },
    BeginWriting {
        prompt_id: String,
    },
    FinishWriting {
        prompt_id: String,
        writing_id: String,
        text: String,
    },
    Reachability,
    Prepare {
        account_id: String,
        draft: Draft,
        instruction: String,
    },
    ApproveRequest {
        account_id: String,
        draft: Draft,
        request_id: String,
    },
    SendRequest {
        account_id: String,
        draft: Draft,
        approval_id: String,
    },
    Apply {
        account_id: String,
        draft: Draft,
        proposal_id: String,
        message: Option<String>,
    },
    Dismiss {
        account_id: String,
        handle: String,
    },
}

impl From<spoke_pair::Error> for Error {
    fn from(e: spoke_pair::Error) -> Self {
        Self::Pairing(e.code())
    }
}

#[derive(Default)]
pub struct Service {
    // Pausing closes the session but keeps the vault's sole peer open.
    transition: Mutex<Option<Arc<Peer>>>,
    live: Mutex<Option<Arc<Session>>>,
    active: RwLock<()>,
}

enum Peer {
    Host(Arc<Desktop>),
    Mobile(Phone),
}

impl Peer {
    fn reset(vault: &Vault, phone: bool) -> Result<()> {
        let (secrets, journal) = (&*vault.secrets, &*vault.journal);
        if phone {
            Phone::reset(secrets, journal)?;
        } else {
            Desktop::reset(secrets, journal)?;
        }
        Ok(())
    }

    fn open(vault: Vault, phone: bool) -> Result<Self> {
        // A device name is public to the other side. Avoid sending the OS
        // account name, host name or a mailbox address as a default.
        Ok(if phone {
            Self::Mobile(Phone::open(vault.secrets, vault.journal, "Spoke phone")?)
        } else {
            Self::Host(Arc::new(Desktop::open(
                vault.secrets,
                vault.journal,
                "Spoke desktop",
            )?))
        })
    }

    fn host(&self) -> Result<&Arc<Desktop>> {
        match self {
            Self::Host(d) => Ok(d),
            _ => Err(Error::Unavailable),
        }
    }

    fn phone(&self) -> Result<&Phone> {
        match self {
            Self::Mobile(p) => Ok(p),
            _ => Err(Error::Unavailable),
        }
    }
}

struct Session {
    peer: Arc<Peer>,
    state: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    closed: bool,
    listener: Option<Listener>,
    prompts: consent::Prompts,
    writing: writing::Requests,
    calls: Vec<(Option<String>, Weak<AtomicBool>)>,
}

fn guard<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| Error::Internal)
}

const DESKTOP: bool = cfg!(any(target_os = "macos", target_os = "windows", test));
const PHONE: bool = cfg!(any(target_os = "ios", target_os = "android"));

impl Service {
    /// A prior shutdown could have been interrupted after persisting "off".
    /// Failure here must never prevent the owner from opening ordinary mail.
    pub fn finish_removal(store: &mut Store) -> Result<()> {
        Self::reset_disabled(store, PHONE)
    }

    fn reset_disabled(store: &mut Store, phone: bool) -> Result<()> {
        if store.pairing_initialized()? && !store.pairing_enabled()? {
            Peer::reset(&store.pairing_vault()?, phone)?;
        }
        Ok(())
    }

    pub fn execute(&self, engine: &Engine, command: Command, cancel: &Cancel) -> Result<Value> {
        self.run(engine, command, cancel, PHONE)
    }

    fn run(
        &self,
        engine: &Engine,
        command: Command,
        cancel: &Cancel,
        phone: bool,
    ) -> Result<Value> {
        use Command::*;
        let (_active, session) = {
            // No mailbox access ever takes this lock. A network exchange must
            // release it so another call can pause or revoke at any time.
            let mut peer = guard(&self.transition)?;
            check(cancel)?;
            if let Permission {
                account_id,
                enabled,
                device_id,
            } = &command
            {
                if !phone {
                    return Err(Error::Unavailable);
                }
                let mail = engine.lock()?;
                check(cancel)?;
                if *enabled == Some(true) {
                    let m = mail.store.mailbox(account_id)?;
                    if !m.allows_paired_replies() {
                        return Err(Error::Denied);
                    }
                    if !m.account.sample || device_id.is_some() {
                        let live = guard(&self.live)?;
                        let session = live.as_ref().ok_or(Error::Unavailable)?;
                        let open = session.open(cancel)?;
                        let desktop = session.peer.phone()?.desktop().ok_or(Error::Unavailable)?;
                        if open.prompts.approving_desktop()
                            || device_id.as_ref() != Some(&desktop.id)
                        {
                            return Err(Error::Conflict);
                        }
                    }
                }
                if let Some(enabled) = enabled {
                    if !enabled {
                        self.forget(account_id);
                    }
                    mail.store.set_pairing_permission(account_id, *enabled)?;
                }
                return Ok(json!({"enabled":mail.store.pairing_permission(account_id)?}));
            }
            if matches!(command, Pause | Disable) {
                let old = guard(&self.live)?.take();
                if let Some(session) = old {
                    session.stop();
                }
                // Network calls now have cancellation signalled. Wait without
                // the mail lock so even a returning request can finish cleanup.
                let _drained = self.active.write().map_err(|_| Error::Internal)?;
                if matches!(command, Disable) {
                    engine.lock()?.store.set_pairing_enabled(false)?;
                    match peer.take().as_deref() {
                        Some(Peer::Host(d)) => d.erase()?,
                        Some(Peer::Mobile(p)) => p.erase()?,
                        None => Self::reset_disabled(&mut engine.lock()?.store, phone)?,
                    }
                }
                return Ok(Value::Null);
            }
            let previous = guard(&self.live)?.clone();
            let session = if let Some(session) = previous {
                session
            } else if matches!(command, Status | Enable) {
                if peer.is_none() {
                    let (enabled, vault) = {
                        let mut mail = engine.lock()?;
                        let enabled = mail.store.pairing_enabled()?;
                        if !enabled && matches!(command, Status) {
                            return Ok(json!({"enabled":false,"devices":[],"address":null}));
                        }
                        (enabled, mail.store.pairing_vault()?)
                    };
                    if !enabled {
                        Peer::reset(&vault, phone)?;
                    }
                    let opened = Peer::open(vault, phone)?;
                    check(cancel)?;
                    if !enabled {
                        engine.lock()?.store.set_pairing_enabled(true)?;
                    }
                    *peer = Some(Arc::new(opened));
                }
                let session = Arc::new(Session {
                    peer: peer.clone().ok_or(Error::Internal)?,
                    state: Mutex::default(),
                });
                *guard(&self.live)? = Some(session.clone());
                session
            } else {
                return Err(Error::Unavailable);
            };
            let owner = match &command {
                Prepare { account_id, .. }
                | ApproveRequest { account_id, .. }
                | SendRequest { account_id, .. }
                | Apply { account_id, .. } => Some(account_id.clone()),
                _ => None,
            };
            let mut open = session.open(cancel)?;
            open.calls.retain(|(_, call)| call.strong_count() > 0);
            open.calls.push((owner, Arc::downgrade(cancel)));
            drop(open);
            (self.active.read().map_err(|_| Error::Internal)?, session)
        };
        let approval = matches!(command, ApproveDesktop { .. } | ApprovePhone { .. });
        let reply = session.execute(engine, command, cancel)?;
        // Successful pairing has already committed on both sides.
        if !approval {
            check(cancel)?;
        }
        Ok(reply)
    }

    /// May be called with the mail lock held. Never enter "transition" here.
    pub fn forget(&self, account: &str) {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = live.as_ref() {
            let mut open = session.state.lock().unwrap_or_else(|e| e.into_inner());
            open.writing.forget(account);
            for (id, flag) in &open.calls {
                if id.as_deref() == Some(account)
                    && let Some(cancel) = flag.upgrade()
                {
                    cancel.store(true, Ordering::Release);
                }
            }
        }
    }
}

impl Session {
    fn open(&self, cancel: &Cancel) -> Result<MutexGuard<'_, Open>> {
        let open = guard(&self.state)?;
        check(cancel)?;
        if open.closed {
            return Err(Error::Cancelled);
        }
        Ok(open)
    }

    fn stop(&self) {
        let listener = {
            let mut open = self.state.lock().unwrap_or_else(|e| e.into_inner());
            open.closed = true;
            for (_, task) in open.calls.drain(..) {
                if let Some(cancel) = task.upgrade() {
                    cancel.store(true, Ordering::Release);
                }
            }
            open.prompts = Default::default();
            open.writing = Default::default();
            open.listener.take()
        };
        if let Ok(host) = self.peer.host() {
            host.cancel_invitation();
        }
        drop(listener);
    }

    fn status(&self, open: &Open) -> Value {
        let devices = match &*self.peer {
            Peer::Host(d) => d.devices(),
            Peer::Mobile(p) => p.desktop().into_iter().collect(),
        };
        let address = open
            .listener
            .as_ref()
            .filter(|l| l.is_running())
            .map(Listener::address);
        json!({"enabled":true, "devices":devices, "address":address})
    }

    fn execute(&self, engine: &Engine, command: Command, cancel: &Cancel) -> Result<Value> {
        use Command::*;
        match command {
            Status | Enable => Ok(self.status(&*self.open(cancel)?)),
            Listen { address, trusted } => {
                if !DESKTOP {
                    return Err(Error::Unavailable);
                }
                if !trusted {
                    return Err(Error::Denied);
                }
                let host = self.peer.host()?;
                let mut open = self.open(cancel)?;
                if open.listener.as_ref().is_some_and(Listener::is_running) {
                    return Err(Error::Conflict);
                }
                if open.listener.take().is_some() {
                    open.prompts.stop_listening();
                }
                open.listener = Some(Listener::start(host.clone(), address)?);
                Ok(self.status(&open))
            }
            Remove { device_id } => {
                // As in permission and writing, take the mailbox lock before session state.
                let mail = engine.lock()?;
                let mut open = self.open(cancel)?;
                match &*self.peer {
                    Peer::Host(d) => d.revoke(&device_id)?,
                    Peer::Mobile(p) => {
                        if open.prompts.approving_desktop()
                            || p.desktop().is_some_and(|d| d.id != device_id)
                        {
                            return Err(Error::Conflict);
                        }
                        mail.store.clear_pairing_permissions()?;
                        open.writing = Default::default();
                        // A failed removal can already have hidden the device
                        // in memory. Retry to make the removal durable.
                        p.forget()?;
                    }
                }
                open.prompts.prune();
                Ok(self.status(&open))
            }
            Reachability => Ok(serde_json::to_value(self.peer.phone()?.status(cancel)?)?),
            Prepare { .. }
            | ApproveRequest { .. }
            | SendRequest { .. }
            | Apply { .. }
            | Dismiss { .. } => self.write(engine, command, cancel),
            other => self.prompt(engine, other, cancel),
        }
    }
}
