use super::*;

#[test]
fn slow_history_leaves_a_listing_turn_after_two_body_and_header_timeouts() {
    let start = Instant::now();
    let wake = start + Duration::from_secs(20);
    for mode in [ContentRetry::Headers, ContentRetry::DeferPage] {
        let mut window = ReadWindow::new(Some(wake), mode, 2, start);
        let mut now = start;
        for _ in 0..2 {
            let (Some(raw), Some(headers)) = window.next(now) else {
                panic!("both reads must be bounded")
            };
            assert!(raw >= now + Duration::from_secs(2));
            assert!(headers >= raw + Duration::from_secs(1));
            now = headers;
        }
        assert!(wake - now >= Duration::from_secs(12));
    }
}

#[test]
fn foreground_listing_bounds_the_first_read_but_opening_the_message_is_unrestricted() {
    let mail = client(vec![Err(Error::Offline), Err(Error::Offline)]);
    let before = Instant::now();
    assert_eq!(
        mail.gmail_load(&mut Page::default(), vec!["m"], Some(ContentRetry::Strict)),
        Err(Error::Offline)
    );
    assert_eq!(mail.gmail_message("m").err(), Some(Error::Offline));
    let requests = mail.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        (before..=Instant::now()).contains(&(requests[0].content_deadline.unwrap() - IMPORT_BODY))
    );
    assert!(requests[1].content_deadline.is_none());
}

#[test]
fn a_prefetched_listing_body_still_has_time_to_drain_after_a_large_first_message() {
    // A streaming response's timeout starts at dispatch, even though the
    // consumer cannot read its bytes until the first message is complete.
    #[derive(Default)]
    struct LargePair(Mutex<Option<Instant>>);
    impl Transport for LargePair {
        fn concurrent_reads(&self) -> bool {
            true
        }

        fn prefetch_content(
            &self,
            request: Request,
        ) -> Result<impl FnOnce() -> Result<Option<Vec<u8>>> + Send> {
            let until = request.content_deadline.unwrap();
            Ok(move || {
                let first = self.0.lock().unwrap().unwrap();
                // Two nine-second transfers on the same slow link.
                let start = first - IMPORT_BODY;
                if until < start + Duration::from_secs(18) {
                    return Err(Error::Offline);
                }
                self.read_content(request)
            })
        }

        fn execute(&self, request: Request) -> Result<Response> {
            let id = request.url().path().rsplit('/').next().unwrap();
            if id == "first" {
                *self.0.lock().unwrap() = request.content_deadline;
            }
            let msg = json!({"id": id, "threadId":id, "historyId":"13",
                "labelIds":["INBOX"],"raw": URL_SAFE_NO_PAD.encode("Subject: Notes\r\n\r\nMeeting notes")});
            Ok(Response {
                status: 200,
                retry_after: None,
                body: serde_json::to_vec(&msg).unwrap(),
            })
        }
    }
    let mail = Client {
        account: client(vec![]).account,
        transport: LargePair::default(),
        gmail_total: None,
        folder_ids: Mutex::default(),
        retry: ContentRetry::Strict,
        window: None,
    };
    let mut page = Page::default();
    mail.gmail_load(
        &mut page,
        vec!["first", "second"],
        Some(ContentRetry::Strict),
    )
    .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(page.messages.iter().all(|m| m.body == "Meeting notes"));
}

#[test]
fn a_listing_fallback_verifies_the_message_once_and_reuses_a_relist_probe() {
    let meta = json!({"id":"m", "threadId":"t", "historyId":"14", "labelIds":["INBOX"],
        "payload":{"headers":[{"name":"Subject","value":"Large report"}]}});
    let mail = client(vec![Err(Error::TooLarge), Ok(meta.clone())]);
    let before = Instant::now();
    let mut page = Page::default();
    mail.gmail_load(&mut page, vec!["m"], Some(ContentRetry::Strict))
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    let message = &page.messages[0];
    assert_eq!(message.subject, "Large report");
    assert!(body_unavailable(message));
    assert_eq!(
        mail.imported_body("m", Ok(None), Some(Ok(meta)))
            .unwrap()
            .id,
        "m"
    );
    let requests = mail.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]
            .url()
            .query_pairs()
            .any(|(k, v)| k == "format" && v == "metadata")
    );
    assert!(
        (before..=Instant::now())
            .contains(&(requests[1].content_deadline.unwrap() - Duration::from_secs(4)))
    );
    drop(requests);

    for error in [
        Error::Unauthorized,
        Error::Offline,
        Error::RateLimited { retry_after: 30 },
    ] {
        let mail = client(vec![Err(Error::TooLarge), Err(error)]);
        let mut page = Page::default();
        assert_eq!(
            mail.gmail_load(&mut page, vec!["m"], Some(ContentRetry::Strict)),
            Err(error)
        );
        assert!(page.messages.is_empty() && page.deferred.is_empty());
    }
}

#[test]
fn slow_foreground_history_has_a_bound_per_read_even_without_a_wake() {
    let now = Instant::now();
    for mode in [
        ContentRetry::Headers,
        ContentRetry::DeferPage,
        ContentRetry::Arrivals,
    ] {
        let mut window = ReadWindow::new(None, mode, 2, now);
        let (Some(body), Some(headers)) = window.next(now) else {
            panic!("a stalled message should not take the full client timeout")
        };
        assert!(now < body && body < headers);
        assert!(headers - now <= Duration::from_secs(16));
    }
}

#[test]
fn arrival_timeouts_leave_a_reconnect_for_identity_even_on_a_full_page() {
    let start = Instant::now();
    let wake = start + Duration::from_secs(20);
    for count in [1, 2, 12, 16] {
        let mut window = ReadWindow::new(Some(wake), ContentRetry::DeferPage, count, start);
        let mut now = start;
        for _ in 0..count {
            let (Some(raw), Some(headers)) = window.next(now) else {
                panic!()
            };
            assert!(raw > now && headers > raw);
            if count <= 2 {
                assert!(headers - raw >= Duration::from_millis(1_100));
            }
            // Model a timeout of both requests without a wall-clock delay.
            now = headers;
        }
        assert!(wake - now >= Duration::from_secs(4));
    }
}

#[test]
fn arrival_history_drains_a_slow_record_across_wakes_before_advancing() {
    struct SlowRecord(Instant);
    impl Transport for SlowRecord {
        fn background_deadline(&self) -> Option<Instant> {
            Some(self.0)
        }

        fn execute(&self, req: Request) -> Result<Response> {
            let id = req.url().path().rsplit('/').next().unwrap();
            let body = if id == "history" {
                let added: Vec<_> = (0..16)
                    .map(|i| json!({"message":{"id":i.to_string()}}))
                    .collect();
                json!({"historyId":"11","history":[{"id":"11","messagesAdded":added}]})
            } else if req
                .url()
                .query_pairs()
                .any(|(k, v)| k == "format" && v == "raw")
            {
                assert!(req.content_deadline.is_some_and(|d| d < self.0));
                return Err(Error::Offline);
            } else {
                json!({"id":id,"threadId":id,"historyId":"11","labelIds":["INBOX"],
                    "payload":{"headers":[{"name":"Subject","value":"Schedule"}]}})
            };
            Ok(Response {
                status: 200,
                retry_after: None,
                body: serde_json::to_vec(&body).unwrap(),
            })
        }
    }
    let mut token = None;
    for turn in 0..8 {
        // The caller resets failures after every successful batch and may
        // create a fresh client on the next wake.
        let mut mail = Client {
            account: client(vec![]).account,
            transport: SlowRecord(Instant::now() + Duration::from_secs(20)),
            gmail_total: None,
            folder_ids: Mutex::default(),
            retry: ContentRetry::Strict,
            window: None,
        };
        mail.set_import_attempt(if turn == 0 { 4 } else { 0 });
        let (page, added) = mail.gmail_history("10", token.as_deref(), 16).unwrap();
        assert_eq!(page.messages.len(), 2);
        assert!(page.deferred.is_empty());
        assert_eq!(added.len(), 2);
        for (offset, m) in page.messages.iter().enumerate() {
            assert_eq!(m.id, (turn * 2 + offset).to_string());
            assert!(added.contains(&m.id) && body_unavailable(m));
        }
        assert_eq!(page.cursor.as_deref(), (turn == 7).then_some("11"));
        token = page.next;
        assert_eq!(token.is_some(), turn < 7);
    }
}

#[test]
fn arrival_recheck_after_import_rotates_an_interrupted_body_and_keeps_headers() {
    let mut mail = client(vec![
        Err(Error::Offline),
        Err(Error::WindowClosed),
        Err(Error::Offline),
        Ok(json!({"id":"m","threadId":"t","historyId":"11","payload":{"headers":[]}})),
        Err(Error::WindowClosed),
    ]);
    let end = Instant::now() + Duration::from_secs(20);
    mail.transport.wake = Some(end);
    assert_eq!(mail.recheck_message("m").err(), Some(Error::Offline));
    assert!(body_unavailable(&mail.recheck_message("m").unwrap()));
    assert_eq!(mail.recheck_message("m").err(), Some(Error::WindowClosed));
    let requests = mail.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    for [body, headers] in requests.as_chunks::<2>().0 {
        assert!(body.content_deadline.is_some_and(|d| d < end));
        assert_eq!(headers.content_deadline, Some(end));
    }
}

#[derive(Default)]
struct Mailbox {
    wake: Option<Instant>,
    requests: Mutex<Vec<Request>>,
    replies: Vec<Result<Value>>,
}

impl Transport for Mailbox {
    fn background_deadline(&self) -> Option<Instant> {
        self.wake
    }

    fn execute(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method(), Method::GET);
        assert_eq!(request.url().path(), "/gmail/v1/users/me/messages/m");
        let mut requests = self.requests.lock().unwrap();
        let reply = self.replies[requests.len()].clone();
        requests.push(request);
        Ok(Response {
            status: 200,
            retry_after: None,
            body: serde_json::to_vec(&reply?).unwrap(),
        })
    }
}

fn client(replies: Vec<Result<Value>>) -> Client<Mailbox> {
    Client {
        account: Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: "me@example.test".into(),
            name: "Test".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
        transport: Mailbox {
            replies,
            ..Default::default()
        },
        gmail_total: None,
        folder_ids: Mutex::default(),
        retry: ContentRetry::Strict,
        window: None,
    }
}

#[test]
fn arrival_body_timeout_leaves_room_for_headers_and_a_healthy_sibling() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct SlowBody {
        wake: Instant,
        paired: bool,
        timed_out: Mutex<Option<Instant>>,
        drained: AtomicBool,
    }

    impl Transport for SlowBody {
        fn background_deadline(&self) -> Option<Instant> {
            Some(self.wake)
        }

        fn concurrent_reads(&self) -> bool {
            self.paired
        }

        fn prefetch_content(
            &self,
            req: Request,
        ) -> Result<impl FnOnce() -> Result<Option<Vec<u8>>> + Send> {
            // The production transport hands back the response before
            // reading its bytes. Model the first transfer using its whole
            // allowance and check the second is still readable then.
            let deadline = req.content_deadline.unwrap();
            Ok(move || {
                let elapsed = self.timed_out.lock().unwrap().unwrap();
                assert!(deadline >= elapsed + Duration::from_secs(1));
                self.drained.store(true, Ordering::Release);
                self.read_content(req)
            })
        }

        fn execute(&self, request: Request) -> Result<Response> {
            let id = request.url().path().rsplit('/').next().unwrap();
            let mut item = json!({"id":id,"threadId":id,"historyId":"12","labelIds":["INBOX"]});
            if id == "history" {
                item = json!({"historyId":"12","history":[{"id":"12","messagesAdded":[
                    {"message":{"id":"slow"}}, {"message":{"id":"fast"}}
                ]}]});
            } else if request
                .url()
                .query_pairs()
                .any(|(key, value)| key == "format" && value == "raw")
            {
                // A raw read without a shorter deadline consumes the wake.
                assert!(request.content_deadline.is_some_and(|d| d < self.wake));
                if id == "slow" {
                    *self.timed_out.lock().unwrap() = request.content_deadline;
                    return Err(Error::Offline);
                }
                assert_eq!(id, "fast");
                item["raw"] =
                    json!(URL_SAFE_NO_PAD.encode("Subject: Updated schedule\r\n\r\nNext week"));
            } else {
                assert_eq!(id, "slow");
                assert!(!self.paired || self.drained.load(Ordering::Acquire));
                item["payload"] = json!({"headers":[{"name":"Subject","value":"Annual report"}]});
            }
            Ok(Response {
                status: 200,
                retry_after: None,
                body: serde_json::to_vec(&item).unwrap(),
            })
        }
    }
    for (paired, failures) in [(true, 0), (false, 0), (false, 2), (false, 4)] {
        let mut mail = Client {
            account: client(vec![]).account,
            transport: SlowBody {
                wake: Instant::now() + Duration::from_secs(20),
                paired,
                timed_out: Mutex::default(),
                drained: AtomicBool::new(false),
            },
            gmail_total: None,
            folder_ids: Mutex::default(),
            retry: ContentRetry::Strict,
            window: None,
        };
        mail.set_arrival_attempt(failures);
        let (page, added) = mail.gmail_history("10", None, 16).unwrap();
        assert_eq!(page.cursor.as_deref(), Some("12"));
        assert_eq!(added.len(), 2);
        assert!(page.deferred.is_empty());
        assert_eq!(page.messages.len(), 2);
        assert!(body_unavailable(&page.messages[0]));
        assert_eq!(page.messages[0].subject, "Annual report");
        assert_eq!(page.messages[1].subject, "Updated schedule");
        assert!(!body_unavailable(&page.messages[1]));
    }
}

#[test]
fn strict_import_counts_an_exhausted_wake_only_after_a_message_read() {
    struct Cutoff {
        paired: bool,
        open: usize,
        wake: Instant,
    }
    fn summary(id: &str) -> Value {
        json!({"id":id,"threadId":id,"historyId":"14","internalDate":"1700000000000","labelIds":["INBOX"],
            "payload":{"headers":[{"name":"Subject","value":"Schedule"}]}})
    }
    impl Transport for Cutoff {
        fn background_deadline(&self) -> Option<Instant> {
            Some(self.wake)
        }
        fn concurrent_reads(&self) -> bool {
            self.paired
        }
        fn execute(&self, req: Request) -> Result<Response> {
            let id = req.url().path().rsplit('/').next().unwrap();
            if id.parse::<usize>().unwrap() >= self.open {
                return Err(Error::WindowClosed);
            }
            if req
                .url()
                .query_pairs()
                .any(|(k, v)| k == "format" && v == "raw")
            {
                if self.paired && id != "2" {
                    // Even on a short wake the queued response has time to
                    // drain after the first, with time left for metadata.
                    let spare = if id == "0" { 4 } else { 2 };
                    assert_eq!(
                        req.content_deadline,
                        Some(self.wake - Duration::from_secs(spare))
                    );
                }
                // Same fallback as a body that used its entire allowance.
                return Err(Error::TooLarge);
            }
            Ok(Response {
                status: 200,
                retry_after: None,
                body: serde_json::to_vec(&summary(id)).unwrap(),
            })
        }
    }
    for paired in [false, true] {
        for open in 0..=2 {
            let mail = Client {
                account: client(vec![]).account,
                transport: Cutoff {
                    paired,
                    open,
                    wake: Instant::now() + Duration::from_secs(12),
                },
                gmail_total: None,
                folder_ids: Mutex::default(),
                retry: ContentRetry::Strict,
                window: None,
            };
            let ids = ["0", "1", "2"];
            let expected = if open == 0 {
                Error::WindowClosed
            } else {
                Error::Offline
            };
            let mut page = Page::default();
            assert_eq!(
                mail.gmail_load(&mut page, ids.to_vec(), Some(mail.retry)),
                Err(expected),
                "listing: paired={paired} open={open}"
            );
            assert_eq!(
                mail.gmail_relist(&mut Page::default(), &ids, &HashMap::new()),
                Err(expected),
                "relist: paired={paired} open={open}"
            );
            let cached = ids
                .into_iter()
                .map(|id| (id.to_string(), mail.gmail_revision(&summary(id)).unwrap()))
                .collect();
            assert_eq!(
                mail.gmail_relist(&mut Page::default(), &ids, &cached),
                Err(expected),
                "verified only: paired={paired} open={open}"
            );
        }
    }
    let mut mail = client(vec![Err(Error::TooLarge), Err(Error::WindowClosed)]);
    mail.transport.wake = Some(Instant::now() + Duration::from_secs(18));
    assert_eq!(
        mail.gmail_load(&mut Page::default(), vec!["m"], Some(mail.retry)),
        Err(Error::Offline)
    );
}

#[test]
fn arrival_counts_a_lost_header_window_only_after_sending_a_body_read() {
    for replies in [
        vec![Err(Error::WindowClosed)],
        vec![Err(Error::Offline), Err(Error::WindowClosed)],
    ] {
        let expected = if replies.len() == 1 {
            Error::WindowClosed
        } else {
            Error::Offline
        };
        let mut mail = client(replies);
        mail.set_arrival_attempt(0);
        mail.transport.wake = Some(Instant::now() + Duration::from_secs(20));
        let mut page = Page::default();
        assert_eq!(
            mail.gmail_load(&mut page, vec!["m"], Some(mail.retry)),
            Err(expected)
        );
        assert!(page.deferred.is_empty());
    }
}

#[test]
fn arrival_requires_gmail_and_three_seconds_before_any_get() {
    let mut mail = client(vec![]);
    assert!(mail.can_recheck_during_import());
    let now = Instant::now();
    mail.transport.wake = Some(now + Duration::from_secs(3));
    assert_eq!(
        mail.import_retry_deadline(now),
        Ok(now + Duration::from_secs(2))
    );
    mail.transport.wake = Some(now + Duration::from_millis(2999));
    assert!(!mail.can_recheck_during_import());
    assert!(matches!(
        mail.recheck_during_import("m"),
        Err(Error::WindowClosed)
    ));
    assert!(matches!(
        mail.recheck_headers_during_import("m"),
        Err(Error::WindowClosed)
    ));
    mail.transport.wake = None;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    assert!(!mail.for_search(&cancel).can_recheck_during_import());
    assert!(matches!(
        mail.for_search(&cancel).recheck_headers_during_import("m"),
        Err(Error::Unsupported)
    ));
    for provider in [Provider::Graph, Provider::Imap, Provider::Pop3] {
        mail.account.provider = provider;
        assert!(!mail.can_recheck_during_import());
        assert!(matches!(
            mail.recheck_during_import("m"),
            Err(Error::Unsupported)
        ));
        assert!(matches!(
            mail.recheck_headers_during_import("m"),
            Err(Error::Unsupported)
        ));
    }
    assert!(mail.transport.requests.lock().unwrap().is_empty());
}

#[test]
fn arrival_with_readable_raw_needs_only_one_get() {
    let raw = URL_SAFE_NO_PAD.encode(b"From: a@example.test\r\nSubject: Test\r\n\r\nHello");
    let mail = client(vec![Ok(json!({
        "id":"m", "threadId":"t", "historyId":"12", "raw":raw
    }))]);
    let message = mail.recheck_during_import("m").unwrap();
    assert!(!body_unavailable(&message));
    assert_eq!(message.account_id, "work");
    assert_eq!(message.id, "m");
    assert_eq!(mail.transport.requests.lock().unwrap().len(), 1);
}

#[test]
fn arrival_reserves_metadata_within_two_seconds_without_limiting_normal_rechecks() {
    let metadata = json!({
        "id":"m", "threadId":"t", "historyId":"12", "payload":{"headers":[]}
    });
    let mail = client(vec![
        Err(Error::Offline),
        Ok(metadata.clone()),
        Err(Error::Offline),
        Ok(metadata),
    ]);
    let start = Instant::now();
    let message = mail.recheck_during_import("m").unwrap();
    let end = Instant::now();
    assert!(body_unavailable(&message));
    assert_eq!(message.id, "m");
    assert!(body_unavailable(&mail.recheck_message("m").unwrap()));
    let requests = mail.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for (req, format) in requests.iter().zip(["raw", "metadata", "raw", "metadata"]) {
        assert!(
            req.url()
                .query_pairs()
                .any(|(k, v)| k == "format" && v == format)
        );
    }
    let raw = requests[0].content_deadline.unwrap();
    let headers = requests[1].content_deadline.unwrap();
    assert_eq!(headers - raw, Duration::from_millis(500));
    assert!((start..=end).contains(&(headers - Duration::from_secs(2))));
    assert!(requests[2..].iter().all(|r| r.content_deadline.is_none()));
}

#[test]
fn arrival_headers_use_two_seconds_for_one_metadata_get() {
    let mail = client(vec![Ok(json!({
        "id":"m", "threadId":"t", "historyId":"12", "labelIds":["INBOX", "UNREAD"],
        "payload":{"headers":[{"name":"From","value":"a@example.test"}]}
    }))]);
    let start = Instant::now();
    let message = mail.recheck_headers_during_import("m").unwrap();
    let end = Instant::now();
    assert!(body_unavailable(&message));
    assert_eq!(message.account_id, "work");
    assert_eq!(message.id, "m");
    assert_eq!(message.thread_id, "t");
    assert_eq!(message.revision, "12");
    assert_eq!(message.from, "a@example.test");
    assert_eq!(message.folder, "inbox");
    assert!(message.unread);

    let requests = mail.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert!(
        req.url()
            .query_pairs()
            .any(|(k, v)| k == "format" && v == "metadata")
    );
    let deadline = req.content_deadline.unwrap();
    assert!((start..=end).contains(&(deadline - Duration::from_secs(2))));
}

#[test]
fn arrival_headers_reject_invalid_metadata_and_propagate_errors() {
    let metadata = json!({
        "id":"m", "threadId":"t", "historyId":"12", "payload":{"headers":[]}
    });
    for (key, value) in [
        ("id", json!("other")),
        ("threadId", json!("")),
        ("historyId", Value::Null),
        ("payload", json!({"headers":false})),
        ("internalDate", json!("invalid")),
        ("labelIds", json!([1])),
    ] {
        let mut invalid = metadata.clone();
        invalid[key] = value;
        let mut mail = client(vec![Ok(invalid)]);
        mail.set_import_attempt(4);
        assert_eq!(
            mail.recheck_headers_during_import("m").err(),
            Some(Error::Protocol),
            "{key}"
        );
    }
    for error in [
        Error::Unauthorized,
        Error::Forbidden,
        Error::RateLimited { retry_after: 7 },
        Error::NotFound,
        Error::Offline,
    ] {
        let mut mail = client(vec![Err(error)]);
        mail.set_import_attempt(4);
        assert_eq!(mail.recheck_headers_during_import("m").err(), Some(error));
        assert_eq!(mail.transport.requests.lock().unwrap().len(), 1);
    }
}

#[test]
fn arrival_preserves_identity_and_backoff_errors() {
    let wrong = json!({"id":"other"});
    let mut mail = client(vec![Ok(wrong.clone()), Err(Error::Offline), Ok(wrong)]);
    mail.set_import_attempt(4);
    assert!(matches!(
        mail.recheck_during_import("m"),
        Err(Error::Protocol)
    ));
    assert!(matches!(
        mail.recheck_during_import("m"),
        Err(Error::Protocol)
    ));
    assert_eq!(mail.transport.requests.lock().unwrap().len(), 3);
    for error in [
        Error::Unauthorized,
        Error::NotFound,
        Error::RateLimited { retry_after: 7 },
    ] {
        let mail = client(vec![Err(error)]);
        assert_eq!(mail.recheck_during_import("m").err(), Some(error));
    }
}
