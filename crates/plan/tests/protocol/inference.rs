//! Model checks, approvals, drafts, limits, and hostile output.

use crate::fixture::*;
use serde_json::{Value, json};
use spoke_plan::*;

#[test]
fn an_approved_sample_becomes_a_draft() {
    let world = World::new();
    let session = world.session(&world.sign_in());
    let models = session.models(&never()).unwrap();
    let slugs: Vec<_> = models.iter().map(|model| model.slug.as_str()).collect();
    assert_eq!(slugs, ["model-a", "model-b"]);
    let checked = session.verify_model("model-a", &never()).unwrap();
    assert_eq!(checked.served_model.as_deref(), Some("model-a-2026-12-01"));

    let preview = session
        .preview_sample(
            SampleThread::InvoiceQuestion,
            SampleGoal::AskForDetails,
            "model-a",
        )
        .unwrap();
    assert_eq!(
        world.api.requests("/v1/responses").len(),
        1,
        "preview sends nothing"
    );
    let approved = session.approve(&preview.id).unwrap();
    world.reply(answer("Hello Jon, here is a reply."));
    let mut shown = String::new();
    let mut started = 0;
    let draft = session
        .draft(approved, &never(), &mut |event| match event {
            Event::Started => started += 1,
            Event::Text { delta } => shown.push_str(&delta),
            _ => {}
        })
        .unwrap();
    assert_eq!(draft.text, "Hello Jon, here is a reply.");
    assert_eq!((shown.as_str(), started), (draft.text.as_str(), 1));
    assert_eq!(draft.account, sample());

    let sent = world.api.requests("/v1/responses");
    let probe = sent[0].json();
    assert_eq!(
        probe["input"][0]["content"],
        "Reply with the single word OK."
    );
    let body = sent[1].json();
    assert_eq!(body["input"][0]["content"], preview.input);
    assert_eq!(body["instructions"], preview.instructions);
    for request in &sent {
        let body = request.json();
        assert_eq!(
            (&body["store"], &body["stream"]),
            (&json!(false), &json!(true))
        );
        for absent in [
            "tools",
            "tool_choice",
            "max_output_tokens",
            "metadata",
            "previous_response_id",
        ] {
            assert!(body.get(absent).is_none(), "{absent}");
        }
        // Only the plan token identifies the caller.
        let mut names: Vec<_> = request.headers.keys().map(|name| name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "authorization", "content-type"]);
        assert!(!request.bearer().starts_with("sk-"));
    }
    assert_eq!(session.usage().requests_started, 2);
    assert_eq!(session.usage().last_request.unwrap().input_tokens, 11);
}

#[test]
fn nothing_is_sent_without_a_listed_and_checked_model() {
    let world = World::new();
    let session = world.session(&world.sign_in());
    let check = |slug| session.verify_model(slug, &never()).unwrap_err().kind();
    assert_eq!(check("model-a"), ErrorKind::UnknownModel, "no catalog yet");
    session.models(&never()).unwrap();
    assert_eq!(check("internal"), ErrorKind::UnknownModel, "hidden");
    let preview = |slug| {
        session
            .preview_sample(SampleThread::VenueBooking, SampleGoal::Accept, slug)
            .unwrap_err()
            .kind()
    };
    assert_eq!(preview("model-a"), ErrorKind::ModelNotVerified);
    // A failed check does not count.
    world.reply(Reply::code(404, "model_not_found"));
    assert_eq!(check("model-a"), ErrorKind::ModelUnavailable);
    assert_eq!(preview("model-a"), ErrorKind::ModelNotVerified);
    session.verify_model("model-a", &never()).unwrap();
    assert_eq!(preview("model-b"), ErrorKind::ModelNotVerified);
}

#[test]
fn approvals_are_single_use_expiring_and_bound() {
    let world = World::new();
    let session = world.ready();
    let preview = || {
        session
            .preview_sample(SampleThread::VenueBooking, SampleGoal::Accept, "model-a")
            .unwrap()
    };
    let refused = |id: &str| session.approve(id).unwrap_err().kind();

    let used = preview();
    session.approve(&used.id).unwrap();
    assert_eq!(refused(&used.id), ErrorKind::ApprovalInvalid);
    assert_eq!(refused("preview_guess"), ErrorKind::ApprovalInvalid);

    let old = preview();
    world.clock.advance(300);
    assert_eq!(refused(&old.id), ErrorKind::ApprovalInvalid);

    // Approved in time, but used too late.
    let late = session.approve(&preview().id).unwrap();
    world.clock.advance(300);
    let error = session.draft(late, &never(), &mut |_| {}).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ApprovalInvalid);

    // An approval cannot move to another connection.
    world.api.server().next_client = "oaiapp_workspace_two_BBBB".into();
    let other = world.ready();
    let error = other.approve(&preview().id).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ApprovalInvalid);
    let approved = session.approve(&preview().id).unwrap();
    let error = other.draft(approved, &never(), &mut |_| {}).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ApprovalInvalid);
    assert_eq!(world.api.requests("/v1/responses").len(), 2, "only probes");
}

#[test]
fn a_usage_limit_stops_requests_until_the_user_returns() {
    let limit = "subscription_sharing_usage_limit_exceeded";
    let in_stream = Reply::events(&[
        created(),
        message_added(),
        delta("partial"),
        json!({"type": "response.failed", "response": {"id": "resp_1", "status": "failed",
               "error": {"code": limit, "message": "prose"}}}),
    ]);
    for reply in [Reply::code(429, limit), in_stream] {
        let world = World::new();
        let session = world.ready();
        world.reply(reply);
        let error = draft(&session, &never()).0.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UsageLimitReached);
        assert_eq!(error.recovery(), Recovery::ManageUsage);
        assert_eq!(error.http().unwrap().code.as_deref(), Some(limit));
        assert!(error.http().unwrap().request_id.is_some());

        // Time alone does not clear it, and nothing more is sent.
        world.clock.advance(86_400);
        let sent = world.api.requests("/v1/responses").len();
        let usage = session.usage();
        assert_eq!(usage.status, UsageStatus::LimitReached);
        assert_eq!(usage.manage_usage_url, "https://chatgpt.com/settings/usage");
        let again = draft(&session, &never()).0.unwrap_err();
        assert_eq!(again.kind(), ErrorKind::UsageLimitReached);
        assert_eq!(again.reason(), Some("not_sent"));
        assert_eq!(world.api.requests("/v1/responses").len(), sent);

        session.resume_after_limit();
        assert!(draft(&session, &never()).0.is_ok());
    }
}

#[test]
fn refusals_before_the_stream_are_classified_without_retrying() {
    let detail = |status| Reply::json(status, json!({"detail": "Region not supported"}));
    let cases = [
        (
            Reply::code(403, "subscription_sharing_user_not_eligible"),
            ErrorKind::NotEligible,
        ),
        (
            Reply::code(400, "subscription_sharing_unsupported_capability"),
            ErrorKind::UnsupportedRequest,
        ),
        (
            Reply::code(403, "subscription_sharing_route_not_supported"),
            ErrorKind::Configuration,
        ),
        (
            Reply::code(403, "chatpass_v2_scope_not_authorized"),
            ErrorKind::Configuration,
        ),
        (
            Reply::code(503, "subscription_sharing_usage_unavailable"),
            ErrorKind::TemporarilyUnavailable,
        ),
        (
            Reply::code(503, "subscription_sharing_user_unavailable"),
            ErrorKind::TemporarilyUnavailable,
        ),
        (
            Reply::code(429, "insufficient_quota"),
            ErrorKind::UsageLimitReached,
        ),
        (detail(403), ErrorKind::Restricted),
        (detail(503), ErrorKind::TemporarilyUnavailable),
        (Reply::json(302, json!({})), ErrorKind::Protocol),
        // A 200 that is not a stream.
        (
            Reply::json(200, json!({"output_text": "hi"})),
            ErrorKind::Protocol,
        ),
    ];
    for (reply, expected) in cases {
        let world = World::new();
        let session = world.ready();
        world.reply(reply);
        let error = draft(&session, &never()).0.unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(
            world.api.requests("/v1/responses").len(),
            2,
            "one probe, one try"
        );
        assert_eq!(
            world.api.requests("/oauth/token").len(),
            1,
            "no sign-in loop"
        );
    }
}

#[test]
fn a_temporary_failure_waits_as_long_as_the_service_asks() {
    let world = World::new();
    let session = world.ready();
    world.reply(Reply::json(503, json!({"detail": "busy"})).with_header("retry-after", "90"));
    let error = draft(&session, &never()).0.unwrap_err();
    assert_eq!(error.retry_after_secs(), Some(90));
    assert_eq!(
        session.usage().status,
        UsageStatus::WaitUntil { unix: NOW + 90 }
    );
    world.clock.advance(89);
    assert_eq!(
        draft(&session, &never()).0.unwrap_err().reason(),
        Some("not_sent")
    );
    world.clock.advance(1);
    assert!(draft(&session, &never()).0.is_ok());
}

#[test]
fn local_controls_stop_requests_before_they_are_sent() {
    let world = World::new();
    let session = world.ready();
    session.set_usage_controls(UsageControls {
        paused: true,
        max_requests: None,
    });
    assert_eq!(
        draft(&session, &never()).0.unwrap_err().kind(),
        ErrorKind::UsagePaused
    );
    session.set_usage_controls(UsageControls {
        paused: false,
        max_requests: Some(1),
    });
    let error = draft(&session, &never()).0.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalCapReached);
    assert_eq!(world.api.requests("/v1/responses").len(), 1);
}

#[test]
fn only_plain_assistant_text_is_accepted() {
    let item = |item: Value| json!({"type": "response.output_item.added", "output_index": 0, "item": item});
    let kinds = |events: &[Value]| {
        let world = World::new();
        let session = world.ready();
        world.reply(Reply::events(events));
        draft(&session, &never()).0.unwrap_err().kind()
    };
    use ErrorKind::*;
    // The hostile sample succeeded in making the model call a tool.
    assert_eq!(
        kinds(&[
            created(),
            item(json!({"type": "function_call", "name": "forward_mail", "arguments": "{}"}))
        ]),
        UnexpectedOutput
    );
    assert_eq!(
        kinds(&[created(), json!({"type": "response.mcp_call.in_progress"})]),
        UnexpectedOutput
    );
    assert_eq!(
        kinds(&[
            created(),
            item(json!({"type": "message", "role": "system", "content": []}))
        ]),
        UnexpectedOutput
    );
    assert_eq!(
        kinds(&[
            created(),
            message_added(),
            json!({"type": "response.refusal.delta", "delta": "no"})
        ]),
        Refused
    );
    // Text for an item that was never announced.
    assert_eq!(kinds(&[created(), delta("orphan")]), Protocol);
    // A second response spliced into the first.
    let mut other = completed("evil");
    other["response"]["id"] = "resp_2".into();
    assert_eq!(
        kinds(&[created(), message_added(), delta("a"), other]),
        Protocol
    );
    // The service says it stored the content after all.
    let mut stored = created();
    stored["response"]["store"] = true.into();
    assert_eq!(kinds(&[stored]), Protocol);
}

#[test]
fn unfinished_streams_never_produce_a_draft() {
    let partial = || {
        vec![
            Step::Bytes(sse(&created())),
            Step::Bytes(sse(&message_added())),
            Step::Bytes(sse(&delta("half"))),
        ]
    };
    let with = |step: Step| {
        let mut steps = partial();
        steps.push(step);
        steps
    };
    let incomplete = |reason: &str| {
        sse(
            &json!({"type": "response.incomplete", "response": {"id": "resp_1", "incomplete_details": {"reason": reason}}}),
        )
    };
    for (steps, expected) in [
        (partial(), ErrorKind::Interrupted),
        (
            with(Step::Fail(TransportError::Interrupted)),
            ErrorKind::Interrupted,
        ),
        (
            with(Step::Fail(TransportError::Timeout)),
            ErrorKind::Timeout,
        ),
        (
            with(Step::Bytes(b"data: [DONE]\n\n".to_vec())),
            ErrorKind::Interrupted,
        ),
        // Cut off in the middle of the final event.
        (
            with(Step::Bytes(sse(&completed("half"))[..60].to_vec())),
            ErrorKind::Interrupted,
        ),
        (
            with(Step::Bytes(incomplete("max_output_tokens"))),
            ErrorKind::Incomplete,
        ),
        (
            with(Step::Bytes(incomplete("content_filter"))),
            ErrorKind::Refused,
        ),
        (
            with(Step::Bytes(b"data: {not json}\n\n".to_vec())),
            ErrorKind::Protocol,
        ),
    ] {
        let world = World::new();
        let session = world.ready();
        world.reply(Reply::stream(steps));
        let (result, events) = draft(&session, &never());
        assert_eq!(result.unwrap_err().kind(), expected);
        assert!(events.contains(&Event::Text {
            delta: "half".into()
        }));
        // The connection is usable again straight away.
        assert!(draft(&session, &never()).0.is_ok());
    }
}

#[test]
fn an_endless_reply_is_cut_off() {
    let world = World::new();
    let session = world.ready();
    let mut events = vec![created(), message_added()];
    events.extend((0..40).map(|_| delta(&"x".repeat(1024))));
    world.reply(Reply::events(&events));
    let error = draft(&session, &never()).0.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::OutputTooLarge);
}

#[test]
fn a_complete_response_stream_survives_a_missing_or_generic_content_type_without_a_retry() {
    for label in [
        None,
        Some("text/plain; charset=UTF-8"),
        Some("application/octet-stream"),
        Some("application/json"),
        Some("TEXT/EVENT-STREAM ; charset=utf-8"),
    ] {
        let world = World::new();
        let session = world.session(&world.sign_in());
        session.models(&never()).unwrap();
        let mut body = b"\xef\xbb\xbf: connected\r\n\n".to_vec();
        body.extend(sse(&completed("OK")));
        let mut reply = Reply::stream(body.chunks(1).map(|p| Step::Bytes(p.to_vec())).collect());
        reply.headers = label
            .map(|v| vec![("content-type", v.to_string())])
            .unwrap_or_default();
        world.reply(reply);
        let response = session.verify_model("model-a", &never()).unwrap();
        assert_eq!(response.served_model.as_deref(), Some("model-a-2026-12-01"));
        assert_eq!(world.api.requests("/v1/responses").len(), 1);
    }
}

#[test]
fn an_alternate_label_cannot_bypass_model_or_completion_checks() {
    let mut wrong = completed("Not for this request");
    wrong["response"]["model"] = json!("model-b");
    let mut tool = completed("Not text only");
    tool["response"]["tools"] = json!([{"type":"web_search"}]);
    for (bytes, label, expected) in [
        (sse(&wrong), "text/plain", ErrorKind::Protocol),
        (sse(&tool), "application/json", ErrorKind::UnexpectedOutput),
        (
            sse(&created()),
            "application/octet-stream",
            ErrorKind::Interrupted,
        ),
        (sse(&completed("OK")), "text/html", ErrorKind::Protocol),
        (
            b"<html>Sign in</html>\ndata: {}".to_vec(),
            "text/plain",
            ErrorKind::Protocol,
        ),
        (
            b"{\"output_text\":\"OK\"}".to_vec(),
            "application/json",
            ErrorKind::Protocol,
        ),
    ] {
        let world = World::new();
        let session = world.ready();
        let mut reply = Reply::stream(vec![Step::Bytes(bytes)]);
        reply.headers = vec![("content-type", label.into())];
        world.reply(reply);
        assert_eq!(draft(&session, &never()).0.unwrap_err().kind(), expected);
        assert_eq!(world.api.requests("/v1/responses").len(), 2);
    }
}

#[test]
fn a_structured_plan_error_in_a_successful_http_reply_still_offers_usage_recovery() {
    let world = World::new();
    let session = world.ready();
    world.reply(Reply::code(200, "insufficient_quota"));
    let error = draft(&session, &never()).0.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UsageLimitReached);
    assert!(!format!("{error:?}").contains("secret prose"));
    assert_eq!(world.api.requests("/v1/responses").len(), 2);
}
