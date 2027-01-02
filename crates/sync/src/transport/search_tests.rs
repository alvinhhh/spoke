use super::*;
use crate::{Client, body_unavailable};
use serde_json::json;
use spoke_model::{Account, Mutation};
use std::sync::Mutex;

struct Wire<F>(F);

impl<F: Fn(Request) -> Result<Response> + Send + Sync> Transport for Wire<F> {
    fn execute(&self, request: Request) -> Result<Response> {
        (self.0)(request)
    }
}

fn gmail(f: impl Fn(Request) -> Result<Response> + Send + Sync) -> Client<impl Transport> {
    Client {
        account: Account {
            id: "test".into(),
            provider: Provider::Gmail,
            email: "test@example.org".into(),
            name: String::new(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
        transport: Wire(f),
        gmail_total: None,
        folder_ids: Mutex::default(),
        retry: crate::ContentRetry::Strict,
        window: None,
    }
}

fn reply(body: Value) -> Result<Response> {
    Ok(Response {
        status: 200,
        retry_after: None,
        body: body.to_string().into_bytes(),
    })
}

#[test]
fn one_stall_skips_raw_for_this_page_only_and_still_checks_each_id() {
    let cancel = AtomicBool::new(false);
    let calls = Mutex::new(vec![]);
    let client = gmail(|req| {
        let id = req.url.path().rsplit('/').next().unwrap();
        let format = req.url.query_pairs().find(|(k, _)| k == "format");
        let format = format.as_ref().map_or("list", |(_, v)| v.as_ref());
        calls.lock().unwrap().push(format.to_owned());
        match format {
            "list" => reply(json!({"messages":[{"id":"a"},{"id":"b"}]})),
            "raw" => Err(Error::Offline),
            "metadata" => {
                assert!(req.content_deadline.is_none());
                reply(
                    json!({"id":id,"threadId":id,"historyId":"1","payload":{"headers":[{"name":"Subject","value":"Test"}]}}),
                )
            }
            _ => panic!("unexpected request"),
        }
    });
    for _ in 0..2 {
        let page = client.for_search(&cancel).search("test", None, 2).unwrap();
        assert_eq!(page.messages.len(), 2);
        assert_eq!(page.messages[0].id, "a");
        assert_eq!(page.messages[1].id, "b");
        assert!(page.messages.iter().all(body_unavailable));
        assert_eq!(
            *calls.lock().unwrap(),
            ["list", "raw", "metadata", "metadata"]
        );
        calls.lock().unwrap().clear();
    }
    assert_eq!(client.message("a"), Err(Error::Offline));
    assert_eq!(*calls.lock().unwrap(), ["raw"]);
}

#[test]
fn cancellation_stops_the_next_call_including_the_fallback() {
    let cancel = AtomicBool::new(false);
    let client = gmail(|req| {
        assert!(req.content_deadline.is_some());
        assert!(!cancel.swap(true, Ordering::AcqRel));
        Err(Error::Offline)
    });
    let search = client.for_search(&cancel);
    assert_eq!(search.message("a"), Err(Error::WindowClosed));
    assert_eq!(search.search("test", None, 2), Err(Error::WindowClosed));
}

#[test]
fn writes_are_blocked_and_provider_refusals_stop_before_metadata() {
    let cancel = AtomicBool::new(false);
    for (status, expected) in [
        (401, Error::Unauthorized),
        (403, Error::RateLimited { retry_after: 25 }),
        (429, Error::RateLimited { retry_after: 25 }),
        (503, Error::RateLimited { retry_after: 25 }),
    ] {
        let client = gmail(|req| {
            assert!(req.content_deadline.is_some());
            Ok(Response {
                status,
                retry_after: Some(25),
                body: br#"{"error":{"errors":[{"reason":"rateLimitExceeded"}]}}"#.to_vec(),
            })
        });
        let search = client.for_search(&cancel);
        assert_eq!(
            search.mutate("a", &Mutation::Archive),
            Err(Error::Unsupported)
        );
        assert_eq!(search.message("a"), Err(expected));
    }
}

#[test]
fn all_sources_share_one_deadline_and_expiry_allows_only_metadata() {
    let cancel = AtomicBool::new(false);
    let raw =
        || Request::endpoint(Provider::Graph, Method::GET, &["messages", "a", "$value"]).unwrap();
    let deadlines = Mutex::new(vec![]);
    let wire = Wire(|req: Request| {
        deadlines.lock().unwrap().push(req.content_deadline);
        reply(json!({}))
    });
    let mut search = SearchTransport::new(&wire, &cancel);
    search
        .execute(Request::endpoint(Provider::Graph, Method::GET, &["messages"]).unwrap())
        .unwrap();
    assert!(search.content_deadline.get().is_none());
    assert!(search.read_content(raw()).unwrap().is_some());
    let deadline = *search.content_deadline.get().unwrap();
    assert!(search.read_content(raw()).unwrap().is_some());
    *search.content_deadline.get_mut().unwrap() = Instant::now();
    assert_eq!(search.read_content(raw()), Ok(None));
    search
        .execute(Request::endpoint(Provider::Graph, Method::GET, &["messages", "a"]).unwrap())
        .unwrap();
    assert_eq!(
        *deadlines.lock().unwrap(),
        [None, Some(deadline), Some(deadline), None]
    );
}

#[test]
fn http_reserves_time_for_headers_without_changing_the_outer_deadline() {
    let mut http = Http::new(Provider::Graph, "synthetic".into()).unwrap();
    let request = || Request::endpoint(Provider::Graph, Method::GET, &["messages", "a"]).unwrap();
    let now = Instant::now();
    http.deadline = Some(now + Duration::from_secs(10));
    let cancel = AtomicBool::new(false);
    let search = SearchTransport::new(&http, &cancel);
    for (seconds, cap) in [(2, 2), (20, 5)] {
        let mut req = request();
        req.content_deadline = Some(search.body_deadline(now + Duration::from_secs(seconds), now));
        assert_eq!(req.content_deadline, Some(now + Duration::from_secs(cap)));
        let prepared = http.timed_request(req).unwrap();
        assert!(*prepared.timeout().unwrap() <= Duration::from_secs(cap));
    }
    let metadata = http.timed_request(request()).unwrap();
    assert!(*metadata.timeout().unwrap() > Duration::from_secs(5));
}
