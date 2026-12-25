//! Keeps every stored credential reachable from the mailbox that owns it.
//!
//! The mailbox names a record before the record is stored. A crash can leave a name without a
//! record, which is harmless. It can't leave a record that nothing would ever delete.
use super::lock;
use crate::{Error, State};
use serde::{Deserialize, Serialize};
use spoke_plan::{
    CancelToken, ConnectionId, HostId, SecretBytes, SecretStore, StoreError, UsageControls,
};
use std::{
    cell::RefCell,
    collections::HashSet,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

/// Mailbox setting that holds [`Saved`].
pub(super) const SETTING: &str = "chatgpt";
/// Credential store key that holds this installation's ID.
const INSTALLATION: &str = "installation";

/// How a connection ends. Deleting it includes signing out.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Ending {
    SignOut,
    Forget,
}

/// Saved in the encrypted mailbox and removed with it. Never holds a credential.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Saved {
    /// Names the record in the credential store.
    pub connection: Option<ConnectionId>,
    /// Started but not finished, so it must finish before anything else.
    pub ending: Option<Ending>,
    pub controls: UsageControls,
}

/// One mailbox. Removing it and adding it again makes a different one.
#[derive(Clone)]
pub(super) struct Owner {
    pub account_id: String,
    pub generation: String,
}

impl Owner {
    /// Read the saved settings and change them in one step.
    pub fn update<T>(
        &self,
        state: &Mutex<State>,
        change: impl FnOnce(&mut Saved) -> T,
    ) -> crate::Result<T> {
        let state = state.lock().map_err(|_| Error::Internal)?;
        let mailbox = state.store.mailbox(&self.account_id)?;
        if mailbox.generation != self.generation {
            return Err(Error::WrongAccount);
        }
        let before: Saved = mailbox.get(SETTING)?.unwrap_or_default();
        let mut saved = before.clone();
        let result = change(&mut saved);
        if saved != before {
            mailbox.set(SETTING, &saved)?;
        }
        Ok(result)
    }
}

/// A sign-in that may store a new credential until it is cancelled.
struct Claim {
    owner: Owner,
    stop: CancelToken,
}

thread_local! {
    /// `PendingSignIn::finish` stores the new credential from the thread that called it.
    static CLAIM: RefCell<Option<Claim>> = const { RefCell::new(None) };
}

/// Let this thread, until it ends, store what the sign-in returns.
pub(super) fn claim(owner: Owner, stop: CancelToken) {
    CLAIM.set(Some(Claim { owner, stop }));
}

/// The credential store as `spoke_plan` sees it. `spoke_plan` may hold its own locks while it
/// waits here, so nothing here calls the client.
pub(super) struct Ledger {
    vault: Arc<dyn SecretStore>,
    state: Weak<Mutex<State>>,
    /// Records that a mailbox names. Only these may be replaced, for example by a renewal.
    named: Mutex<HashSet<String>>,
    /// Whether the last failure was a locked store. `spoke_plan` doesn't pass that on.
    locked: AtomicBool,
}

impl Ledger {
    pub fn new(vault: Arc<dyn SecretStore>, state: Weak<Mutex<State>>) -> Self {
        Self {
            vault,
            state,
            named: Mutex::default(),
            locked: AtomicBool::new(false),
        }
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Acquire)
    }

    fn note<T>(&self, result: Result<T, StoreError>) -> Result<T, StoreError> {
        if let Err(error) = &result {
            self.locked
                .store(*error == StoreError::Locked, Ordering::Release);
        }
        result
    }

    /// This installation's ID, made once. A store that can't be read is an error, never a reason
    /// to make another, because ChatGPT would see a new device.
    pub fn installation(&self) -> Result<HostId, StoreError> {
        if let Some(known) = self.stored_installation()? {
            return Ok(known);
        }
        let hex = spoke_store::random_id();
        // A version 4 UUID.
        let fresh = format!(
            "urn:uuid:{}-{}-4{}-a{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[13..16],
            &hex[17..20],
            &hex[20..]
        );
        self.note(
            self.vault
                .save(INSTALLATION, &SecretBytes::new(fresh.into_bytes())),
        )?;
        // Read it back, so two copies of Spoke starting together settle on one.
        self.stored_installation()?.ok_or(StoreError::Failed)
    }

    fn stored_installation(&self) -> Result<Option<HostId>, StoreError> {
        let stored = self.note(self.vault.load(INSTALLATION))?;
        Ok(stored.and_then(|bytes| HostId::parse(std::str::from_utf8(bytes.expose()).ok()?).ok()))
    }

    /// Name a record in its mailbox. Fails if the sign-in was cancelled, the mailbox is gone, or
    /// it already has another connection.
    fn name(&self, claim: &Claim, key: &str) -> bool {
        let (Some(state), Ok(id)) = (self.state.upgrade(), ConnectionId::parse(key)) else {
            return false;
        };
        let named = claim.owner.update(&state, |saved| {
            // Checked under the engine lock. Whoever cancels and then takes that lock knows that
            // the name is either there already or never will be.
            let allowed = !claim.stop.is_cancelled()
                && saved.connection.as_ref().is_none_or(|known| *known == id);
            if allowed {
                saved.connection = Some(id);
            }
            allowed
        });
        if named == Ok(true) {
            lock(&self.named).insert(key.to_owned());
            return true;
        }
        false
    }
}

impl SecretStore for Ledger {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError> {
        let found = self.note(self.vault.load(key))?;
        if found.is_some() {
            lock(&self.named).insert(key.to_owned());
        }
        Ok(found)
    }

    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError> {
        let allowed = CLAIM.with_borrow(|claim| match claim {
            Some(claim) => self.name(claim, key),
            None => lock(&self.named).contains(key),
        });
        if !allowed {
            return self.note(Err(StoreError::Failed));
        }
        self.note(self.vault.save(key, value))
    }

    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.note(self.vault.remove(key))?;
        lock(&self.named).remove(key);
        Ok(())
    }
}
