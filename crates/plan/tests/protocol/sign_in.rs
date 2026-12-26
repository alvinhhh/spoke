//! Registration, the loopback callback, and the code exchange.

use crate::fixture::*;
use spoke_plan::*;
use std::{io::Write, net::TcpStream, thread};

#[test]
fn first_sign_in_registers_verifies_and_stores() {
    let world = World::new();
    let done = world.try_sign_in(SignIn::new(sample())).unwrap();
    assert_eq!(done.connection.status, ConnectionStatus::Ready);
    assert_eq!(
        done.connection.email.as_deref(),
        Some("alex@sample.example")
    );
    assert_eq!(done.connection.tag, "AAAA");
    assert!(done.show_plan_welcome);

    // The code contained `&client_id=smuggled`. Form encoding kept it whole.
    let exchange = &world.api.requests("/oauth/token")[0].form();
    assert_eq!(exchange["client_id"], "oaiapp_workspace_one_AAAA");
    assert!(exchange["code"].ends_with("&client_id=smuggled"));

    let record = world.store.record(&done.connection.id);
    assert_eq!(record["client_id"], "oaiapp_workspace_one_AAAA");
    assert_eq!(record["identity"]["subject"], "user-one");
    assert_eq!(record["host_id"], HOST_ID);

    // It survives a restart without the network.
    let before = world.api.server().seen.len();
    let info = world
        .restart()
        .connection(&sample(), &done.connection.id)
        .unwrap();
    assert_eq!(info, done.connection);
    assert_eq!(world.api.server().seen.len(), before);
}

#[test]
fn returning_sign_in_reuses_the_registration() {
    let world = World::new();
    let id = world.sign_in();
    let (pending, callback) = world.begin(SignIn::again(sample(), id.clone()));
    let url = pending.authorization_url().expose().to_owned();
    assert!(url.contains("client_id=oaiapp_workspace_one_AAAA"));
    assert!(url.contains("id_token_hint="));
    assert!(url.contains("login_hint=alex%40sample.example"));
    assert!(!url.contains("prompt="));
    // The callback may leave out the client ID when signing in again.
    let done = world
        .finish(pending, &[with_param(&callback, "client_id", None)])
        .unwrap();
    assert_eq!(done.connection.id, id);
    assert!(!done.show_plan_welcome, "the welcome is shown once");

    // Signing out clears the hint but keeps the registration.
    world.client.sign_out(&sample(), &id, &never()).unwrap();
    let (pending, _) = world.begin(SignIn::again(sample(), id));
    let url = pending.authorization_url().expose();
    assert!(!url.contains("id_token_hint="));
    assert!(url.contains("client_id=oaiapp_workspace_one_AAAA"));
}

#[test]
fn forged_callbacks_are_ignored_until_the_real_one_arrives() {
    let world = World::new();
    let (pending, real) = world.begin(SignIn::new(sample()));
    let worker = thread::spawn(move || pending.finish(&never()));

    let host = format!("127.0.0.1:{}", real.port().unwrap());
    let query = real.query().unwrap();
    let markup = "\"><script>alert(1)</script>";
    let forged = [
        visit(&with_param(&real, "state", Some("guess"))),
        visit(&with_param(&real, "state", None)),
        // A decline without the state must not end the attempt.
        visit(&with_param(
            &with_param(&real, "state", Some(markup)),
            "error",
            Some("access_denied"),
        )),
        // Repeating `state` must not select the matching copy.
        raw(
            &real,
            &format!("GET /auth/callback?state=x&{query} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        ),
        // DNS rebinding and `localhost` arrive with another host name.
        raw(
            &real,
            &format!("GET /auth/callback?{query} HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
        ),
        raw(
            &real,
            &format!("GET /auth/callback?{query} HTTP/1.1\r\nHost: {host}\r\nHost: {host}\r\n\r\n"),
        ),
        raw(
            &real,
            &format!("GET /callback?{query} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        ),
        raw(
            &real,
            &format!(
                "POST /auth/callback?{query} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\n"
            ),
        ),
        raw(&real, "not http at all\r\n\r\n"),
    ];
    for reply in &forged {
        assert!(reply.starts_with("HTTP/1.1 4"), "{reply}");
        assert!(!reply.contains("script>"), "input was echoed");
        assert!(reply.contains("Content-Security-Policy: default-src 'none'"));
    }
    // An oversized request is dropped without an answer.
    let long = "x".repeat(70_000);
    raw(&real, &format!("GET /auth/callback?{long} HTTP/1.1\r\n"));
    assert!(world.api.requests("/oauth/token").is_empty());

    assert!(visit(&real).starts_with("HTTP/1.1 200"));
    assert!(worker.join().unwrap().is_ok());
    // The port closes, so the same callback cannot be replayed.
    assert!(TcpStream::connect(("127.0.0.1", real.port().unwrap())).is_err());
}

#[test]
fn idle_and_slow_connections_do_not_block_the_browser() {
    let world = World::new();
    let (pending, callback) = world.begin(SignIn::new(sample()));
    // Browsers open spare connections and may never use them.
    let idle: Vec<_> = (0..8)
        .map(|_| {
            let mut stream = TcpStream::connect(("127.0.0.1", callback.port().unwrap())).unwrap();
            stream.write_all(b"GET /auth/").unwrap();
            stream
        })
        .collect();
    let started = std::time::Instant::now();
    assert!(world.finish(pending, &[callback]).is_ok());
    assert!(started.elapsed() < PROMPT, "waited for idle visitors");
    drop(idle);
}

#[test]
fn untrustworthy_callbacks_stop_before_the_exchange() {
    type Edit = fn(&url::Url) -> url::Url;
    let cases: [(ErrorKind, Edit); 8] = [
        (ErrorKind::ConsentDeclined, |url| {
            with_param(
                &with_param(url, "code", None),
                "error",
                Some("access_denied"),
            )
        }),
        (ErrorKind::TemporarilyUnavailable, |url| {
            with_param(
                &with_param(url, "code", None),
                "error",
                Some("server_error"),
            )
        }),
        (ErrorKind::CallbackRejected, |url| {
            with_param(url, "error", Some("access_denied"))
        }),
        (ErrorKind::CallbackRejected, |url| {
            with_param(url, "iss", Some("https://auth.openai.com.evil.example"))
        }),
        (ErrorKind::CallbackRejected, |url| {
            url::Url::parse(&format!("{url}&code=second")).unwrap()
        }),
        (ErrorKind::CallbackRejected, |url| {
            with_param(url, "client_id", Some("oaiapp_x\r\nInjected: 1"))
        }),
        (ErrorKind::RegistrationIncomplete, |url| {
            with_param(url, "client_id", None)
        }),
        (ErrorKind::RegistrationIncomplete, |url| {
            with_param(url, "client_id", Some("dynamic_agent_client"))
        }),
    ];
    for (expected, edit) in cases {
        let world = World::new();
        let (pending, callback) = world.begin(SignIn::new(sample()));
        let error = world.finish(pending, &[edit(&callback)]).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert!(world.api.requests("/oauth/token").is_empty());
        assert!(hold(&world.store.items).is_empty());
    }
    // The right issuer is accepted.
    let world = World::new();
    let (pending, callback) = world.begin(SignIn::new(sample()));
    let callback = with_param(&callback, "iss", Some("https://auth.openai.com"));
    assert!(world.finish(pending, &[callback]).is_ok());
}

#[test]
fn a_late_callback_is_refused() {
    let world = World::new();
    let (pending, callback) = world.begin(SignIn::new(sample()));
    assert_eq!(pending.expires_at(), NOW + 900);
    // `finish` reads the clock, and then the laptop sleeps.
    let worker = world
        .clock
        .until_read(|| thread::spawn(move || pending.finish(&never())));
    world.clock.advance(901);
    visit(&callback);
    let error = worker.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SignInExpired);
    assert!(world.api.requests("/oauth/token").is_empty());
}

#[test]
fn a_refused_code_keeps_the_registration_for_the_retry() {
    let world = World::new();
    world.api.server().token.push_back(Reply::json(
        400,
        serde_json::json!({"error": "invalid_grant"}),
    ));
    let error = world.try_sign_in(SignIn::new(sample())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ExchangeRejected);
    assert_eq!(error.recovery(), Recovery::SignIn);
    assert!(hold(&world.store.items).is_empty(), "nothing verified yet");

    let id = error.connection().unwrap().clone();
    let done = world
        .try_sign_in(SignIn::again(sample(), id.clone()))
        .unwrap();
    assert_eq!(done.connection.id, id);
    let clients: Vec<_> = world
        .api
        .requests("/oauth/token")
        .iter()
        .map(|seen| seen.form()["client_id"].clone())
        .collect();
    assert_eq!(clients, ["oaiapp_workspace_one_AAAA"; 2]);
}

#[test]
fn discarding_only_an_unverified_registration_does_not_sign_out_a_valid_session() {
    let world = World::new();
    let first = world.sign_in();
    world.client.discard_unverified(&sample(), &first);
    assert!(world.session(&first).models(&never()).is_ok());
    world.api.server().token.push_back(Reply::json(
        400,
        serde_json::json!({"error": "invalid_grant"}),
    ));
    let failure = world.try_sign_in(SignIn::new(sample())).unwrap_err();
    let pending = failure.connection().unwrap().clone();
    let other = spoke_plan::LocalAccount::sample("other").unwrap();
    world.client.discard_unverified(&other, &pending);
    assert!(world.client.connection(&sample(), &pending).is_ok());
    world.client.discard_unverified(&sample(), &pending);
    assert_eq!(
        world
            .client
            .connection(&sample(), &pending)
            .unwrap_err()
            .kind(),
        ErrorKind::UnknownConnection
    );
    assert!(world.session(&first).models(&never()).is_ok());
}

#[test]
fn identity_without_plan_use_signs_in_but_cannot_run_models() {
    for scope in [
        "openid profile email offline_access",
        "resource.invoke openid",
    ] {
        let world = World::new();
        world.api.server().scope = scope.into();
        let done = world.try_sign_in(SignIn::new(sample())).unwrap();
        assert_eq!(done.connection.status, ConnectionStatus::PlanAccessMissing);
        assert!(!done.show_plan_welcome);
        let id = done.connection.id;
        let error = world.session(&id).models(&never()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PlanAccessNotGranted);
        assert_eq!(error.recovery(), Recovery::EnablePlanUsage);
        assert!(world.api.requests("/v1/models").is_empty());

        // Turning it on asks for consent and keeps the same registration.
        world.api.server().scope = PLAN_SCOPES.into();
        let (pending, callback) = world.begin(SignIn::enable_plan_use(sample(), id.clone()));
        let url = pending.authorization_url().expose().to_owned();
        assert!(url.contains("prompt=consent"));
        assert!(!url.contains("force_reconsent"));
        let done = world.finish(pending, &[callback]).unwrap();
        assert_eq!(done.connection.id, id);
        assert_eq!(done.connection.status, ConnectionStatus::Ready);
        assert!(done.show_plan_welcome);
    }
}

#[test]
fn a_missing_scope_field_is_not_a_grant() {
    let world = World::new();
    world.api.server().change = Some(std::sync::Arc::new(|body| {
        body.as_object_mut().unwrap().remove("scope");
    }));
    let done = world.try_sign_in(SignIn::new(sample())).unwrap();
    assert_eq!(done.connection.status, ConnectionStatus::PlanAccessMissing);
}

#[test]
fn discovery_cannot_move_credentials_to_another_host() {
    for (field, value) in [
        ("token_endpoint", "https://evil.example/token"),
        (
            "revocation_endpoint",
            "https://auth.openai.com.evil.example/x",
        ),
        ("jwks_uri", "https://api.openai.com/keys"),
        ("authorization_endpoint", "http://auth.openai.com/authorize"),
        ("issuer", "https://evil.example"),
    ] {
        let world = World::new();
        world.api.server().discovery = Some(std::sync::Arc::new(move |document| {
            document[field] = value.into()
        }));
        // The fake panics on any unexpected address, including a moved key set.
        let client = world.client.clone();
        let result = thread::spawn(move || {
            client
                .begin_sign_in(SignIn::new(sample()), &never())
                .map(|_| ())
        })
        .join();
        match result {
            Ok(result) => assert_eq!(result.unwrap_err().kind(), ErrorKind::Protocol, "{field}"),
            Err(_) => assert_eq!(field, "jwks_uri"),
        }
        assert!(world.api.requests("/token").is_empty());
    }
}

#[test]
fn a_failed_save_keeps_the_previous_session() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    *hold(&world.store.refuse_save) = true;
    let error = world
        .try_sign_in(SignIn::again(sample(), id.clone()))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::SecretStore);
    *hold(&world.store.refuse_save) = false;
    assert_eq!(world.store.record(&id), before);
    assert!(world.session(&id).models(&never()).is_ok());
}
