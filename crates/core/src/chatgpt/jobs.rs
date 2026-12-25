//! Work that outlives the request that started it, and work a request waits for.
use super::{
    failure::{Failure, camel},
    lock,
};
use crate::{Cancel, Error};
use serde_json::{Value, json};
use spoke_plan::{CancelToken, Draft, ErrorKind, Event, SamplePreview, TokenUsage};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

/// Most provisional text returned by one poll.
const MAX_DELTA_BYTES: usize = 8 * 1024;
/// How often to look at a host's cancel flag.
const LOOK: Duration = Duration::from_millis(25);

/// Run blocking work, and fire `stop` if the host cancels the request or `limit` passes.
pub(super) fn watched<T>(
    host: &Cancel,
    stop: &CancelToken,
    limit: Option<Duration>,
    work: impl FnOnce() -> T,
) -> T {
    let (finished, running) = mpsc::channel::<()>();
    thread::scope(|scope| {
        scope.spawn(move || {
            let start = Instant::now();
            // Ends at once when `finished` is dropped.
            while running.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                let late = limit.is_some_and(|limit| start.elapsed() >= limit);
                if late || host.load(Ordering::Acquire) {
                    return stop.cancel();
                }
            }
        });
        let result = work();
        drop(finished);
        result
    })
}

/// Held while a model request runs. A second one is refused before it spends an approval.
pub(super) struct Slot(Arc<AtomicBool>);

impl Slot {
    pub fn take(busy: Arc<AtomicBool>) -> Option<Self> {
        (!busy.swap(true, Ordering::AcqRel)).then(|| Self(busy))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Starting,
    Waiting,
    Completed,
    Failed,
    Cancelled,
}

pub(super) struct SignInJob {
    pub id: String,
    pub stop: CancelToken,
    pub phase: Phase,
    pub expires_at: Option<i64>,
    pub show_plan_welcome: bool,
    pub failure: Option<Failure>,
}

impl SignInJob {
    pub fn new(id: String, stop: CancelToken) -> Self {
        Self {
            id,
            stop,
            phase: Phase::Starting,
            expires_at: None,
            show_plan_welcome: false,
            failure: None,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Waiting)
    }

    pub fn fail(&mut self, failure: Failure) {
        if !self.is_running() {
            return;
        }
        if failure.kind() == Some(ErrorKind::Cancelled) {
            self.phase = Phase::Cancelled;
        } else {
            self.phase = Phase::Failed;
            self.failure = Some(failure);
        }
    }

    /// `url` can contain an ID token, so only the request that made it gets it.
    pub fn view(&self, url: Option<&str>) -> Value {
        let phase = match self.phase {
            Phase::Starting => "starting",
            Phase::Waiting => "waiting",
            Phase::Completed => "completed",
            Phase::Failed => "failed",
            Phase::Cancelled => "cancelled",
        };
        json!({
            "id": self.id,
            "phase": phase,
            "url": url.filter(|_| self.phase == Phase::Waiting),
            "expiresAt": self.expires_at,
            "showPlanWelcome": self.show_plan_welcome,
            "error": self.failure.as_ref().map(Failure::view),
        })
    }
}

enum Progress {
    /// Provisional text so far.
    Running(String),
    Completed(String, Option<TokenUsage>),
    Failed(Failure),
    Cancelled,
}

/// One approved request. Provisional text is dropped as soon as the request ends.
pub(super) struct DraftJob {
    pub id: String,
    pub stop: CancelToken,
    thread: String,
    goal: String,
    model: String,
    progress: Mutex<Progress>,
}

impl DraftJob {
    pub fn new(preview: &SamplePreview) -> Self {
        Self {
            id: spoke_store::random_id(),
            stop: CancelToken::new(),
            thread: camel(preview.thread),
            goal: camel(preview.goal),
            model: preview.model.clone(),
            progress: Mutex::new(Progress::Running(String::new())),
        }
    }

    pub fn push(&self, event: Event) {
        if let (Event::Text { delta }, Progress::Running(text)) =
            (event, &mut *lock(&self.progress))
        {
            text.push_str(&delta);
        }
    }

    /// Returns `false` if it had already ended. The first ending counts, so a cancelled draft
    /// can't complete later.
    pub fn finish(&self, result: Result<Draft, Failure>) -> bool {
        let mut progress = lock(&self.progress);
        if !matches!(*progress, Progress::Running(_)) {
            return false;
        }
        *progress = match result {
            Ok(draft) => Progress::Completed(draft.text, draft.tokens),
            Err(failure) if failure.kind() == Some(ErrorKind::Cancelled) => Progress::Cancelled,
            Err(failure) => Progress::Failed(failure),
        };
        true
    }

    pub fn cancel(&self) -> bool {
        let running = self.finish(Err(Failure::Refused(ErrorKind::Cancelled)));
        self.stop.cancel();
        running
    }

    /// Provisional text after `cursor`, or the outcome. Without a cursor, only says whether there
    /// is text to read.
    pub fn view(&self, cursor: Option<usize>) -> crate::Result<Value> {
        let mut view = json!({
            "id": self.id,
            "phase": "running",
            "thread": self.thread,
            "goal": self.goal,
            "model": self.model,
            "delta": "",
            "cursor": cursor.unwrap_or(0),
            "more": false,
            "text": null,
            "tokens": null,
            "error": null,
        });
        match &*lock(&self.progress) {
            Progress::Running(text) => match cursor {
                None => view["more"] = (!text.is_empty()).into(),
                Some(from) => {
                    let rest = text.get(from..).ok_or(Error::Invalid)?;
                    let mut end = rest.len().min(MAX_DELTA_BYTES);
                    while !rest.is_char_boundary(end) {
                        end -= 1;
                    }
                    view["delta"] = rest[..end].into();
                    view["cursor"] = (from + end).into();
                    view["more"] = (end < rest.len()).into();
                }
            },
            Progress::Completed(text, used) => {
                view["phase"] = "completed".into();
                view["text"] = text.as_str().into();
                view["tokens"] = tokens(*used);
            }
            Progress::Failed(failure) => {
                view["phase"] = "failed".into();
                view["error"] = failure.view();
            }
            Progress::Cancelled => view["phase"] = "cancelled".into(),
        }
        Ok(view)
    }
}

pub(super) fn tokens(used: Option<TokenUsage>) -> Value {
    used.map_or(
        Value::Null,
        |used| json!({"inputTokens": used.input_tokens, "outputTokens": used.output_tokens}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_passes_its_limit_is_stopped() {
        let stop = CancelToken::new();
        let (stopped, wait) = mpsc::channel();
        let _hook = stop.on_cancel(move || {
            let _ = stopped.send(());
        });
        let limit = Some(Duration::from_millis(1));
        let result = watched(&Cancel::default(), &stop, limit, || {
            wait.recv_timeout(Duration::from_secs(60))
        });
        assert_eq!(result, Ok(()));
    }
}
