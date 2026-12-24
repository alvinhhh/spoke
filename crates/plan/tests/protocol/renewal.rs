//! Refresh-token rotation, including failures at the worst moment.

use crate::fixture::*;
use serde_json::json;
use spoke_plan::*;
use std::{
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

fn refreshes(world: &World) -> usize {
    world
        .api
        .requests("/oauth/token")
        .iter()
        .filter(|seen| seen.form()["grant_type"] == "refresh_token")
        .count()
}

#[test]
fn a_session_renews_early_and_saves_before_use() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    let session = world.session(&id);
    session.models(&never()).unwrap();
    assert_eq!(refreshes(&world), 0);

    world.clock.advance(3600 - 299);
    session.models(&never()).unwrap();
    assert_eq!(refreshes(&world), 1);
    let after = world.store.record(&id);
    assert_ne!(after["session"]["refresh"], before["session"]["refresh"]);
    assert_ne!(after["session"]["access"], before["session"]["access"]);
    // The verified ID token is kept, not replaced by the renewed one.
    assert_eq!(after["session"]["id_token"], before["session"]["id_token"]);
    let used = world.api.requests("/v1/models").pop().unwrap().bearer();
    assert_eq!(after["session"]["access"], used);

    // The saved record alone is enough to renew again after a restart.
    world.clock.advance(3600);
    let client = world.restart();
    let session = client.session(&sample(), &id).unwrap();
    session.models(&never()).unwrap();
    assert_eq!(refreshes(&world), 2);
}

#[test]
fn parallel_requests_spend_one_refresh_token() {
    let world = World::new();
    let session = world.session(&world.sign_in());
    world.clock.advance(3600);
    let workers: Vec<_> = (0..6)
        .map(|_| {
            let session = session.clone();
            thread::spawn(move || session.models(&never()).map(|_| ()))
        })
        .collect();
    for worker in workers {
        worker.join().unwrap().unwrap();
    }
    assert_eq!(refreshes(&world), 1);
}

#[test]
fn every_terminal_code_ends_the_session_but_keeps_the_registration() {
    for (at, code) in [
        "invalid_grant",
        "invalid_refresh_token",
        "token_expired",
        "refresh_token_expired",
        "refresh_token_invalidated",
        "refresh_token_reused",
    ]
    .into_iter()
    .enumerate()
    {
        let world = World::new();
        let id = world.sign_in();
        world.clock.advance(3600);
        // Both documented error shapes appear in practice.
        world.api.server().token.push_back(if at % 2 == 0 {
            Reply::json(400, json!({"error": code, "error_description": "prose"}))
        } else {
            Reply::code(401, code)
        });
        let error = world.session(&id).models(&never()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SignInRequired, "{code}");
        assert_eq!(error.connection(), Some(&id));
        assert_eq!(error.http().unwrap().code.as_deref(), Some(code));
        let record = world.store.record(&id);
        assert!(record["session"].is_null());
        assert_eq!(record["client_id"], "oaiapp_workspace_one_AAAA");
        assert!(world.api.requests("/v1/models").is_empty());
    }
}

#[test]
fn temporary_failures_never_erase_credentials() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    let before = world.store.record(&id);

    // Inside the early window the old token still works.
    world.clock.advance(3600 - 60);
    world.api.server().token.push_back(Reply::code(503, "x"));
    assert!(session.models(&never()).is_ok());

    // After expiry the failure is reported, and nothing is lost.
    world.clock.advance(60);
    for (reply, expected) in [
        (Reply::code(503, "x"), ErrorKind::TemporarilyUnavailable),
        (Reply::code(429, "x"), ErrorKind::RateLimited),
        (Reply::code(401, "invalid_client"), ErrorKind::Configuration),
        (Reply::json(200, json!({"nope": 1})), ErrorKind::Protocol),
    ] {
        world.api.server().token.push_back(reply);
        assert_eq!(session.models(&never()).unwrap_err().kind(), expected);
        assert_eq!(world.store.record(&id), before);
    }
    assert!(session.models(&never()).is_ok());
}

#[test]
fn cancelling_does_not_lose_a_rotated_token() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    world.clock.advance(3600);
    let (arrived, release) = arm(&world.api.gate);
    let cancel = CancelToken::new();
    let worker = {
        let (session, cancel) = (world.session(&id), cancel.clone());
        thread::spawn(move || session.models(&cancel).map(|_| ()))
    };
    // The service has used up the old token and is about to answer.
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    let asked = Instant::now();
    cancel.cancel();
    let error = worker.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "cancel must be prompt"
    );
    release.send(()).unwrap();

    // The next request uses the token that arrived after the cancel.
    world.session(&id).models(&never()).unwrap();
    assert_eq!(refreshes(&world), 1);
    let after = world.store.record(&id);
    assert_ne!(after["session"]["refresh"], before["session"]["refresh"]);
}

#[test]
fn a_locked_store_prevents_rotation() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    world.clock.advance(3600);
    *hold(&world.store.locked) = true;
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SecretStore);
    assert_eq!(
        refreshes(&world),
        0,
        "a new token could not have been saved"
    );
    *hold(&world.store.locked) = false;
    assert!(session.models(&never()).is_ok());
}

#[test]
fn a_failed_save_is_retried_with_the_rotated_token() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    world.clock.advance(3600);
    *hold(&world.store.refuse_save) = true;
    for _ in 0..2 {
        let error = session.models(&never()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SecretStore);
    }
    assert_eq!(refreshes(&world), 1);
    *hold(&world.store.refuse_save) = false;
    session.models(&never()).unwrap();
    assert_eq!(refreshes(&world), 1);
    let live = world.api.server().refresh.keys().next().unwrap().clone();
    assert_eq!(world.store.record(&id)["session"]["refresh"], live);
}

#[test]
fn another_process_may_renew_first() {
    let world = World::new();
    let id = world.sign_in();
    let ours = world.session(&id);
    let theirs = world.restart().session(&sample(), &id).unwrap();
    world.clock.advance(3600);
    theirs.models(&never()).unwrap();
    // Our copy is now stale. It adopts the saved one instead of reusing it.
    ours.models(&never()).unwrap();
    assert_eq!(refreshes(&world), 1);
}

#[test]
fn a_removed_record_is_not_brought_back() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    hold(&world.store.items).clear();
    world.clock.advance(3600);
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SignInRequired);
    assert!(hold(&world.store.items).is_empty());
    assert_eq!(refreshes(&world), 0);
}

#[test]
fn a_refused_token_is_renewed_and_retried_once() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    world.reply(Reply::json(401, json!({"detail": "expired"})));
    assert_eq!(session.models(&never()).unwrap().len(), 2);
    assert_eq!(refreshes(&world), 1);
    let sent = world.api.requests("/v1/models");
    assert_ne!(sent[0].bearer(), sent[1].bearer());

    // Still refused after renewing: stop, and keep the credentials.
    for _ in 0..2 {
        world.reply(Reply::json(401, json!({"detail": "still no"})));
    }
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CredentialRejected);
    assert_eq!(error.recovery(), Recovery::SignIn);
    assert_eq!(error.http().unwrap().body, BodyShape::Detail);
    assert_eq!(world.api.requests("/v1/models").len(), 4);
    assert!(!world.store.record(&id)["session"].is_null());
}

#[test]
fn a_disconnected_app_asks_for_sign_in() {
    let world = World::new();
    let id = world.sign_in();
    // The user removed Spoke in ChatGPT settings.
    world.api.server().refresh.clear();
    world.reply(Reply::code(401, "subscription_sharing_invalid_user"));
    let error = world.session(&id).models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SignInRequired);
    assert_eq!(error.connection(), Some(&id));
}

#[test]
fn the_earliest_renewal_time_is_respected() {
    let world = World::new();
    world.api.server().change = Some(Arc::new(|body| {
        body["earliest_refresh_at"] = (NOW + 1800).into();
    }));
    let session = world.session(&world.sign_in());
    world.reply(Reply::json(401, json!({"detail": "no"})));
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CredentialRejected);
    assert_eq!(refreshes(&world), 0);
    world.clock.advance(1800);
    world.reply(Reply::json(401, json!({"detail": "no"})));
    assert!(session.models(&never()).is_ok());
    assert_eq!(refreshes(&world), 1);
}

#[test]
fn renewed_tokens_for_someone_else_are_dropped() {
    for swap_client in [true, false] {
        let world = World::new();
        let id = world.sign_in();
        world.clock.advance(3600);
        if swap_client {
            world.api.server().access_client = Some("oaiapp_workspace_two_BBBB".into());
        } else {
            world.api.server().subject = "user-two".into();
        }
        let error = world.session(&id).models(&never()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AccountMismatch);
        assert!(world.store.record(&id)["session"].is_null());
        assert!(world.api.requests("/v1/models").is_empty());
    }
}

#[test]
fn omitted_fields_keep_the_existing_grant() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    world.api.server().change = Some(Arc::new(|body| {
        for field in ["scope", "id_token", "refresh_token"] {
            body.as_object_mut().unwrap().remove(field);
        }
    }));
    world.clock.advance(3600);
    world.session(&id).models(&never()).unwrap();
    let after = world.store.record(&id);
    assert_eq!(after["session"]["scopes"], before["session"]["scopes"]);
    assert_eq!(after["session"]["refresh"], before["session"]["refresh"]);
    assert!(world.store.saves.load(Ordering::SeqCst) >= 2);
}

#[test]
fn a_narrowed_grant_stops_plan_use() {
    let world = World::new();
    let id = world.sign_in();
    let session = world.session(&id);
    world.clock.advance(3600);
    world.api.server().scope = "openid profile email offline_access".into();
    // The renewal itself succeeds; the next request sees the lost permission.
    let _ = session.models(&never());
    assert_eq!(session.info().status, ConnectionStatus::PlanAccessMissing);
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PlanAccessNotGranted);
}

#[test]
fn a_session_without_offline_access_lasts_one_token() {
    let world = World::new();
    world.api.server().change = Some(Arc::new(|body| {
        body.as_object_mut().unwrap().remove("refresh_token");
    }));
    let session = world.session(&world.sign_in());
    world.clock.advance(3599);
    assert!(session.models(&never()).is_ok());
    world.clock.advance(1);
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SignInRequired);
}
