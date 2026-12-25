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
    for method in [Method::GET, Method::PUT, Method::DELETE] {
        let req = service.request(method.clone(), &token).unwrap();
        assert_eq!(req.method(), method);
        assert_eq!(
            req.url().as_str(),
            "https://images.example.org:8443/v1/events"
        );
        assert!(req.body().is_none());
        assert_eq!(req.headers().len(), 3);
        assert_eq!(req.headers()[ACCEPT], "application/json");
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
    for first_load_at in [None, Some(1799999999)] {
        let first = serde_json::to_string(&first_load_at).unwrap();
        let body = format!(r#"{{"firstLoadAt":{first},"expiresAt":1800000000}}"#);
        let load = Load {
            first_load_at,
            expires_at: 1800000000,
        };
        assert_eq!(
            interpret(Method::GET, StatusCode::OK, body.as_bytes()),
            Ok(Some(load))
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
