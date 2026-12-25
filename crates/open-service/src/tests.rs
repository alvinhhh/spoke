use super::*;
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

#[test]
fn lifecycle_and_concurrent_pixels() {
    with_server(|addr| {
        let raw = [0xe9; 32];
        let token = URL_SAFE_NO_PAD.encode(raw);
        let id = URL_SAFE_NO_PAD.encode(Sha256::digest(raw));
        let sender = auth(&token);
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
        send(addr, "PUT /v1/events", &sender, 204);
        assert_eq!(send(addr, &pixel, PROXY, 200), gif);
        assert_eq!(status(), loaded);
        for _ in 0..2 {
            send(addr, "DELETE /v1/events", &sender, 204);
        }
        assert_eq!(send(addr, &pixel, PROXY, 200), gif);
        send(addr, "GET /v1/events", &sender, 404);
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
