//! Clocks, expiry and the conditions that end a wait.

use crate::{Error, Result};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Wall-clock time. Replace it only in tests.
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
            .and_then(|past| i64::try_from(past.as_secs()).ok())
            .unwrap_or(0)
    }
}

/// Ends on whichever clock gets there first. Monotonic time can pause while a
/// laptop sleeps, and wall time can be set back.
#[derive(Clone)]
pub(crate) struct Expiry {
    clock: Arc<dyn Clock>,
    until: i64,
    at: Instant,
}

impl Expiry {
    pub(crate) fn after(clock: &Arc<dyn Clock>, length: Duration) -> Self {
        let seconds = i64::try_from(length.as_secs()).unwrap_or(i64::MAX);
        Self {
            clock: Arc::clone(clock),
            until: clock.now().saturating_add(seconds),
            at: Instant::now() + length,
        }
    }

    pub(crate) fn passed(&self) -> bool {
        self.clock.now() >= self.until || Instant::now() >= self.at
    }

    /// Whole seconds left.
    pub(crate) fn left(&self) -> u64 {
        let wall = self.until.saturating_sub(self.clock.now());
        let steady = self.at.saturating_duration_since(Instant::now());
        u64::try_from(wall).unwrap_or(0).min(steady.as_secs())
    }
}

/// Ends when a pairing does. Whatever is done under a pairing holds a copy, so
/// removing a device ends all of it in one step.
#[derive(Clone, Default)]
pub(crate) struct Bond(Arc<AtomicBool>);

impl Bond {
    pub(crate) fn end(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) fn ended(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl PartialEq for Bond {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Bond {}

/// What ends a wait early. Every blocking call in this crate takes one.
#[derive(Clone, Copy)]
pub(crate) struct Wait<'a> {
    stops: [&'a AtomicBool; 2],
    bond: Option<&'a Bond>,
    expiry: Option<&'a Expiry>,
    limit: Option<Instant>,
}

impl<'a> Wait<'a> {
    pub(crate) fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            stops: [cancel, cancel],
            bond: None,
            expiry: None,
            limit: None,
        }
    }

    /// Also stop when `other` is set.
    pub(crate) fn or(mut self, other: &'a AtomicBool) -> Self {
        self.stops[1] = other;
        self
    }

    /// Also stop when the pairing ends.
    pub(crate) fn under(mut self, bond: &'a Bond) -> Self {
        self.bond = Some(bond);
        self
    }

    pub(crate) fn until(mut self, expiry: &'a Expiry) -> Self {
        self.expiry = Some(expiry);
        self
    }

    pub(crate) fn within(mut self, length: Duration) -> Self {
        let end = Instant::now() + length;
        self.limit = Some(self.limit.map_or(end, |limit| limit.min(end)));
        self
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.bond.is_some_and(Bond::ended) {
            Err(Error::NotPaired)
        } else if self.stops.iter().any(|stop| stop.load(Ordering::Acquire)) {
            Err(Error::Cancelled)
        } else if self.expiry.is_some_and(Expiry::passed) {
            Err(Error::Expired)
        } else if self.limit.is_some_and(|limit| Instant::now() >= limit) {
            Err(Error::Offline)
        } else {
            Ok(())
        }
    }
}
