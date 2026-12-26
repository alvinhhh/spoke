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

/// Read both clocks at the start of an operation. On the desktop a
/// request can spend part of its remaining lifetime in transit.
pub(crate) struct Start {
    clock: Arc<dyn Clock>,
    wall: i64,
    steady: Instant,
}

impl Start {
    pub(crate) fn now(clock: &Arc<dyn Clock>) -> Self {
        let steady = Instant::now();
        Self {
            clock: Arc::clone(clock),
            wall: clock.now(),
            steady,
        }
    }

    pub(crate) fn after(self, length: Duration) -> Expiry {
        let seconds = i64::try_from(length.as_secs()).unwrap_or(i64::MAX);
        Expiry {
            clock: self.clock,
            until: self.wall.saturating_add(seconds),
            at: self.steady + length,
            expired: Arc::default(),
        }
    }
}

/// Ends on whichever clock gets there first. Monotonic time can pause while a
/// laptop sleeps, and wall time can be set back.
#[derive(Clone)]
pub(crate) struct Expiry {
    clock: Arc<dyn Clock>,
    until: i64,
    at: Instant,
    expired: Arc<AtomicBool>,
}

impl Expiry {
    pub(crate) fn after(clock: &Arc<dyn Clock>, length: Duration) -> Self {
        Start::now(clock).after(length)
    }

    /// Use the exact wall deadline the user approved. Converting it to a
    /// duration and adding it to a second clock reading can extend consent.
    pub(crate) fn until(clock: &Arc<dyn Clock>, until: i64, max: Duration) -> Result<Self> {
        let start = Start::now(clock);
        let seconds = until.saturating_sub(start.wall);
        if seconds <= 0 {
            return Err(Error::Expired);
        }
        let length = Duration::from_secs(seconds as u64);
        if length > max {
            return Err(Error::Invalid);
        }
        Ok(start.after(length))
    }

    pub(crate) fn deadline(&self) -> i64 {
        self.until
    }

    fn remaining(&self) -> Duration {
        if self.expired.load(Ordering::Acquire) {
            return Duration::ZERO;
        }
        let seconds = self.until.saturating_sub(self.clock.now());
        let steady = self.at.saturating_duration_since(Instant::now());
        if seconds <= 0 || steady.is_zero() {
            // The watcher, request handler and approval screen share an
            // expiration. A clock correction cannot reopen one of them.
            self.expired.store(true, Ordering::Release);
            Duration::ZERO
        } else if self.expired.load(Ordering::Acquire) {
            Duration::ZERO
        } else {
            steady.min(Duration::from_secs(seconds as u64))
        }
    }

    pub(crate) fn passed(&self) -> bool {
        self.remaining().is_zero()
    }

    /// Whole seconds left.
    pub(crate) fn left(&self) -> u64 {
        self.remaining().as_secs()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI64;

    struct Ticking(AtomicI64);

    impl Clock for Ticking {
        fn now(&self) -> i64 {
            self.0.fetch_add(1, Ordering::SeqCst)
        }
    }

    #[test]
    fn crossing_a_second_never_extends_an_absolute_deadline() {
        let clock: Arc<dyn Clock> = Arc::new(Ticking(AtomicI64::new(1000)));
        let approval = Expiry::until(&clock, 1120, Duration::from_secs(120)).unwrap();
        assert_eq!(approval.deadline(), 1120);
        assert_eq!(clock.now(), 1001);
    }

    #[test]
    fn transit_counts_and_expiration_survives_clock_rollback() {
        let source = Arc::new(Ticking(AtomicI64::new(1000)));
        let clock: Arc<dyn Clock> = source.clone();
        let start = Start::now(&clock);
        source.0.store(1003, Ordering::SeqCst);
        let approval = start.after(Duration::from_secs(119));
        assert_eq!(approval.deadline(), 1119);
        let watcher = approval.clone();
        source.0.store(1119, Ordering::SeqCst);
        assert_eq!(watcher.left(), 0);
        source.0.store(1000, Ordering::SeqCst);
        assert!(approval.passed());
        assert_eq!(watcher.left(), 0);
    }
}
