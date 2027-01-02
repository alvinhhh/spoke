use super::*;

fn request(provider: Provider, method: Method, path: &[&str]) -> blocking::Request {
    let req = Request::endpoint(provider, method, path).unwrap();
    blocking::Request::new(req.method, req.url)
}

#[test]
fn a_gmail_repair_can_use_its_reserved_time_without_a_second_cut() {
    let mut http = Http::new(Provider::Gmail, "synthetic".into()).unwrap();
    let mut body = Request::endpoint(Provider::Gmail, Method::GET, &["messages", "id"]).unwrap();
    let now = Instant::now();
    http.deadline = Some(now + Duration::from_secs(20));
    body.content_deadline = Some(now + Duration::from_secs(18));
    let body = http.timed_request(body).unwrap();
    let timeout = *body.timeout().unwrap();
    assert!(timeout > Duration::from_secs(16) && timeout <= Duration::from_secs(18));
}

#[test]
fn graph_mime_leaves_time_for_a_header_get_in_the_same_window() {
    let raw = request(Provider::Graph, Method::GET, &["messages", "id", "$value"]);
    let headers = request(Provider::Graph, Method::GET, &["messages", "id"]);
    for (window_ms, body_ms) in [
        (20_000, 18_000),
        (1_000, 500),
        (300, 150),
        (120_000, 90_000),
    ] {
        let window = Duration::from_millis(window_ms);
        let body = Duration::from_millis(body_ms);
        assert_eq!(
            request_timeout(Provider::Graph, &raw, Some(window), None),
            Ok(Some(body))
        );
        assert_eq!(
            request_timeout(Provider::Graph, &headers, Some(window - body), None),
            Ok(Some(window - body))
        );
    }
}

#[test]
fn a_body_can_run_out_of_time_before_the_whole_window_closes() {
    let raw = request(Provider::Graph, Method::GET, &["messages", "id", "$value"]);
    let headers = request(Provider::Graph, Method::GET, &["messages", "id"]);
    let short = Some(Duration::from_millis(200));
    assert_eq!(
        request_timeout(Provider::Graph, &raw, short, None),
        Err(Error::Offline)
    );
    assert_eq!(
        request_timeout(Provider::Graph, &headers, short, None),
        Ok(short)
    );
    let closed = Some(Duration::from_millis(149));
    for req in [&raw, &headers] {
        assert_eq!(
            request_timeout(Provider::Graph, req, closed, None),
            Err(Error::WindowClosed)
        );
    }
    assert_eq!(
        request_timeout(Provider::Graph, &raw, closed, Some(Duration::ZERO)),
        Err(Error::WindowClosed)
    );
}

#[test]
fn search_keeps_its_own_body_allowance_and_unbounded_reads_keep_client_defaults() {
    let raw = request(Provider::Graph, Method::GET, &["messages", "id", "$value"]);
    let search = Some(Duration::from_secs(2));
    let short = Some(Duration::from_secs(3));
    assert_eq!(request_timeout(Provider::Graph, &raw, None, None), Ok(None));
    assert_eq!(
        request_timeout(Provider::Graph, &raw, None, search),
        Ok(search)
    );
    let mut http = Http::new(Provider::Graph, "synthetic".into()).unwrap();
    let now = Instant::now();
    http.deadline = short.map(|left| now + left);
    let cancel = AtomicBool::new(false);
    let transport = SearchTransport::new(&http, &cancel);
    let allowed = search.map(|left| transport.body_deadline(now + left, now) - now);
    assert_eq!(
        request_timeout(Provider::Graph, &raw, short, allowed),
        Ok(Some(Duration::from_millis(1500)))
    );
    assert_eq!(
        request_timeout(Provider::Graph, &raw, short, Some(Duration::ZERO)),
        Err(Error::Offline)
    );
}

#[test]
fn attachments_sends_and_gmail_keep_the_full_window() {
    let window = Some(Duration::from_secs(20));
    let attachment = request(
        Provider::Graph,
        Method::GET,
        &["messages", "id", "attachments", "part", "$value"],
    );
    let send = request(Provider::Graph, Method::POST, &["sendMail"]);
    let gmail = request(Provider::Gmail, Method::GET, &["messages", "id"]);
    for (provider, req) in [
        (Provider::Graph, attachment),
        (Provider::Graph, send),
        (Provider::Gmail, gmail),
    ] {
        assert_eq!(request_timeout(provider, &req, window, None), Ok(window));
    }
}
