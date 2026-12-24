use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};

/// Generous limits, so a busy machine cannot fail a test.
const ROOMY: Limits = Limits {
    headers: Duration::from_secs(30),
    idle: Duration::from_secs(30),
    total: Duration::from_secs(60),
    body_bytes: 1024,
};
const PARTIAL: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n";

/// The production client, except that it may reach this device over HTTP.
fn local() -> HttpTransport {
    HttpTransport {
        io: Io::start().unwrap(),
        client: HttpTransport::builder().no_proxy().build().unwrap(),
        allow_loopback: true,
    }
}

/// Answer one request with `script`. Returns the URL.
fn serve(script: impl FnOnce(&mut TcpStream, String) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/path", listener.local_addr().unwrap());
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        script(&mut stream, String::from_utf8(head).unwrap());
    });
    url
}

/// Wait until the client hangs up. It never sends anything after its request.
fn hung_up(stream: &mut TcpStream) -> bool {
    matches!(stream.read(&mut [0]), Ok(0) | Err(_))
}

fn get(url: &str, limits: Limits) -> Request {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret".parse().unwrap());
    Request {
        method: Method::GET,
        url: url.into(),
        headers,
        body: Zeroizing::new(Vec::new()),
        limits,
    }
}

/// Send, then read the whole body.
fn fetch(
    transport: &HttpTransport,
    request: Request,
    cancel: &CancelToken,
) -> std::result::Result<(u16, Vec<u8>), TransportError> {
    let mut response = transport.send(request, cancel)?;
    let mut all = Vec::new();
    while let Some(chunk) = response.body.chunk()? {
        all.extend(chunk);
    }
    Ok((response.status, all))
}

#[test]
fn only_openai_over_https_is_admitted() {
    let transport = HttpTransport::new().unwrap();
    for url in [
        "http://api.openai.com/v1/models",
        "https://api.openai.com.evil.example/v1/models",
        "https://evil.example/?https://api.openai.com",
        "https://api.openai.com@evil.example/",
        "https://user:pass@api.openai.com/v1/models",
        "https://api.openai.com:8443/v1/models",
        "https://127.0.0.1/",
        "file:///etc/passwd",
        "not a url",
    ] {
        let result = transport.send(get(url, ROOMY), &CancelToken::new());
        assert_eq!(result.err(), Some(TransportError::Rejected), "{url}");
    }
    for url in [
        crate::endpoints::MODELS,
        crate::endpoints::RESPONSES,
        "https://auth.openai.com/x",
    ] {
        assert!(transport.admits(url));
    }
}

#[test]
fn redirects_are_returned_and_never_followed() {
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let to = elsewhere.local_addr().unwrap();
    let transport = local();
    for status in [301, 302, 307, 308] {
        let url = serve(move |stream, head| {
            assert!(head.contains("authorization: Bearer secret"));
            assert!(!head.to_lowercase().contains("cookie"));
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Moved\r\nLocation: http://{to}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        });
        let answer = fetch(&transport, get(&url, ROOMY), &CancelToken::new());
        assert_eq!(answer, Ok((status, Vec::new())));
    }
    let visit = elsewhere.accept().unwrap_err();
    assert_eq!(visit.kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn every_limit_is_enforced() {
    let short = Duration::from_millis(150);
    let large = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
    for (limits, answer, expected) in [
        (
            Limits {
                headers: short,
                ..ROOMY
            },
            &b""[..],
            TransportError::Timeout,
        ),
        (
            Limits {
                idle: short,
                ..ROOMY
            },
            PARTIAL,
            TransportError::Timeout,
        ),
        (
            Limits {
                body_bytes: 4,
                ..ROOMY
            },
            large,
            TransportError::TooLarge,
        ),
    ] {
        let url = serve(move |stream, _| {
            stream.write_all(answer).unwrap();
            hung_up(stream);
        });
        let result = fetch(&local(), get(&url, limits), &CancelToken::new());
        assert_eq!(result, Err(expected));
    }
    // A steady trickle never goes idle, so only the total limit stops it.
    let url = serve(|stream, _| {
        stream.write_all(PARTIAL).unwrap();
        while stream.write_all(b"1\r\nx\r\n").is_ok() {
            thread::sleep(Duration::from_millis(10));
        }
    });
    let limits = Limits {
        total: Duration::from_millis(400),
        body_bytes: usize::MAX,
        ..ROOMY
    };
    let result = fetch(&local(), get(&url, limits), &CancelToken::new());
    assert_eq!(result, Err(TransportError::Timeout));
}

#[test]
fn broken_connections_are_told_apart() {
    // Closed in the middle of the body.
    let url = serve(|stream, _| stream.write_all(PARTIAL).unwrap());
    let result = fetch(&local(), get(&url, ROOMY), &CancelToken::new());
    assert_eq!(result, Err(TransportError::Interrupted));

    // Nothing is listening.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let request = get(&format!("http://{free}/"), ROOMY);
    let result = fetch(&local(), request, &CancelToken::new());
    assert_eq!(result, Err(TransportError::Connect));
}

#[test]
fn stopping_early_closes_the_connection() {
    // Kept alive throughout, so only the abort can close the socket.
    let transport = Arc::new(local());
    let wait = Duration::from_secs(20);

    // Cancelled while waiting for headers, then in the middle of the body.
    for answer in [&b""[..], PARTIAL] {
        let (ready, started) = mpsc::channel();
        let (closed, ended) = mpsc::channel();
        let url = serve(move |stream, _| {
            stream.write_all(answer).unwrap();
            ready.send(()).unwrap();
            closed.send(hung_up(stream)).unwrap();
        });
        let cancel = CancelToken::new();
        let worker = {
            let (transport, cancel) = (Arc::clone(&transport), cancel.clone());
            thread::spawn(move || fetch(&transport, get(&url, ROOMY), &cancel))
        };
        started.recv_timeout(wait).unwrap();
        cancel.cancel();
        assert_eq!(worker.join().unwrap(), Err(TransportError::Cancelled));
        assert!(ended.recv_timeout(wait).unwrap());
    }

    // The caller stops reading.
    let (closed, ended) = mpsc::channel();
    let url = serve(move |stream, _| {
        stream.write_all(PARTIAL).unwrap();
        closed.send(hung_up(stream)).unwrap();
    });
    drop(
        transport
            .send(get(&url, ROOMY), &CancelToken::new())
            .unwrap(),
    );
    assert!(ended.recv_timeout(wait).unwrap());
}

#[test]
fn requests_print_without_credentials() {
    let mut request = get("https://auth.openai.com/token?code=secret#secret", ROOMY);
    request.body = Zeroizing::new(b"secret".to_vec());
    let text = format!("{request:?}");
    assert_eq!(text, "Request(GET https://auth.openai.com/token)");
}

/// Public metadata only: no sign-in, no credential, and no model request.
#[test]
#[ignore = "uses the network"]
fn live_discovery_works_with_the_production_client() {
    use crate::oidc::{Caller, Provider};
    let transport = HttpTransport {
        client: HttpTransport::builder()
            .https_only(true)
            .user_agent("rust-client")
            .build()
            .unwrap(),
        allow_loopback: false,
        ..local()
    };
    let caller = Caller {
        transport: &transport,
        cancel: &CancelToken::new(),
    };
    assert_eq!(Provider::discover(caller, 0).map(|_| ()), Ok(()));
}
