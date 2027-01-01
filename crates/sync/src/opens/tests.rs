use super::*;
use std::net::SocketAddr;

// Raw bytes 0x00 through 0x1f, then SHA-256 of those bytes, both base64url encoded.
const SECRET: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
const PUBLIC: &str = "Yw3NKWbEM2aRElRIu7JbT_QSpJxzLbLIq8G4WBvXEN0";

#[test]
fn secret_roundtrip_and_public_image_vector() {
    let service = Opens::new("HTTPS://Images.Example.ORG:443/").unwrap();
    assert_eq!(service.origin(), "https://images.example.org");
    let token = Capability::parse(SECRET).unwrap();
    assert_eq!(token.expose(), SECRET);
    assert_eq!(
        service.image_url(&token),
        format!("https://images.example.org/v1/p/{PUBLIC}.gif")
    );
    let fresh = Capability::new().unwrap();
    assert_eq!(fresh.expose().len(), 43);
    assert_ne!(fresh.expose(), Capability::new().unwrap().expose());
    let restored = Capability::parse(fresh.expose()).unwrap();
    assert_eq!(service.image_url(&restored), service.image_url(&fresh));
    for bad in [
        "",
        &SECRET[..42],
        &format!("{SECRET}="),
        &SECRET.replace('8', "9"),
        &SECRET.replace('8', "/"),
    ] {
        assert!(Capability::parse(bad).is_err());
    }
}

#[test]
fn only_bare_https_dns_origins() {
    for bad in [
        "http://images.example.org",
        "https://localhost",
        "https://images.localhost",
        "https://images.local",
        "https://images.home.arpa",
        "https://images.internal",
        "https://intranet",
        "https://127.1",
        "https://0x7f000001",
        "https://8.8.8.8",
        "https://[::ffff:127.0.0.1]",
        "https://images.example.org.",
        "https://images.example.org:0",
        "https://images.example.org:0443",
        "https://images.example.org:",
        "https://images.example.org//",
        "https://images.example.org/a/..",
        "https://images.example.org?",
        "https://images.example.org#",
        "https://images.example.org\n",
        "https://images.example.org\\",
        "https://@images.example.org",
        "https://user:secret@images.example.org",
        "https://%69mages.example.org",
        "https://-bad.example.org",
        "https://bad..example.org",
        "https://bad_label.example.org",
        &format!("https://{}.example.org", "a".repeat(64)),
    ] {
        assert!(Opens::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn mixed_dns_answers_cannot_fall_back_to_private_addresses() {
    fn addr(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 0)
    }
    let public = [addr("8.8.8.8"), addr("2606:4700:4700::1111")];
    assert_eq!(destination::checked(public.into_iter()).unwrap(), public);
    assert_eq!(
        destination::checked(std::iter::empty()),
        Err(Error::Offline)
    );
    for private in [
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "127.0.0.2",
        "169.254.169.254",
        "172.31.255.255",
        "192.0.0.1",
        "192.0.2.1",
        "192.168.0.1",
        "198.19.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:a00:1",
        "64:ff9b::a00:1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
        "2001::1",
        "2001:db8::1",
        "2002:7f00:1::",
        "3fff::1",
    ] {
        let answers = public.into_iter().chain([addr(private)]);
        assert_eq!(
            destination::checked(answers),
            Err(Error::Forbidden),
            "{private}"
        );
    }
}

#[test]
fn event_requests_have_only_one_sensitive_credential_and_no_body() {
    let service = Opens::new("https://images.example.org:8443/").unwrap();
    let token = Capability::parse(SECRET).unwrap();
    for (method, accept) in [
        (Method::GET, "application/vnd.spoke.opens+json"),
        (Method::PUT, "application/json"),
        (Method::DELETE, "application/json"),
    ] {
        let req = service.request(method.clone(), &token).unwrap();
        assert_eq!(req.method(), method);
        assert_eq!(
            req.url().as_str(),
            "https://images.example.org:8443/v1/events"
        );
        assert!(req.body().is_none());
        if method == Method::GET {
            assert_eq!(req.headers().len(), 4);
            assert_eq!(req.headers()["spoke-opens-version"], "2");
        } else {
            assert_eq!(req.headers().len(), 3);
            assert!(!req.headers().contains_key("spoke-opens-version"));
        }
        assert_eq!(req.headers()[ACCEPT], accept);
        assert_eq!(req.headers()[CACHE_CONTROL], "no-cache, no-store");
        assert!(req.headers()[AUTHORIZATION].is_sensitive());
        assert_eq!(req.headers()[AUTHORIZATION], format!("Bearer {SECRET}"));
        assert!(!format!("{req:?}").contains(SECRET));
    }
}

#[test]
fn exact_protocol_results_and_missing_status() {
    for method in [Method::PUT, Method::DELETE] {
        assert_eq!(
            interpret(method.clone(), StatusCode::NO_CONTENT, &[][..]),
            Ok(None)
        );
        assert_eq!(
            interpret(method, StatusCode::OK, &[][..]),
            Err(Error::Protocol)
        );
    }
    assert_eq!(
        interpret(Method::GET, StatusCode::NOT_FOUND, &[][..]),
        Ok(None)
    );
    assert_eq!(
        interpret(Method::GET, StatusCode::FOUND, &[][..]),
        Err(Error::Forbidden)
    );
    assert_eq!(
        interpret(Method::GET, StatusCode::SERVICE_UNAVAILABLE, &[][..]),
        Err(Error::Server)
    );
    for first_load_at in [None, Some(0), Some(1799999999)] {
        let first = serde_json::to_string(&first_load_at).unwrap();
        let body = format!(r#"{{"firstLoadAt":{first},"expiresAt":1800000000}}"#);
        let load = Load {
            first_load_at,
            last_load_at: first_load_at,
            last_load_source: None,
            expires_at: 1800000000,
        };
        assert_eq!(
            interpret(Method::GET, StatusCode::OK, body.as_bytes()),
            Ok(Some(load))
        );
    }
}

#[test]
fn modern_status_reports_first_and_last_loads() {
    for (first_load_at, last_load_at) in [
        (None, None),
        (Some(0), Some(0)),
        (Some(0), Some(99)),
        (Some(90), Some(90)),
        (Some(90), Some(99)),
    ] {
        let first = serde_json::to_string(&first_load_at).unwrap();
        let last = serde_json::to_string(&last_load_at).unwrap();
        let body = format!(r#"{{"firstLoadAt":{first},"lastLoadAt":{last},"expiresAt":100}}"#);
        assert_eq!(
            interpret(Method::GET, StatusCode::OK, body.as_bytes()),
            Ok(Some(Load {
                first_load_at,
                last_load_at,
                last_load_source: None,
                expires_at: 100,
            }))
        );
    }
}

#[test]
fn malformed_and_oversized_status_are_unavailable() {
    for bad in [
        r#"{"expiresAt":100}"#,
        r#"{"firstLoadAt":null}"#,
        r#"{"firstLoadAt":100,"expiresAt":100}"#,
        r#"{"firstLoadAt":-1,"expiresAt":100}"#,
        r#"{"firstLoadAt":"90","expiresAt":100}"#,
        r#"{"firstLoadAt":null,"expiresAt":100,"extra":true}"#,
        r#"{"firstLoadAt":null,"firstLoadAt":1,"expiresAt":100}"#,
        r#"{"firstLoadAt":null,"expiresAt":0}"#,
        r#"{"firstLoadAt":null,"expiresAt":-1}"#,
        r#"{"firstLoadAt":null,"expiresAt":100.5}"#,
        r#"{"firstLoadAt":null,"expiresAt":null}"#,
        r#"{"firstLoadAt":true,"expiresAt":100}"#,
        r#"{"firstLoadAt":90.5,"expiresAt":100}"#,
        r#"{"firstLoadAt":[],"expiresAt":100}"#,
        r#"{"firstLoadAt":{},"expiresAt":100}"#,
        r#"{"firstLoadAt":9223372036854775808,"expiresAt":100}"#,
    ] {
        assert_eq!(
            interpret(Method::GET, StatusCode::OK, bad.as_bytes()),
            Err(Error::Protocol)
        );
    }
    let mut body = std::io::Cursor::new(vec![b' '; MAX_STATUS as usize * 3]);
    assert_eq!(
        interpret(Method::GET, StatusCode::OK, &mut body),
        Err(Error::TooLarge)
    );
    assert_eq!(body.position(), MAX_STATUS + 1);
}

#[test]
fn latest_load_source_uses_only_the_coarse_protocol_categories() {
    use spoke_model::LoadSource::*;
    for (name, source) in [
        ("unknown", Unknown),
        ("phone", Phone),
        ("tablet", Tablet),
        ("computer", Computer),
        ("proxy", Proxy),
        ("scanner", Scanner),
        ("agent", Agent),
    ] {
        let body = format!(
            r#"{{"firstLoadAt":3,"lastLoadAt":5,"lastLoadSource":"{name}","expiresAt":100}}"#
        );
        let load = interpret(Method::GET, StatusCode::OK, body.as_bytes())
            .unwrap()
            .unwrap();
        assert_eq!(load.last_load_source, Some(source));
        assert_eq!((load.first_load_at, load.last_load_at), (Some(3), Some(5)));
    }
    let empty = br#"{"firstLoadAt":null,"lastLoadAt":null,"lastLoadSource":null,"expiresAt":100}"#;
    assert_eq!(
        interpret(Method::GET, StatusCode::OK, &empty[..])
            .unwrap()
            .unwrap()
            .last_load_source,
        None
    );
}

#[test]
fn modern_status_rejects_malformed_or_contradictory_loads() {
    for bad in [
        r#"{"firstLoadAt":null,"lastLoadAt":null,"lastLoadSource":"proxy","expiresAt":100}"#,
        r#"{"firstLoadAt":20,"lastLoadSource":"phone","expiresAt":100}"#,
        r#"{"firstLoadAt":20,"lastLoadAt":23,"lastLoadSource":"device fingerprint","expiresAt":100}"#,
        r#"{"firstLoadAt":20,"lastLoadAt":23,"lastLoadSource":"agent","lastLoadSource":"phone","expiresAt":100}"#,
        r#"{"lastLoadAt":90,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":null,"expiresAt":100}"#,
        r#"{"firstLoadAt":null,"lastLoadAt":90,"expiresAt":100}"#,
        r#"{"firstLoadAt":-1,"lastLoadAt":90,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":-1,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":89,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":100,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":101,"expiresAt":100}"#,
        r#"{"firstLoadAt":100,"lastLoadAt":100,"expiresAt":100}"#,
        r#"{"firstLoadAt":"90","lastLoadAt":90,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":"90","expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":true,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":90.5,"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":[],"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":{},"expiresAt":100}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":9223372036854775808,"expiresAt":100}"#,
        r#"{"firstLoadAt":null,"lastLoadAt":null,"expiresAt":100,"extra":true}"#,
        r#"{"firstLoadAt":90,"lastLoadAt":90,"lastLoadAt":91,"expiresAt":100}"#,
        r#"{"firstLoadAt":null,"lastLoadAt":null,"lastLoadAt":null,"expiresAt":100}"#,
        r#"{"firstLoadAt":null,"lastLoadAt":null,"expiresAt":0}"#,
        r#"{"firstLoadAt":null,"lastLoadAt":null,"expiresAt":-1}"#,
    ] {
        assert_eq!(
            interpret(Method::GET, StatusCode::OK, bad.as_bytes()),
            Err(Error::Protocol),
            "{bad}"
        );
    }
}

#[test]
fn status_errors_preserve_transport_and_http_failures() {
    struct Unreadable;

    impl Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::TimedOut))
        }
    }

    assert_eq!(
        interpret(Method::GET, StatusCode::OK, Unreadable),
        Err(Error::Offline)
    );
    for (status, expected) in [
        (StatusCode::UNAUTHORIZED, Error::Unauthorized),
        (StatusCode::FORBIDDEN, Error::Forbidden),
        (
            StatusCode::TOO_MANY_REQUESTS,
            Error::RateLimited { retry_after: 60 },
        ),
        (StatusCode::BAD_GATEWAY, Error::Server),
        (StatusCode::NO_CONTENT, Error::Protocol),
    ] {
        assert_eq!(interpret(Method::GET, status, Unreadable), Err(expected));
    }
    assert_eq!(
        interpret(Method::GET, StatusCode::NOT_FOUND, Unreadable),
        Ok(None)
    );
}
