//! Nothing printable or serialized may contain a credential.

use crate::fixture::*;
use serde_json::json;
use spoke_plan::*;
use std::sync::Arc;

#[test]
fn no_public_value_reveals_a_credential() {
    let world = World::new();
    let (pending, callback) = world.begin(SignIn::new(sample()));
    let mut printed = vec![
        format!("{pending:?}"),
        format!("{:?}", pending.authorization_url()),
    ];
    let done = world.finish(pending, &[callback]).unwrap();
    let id = done.connection.id.clone();
    let session = world.session(&id);
    let models = session.models(&never()).unwrap();
    let checked = session.verify_model("model-a", &never()).unwrap();
    let preview = session
        .preview_sample(SampleThread::HostileRequest, SampleGoal::Decline, "model-a")
        .unwrap();
    let (draft, events) = draft(&session, &never());
    let draft = draft.unwrap();
    printed.extend([
        format!("{done:?} {models:?} {checked:?} {preview:?} {draft:?} {events:?}"),
        json!([
            done,
            models,
            checked,
            preview,
            draft,
            events,
            session.usage()
        ])
        .to_string(),
    ]);

    // The service echoes every secret back inside its errors.
    let record = world.store.record(&id);
    let secrets: Vec<String> = ["access", "refresh", "id_token"]
        .iter()
        .map(|name| record["session"][name].as_str().unwrap().to_owned())
        .collect();
    for (at, status) in (0..).zip([400, 403, 429, 500]) {
        let echoed = &secrets[at % 3];
        let echo =
            json!({"error": {"code": echoed, "param": echoed, "message": secrets.join(" ")}});
        world.reply(Reply::json(status, echo).with_header("openai-request-id", echoed));
        let error = session.models(&never()).unwrap_err();
        printed.push(format!("{error} {error:?} {}", json!(error)));
    }
    world.clock.advance(3600);
    for body in [
        json!({"error": secrets[1]}),
        json!({"access_token": 7, "refresh_token": secrets[1]}),
    ] {
        world
            .api
            .server()
            .token
            .push_back(Reply::json(400, body.clone()));
        world.api.server().token.push_back(Reply::json(200, body));
        for _ in 0..2 {
            let error = session.models(&never()).unwrap_err();
            printed.push(format!("{error} {error:?} {}", json!(error)));
        }
    }

    for text in &printed {
        for secret in &secrets {
            assert!(!text.contains(secret.as_str()), "leaked in {text}");
        }
        assert!(!text.contains("code-1"), "authorization code leaked");
    }
    // Debug output also leaves out the person's address.
    assert!(!format!("{done:?}").contains("alex@"));
}

#[test]
fn errors_serialize_for_the_native_app() {
    let world = World::new();
    let session = world.ready();
    world.reply(
        Reply::code(429, "subscription_sharing_usage_limit_exceeded")
            .with_header("retry-after", "999999"),
    );
    let error = draft(&session, &never()).0.unwrap_err();
    assert_eq!(
        json!(error),
        json!({
            "kind": "usage_limit_reached",
            "recovery": "manage_usage",
            "message": "ChatGPT usage limit reached.",
            "reason": null,
            "connection": null,
            "http": {
                "status": 429,
                "code": "subscription_sharing_usage_limit_exceeded",
                "param": null,
                "request_id": "req_synthetic_1",
                "body": "error_object",
                "retry_after_secs": 3600
            }
        })
    );
}

#[test]
fn a_token_that_could_split_a_header_is_refused() {
    let world = World::new();
    world.api.server().change = Some(Arc::new(|body| {
        body["access_token"] = "abc\r\nX-Injected: 1".into();
    }));
    let error = world.try_sign_in(SignIn::new(sample())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Protocol);
    assert_eq!(error.reason(), Some("access_token"));
    assert!(hold(&world.store.items).is_empty());
}

#[test]
fn results_serialize_for_the_native_app() {
    let world = World::new();
    let done = world.try_sign_in(SignIn::new(sample())).unwrap();
    let id = done.connection.id.clone();
    let account = json!({"id": "sample-inbox", "kind": "sample"});
    let tokens = json!({"input_tokens": 11, "output_tokens": 3});
    assert_eq!(
        json!(done),
        json!({
            "connection": {
                "id": id, "account": account, "label": "alex@sample.example", "tag": "AAAA",
                "email": "alex@sample.example", "email_verified": true, "name": "Alex Rivera",
                "status": "ready"
            },
            "show_plan_welcome": true
        })
    );
    let session = world.session(&id);
    assert_eq!(
        json!(session.models(&never()).unwrap()[0]),
        json!({"slug": "model-a", "display_name": "Model A"})
    );
    assert_eq!(
        json!(session.verify_model("model-a", &never()).unwrap()),
        json!({"slug": "model-a", "served_model": "model-a-2026-12-01", "verified_at": NOW, "tokens": tokens})
    );
    assert_eq!(
        json!(session.usage()),
        json!({
            "status": {"state": "ready"},
            "controls": {"paused": false, "max_requests": 20},
            "requests_started": 1,
            "last_request": tokens,
            "manage_usage_url": "https://chatgpt.com/settings/usage"
        })
    );
    let (draft, events) = draft(&session, &never());
    assert_eq!(
        json!(events),
        json!([{"type": "started"}, {"type": "text", "delta": "O"}, {"type": "text", "delta": "K"}])
    );
    assert_eq!(
        json!(draft.unwrap()),
        json!({
            "connection": id, "account": account, "model": "model-a",
            "thread": "venue_booking", "text": "OK", "tokens": tokens
        })
    );
    assert_eq!(
        json!([
            UsageStatus::LimitReached,
            UsageStatus::WaitUntil { unix: 5 }
        ]),
        json!([{"state": "limit_reached"}, {"state": "wait_until", "unix": 5}])
    );
    assert_eq!(
        json!(real_mail_gate()),
        json!({"enabled": false, "pending": ["retention", "training", "mail_provider_terms"]})
    );
    assert_eq!(
        json!(world.client.sign_out(&sample(), &id, &never()).unwrap()),
        json!({"revocation": "confirmed"})
    );
}
