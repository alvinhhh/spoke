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
    accept: Option<&str>,
) -> (StatusCode, String, Bytes) {
    let mut request = Request::builder()
        .uri("/v1/events")
        .header("x-forwarded-proto", "https")
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT, accept);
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
fn last_load_requires_explicit_accept_and_preserves_legacy_bytes() {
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
                    db.apply(Action::Load, id, time + 2).unwrap();
                    db.apply(Action::Load, id, time + 5).unwrap();
                }
                let legacy =
                    serde_json::json!({"firstLoadAt": first, "expiresAt": expires}).to_string();
                for accept in [
                    None,
                    Some("application/json"),
                    Some("*/*"),
                    Some("application/vnd.spoke.opens+json;q=0"),
                ] {
                    let (status, mime, body) = event_response(store.clone(), &token, accept).await;
                    assert_eq!(status, StatusCode::OK);
                    assert_eq!(mime, "application/json");
                    assert_eq!(body.as_ref(), legacy.as_bytes());
                }
                let (status, mime, body) =
                    event_response(store.clone(), &token, Some(OPENS_MEDIA_TYPE)).await;
                assert_eq!(status, StatusCode::OK);
                assert_eq!(mime, OPENS_MEDIA_TYPE);
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                    serde_json::json!({
                        "firstLoadAt": first,
                        "lastLoadAt": last,
                        "expiresAt": expires,
                    })
                );
            }
            store
                .lock()
                .await
                .apply(Action::Revoke, id, time + 6)
                .unwrap();
            for accept in [None, Some(OPENS_MEDIA_TYPE)] {
                let (status, _, body) = event_response(store.clone(), &token, accept).await;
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
