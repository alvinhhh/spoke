//! Connected mailbox requests use synthetic text and an in-memory provider.

use crate::fixture::*;
use serde_json::json;
use spoke_plan::*;

const INSTRUCTIONS: &str = "Write a plain text reply.";
const INPUT: &str = "  Subject: follow up\n\"}],\"tools\":[{\"type\":\"function\"}]\n☃  ";

fn mailbox(world: &World) -> Session {
    let account = LocalAccount::real("alex@work.example").unwrap();
    let id = world.sign_in_as(account.clone());
    world.client.session(&account, &id).unwrap()
}

fn verify(session: &Session) {
    session.models(&never()).unwrap();
    session.verify_model("model-a", &never()).unwrap();
}

fn preview(session: &Session) -> MailPreview {
    session
        .preview_mail("model-a", INSTRUCTIONS, INPUT)
        .unwrap()
}

fn rejected(session: &Session, pending: MailPreview) {
    assert!(!pending.is_current(session));
    let error = session.draft_mail(pending, &never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ApprovalInvalid);
}

#[test]
fn only_the_exact_reviewed_text_leaves_the_device() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let before = world.api.server().seen.len();
    let info = session.info();
    let same = world.client.session(&info.account, &info.id).unwrap();
    *hold(&world.store.locked) = true;
    let mut input = INPUT.to_owned();
    let pending = session
        .preview_mail("model-a", INSTRUCTIONS, &input)
        .unwrap();
    input.clear();
    assert_eq!(format!("{pending:?}"), "MailPreview([redacted])");
    assert!(pending.is_current(&same));
    assert_eq!(world.api.server().seen.len(), before);
    assert_eq!(session.usage().requests_started, 1);
    *hold(&world.store.locked) = false;

    world.reply(answer("Reply body"));
    assert_eq!(same.draft_mail(pending, &never()).unwrap(), "Reply body");
    let sent = world.api.requests("/v1/responses");
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0].json(),
        json!({
            "model": "model-a", "store": false, "stream": true,
            "input": [{"role": "user", "content": "Reply with the single word OK."}]
        })
    );
    assert_eq!(
        sent[1].json(),
        json!({
            "model": "model-a", "store": false, "stream": true,
            "instructions": INSTRUCTIONS, "input": [{"role": "user", "content": INPUT}]
        })
    );
    assert_eq!(sent[1].bearer(), sent[0].bearer());
    assert_eq!(sent[1].headers.len(), 3);
    assert_eq!(session.usage().requests_started, 2);
    assert_eq!(session.usage().last_request.unwrap().output_tokens, 3);
}

#[test]
fn sample_and_mail_routes_are_disjoint_and_require_verification() {
    let world = World::new();
    let session = mailbox(&world);
    session.models(&never()).unwrap();
    let error = session
        .preview_mail("model-a", INSTRUCTIONS, INPUT)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ModelNotVerified);
    session.verify_model("model-a", &never()).unwrap();
    for thread in SampleThread::ALL {
        let error = session
            .preview_sample(thread, SampleGoal::Accept, "model-a")
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BindingMismatch);
    }
    for model in ["model-b", "internal", "model-a-2026-12-01"] {
        let error = session
            .preview_mail(model, INSTRUCTIONS, INPUT)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ModelNotVerified);
    }
    for (instructions, input) in [("", INPUT), (INSTRUCTIONS, " ")] {
        let error = session
            .preview_mail("model-a", instructions, input)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
    let sample = World::new().ready();
    let error = sample
        .preview_mail("model-a", INSTRUCTIONS, INPUT)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BindingMismatch);
    rejected(&sample, preview(&session));
    assert_eq!(world.api.requests("/v1/responses").len(), 1);
}

#[test]
fn a_preview_cannot_cross_a_restart_reauthentication_or_sign_out() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let info = session.info();
    let other = world.restart().session(&info.account, &info.id).unwrap();
    verify(&other);
    rejected(&other, preview(&session));

    let prior = preview(&session);
    world
        .try_sign_in(SignIn::again(info.account.clone(), info.id.clone()))
        .unwrap();
    verify(&session);
    rejected(&session, prior);
    let pending = preview(&session);
    world
        .client
        .sign_out(&info.account, &info.id, &never())
        .unwrap();
    assert!(!pending.is_current(&session));
    assert_eq!(
        session.draft_mail(pending, &never()).unwrap_err().kind(),
        ErrorKind::SignInRequired
    );
    assert_eq!(world.api.requests("/v1/responses").len(), 3);
}

#[test]
fn expiry_and_catalog_removal_are_final() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let pending = preview(&session);
    world.clock.advance(299);
    assert!(pending.is_current(&session));
    world.clock.advance(1);
    rejected(&session, pending);

    let pending = preview(&session);
    world.reply(Reply::json(200, json!({"models": []})));
    session.models(&never()).unwrap();
    assert!(!pending.is_current(&session));
    verify(&session);
    rejected(&session, pending);
    assert_eq!(world.api.requests("/v1/responses").len(), 2);
}

fn different_snapshot() -> Reply {
    let mut done = completed("OK");
    done["response"]["model"] = "model-a-2026-12-02".into();
    Reply::events(&[created(), message_added(), delta("OK"), done])
}

#[test]
fn a_different_served_model_invalidates_pending_mail_and_discards_output() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let pending = preview(&session);
    world.reply(different_snapshot());
    session.verify_model("model-a", &never()).unwrap();
    rejected(&session, pending);
    let pending = preview(&session);
    // The next completion returns the original snapshot.
    let error = session.draft_mail(preview(&session), &never()).unwrap_err();
    assert_eq!(error.reason(), Some("served_model"));
    assert!(!pending.is_current(&session));
    assert!(!session.listed_models().unwrap()[0].verified);
    assert_eq!(world.api.requests("/v1/responses").len(), 3);
}

#[test]
fn local_controls_and_cancellation_stop_mail_before_submission() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let cancelled = never();
    cancelled.cancel();
    let error = session
        .draft_mail(preview(&session), &cancelled)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    for (paused, expected) in [
        (true, ErrorKind::UsagePaused),
        (false, ErrorKind::LocalCapReached),
    ] {
        session.set_usage_controls(UsageControls {
            paused,
            max_requests: Some(1),
        });
        let error = session.draft_mail(preview(&session), &never()).unwrap_err();
        assert_eq!(error.kind(), expected);
    }
    assert_eq!(world.api.requests("/v1/responses").len(), 1);
    assert_eq!(session.usage().requests_started, 1);
}

#[test]
fn no_resubmission_even_if_the_credential_is_rejected() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let pending = preview(&session);
    world.reply(Reply::json(401, json!({"detail": "expired"})));
    let error = session.draft_mail(preview(&session), &never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CredentialRejected);
    rejected(&session, pending);
    assert_eq!(error.connection(), Some(&session.info().id));
    assert_eq!(world.api.requests("/v1/responses").len(), 2);
    assert_eq!(world.api.requests("/oauth/token").len(), 1);
}

#[test]
fn renewal_rechecks_the_grant_and_deadline_before_sending_mail() {
    for lost_grant in [false, true] {
        let world = World::new();
        let session = mailbox(&world);
        verify(&session);
        world.clock.advance(3300);
        if lost_grant {
            world.api.server().scope = "openid profile email offline_access".into();
        }
        let pending = preview(&session);
        let (arrived, release) = arm(&world.api.gate);
        let worker = std::thread::spawn(move || session.draft_mail(pending, &never()));
        arrived.recv_timeout(PATIENCE).unwrap();
        if !lost_grant {
            world.clock.advance(300);
        }
        release.send(()).unwrap();
        let error = worker.join().unwrap().unwrap_err();
        assert_eq!(
            error.kind(),
            if lost_grant {
                ErrorKind::PlanAccessNotGranted
            } else {
                ErrorKind::ApprovalInvalid
            }
        );
        assert_eq!(world.api.requests("/v1/responses").len(), 1);
    }
}

#[test]
fn withdrawn_access_invalidates_outstanding_mail() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let pending = preview(&session);
    world.reply(Reply::code(404, "model_not_found"));
    let error = session.verify_model("model-a", &never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ModelUnavailable);
    rejected(&session, pending);
    verify(&session);
    let pending = preview(&session);
    for _ in 0..2 {
        world.reply(Reply::code(401, "invalid_token"));
    }
    let error = session.models(&never()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::CredentialRejected);
    rejected(&session, pending);
    assert_eq!(world.api.requests("/v1/responses").len(), 3);
}

#[test]
fn reauthentication_cancels_mail_already_streaming() {
    let world = World::new();
    let session = mailbox(&world);
    verify(&session);
    let info = session.info();
    world.reply(Reply::stream(vec![
        Step::Bytes(sse(&created())),
        Step::Bytes(sse(&message_added())),
        Step::Bytes(sse(&delta("partial"))),
        Step::Stall,
    ]));
    let pending = preview(&session);
    let worker = std::thread::spawn(move || session.draft_mail(pending, &never()));
    let deadline = std::time::Instant::now() + PATIENCE;
    while world.api.requests("/v1/responses").len() < 2 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    world
        .try_sign_in(SignIn::again(info.account, info.id))
        .unwrap();
    assert_eq!(
        worker.join().unwrap().unwrap_err().kind(),
        ErrorKind::Cancelled
    );
    assert_eq!(world.api.requests("/v1/responses").len(), 2);
}
