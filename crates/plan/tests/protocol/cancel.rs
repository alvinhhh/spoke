//! Cancelling, signing out, and removing an account.

use crate::fixture::*;
use spoke_plan::*;
use std::{
    result::Result,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const PROMPT: Duration = Duration::from_secs(2);

#[test]
fn cancelling_the_browser_step_closes_the_port() {
    let world = World::new();
    let (pending, callback) = world.begin(SignIn::new(sample()));
    let cancel = CancelToken::new();
    let worker = {
        let cancel = cancel.clone();
        thread::spawn(move || pending.finish(&cancel))
    };
    thread::sleep(Duration::from_millis(50));
    let asked = Instant::now();
    cancel.cancel();
    let error = worker.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(error.recovery(), Recovery::None);
    assert!(asked.elapsed() < PROMPT);
    assert!(std::net::TcpStream::connect(("127.0.0.1", callback.port().unwrap())).is_err());
    assert!(world.api.requests("/oauth/token").is_empty());
}

#[test]
fn a_cancelled_token_sends_nothing() {
    let world = World::new();
    let session = world.ready();
    let cancel = CancelToken::new();
    cancel.cancel();
    let sent = world.api.server().seen.len();
    assert_eq!(
        session.models(&cancel).unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(
        draft(&session, &cancel).0.unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(world.api.server().seen.len(), sent);
    assert_eq!(
        session.usage().requests_started,
        1,
        "only the probe counted"
    );
}

/// Start a draft that sends some text and then goes silent.
fn stalled(
    world: &World,
    session: &Session,
    cancel: &CancelToken,
) -> thread::JoinHandle<Result<Draft, Error>> {
    world.reply(Reply::stream(vec![
        Step::Bytes(sse(&created())),
        Step::Bytes(sse(&message_added())),
        Step::Bytes(sse(&delta("partial"))),
        Step::Stall,
    ]));
    let preview = session
        .preview_sample(SampleThread::VenueBooking, SampleGoal::Accept, "model-a")
        .unwrap();
    let approved = session.approve(&preview.id).unwrap();
    let (session, cancel) = (session.clone(), cancel.clone());
    let (flowing, seen) = mpsc::channel();
    let worker = thread::spawn(move || {
        session.draft(approved, &cancel, &mut |event| {
            if matches!(event, Event::Text { .. }) {
                flowing.send(()).unwrap();
            }
        })
    });
    seen.recv_timeout(Duration::from_secs(10)).unwrap();
    worker
}

#[test]
fn cancelling_a_draft_is_prompt_and_frees_the_connection() {
    let world = World::new();
    let session = world.ready();
    let cancel = CancelToken::new();
    let worker = stalled(&world, &session, &cancel);

    // One request at a time while it runs.
    assert_eq!(
        draft(&session, &never()).0.unwrap_err().kind(),
        ErrorKind::Busy
    );

    let asked = Instant::now();
    cancel.cancel();
    assert_eq!(
        worker.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert!(asked.elapsed() < PROMPT);
    // Cancelling is not a service failure, so nothing is blocked.
    assert_eq!(session.usage().status, UsageStatus::Ready);
    assert!(draft(&session, &never()).0.is_ok());
}

#[test]
fn signing_out_stops_requests_and_revokes_the_newest_token() {
    let world = World::new();
    let session = world.ready();
    let id = session.info().id;
    // Renew once, so an old token would be the wrong one to revoke.
    world.clock.advance(3600);
    session.models(&never()).unwrap();
    let live = world.api.server().refresh.keys().next().unwrap().clone();

    let worker = stalled(&world, &session, &never());
    let done = world.client.sign_out(&sample(), &id, &never()).unwrap();
    assert_eq!(done.revocation, Revocation::Confirmed);
    assert_eq!(
        worker.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(world.api.server().revoked, [live]);

    let record = world.store.record(&id);
    assert!(record["session"].is_null());
    assert_eq!(
        record["identity"]["subject"], "user-one",
        "registration stays"
    );
    // Handles opened earlier stop working too.
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SignInRequired);
    let again = world.client.sign_out(&sample(), &id, &never()).unwrap();
    assert_eq!(again.revocation, Revocation::NotNeeded);
}

#[test]
fn signing_out_during_a_renewal_revokes_the_token_that_arrives() {
    let world = World::new();
    let session = world.session(&world.sign_in());
    let id = session.info().id;
    world.clock.advance(3600);
    let (arrived, release) = arm(&world.api.gate);
    let request = {
        let session = session.clone();
        thread::spawn(move || session.models(&never()).map(|_| ()))
    };
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    let sign_out = {
        let (client, id) = (world.client.clone(), id.clone());
        thread::spawn(move || client.sign_out(&sample(), &id, &never()))
    };
    assert_eq!(
        request.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    release.send(()).unwrap();
    let done = sign_out.join().unwrap().unwrap();
    assert_eq!(done.revocation, Revocation::Confirmed);
    assert!(
        world.api.server().refresh.is_empty(),
        "no session outlives sign-out"
    );
    assert!(world.store.record(&id)["session"].is_null());
}

#[test]
fn a_late_write_cannot_restore_a_signed_out_session() {
    let world = World::new();
    let session = world.session(&world.sign_in());
    let id = session.info().id;
    // A renewal whose save failed leaves a record waiting to be written.
    world.clock.advance(3600);
    *hold(&world.store.refuse_save) = true;
    assert!(session.models(&never()).is_err());
    *hold(&world.store.refuse_save) = false;

    // The retry has read the record, tokens included, and is being written.
    let (arrived, release) = arm(&world.store.gate);
    let retry = {
        let session = session.clone();
        thread::spawn(move || session.models(&never()).map(|_| ()))
    };
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    let sign_out = {
        let (client, id) = (world.client.clone(), id.clone());
        thread::spawn(move || client.sign_out(&sample(), &id, &never()))
    };
    while world.api.server().revoked.is_empty() {
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(100));
    release.send(()).unwrap();
    let _ = retry.join().unwrap();
    sign_out.join().unwrap().unwrap();
    assert!(
        world.store.record(&id)["session"].is_null(),
        "tokens came back after sign-out"
    );
}

#[test]
fn a_pending_sign_in_cannot_restore_a_removed_account() {
    let world = World::new();
    let id = world.sign_in();
    let (pending, callback) = world.begin(SignIn::again(sample(), id.clone()));
    world.client.forget(&sample(), &id, &never()).unwrap();
    let error = world.finish(pending, &[callback]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownConnection);
    assert!(hold(&world.store.items).is_empty());
}

#[test]
fn signing_out_offline_still_erases_tokens() {
    let world = World::new();
    let id = world.sign_in();
    world.api.server().offline = true;
    let cancel = CancelToken::new();
    let worker = {
        let (client, id, cancel) = (world.client.clone(), id.clone(), cancel.clone());
        thread::spawn(move || client.sign_out(&sample(), &id, &cancel))
    };
    // Stop waiting for retries. The tokens must go regardless.
    thread::sleep(Duration::from_millis(100));
    cancel.cancel();
    let done = worker.join().unwrap().unwrap();
    assert_eq!(done.revocation, Revocation::Unconfirmed);
    assert!(world.store.record(&id)["session"].is_null());
}

#[test]
fn a_brief_outage_is_retried_during_sign_out() {
    let world = World::new();
    let id = world.sign_in();
    world
        .api
        .server()
        .revocation
        .push_back(Reply::code(503, "x"));
    let done = world.client.sign_out(&sample(), &id, &never()).unwrap();
    assert_eq!(done.revocation, Revocation::Confirmed);
    assert_eq!(world.api.requests("/oauth/revoke").len(), 2);
}

#[test]
fn forgetting_removes_the_whole_record() {
    let world = World::new();
    let id = world.sign_in();
    let done = world.client.forget(&sample(), &id, &never()).unwrap();
    assert_eq!(done.revocation, Revocation::Confirmed);
    assert!(hold(&world.store.items).is_empty());
    let error = world.client.connection(&sample(), &id).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownConnection);
}
