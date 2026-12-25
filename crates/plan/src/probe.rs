//! Synthetic device test of the sign-in callback. Not a sign-in.
//!
//! It runs the production listener and callback checks against a made-up
//! redirect, to show that a browser on the device can return to the app. It
//! contacts nothing outside loopback, exchanges no token, and stores nothing.
//! The caller opens the URL. Never enable this feature in a shipping build.

use crate::{
    CancelToken, Error, ErrorKind, Result,
    callback::{self, Loopback},
    transport::Io,
};
use openidconnect::CsrfToken;
use std::{
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
    time::Duration,
};

const CODE: &str = "synthetic-probe-code";
const CLIENT_ID: &str = "synthetic-probe-client";
const LIMIT: Duration = Duration::from_secs(90);

/// One running callback test. Dropping it closes the listener.
pub struct Probe {
    cancel: CancelToken,
    outcome: Arc<OnceLock<&'static str>>,
    worker: Option<JoinHandle<()>>,
}

impl Probe {
    /// Open the listener and return it with the synthetic redirect URL to load
    /// in the device's browser. The test ends after 90 seconds.
    pub fn start() -> Result<(Self, String)> {
        Self::start_for(LIMIT)
    }

    fn start_for(limit: Duration) -> Result<(Self, String)> {
        let io = Io::start()?;
        let loopback = Loopback::bind()?;
        let state = CsrfToken::new_random_len(32);
        // Every value is URL-safe: the state is unpadded base64url.
        let url = format!(
            "{}?code={CODE}&client_id={CLIENT_ID}&state={}",
            loopback.redirect_uri(),
            state.secret()
        );
        let cancel = CancelToken::new();
        let outcome = Arc::new(OnceLock::new());
        let worker = {
            let (cancel, outcome) = (cancel.clone(), Arc::clone(&outcome));
            thread::Builder::new()
                .name("spoke-callback-probe".into())
                .spawn(move || {
                    let _ = outcome.set(run(loopback, &io, state, limit, &cancel));
                })
                .map_err(|_| Error::because(ErrorKind::Loopback, "probe_thread"))?
        };
        let probe = Self {
            cancel,
            outcome,
            worker: Some(worker),
        };
        Ok((probe, url))
    }

    /// `waiting`, `passed`, `expired` or `failed`. Only `waiting` can change.
    pub fn status(&self) -> &'static str {
        // Read before the outcome, so a finished worker has already set it. A
        // worker that ended without one panicked.
        let ended = self.worker.as_ref().is_none_or(JoinHandle::is_finished);
        let unset = if ended { "failed" } else { "waiting" };
        self.outcome.get().copied().unwrap_or(unset)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.cancel.cancel();
        // Cancelling ends the wait at once. Joining means the port is closed
        // when this returns.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    loopback: Loopback,
    io: &Io,
    state: CsrfToken,
    limit: Duration,
    cancel: &CancelToken,
) -> &'static str {
    // No registered client, so the redirect itself must carry the client ID.
    let accepted = loopback
        .wait(io, state, limit, cancel)
        .and_then(|returned| callback::accept(&returned, None));
    match accepted {
        Ok(accepted) if accepted.code.expose() == CODE && accepted.client_id == CLIENT_ID => {
            "passed"
        }
        Err(error) if error.kind() == ErrorKind::SignInExpired => "expired",
        _ => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        time::Instant,
    };

    const PATIENCE: Duration = Duration::from_secs(5);

    fn split(url: &str) -> (&str, &str) {
        let rest = url.strip_prefix("http://").unwrap();
        rest.split_at(rest.find('/').unwrap())
    }

    /// Load `url` as a browser would and return the raw response.
    fn load(url: &str) -> String {
        let (authority, target) = split(url);
        let mut stream = TcpStream::connect(authority).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: {authority}\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn settled(probe: &Probe) -> &'static str {
        let deadline = Instant::now() + PATIENCE;
        while probe.status() == "waiting" && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        probe.status()
    }

    #[test]
    fn a_wrong_state_is_ignored_and_the_right_one_passes() {
        let (probe, url) = Probe::start().unwrap();
        let (authority, target) = split(&url);
        assert!(authority.starts_with("127.0.0.1:"));
        assert!(target.starts_with("/auth/callback?"));

        let wrong = url.replace("&state=", "&state=wrong-");
        assert!(load(&wrong).starts_with("HTTP/1.1 400 "));
        assert_eq!(probe.status(), "waiting");

        assert!(load(&url).starts_with("HTTP/1.1 200 "));
        assert_eq!(settled(&probe), "passed");
    }

    #[test]
    fn only_the_synthetic_identifiers_pass() {
        for (from, to) in [
            (CODE, "another-code"),
            (CLIENT_ID, "another-client"),
            ("&client_id=", "&other="),
        ] {
            let (probe, url) = Probe::start().unwrap();
            load(&url.replace(from, to));
            assert_eq!(settled(&probe), "failed", "{from}");
        }
    }

    #[test]
    fn dropping_it_closes_the_listener() {
        let (probe, url) = Probe::start().unwrap();
        assert_eq!(probe.status(), "waiting");
        let started = Instant::now();
        drop(probe);
        assert!(started.elapsed() < PATIENCE);
        assert!(TcpStream::connect(split(&url).0).is_err());
    }

    #[test]
    fn it_expires_without_a_redirect() {
        let (probe, _url) = Probe::start_for(Duration::from_millis(20)).unwrap();
        assert_eq!(settled(&probe), "expired");
    }
}
