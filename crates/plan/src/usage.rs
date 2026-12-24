//! Local controls over how much of the user's plan this app may use.

use crate::{Error, ErrorKind, Result, endpoints};
use serde::{Deserialize, Serialize};

/// Controls the user sets in Spoke.
///
/// These only stop requests from this app. The plan limit, this app's weekly
/// limit, and credit use are managed by the user in ChatGPT settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageControls {
    /// Refuse new model requests.
    pub paused: bool,
    /// Most model requests to start on this connection until the app
    /// restarts. `None` removes the cap.
    pub max_requests: Option<u32>,
}

impl Default for UsageControls {
    fn default() -> Self {
        Self {
            paused: false,
            max_requests: Some(20),
        }
    }
}

/// Whether a model request may start now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UsageStatus {
    /// Requests may start.
    Ready,
    /// The user paused plan usage in Spoke.
    Paused,
    /// The local cap was reached.
    CapReached,
    /// ChatGPT reported a plan or app limit. Stays until
    /// [`resume_after_limit`](crate::Session::resume_after_limit).
    LimitReached,
    /// This account cannot use plan sharing.
    NotEligible,
    /// Wait after a temporary failure.
    WaitUntil {
        /// Unix time in seconds.
        unix: i64,
    },
}

/// Token counts reported by the service for one request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Tokens sent.
    pub input_tokens: u64,
    /// Tokens produced, including hidden reasoning.
    pub output_tokens: u64,
}

/// Current usage state for the settings page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsageSnapshot {
    /// Whether a request may start.
    pub status: UsageStatus,
    /// Controls in effect.
    pub controls: UsageControls,
    /// Model requests started on this connection since launch.
    pub requests_started: u32,
    /// Counts from the most recent completed request.
    pub last_request: Option<TokenUsage>,
    /// Where the user reviews and changes ChatGPT limits.
    pub manage_usage_url: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Limit,
    NotEligible,
    Until(i64),
}

#[derive(Default)]
pub(crate) struct Usage {
    pub(crate) controls: UsageControls,
    started: u32,
    failures: u32,
    block: Option<Block>,
    last: Option<TokenUsage>,
}

impl Usage {
    fn status(&self, now: i64) -> UsageStatus {
        if self.controls.paused {
            return UsageStatus::Paused;
        }
        match self.block {
            Some(Block::NotEligible) => return UsageStatus::NotEligible,
            Some(Block::Limit) => return UsageStatus::LimitReached,
            Some(Block::Until(unix)) if now < unix => return UsageStatus::WaitUntil { unix },
            _ => {}
        }
        if self
            .controls
            .max_requests
            .is_some_and(|cap| self.started >= cap)
        {
            return UsageStatus::CapReached;
        }
        UsageStatus::Ready
    }

    pub(crate) fn snapshot(&self, now: i64) -> UsageSnapshot {
        UsageSnapshot {
            status: self.status(now),
            controls: self.controls,
            requests_started: self.started,
            last_request: self.last,
            manage_usage_url: endpoints::MANAGE_USAGE,
        }
    }

    /// Count a request, or refuse it before anything is sent.
    pub(crate) fn admit(&mut self, now: i64) -> Result<()> {
        let refused = match self.status(now) {
            UsageStatus::Ready => {
                self.started = self.started.saturating_add(1);
                return Ok(());
            }
            UsageStatus::Paused => ErrorKind::UsagePaused,
            UsageStatus::CapReached => ErrorKind::LocalCapReached,
            UsageStatus::LimitReached => ErrorKind::UsageLimitReached,
            UsageStatus::NotEligible => ErrorKind::NotEligible,
            UsageStatus::WaitUntil { .. } => ErrorKind::TemporarilyUnavailable,
        };
        Err(Error::because(refused, "not_sent"))
    }

    pub(crate) fn succeeded(&mut self, tokens: Option<TokenUsage>) {
        self.failures = 0;
        self.block = None;
        self.last = tokens;
    }

    /// Update the block from a service failure. Never schedules a retry.
    pub(crate) fn failed(&mut self, now: i64, error: &Error) {
        match error.kind() {
            ErrorKind::UsageLimitReached => self.block = Some(Block::Limit),
            ErrorKind::NotEligible => self.block = Some(Block::NotEligible),
            ErrorKind::TemporarilyUnavailable | ErrorKind::RateLimited => {
                let step = 2i64 << self.failures.min(7);
                self.failures = self.failures.saturating_add(1);
                let wait = error.retry_after_secs().map_or(step.min(300), i64::from);
                self.block = Some(Block::Until(now.saturating_add(wait)));
            }
            _ => {}
        }
    }

    /// The user says they changed something in ChatGPT settings.
    pub(crate) fn resume(&mut self) {
        self.failures = 0;
        self.block = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_stays_bounded() {
        let mut usage = Usage::default();
        let mut waits = Vec::new();
        for _ in 0..12 {
            usage.failed(1000, &Error::new(ErrorKind::TemporarilyUnavailable));
            let UsageStatus::WaitUntil { unix } = usage.status(1000) else {
                panic!("expected a wait");
            };
            waits.push(unix - 1000);
        }
        assert_eq!(waits[..4], [2, 4, 8, 16]);
        assert!(waits.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(*waits.last().unwrap(), 256);
        assert_eq!(usage.status(1256), UsageStatus::Ready);
    }

    #[test]
    fn limits_block_until_the_user_resumes_and_do_not_expire() {
        let mut usage = Usage::default();
        usage.failed(1000, &Error::new(ErrorKind::UsageLimitReached));
        assert_eq!(usage.status(i64::MAX), UsageStatus::LimitReached);
        let refused = usage.admit(i64::MAX).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::UsageLimitReached);
        usage.resume();
        assert!(usage.admit(1000).is_ok());
    }

    #[test]
    fn cap_and_pause_refuse_without_counting() {
        let mut usage = Usage {
            controls: UsageControls {
                paused: false,
                max_requests: Some(1),
            },
            ..Usage::default()
        };
        assert!(usage.admit(0).is_ok());
        assert_eq!(
            usage.admit(0).unwrap_err().kind(),
            ErrorKind::LocalCapReached
        );
        usage.controls = UsageControls {
            paused: true,
            max_requests: None,
        };
        assert_eq!(usage.admit(0).unwrap_err().kind(), ErrorKind::UsagePaused);
        assert_eq!(usage.snapshot(0).requests_started, 1);
    }
}
