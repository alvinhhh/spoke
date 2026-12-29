//! Keeps one approval and answers the connector. The thread and the channel exist only while an
//! approval is open.
use crate::{
    App, Error, Live, Phase, Preview, Proposal, Result, Status, TTL, Target, ipc, unix_now, wire,
};
use spoke_ai::{
    Error as Refusal, Suggestion,
    mcp::{Handoff, MAX_TEXT, Outcome, Scope},
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// Longest wait for a connected program to send, or to take its reply.
const PATIENCE: Duration = Duration::from_secs(2);
/// Longest sleep between looks at the clock. A timer can stand still while the computer sleeps.
const TICK: Duration = Duration::from_secs(1);
/// Longest wait for the previous approval's thread to finish.
const CLOSING: Duration = Duration::from_secs(1);
/// A session needs two calls. The rest leaves room for mistakes.
const MAX_REQUESTS: u8 = 16;

const STALE: &str = "The conversation or draft changed in Spoke after the user approved it, so the \
approval has ended. Ask the user to approve it again.";
const ALREADY_READ: &str = "This approval was already read, and it can be read only once. Ask the \
user to approve the conversation again in Spoke.";
/// The same words whatever is open, so a session can't learn about another mailbox's approval.
const WRONG_CODE: &str = "The code does not match. Ask the user to copy the current request from \
Spoke. Nothing was shared.";
const WRONG_ID: &str = "No approval that has been read matches this handoff ID. Use the ID that \
read_approved_context returned.";
const MISMATCH: &str = "Spoke and this connector are different versions. Ask the user to reconnect \
the spoke server, then try again.";
const DONE: &str = "The draft is in Spoke for the user to review. Nothing was sent.";

/// Holds at most one approval at a time. Dropping it revokes the approval.
pub struct Host(Arc<Inner>);

struct Inner {
    app: Box<dyn App>,
    endpoint: ipc::Endpoint,
    ttl: Duration,
    state: Mutex<State>,
    rested: Condvar,
}

#[derive(Default)]
struct State {
    /// ID of the latest preview. Revoking moves it on too, so nothing shown before can be approved.
    previews: u64,
    preview: Option<Grant>,
    session: Option<Session>,
    /// The thread is running, if only to close its channel.
    working: bool,
}

/// What the user was shown. Every later check compares current records with it.
#[derive(Clone)]
pub(crate) struct Grant {
    target: Target,
    only: Option<Vec<String>>,
    scope: Scope,
    revision: i64,
}

struct Session {
    grant: Grant,
    handoff: Handoff,
    phase: Phase,
    read: bool,
    proposal: Option<Proposal>,
    clock: Clock,
    requests: u8,
    line: Option<Arc<ipc::Stream>>,
    stop: ipc::Stop,
}

/// Time is up when either clock says so. One can stop during sleep and the other can be changed.
struct Clock {
    started: (Instant, SystemTime),
    ttl: Duration,
}

impl Host {
    pub fn new(app: impl App) -> Self {
        Self::with(app, ipc::Endpoint::default(), TTL)
    }

    /// A host on its own channel, for tests that must not meet a running app.
    #[cfg(feature = "test-endpoint")]
    pub fn for_test(app: impl App, channel: &str, ttl: Duration) -> Self {
        Self::with(app, ipc::Endpoint::test(channel), ttl.min(TTL))
    }

    fn with(app: impl App, endpoint: ipc::Endpoint, ttl: Duration) -> Self {
        Self(Arc::new(Inner {
            app: Box::new(app),
            endpoint,
            ttl,
            state: Mutex::default(),
            rested: Condvar::new(),
        }))
    }

    /// Reduce a conversation to what may be shared, and remember it for [`Host::approve`]. Nothing
    /// leaves the app. `only` narrows the result to these message IDs. It fails if one of them may
    /// not be shared.
    pub fn preview(&self, live: &Live, only: Option<&[String]>) -> Result<Preview> {
        let grant = Grant::new(live, only)?;
        let mut state = self.0.lock();
        state.previews += 1;
        let scope = &grant.scope;
        let preview = Preview {
            id: state.previews,
            target: grant.target.clone(),
            account: live.account.email.clone(),
            sender: scope.sender.clone(),
            recipients: scope.recipients.clone(),
            shared: scope.shared.clone(),
            message_ids: scope.message_ids(),
            omitted: scope.omitted,
            withheld: scope.withheld,
            read_code: scope.read_code().map(str::to_owned),
        };
        state.preview = Some(grant);
        Ok(preview)
    }

    /// Open the approval. Call it only when the user accepts the latest preview, with records read
    /// again at that moment. A preview works once.
    pub fn approve(&self, preview: u64, live: &Live) -> Result<Status> {
        let mut state = self.0.lock();
        if preview != state.previews {
            return Err(Refusal::Stale.into());
        }
        let grant = state.preview.take().ok_or(Refusal::Denied)?;
        grant.check(live, Scope::eq)?;
        if state.open().is_some() {
            return Err(Error::Busy);
        }
        let (mut state, _) = self
            .0
            .rested
            .wait_timeout_while(state, CLOSING, |s| s.working)
            .unwrap_or_else(PoisonError::into_inner);
        if state.working {
            return Err(Error::Busy);
        }
        // The user may have changed their mind during that wait.
        if preview != state.previews {
            return Err(Refusal::Stale.into());
        }
        let (listener, stop) = ipc::listen(&self.0.endpoint).map_err(|e| match e.kind() {
            io::ErrorKind::ResourceBusy => Error::Busy,
            _ => Error::Channel,
        })?;
        // The new thread waits for this lock, so it always finds the session below.
        let inner = Arc::clone(&self.0);
        thread::Builder::new()
            .name("spoke-handoff".into())
            .spawn(move || inner.work(listener))
            .map_err(|_| Error::Channel)?;
        state.working = true;
        state.session = Some(Session {
            handoff: Handoff::open(
                grant.scope.clone(),
                unix_now(),
                self.0.ttl.as_secs_f32().ceil() as i64,
            ),
            grant,
            phase: Phase::Waiting,
            read: false,
            proposal: None,
            clock: Clock {
                started: (Instant::now(), SystemTime::now()),
                ttl: self.0.ttl,
            },
            requests: 0,
            line: None,
            stop,
        });
        Ok(state.status())
    }

    pub fn status(&self) -> Status {
        self.0.lock().status()
    }

    /// Stop now and drop any draft not taken yet. Nothing more is shared once this returns. It
    /// never waits for the app or a session.
    pub fn revoke(&self) {
        let mut state = self.0.lock();
        state.previews += 1;
        state.preview = None;
        if let Some(session) = &mut state.session
            && (session.open() || session.proposal.take().is_some())
        {
            session.end(Phase::Revoked);
        }
    }

    /// The returned draft, once. The host is idle afterwards.
    pub fn take(&self) -> Option<Proposal> {
        let mut state = self.0.lock();
        let proposal = state.session.as_mut()?.proposal.take()?;
        state.session = None;
        Some(proposal)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl Grant {
    fn new(live: &Live, only: Option<&[String]>) -> Result<Self> {
        let scope = live.scope(only)?;
        let thread_id = live.draft.thread_id.clone().ok_or(Refusal::Scope)?;
        if live.draft.id.is_empty() {
            return Err(Refusal::Scope.into());
        }
        Ok(Self {
            target: Target {
                account_id: live.account.id.clone(),
                thread_id,
                draft_id: live.draft.id.clone(),
            },
            only: only.map(<[String]>::to_vec),
            scope,
            revision: live.draft.revision,
        })
    }

    pub(crate) fn check(&self, live: &Live, same: fn(&Scope, &Scope) -> bool) -> Result<()> {
        match live.scope(self.only.as_deref()) {
            Ok(scope) if same(&self.scope, &scope) => Ok(()),
            _ => Err(Refusal::Stale.into()),
        }
    }

    fn propose(self, suggestion: Suggestion, live: &Live) -> Proposal {
        Proposal {
            text: suggestion.text(&live.account, &live.draft),
            message: suggestion.body,
            source_ids: self.scope.message_ids(),
            revision: self.revision,
            expires_at: suggestion.expires_at,
            grant: self,
        }
    }
}

impl Session {
    fn open(&self) -> bool {
        matches!(self.phase, Phase::Waiting | Phase::Read)
    }

    fn end(&mut self, phase: Phase) {
        self.phase = phase;
        self.stop.stop();
        if let Some(line) = self.line.take() {
            line.cut();
        }
    }
}

impl Clock {
    fn left(&self) -> Option<Duration> {
        self.left_at(Instant::now(), SystemTime::now())
    }

    fn left_at(&self, now: Instant, wall: SystemTime) -> Option<Duration> {
        let wall = wall.duration_since(self.started.1).ok()?;
        let spent = now.saturating_duration_since(self.started.0).max(wall);
        self.ttl.checked_sub(spent).filter(|left| !left.is_zero())
    }
}

impl State {
    /// The open session and its remaining time. Ends it first if the time is up.
    fn open(&mut self) -> Option<(&mut Session, Duration)> {
        let session = self.session.as_mut().filter(|s| s.open())?;
        match session.clock.left() {
            Some(left) => Some((session, left)),
            None => {
                session.end(Phase::Expired);
                None
            }
        }
    }

    fn status(&mut self) -> Status {
        let left = self.open().map(|(_, left)| left);
        let session = self.session.as_ref();
        Status {
            phase: session.map_or(Phase::Idle, |s| s.phase),
            read: session.is_some_and(|s| s.read),
            expires_in: left.map_or(0, |d| d.as_secs_f32().ceil() as u64),
            target: session.map(|s| s.grant.target.clone()),
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self, listener: ipc::Listener) {
        // A panic in the app's callback must not leave an approval that looks open.
        let _ = catch_unwind(AssertUnwindSafe(|| self.serve(listener)));
        let mut state = self.lock();
        if let Some((session, _)) = state.open() {
            session.end(Phase::Failed);
        }
        state.working = false;
        drop(state);
        self.rested.notify_all();
        self.app.changed();
    }

    fn serve(&self, listener: ipc::Listener) -> io::Result<()> {
        loop {
            let Some(left) = self.lock().open().map(|(_, left)| left) else {
                return Ok(());
            };
            if let Some(line) = listener.accept(Instant::now() + left.min(TICK))? {
                self.converse(&Arc::new(line));
                self.app.changed();
            }
        }
    }

    /// One request, one reply. Ending the session cuts the line, whichever thread does it.
    fn converse(&self, line: &Arc<ipc::Stream>) {
        let until = {
            let mut state = self.lock();
            let Some((session, left)) = state.open() else {
                return;
            };
            session.requests += 1;
            if session.requests > MAX_REQUESTS {
                return session.end(Phase::Failed);
            }
            session.line = Some(Arc::clone(line));
            Instant::now() + left.min(PATIENCE)
        };
        let request = wire::receive(line, until);
        let shares = matches!(request, Ok(wire::Request::Read { .. }));
        let reply = match request {
            Ok(request) => self.answer(request),
            Err(e) if e.kind() == io::ErrorKind::Unsupported => Some(Err(MISMATCH.into())),
            // The connector never sends this, so there is nobody to tell.
            Err(_) => None,
        };
        let Some(reply) = reply else {
            return self.hang_up(false);
        };
        let until = Instant::now() + PATIENCE;
        let sent = wire::send(line, &reply, until);
        if sent.is_ok() {
            // Closing a Windows pipe drops what the other side has not read yet.
            let _ = line.read(&mut [0], until);
        }
        self.hang_up(shares && reply.is_ok() && sent.is_err());
    }

    fn hang_up(&self, lost: bool) {
        let mut state = self.lock();
        if let Some(session) = &mut state.session {
            session.line = None;
            // The text can't be shared twice, so nothing useful can come back.
            if lost && session.open() {
                session.end(Phase::Failed);
            }
        }
    }

    /// `None` if the approval ended meanwhile, which has cut the line already.
    fn answer(&self, request: wire::Request) -> Option<Outcome> {
        let grant = {
            let mut state = self.lock();
            let (session, _) = state.open()?;
            if let wire::Request::Read { code } = &request
                && !session.handoff.admits(code.as_deref())
            {
                return Some(Err(WRONG_CODE.into()));
            }
            session.grant.clone()
        };
        let live = self.app.live(&grant.target);
        let scope = match &live {
            Some(live) => live.scope(grant.only.as_deref()),
            None => Err(Refusal::Stale),
        };

        let mut state = self.lock();
        let (session, _) = state.open()?;
        let now = unix_now();
        let (result, denied) = match &request {
            wire::Request::Read { code } => (
                scope.and_then(|scope| session.handoff.read(&scope, now, code.as_deref())),
                ALREADY_READ,
            ),
            wire::Request::Return { handoff, body } => (
                scope
                    .and_then(|scope| session.handoff.propose(&scope, now, handoff, body))
                    .map(|()| DONE.into()),
                WRONG_ID,
            ),
        };
        Some(match result {
            Ok(text) => {
                session.phase = Phase::Read;
                session.read = true;
                if let Some((suggestion, live)) = session.handoff.take_proposal().zip(live) {
                    session.phase = Phase::Proposed;
                    session.proposal = Some(grant.propose(suggestion, &live));
                }
                Ok(text)
            }
            Err(Refusal::Denied) => Err(denied.into()),
            Err(Refusal::Protocol) => Err(format!(
                "The draft was empty or too long. Send up to {MAX_TEXT} characters of plain text."
            )),
            Err(_) => {
                // Only the phase changes here, so this reply still goes out.
                session.phase = Phase::Stale;
                Err(STALE.into())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_clock_ends_the_approval() {
        let seconds = Duration::from_secs;
        let started = (Instant::now(), SystemTime::now());
        let clock = Clock {
            started,
            ttl: seconds(300),
        };
        let left = |timer, wall| clock.left_at(started.0 + seconds(timer), started.1 + wall);
        assert_eq!(left(10, seconds(10)), Some(seconds(290)));
        // The computer slept, and the timer with it.
        assert_eq!(left(1, seconds(299)), Some(seconds(1)));
        assert_eq!(left(1, seconds(300)), None);
        // Someone set the wall clock back.
        assert_eq!(left(300, seconds(1)), None);
        assert_eq!(clock.left_at(started.0, started.1 - seconds(1)), None);
    }
}
