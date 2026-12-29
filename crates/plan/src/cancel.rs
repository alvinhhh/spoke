//! Cancellation shared between the interface and a worker thread.

use crate::{Error, ErrorKind, Result, lock};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    cancelled: bool,
    next: u64,
    hooks: HashMap<u64, Hook>,
}

/// Stops one operation from any thread. Clones share the same signal.
///
/// A token stays cancelled. Create a new one for each operation.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<Mutex<State>>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop the operation. Safe to call repeatedly and from any thread.
    pub fn cancel(&self) {
        let hooks = {
            let mut state = lock(&self.0);
            state.cancelled = true;
            std::mem::take(&mut state.hooks)
        };
        // Run outside the lock so a hook may use this token.
        for hook in hooks.into_values() {
            hook();
        }
    }

    /// Whether [`cancel`](Self::cancel) was called.
    pub fn is_cancelled(&self) -> bool {
        lock(&self.0).cancelled
    }

    /// Run `hook` once on cancellation, or immediately if already cancelled.
    /// Dropping the subscription removes the hook. Intended for custom
    /// [`Transport`](crate::Transport) implementations.
    #[must_use = "the hook is removed when the subscription is dropped"]
    pub fn on_cancel(&self, hook: impl FnOnce() + Send + 'static) -> Subscription {
        let mut state = lock(&self.0);
        if state.cancelled {
            drop(state);
            hook();
            return Subscription {
                token: self.clone(),
                id: None,
            };
        }
        let id = state.next;
        state.next += 1;
        state.hooks.insert(id, Box::new(hook));
        Subscription {
            token: self.clone(),
            id: Some(id),
        }
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::new(ErrorKind::Cancelled))
        } else {
            Ok(())
        }
    }

    /// Identify the same signal even before cancellation hooks have run.
    pub(crate) fn same_signal(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Cancel `child` whenever this token is cancelled.
    pub(crate) fn link(&self, child: &CancelToken) -> Subscription {
        let child = child.clone();
        self.on_cancel(move || child.cancel())
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CancelToken")
            .field(&self.is_cancelled())
            .finish()
    }
}

/// Keeps a cancellation hook registered.
pub struct Subscription {
    token: CancelToken,
    id: Option<u64>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            // Drop the closure after releasing the lock.
            let hook = lock(&self.token.0).hooks.remove(&id);
            drop(hook);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn hooks_run_once_and_can_be_removed() {
        let runs = Arc::new(AtomicUsize::new(0));
        let count = |runs: &Arc<AtomicUsize>| {
            let runs = Arc::clone(runs);
            move || {
                runs.fetch_add(1, Ordering::SeqCst);
            }
        };
        let token = CancelToken::new();
        let kept = token.on_cancel(count(&runs));
        drop(token.on_cancel(count(&runs)));
        token.cancel();
        token.cancel();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // Subscribing late still fires, so a cancel cannot be missed.
        let _late = token.on_cancel(count(&runs));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        drop(kept);
    }

    #[test]
    fn linked_tokens_cancel_children_only() {
        let (parent, child) = (CancelToken::new(), CancelToken::new());
        let _link = parent.link(&child);
        child.cancel();
        assert!(!parent.is_cancelled());
        let other = CancelToken::new();
        let _link = parent.link(&other);
        parent.cancel();
        assert!(other.is_cancelled());
    }
}
