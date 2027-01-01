use super::*;
use http_body_util::BodyExt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::thread;

fn with_server(test: impl FnOnce(SocketAddr) + Send + 'static) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let store = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
            let server = tokio::spawn(serve(listener, Arc::new(Mutex::new(store))));
            tokio::task::spawn_blocking(move || test(addr))
                .await
                .unwrap();
            server.abort();
        });
}

fn send(addr: SocketAddr, route: &str, headers: &str, expected: u16) -> (String, Vec<u8>) {
    let mut conn = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    write!(conn, "{route} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n").unwrap();
    let mut bytes = Vec::new();
    conn.read_to_end(&mut bytes).unwrap();
    let split = bytes
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .unwrap();
    let headers = String::from_utf8(bytes[..split].to_vec())
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        headers.starts_with(&format!("http/1.1 {expected} ")),
        "{headers}"
    );
    assert!(headers.contains("no-store"));
    assert!(!headers.contains("set-cookie") && !headers.contains("location:"));
    (headers, bytes[split + 4..].to_vec())
}

const PROXY: &str = "X-Forwarded-Proto: https\r\n";
fn auth(token: &str) -> String {
    format!("{PROXY}Authorization: Bearer {token}\r\n")
}

async fn event_response(
    store: Shared,
    token: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, String, Bytes) {
    let mut request = Request::builder()
        .uri("/v1/events")
        .header("x-forwarded-proto", "https")
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = handle(store, request.body(()).unwrap()).await;
    let status = response.status();
    let mime = response.headers()[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .to_owned();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, mime, body)
}

#[test]
fn each_response_shape_is_explicit_and_older_bytes_are_unchanged() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let raw = [0x7a; 32];
            let token = URL_SAFE_NO_PAD.encode(raw);
            let id = Sha256::digest(raw).into();
            let time = now().unwrap() - 10;
            let expires = time + store::TTL;
            let mut db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
            db.apply(Action::Register, id, time).unwrap();
            let store = Arc::new(Mutex::new(db));
            for loaded in [false, true] {
                let first = loaded.then_some(time + 2);
                let last = loaded.then_some(time + 5);
                if loaded {
                    let mut db = store.lock().await;
                    db.apply(Action::Load("phone"), id, time + 2).unwrap();
                    db.apply(Action::Load("proxy"), id, time + 5).unwrap();
                }
                let source = loaded.then_some("proxy");
                let legacy =
                    serde_json::json!({"firstLoadAt": first, "expiresAt": expires}).to_string();
                let v1 = serde_json::json!({
                    "firstLoadAt": first,
                    "lastLoadAt": last,
                    "expiresAt": expires,
                })
                .to_string();
                let v2 = serde_json::json!({
                    "firstLoadAt": first,
                    "lastLoadAt": last,
                    "lastLoadSource": source,
                    "expiresAt": expires,
                })
                .to_string();
                const JSON: &str = "application/json";
                const V1: &str = OPENS_MEDIA_TYPE;
                const V2: &str = OPENS_V2_MEDIA_TYPE;
                const TWO: (&str, &str) = ("spoke-opens-version", "2");
                let (v1_q0, v2_q0) = (format!("{V1};q=0"), format!("{V2};q=0"));
                let both = format!("{V1}, {V2}");
                let upper = V2.to_ascii_uppercase();
                type ResponseCase<'a> = (&'a [(&'a str, &'a str)], &'a str, &'a str);
                let cases: &[ResponseCase<'_>] = &[
                    (&[], JSON, &legacy),
                    (&[("accept", JSON)], JSON, &legacy),
                    (&[("accept", "*/*")], JSON, &legacy),
                    (&[("accept", &v1_q0)], JSON, &legacy),
                    (&[("accept", &v2_q0)], JSON, &legacy),
                    (&[("accept", &both)], JSON, &legacy),
                    (&[("accept", V1), ("accept", V2)], JSON, &legacy),
                    // The version header alone changes nothing.
                    (&[TWO], JSON, &legacy),
                    (&[("accept", JSON), TWO], JSON, &legacy),
                    (&[("accept", V1)], V1, &v1),
                    (&[("accept", V1), ("spoke-opens-version", "1")], V1, &v1),
                    (&[("accept", V1), ("spoke-opens-version", "2, 2")], V1, &v1),
                    (&[("accept", V1), TWO, TWO], V1, &v1),
                    (&[("accept", V1), TWO], V1, &v2),
                    (&[("accept", V2)], V2, &v2),
                    (&[("accept", &upper)], V2, &v2),
                    (&[("accept", V2), TWO], V2, &v2),
                ];
                for (headers, mime, body) in cases {
                    let reply = event_response(store.clone(), &token, headers).await;
                    assert_eq!(reply.0, StatusCode::OK, "{headers:?}");
                    assert_eq!(reply.1, *mime, "{headers:?}");
                    assert_eq!(reply.2, body.as_bytes(), "{headers:?}");
                }
            }
            store
                .lock()
                .await
                .apply(Action::Revoke, id, time + 6)
                .unwrap();
            for accept in ["*/*", OPENS_MEDIA_TYPE, OPENS_V2_MEDIA_TYPE] {
                let (status, _, body) =
                    event_response(store.clone(), &token, &[("accept", accept)]).await;
                assert_eq!(status, StatusCode::NOT_FOUND);
                assert!(body.is_empty());
            }
        });
}

#[test]
fn lifecycle_and_concurrent_pixels() {
    with_server(|addr| {
        let raw = [0xe9; 32];
        let token = URL_SAFE_NO_PAD.encode(raw);
        let id = URL_SAFE_NO_PAD.encode(Sha256::digest(raw));
        let sender = auth(&token);
        let opens = format!("{sender}Accept: {OPENS_MEDIA_TYPE}\r\n");
        let pixel = format!("GET /v1/p/{id}.gif");
        let gif = send(addr, &pixel, PROXY, 200);
        assert!(gif.0.contains("content-type: image/gif"));
        assert_eq!(gif.1, GIF);
        assert_eq!(send(addr, "GET /v1/p/invalid.gif", PROXY, 200), gif);
        let status = || -> serde_json::Value {
            let (headers, bytes) = send(addr, "GET /v1/events", &sender, 200);
            assert!(headers.contains("application/json"));
            serde_json::from_slice(&bytes).unwrap()
        };
        let before = now().unwrap();
        send(addr, "PUT /v1/events", &sender, 204);
        let head = send(addr, &format!("HEAD /v1/p/{id}.gif"), PROXY, 200);
        assert!(head.1.is_empty());
        assert!(head.0.contains(&format!("content-length: {}", GIF.len())));
        let initial = status();
        let expiry = initial["expiresAt"].as_i64().unwrap();
        assert!((before + store::TTL..=now().unwrap() + store::TTL).contains(&expiry));
        assert_eq!(
            initial,
            serde_json::json!({"firstLoadAt":null, "expiresAt":expiry})
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &send(addr, "GET /v1/events", &opens, 200).1
            )
            .unwrap(),
            serde_json::json!({"firstLoadAt":null, "lastLoadAt":null, "expiresAt":expiry})
        );
        send(addr, "GET /v1/events", &auth(&id), 404);
        send(addr, "DELETE /v1/events", &auth(&id), 204);
        assert_eq!(status(), initial);

        let start = std::sync::Barrier::new(8);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    assert_eq!(send(addr, &pixel, PROXY, 200), gif);
                });
            }
        });
        let loaded = status();
        assert!((before..=now().unwrap()).contains(&loaded["firstLoadAt"].as_i64().unwrap()));
        assert_eq!(loaded["expiresAt"], expiry);
        let (headers, body) = send(addr, "GET /v1/events", &opens, 200);
        assert!(headers.contains(&format!("content-type: {OPENS_MEDIA_TYPE}")));
        let latest = serde_json::from_slice::<serde_json::Value>(&body).unwrap();
        assert_eq!(latest["firstLoadAt"], loaded["firstLoadAt"]);
        assert_eq!(latest["expiresAt"], expiry);
        assert!(
            (loaded["firstLoadAt"].as_i64().unwrap()..=now().unwrap())
                .contains(&latest["lastLoadAt"].as_i64().unwrap())
        );
        send(addr, "PUT /v1/events", &sender, 204);
        assert_eq!(send(addr, &pixel, PROXY, 200), gif);
        assert_eq!(status(), loaded);
        for _ in 0..2 {
            send(addr, "DELETE /v1/events", &sender, 204);
        }
        assert_eq!(send(addr, &pixel, PROXY, 200), gif);
        send(addr, "GET /v1/events", &sender, 404);
        send(addr, "GET /v1/events", &opens, 404);
    });
}

#[test]
fn require_proxy_and_one_canonical_capability() {
    with_server(|addr| {
        let token = URL_SAFE_NO_PAD.encode([0; 32]);
        let route = "PUT /v1/events";
        send(addr, route, "", 403);
        send(
            addr,
            route,
            &format!("{}X-Forwarded-Proto: http\r\n", auth(&token)),
            403,
        );
        send(addr, route, PROXY, 401);
        for invalid in [
            "short".to_owned(),
            format!("{token}="),
            format!("{}B", &token[..42]),
        ] {
            send(addr, route, &auth(&invalid), 401);
        }
        send(
            addr,
            route,
            &format!("{}Authorization: Bearer {token}\r\n", auth(&token)),
            401,
        );
        send(addr, &format!("{route}?token={token}"), PROXY, 404);
        send(addr, "GET /v1/events", &auth(&token), 404);
    });
}

#[test]
fn only_a_valid_image_get_records_a_source_and_nothing_else_about_it() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let db = Store::init(rusqlite::Connection::open(file.path()).unwrap()).unwrap();
    let store = Arc::new(Mutex::new(db));
    const PHONE: &str = "Mozilla/5.0 (Linux; Android 15; FictionalModel) Mobile";
    const PROXIED: &str = "Mozilla/5.0 (iPhone; FictionalModel) GoogleImageProxy";
    // One event per case: loads in the same second keep the first source.
    let cases: &[(&str, &str, &[&str], Option<&str>)] = &[
        ("GET", "", &[PHONE], Some("phone")),
        ("GET", "", &[PROXIED], Some("proxy")),
        ("GET", "", &["Googlebot/2.1 (iPhone)"], Some("scanner")),
        ("GET", "", &[], Some("unknown")),
        ("GET", "", &[PHONE, PHONE], Some("unknown")),
        ("GET", "", &["Android Mobile \u{e9}"], Some("unknown")),
        ("HEAD", "", &[PHONE], None),
        ("GET", "?a=1", &[PHONE], None),
        ("POST", "", &[PHONE], None),
    ];
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for (i, (method, query, agents, source)) in cases.iter().enumerate() {
                let raw = [i as u8; 32];
                let token = URL_SAFE_NO_PAD.encode(raw);
                let digest: Id = Sha256::digest(raw).into();
                let id = URL_SAFE_NO_PAD.encode(digest);
                store
                    .lock()
                    .await
                    .apply(Action::Register, digest, now().unwrap())
                    .unwrap();
                let mut request = Request::builder()
                    .method(*method)
                    .uri(format!("/v1/p/{id}.gif{query}"))
                    .header("x-forwarded-proto", "https")
                    .header("x-forwarded-for", "192.0.2.7")
                    .header("cookie", "fictional=cookie")
                    .header("referer", "https://mail.example.com/fictional");
                for agent in *agents {
                    request = request.header("user-agent", agent.as_bytes());
                }
                let reply = handle(store.clone(), request.body(()).unwrap()).await;
                if *method != "POST" {
                    assert_eq!(reply.status(), StatusCode::OK);
                    assert_eq!(reply.headers()[header::CONTENT_TYPE], "image/gif");
                    let body = reply.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(body, GIF);
                }

                // The sender's own User-Agent never counts.
                let headers = [
                    ("accept", OPENS_V2_MEDIA_TYPE),
                    ("user-agent", "Mozilla/5.0 (Macintosh)"),
                ];
                let (status, _, body) = event_response(store.clone(), &token, &headers).await;
                assert_eq!(status, StatusCode::OK);
                let event = serde_json::from_slice::<serde_json::Value>(&body).unwrap();
                assert_eq!(event["lastLoadSource"], serde_json::json!(source), "{i}");
                assert_eq!(event["lastLoadAt"].is_null(), source.is_none(), "{i}");
                assert_eq!(event.as_object().unwrap().len(), 4);
            }
        });
    drop(store);
    let stored = std::fs::read(file.path()).unwrap();
    for private in [
        "Mozilla",
        "FictionalModel",
        "Googlebot",
        "192.0.2.7",
        "cookie",
        "example.com",
    ] {
        assert!(
            !stored
                .windows(private.len())
                .any(|part| part == private.as_bytes()),
            "{private}"
        );
    }
}
