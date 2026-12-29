//! On its own because it changes the whole process. A Rust program ignores SIGPIPE. An app written
//! in Swift or C does not, and would be killed by it.
#![cfg(unix)]
mod support;
use spoke_handoff::Phase;
use std::{io::Write, os::unix::net::UnixStream, sync::atomic::Ordering, time::Duration};
use support::*;

#[test]
fn a_session_that_leaves_early_does_not_take_the_app_with_it() {
    // SAFETY: restores the default before any other thread uses a pipe.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let (host, records) = approved("signal", Duration::from_secs(60));
    let busy = records.busy.lock().unwrap();
    let mut stream = UnixStream::connect(channel_dir("signal").join("socket")).unwrap();
    let body = br#"{"version":2,"message":{"read":{}}}"#;
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(body).unwrap();
    eventually("the question", || records.asked.load(Ordering::SeqCst) == 1);
    drop(stream);
    drop(busy);
    // The text may be gone for good, so the approval can't be used again.
    eventually("the failure", || host.status().phase == Phase::Failed);
    assert!(host.status().read);
}
