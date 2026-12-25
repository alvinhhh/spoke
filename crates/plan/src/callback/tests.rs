use super::*;

const STATE: &str = "expected-state";

#[test]
fn only_an_exact_request_is_accepted() {
    let guard = Guard {
        authority: "127.0.0.1:5000".into(),
        state: CsrfToken::new(STATE.into()),
    };
    let accepts = |method: &str, target: &str, headers: &str| {
        let head = format!("{method} {target} HTTP/1.1\r\n{headers}\r\n\r\n");
        guard.judge(head.as_bytes()).1.is_some()
    };
    let own = "Host: 127.0.0.1:5000";
    let good = format!("/auth/callback?code=c&state={STATE}");
    assert!(accepts("GET", &good, own));
    assert!(accepts("GET", &good, "Accept: */*\r\nhOsT: 127.0.0.1:5000"));

    for headers in [
        "Accept: */*",
        "Host: localhost:5000",
        "Host: 127.0.0.1",
        "Host: 127.0.0.1:5001",
        "Host: 127.0.0.1:5000.evil.example",
    ] {
        assert!(!accepts("GET", &good, headers), "{headers}");
    }
    for method in ["HEAD", "OPTIONS", "get"] {
        assert!(!accepts(method, &good, own), "{method}");
    }
    for target in [
        format!("http://127.0.0.1:5000{good}"),
        format!("/{good}"),
        format!("/auth/callback/?state={STATE}"),
        format!("/auth/%63allback?state={STATE}"),
        format!("/auth/callback?State={STATE}"),
        format!("/auth/callback?state={STATE}%20"),
        format!("/auth/callback?state={STATE}&state={STATE}"),
        "/auth/callback?state=".into(),
        "/auth/callback".into(),
    ] {
        assert!(!accepts("GET", &target, own), "{target}");
    }
}

#[test]
fn only_a_consistent_result_is_accepted() {
    let read = |query: &str, registered| {
        accept(&Returned::parse(query), registered)
            .map(|accepted| accepted.client_id)
            .map_err(|error| (error.kind(), error.reason()))
    };
    let known = Some("oaiapp_a");
    for (query, registered) in [
        ("code=c&client_id=oaiapp_a", None),
        ("code=c", known),
        ("code=c&client_id=oaiapp_a&scope=openid&new=1", known),
    ] {
        assert_eq!(read(query, registered), Ok("oaiapp_a".into()));
    }
    for name in ["code", "client_id", "iss", "error"] {
        let query = format!("code=c&client_id=oaiapp_a&{name}=x&{name}=x");
        let expected = (ErrorKind::CallbackRejected, Some("repeated_parameter"));
        assert_eq!(read(&query, known), Err(expected), "{name}");
    }
    let long = format!("code=c&client_id={}", "a".repeat(201));
    for (query, registered, kind, reason) in [
        (
            "client_id=oaiapp_a",
            None,
            ErrorKind::CallbackRejected,
            Some("code"),
        ),
        (
            "code=%20&client_id=oaiapp_a",
            None,
            ErrorKind::CallbackRejected,
            Some("code"),
        ),
        (
            "code=c&client_id=",
            None,
            ErrorKind::CallbackRejected,
            Some("client_id"),
        ),
        (
            long.as_str(),
            None,
            ErrorKind::CallbackRejected,
            Some("client_id"),
        ),
        (
            "error=invalid_scope",
            known,
            ErrorKind::CallbackRejected,
            Some("provider_error"),
        ),
        (
            "code=c&client_id=oaiapp_b",
            known,
            ErrorKind::AccountMismatch,
            Some("client_id"),
        ),
    ] {
        assert_eq!(read(query, registered), Err((kind, reason)), "{query}");
    }
}

#[test]
fn waiting_ends_at_the_limit_or_on_cancel() {
    let io = Io::start().unwrap();
    let wait = |limit, cancel: &CancelToken| {
        let state = CsrfToken::new(STATE.into());
        let result = Loopback::bind().unwrap().wait(&io, state, limit, cancel);
        result.map(|_| ()).unwrap_err().kind()
    };
    let cancel = CancelToken::new();
    assert_eq!(
        wait(Duration::from_millis(20), &cancel),
        ErrorKind::SignInExpired
    );
    cancel.cancel();
    assert_eq!(wait(Duration::from_secs(60), &cancel), ErrorKind::Cancelled);
}
