use super::*;

const OLD: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=old";
const NEXT: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$skiptoken=continue";
const THIRD: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$skiptoken=third";
const NEW: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=new";
const SEARCH_NEXT: &str = "https://graph.microsoft.com/v1.0/me/messages?$skip=1";

struct Mailbox {
    entries: Value,
    more: bool,
    expected_delta_size: Option<u16>,
    lookup: Mutex<Option<Result<Value>>>,
    failure: Option<(&'static str, Result<u16>)>,
    requests: Mutex<Vec<Url>>,
}

impl Transport for Mailbox {
    fn execute(&self, req: Request) -> Result<Response> {
        assert_eq!(req.method(), Method::GET);
        assert!(req.prefer().unwrap().contains("IdType=\"ImmutableId\""));
        self.requests.lock().unwrap().push(req.url().clone());
        if let Some((path, status)) = self.failure
            && req.url().path() == path
        {
            return Ok(Response {
                status: status?,
                retry_after: None,
                body: vec![],
            });
        }
        let body = match req.url().path() {
            "/v1.0/me/mailFolders" if self.more => {
                let page = self.requests.lock().unwrap().len();
                assert!(page <= 3, "followed a repeated folder link");
                let next = format!(
                    "https://graph.microsoft.com/v1.0/me/mailFolders?$skiptoken={}",
                    page % 2
                );
                json!({"value":[], "@odata.nextLink":next})
                    .to_string()
                    .into_bytes()
            }
            "/v1.0/me/messages"
            | "/v1.0/me/mailFolders/inbox/messages"
            | "/v1.0/me/mailFolders/archive/messages" => {
                let mut page = json!({"value":self.entries});
                if self.more {
                    page["@odata.nextLink"] = json!(SEARCH_NEXT);
                }
                page.to_string().into_bytes()
            }
            "/v1.0/me/mailFolders/recoverableitemsdeletions" => {
                json!({"id":"Hidden"}).to_string().into_bytes()
            }
            "/v1.0/me/mailFolders/In/messages/delta" => {
                if let Some(size) = self.expected_delta_size {
                    assert!(
                        req.prefer()
                            .unwrap()
                            .ends_with(&format!("odata.maxpagesize={size}"))
                    );
                }
                assert!(
                    matches!(req.url().as_str(), OLD | NEXT | THIRD)
                        || req.url().query_pairs().any(|(key, _)| key == "$select")
                );
                if self.more {
                    let next = if req.url().as_str() == NEXT {
                        THIRD
                    } else {
                        NEXT
                    };
                    json!({"value":self.entries, "@odata.nextLink":next})
                } else {
                    json!({"value":self.entries, "@odata.deltaLink":NEW})
                }
                .to_string()
                .into_bytes()
            }
            "/v1.0/me/messages/m" => self
                .lookup
                .lock()
                .unwrap()
                .take()
                .expect("unexpected metadata request")?
                .to_string()
                .into_bytes(),
            "/v1.0/me/messages/m/$value" | "/v1.0/me/messages/n/$value" => {
                b"Subject: Receipt\r\n\r\nPaid".to_vec()
            }
            path if path.starts_with("/v1.0/me/messages/probe-") && !path.ends_with("/$value") => {
                let id = path.rsplit('/').next().unwrap();
                self.entries
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|entry| entry["id"] == id)
                    .expect("unlisted probe")
                    .to_string()
                    .into_bytes()
            }
            path if path.starts_with("/v1.0/me/messages/probe-") && path.ends_with("/$value") => {
                b"Subject: Arrival\r\n\r\nHello".to_vec()
            }
            other => panic!("unexpected path {other}"),
        };
        Ok(Response {
            status: 200,
            retry_after: None,
            body,
        })
    }
}

fn resume(entries: Value, lookup: Option<Result<Value>>) -> Result<Page> {
    read_page(entries, lookup, None, false)
}

fn read_page(
    entries: Value,
    lookup: Option<Result<Value>>,
    next: Option<&str>,
    more: bool,
) -> Result<Page> {
    let client = mailbox(entries, lookup, more);
    let result = client.changes("inbox", Some(OLD), next, 50);
    assert_eq!(
        client.transport.requests.lock().unwrap()[0].as_str(),
        next.unwrap_or(OLD)
    );
    assert!(client.transport.lookup.lock().unwrap().is_none());
    result
}

fn mailbox(entries: Value, lookup: Option<Result<Value>>, more: bool) -> Client<Mailbox> {
    Client {
        account: Account {
            id: "work".into(),
            provider: Provider::Graph,
            email: "me@example.test".into(),
            name: "Test".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
        transport: Mailbox {
            entries,
            more,
            expected_delta_size: None,
            lookup: Mutex::new(lookup),
            failure: None,
            requests: Mutex::default(),
        },
        gmail_total: None,
        folder_ids: Mutex::new(HashMap::from([
            ("inbox".into(), "In".into()),
            ("archive".into(), "Out".into()),
            ("trash".into(), "Trash".into()),
            ("sent".into(), "Sent".into()),
            ("drafts".into(), "Drafts".into()),
            ("spam".into(), "Spam".into()),
        ])),
        retry: crate::ContentRetry::Strict,
        window: None,
    }
}

#[test]
fn an_archive_page_uses_its_own_folder_even_when_inbox_lookups_fail() {
    let mut client = mailbox(json!([]), None, false);
    client.folder_ids.get_mut().unwrap().clear();
    client.cache_folder("archive", "Out").unwrap();
    client.transport.failure = Some(("/v1.0/me/mailFolders/inbox", Err(Error::Offline)));

    assert_eq!(client.visible_folder("Out").unwrap(), "archive");
    assert!(client.transport.requests.lock().unwrap().is_empty());
    // A different ID can mean a move. Never guess its current folder.
    assert_eq!(client.visible_folder("Elsewhere"), Err(Error::Offline));
}

fn item(folder: &str, revision: &str) -> Value {
    json!({
        "id":"m", "conversationId":"thread", "parentFolderId":folder,
        "isRead":true, "flag":null, "categories":[], "changeKey":revision, "bccRecipients":[]
    })
}

#[test]
fn a_saved_body_requires_a_complete_match_after_an_outlook_restart() {
    let mut row = item("In", "key");
    row["flag"] = json!({"flagStatus": "notFlagged"});
    row["receivedDateTime"] = json!("2025-05-01T12:00:00Z");
    row["categories"] = json!(["Yellow", "Blue"]);
    let known = CachedRevision {
        id: "m".into(),
        account_id: "work".into(),
        folder: "inbox".into(),
        revision: "key".into(),
        thread_id: "thread".into(),
        at: received_at(&row).unwrap(),
        unread: false,
        starred: false,
        labels: vec!["Blue".into(), "Yellow".into()],
    };
    let read = |fresh: Value, cached: &CachedRevision| {
        // The saved page always lists the old state. Only the second response is current.
        let client = mailbox(json!([row]), Some(Ok(fresh)), false);
        let page = client
            .graph_listing_continuation("inbox", NEXT, 12, &|_| {
                HashMap::from([("m".into(), cached.clone())])
            })
            .unwrap();
        assert!(client.transport.lookup.lock().unwrap().is_none());
        assert_eq!(page.cursor.as_deref(), Some(NEW));
        page
    };
    let same = read(row.clone(), &known);
    assert!(same.messages.is_empty());
    assert_eq!(same.revalidated, std::slice::from_ref(&known));
    assert!(
        serde_json::to_value(&same)
            .unwrap()
            .get("revalidated")
            .is_none()
    );

    for (field, value) in [
        ("conversationId", json!("another")),
        ("changeKey", json!("revised")),
        ("receivedDateTime", json!("2025-05-01T12:00:01Z")),
        ("isRead", json!(false)),
        ("categories", json!(["Blue"])),
        ("flag", json!({"flagStatus":"flagged"})),
        ("flag", json!({"flagStatus":"unknownFutureValue"})),
        (
            "bccRecipients",
            json!([{"emailAddress":{"address":"desk@example.test"}}]),
        ),
        ("parentFolderId", json!("Out")),
    ] {
        let mut current = row.clone();
        current[field] = value;
        let page = read(current, &known);
        assert_eq!(page.messages.len(), 1, "{field}");
        assert!(page.revalidated.is_empty(), "{field}");
    }
    for previous in [
        CachedRevision {
            id: "different".into(),
            ..known.clone()
        },
        CachedRevision {
            account_id: "personal".into(),
            ..known.clone()
        },
        CachedRevision {
            folder: "archive".into(),
            ..known.clone()
        },
    ] {
        assert_eq!(read(row.clone(), &previous).messages.len(), 1);
    }
}

fn search_item(id: &str, subject: &str) -> Value {
    let mut entry = item("In", "listed");
    entry["id"] = json!(id);
    entry["subject"] = json!(subject);
    entry
}

fn assert_collection_fields(url: &Url) {
    let (_, select) = url.query_pairs().find(|(key, _)| key == "$select").unwrap();
    let fields: HashSet<_> = select.split(',').collect();
    assert!(fields.contains("internetMessageHeaders"));
    for key in FIELDS.split(',').chain(ENVELOPE.split(',')) {
        assert!(fields.contains(key), "missing {key}");
    }
}

#[test]
fn search_and_filter_spend_the_body_window_in_first_listed_order() {
    for filtered in [false, true] {
        let mut first = search_item("m", "First");
        first["internetMessageHeaders"] = json!([{"name":"In-Reply-To","value":"<stale@test>"}]);
        let mut second = search_item("n", "Second");
        second["sender"] = json!({"emailAddress":{"address":"sender@example.test"}});
        second["internetMessageHeaders"] = json!([
            {"name":"Auto-Submitted","value":"auto-replied"},
            {"name":"in-reply-to","value":"<earlier@test> <parent@test>"},
            {"name":"REFERENCES","value":"<root@test>\r\n\t<parent@test>"}
        ]);
        let entries = json!([first, second, first, search_item("p", "Third")]);
        let mut client = mailbox(entries, None, false);
        client.transport.failure = Some(("/v1.0/me/messages/n/$value", Err(Error::Offline)));
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let search = client.for_search(&cancel);
        search.cache_folder("inbox", "In").unwrap();
        let (page, coverage) = if filtered {
            let filter = MessageFilter {
                folder: Some("inbox".into()),
                ..Default::default()
            };
            search.filtered(&filter, None, 50).unwrap()
        } else {
            search.search_with_coverage("receipt", None, 50).unwrap()
        };
        assert_eq!(coverage.unavailable, 2);
        let messages = &page.messages;
        assert_eq!(
            messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["m", "n", "p"]
        );
        assert_eq!(messages[0].subject, "Receipt");
        assert!(messages[0].in_reply_to.is_empty());
        assert_eq!(messages[1].subject, "Second");
        assert_eq!(messages[1].from, "sender@example.test");
        assert!(messages[1].auto_submitted);
        assert_eq!(messages[1].in_reply_to, "parent@test");
        assert_eq!(messages[1].references, ["root@test", "parent@test"]);
        assert_eq!(messages[2].subject, "Third");
        assert!(messages[2].in_reply_to.is_empty());
        assert!(messages[2].references.is_empty());
        assert!(!messages[2].auto_submitted);
        let requests = client.transport.requests.lock().unwrap();
        assert_collection_fields(&requests[0]);
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].path(), "/v1.0/me/messages/m/$value");
        assert_eq!(requests[2].path(), "/v1.0/me/messages/n/$value");
    }
}

#[test]
fn continuation_uses_only_the_current_envelope_and_state() {
    let mut current = item("Out", "fresh");
    current["subject"] = json!("Current");
    let mut client = mailbox(json!([search_item("m", "Old")]), Some(Ok(current)), false);
    client.transport.failure = Some(("/v1.0/me/messages/m/$value", Ok(413)));
    let token = json!([1, SEARCH_NEXT]).to_string();
    let page = client.search("receipt", Some(&token), 50).unwrap();
    let message = &page.messages[0];
    assert_eq!(message.folder, "archive");
    assert_eq!(message.revision, "fresh");
    assert_eq!(message.subject, "Current");
    assert_eq!(Coverage::of(&page).unavailable, 1);
    let requests = client.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].as_str(), SEARCH_NEXT);
    assert_collection_fields(&requests[1]);
}

#[test]
fn continuation_cannot_use_listed_headers_to_cover_invalid_metadata() {
    let token = json!([1, SEARCH_NEXT]).to_string();
    let mut missing_revision = search_item("m", "Current");
    missing_revision["changeKey"] = Value::Null;
    for current in [search_item("other", "Current"), missing_revision] {
        let mut client = mailbox(json!([search_item("m", "Old")]), Some(Ok(current)), false);
        client.transport.failure = Some(("/v1.0/me/messages/m/$value", Ok(413)));
        assert_eq!(
            client.search("receipt", Some(&token), 50),
            Err(Error::Protocol)
        );
    }
}

#[test]
fn raw_not_found_rechecks_identity_even_with_listed_headers() {
    let search = |lookup| {
        let mut client = mailbox(json!([search_item("m", "Old")]), Some(lookup), false);
        client.transport.failure = Some(("/v1.0/me/messages/m/$value", Ok(404)));
        client.skip_failing_content().search("receipt", None, 50)
    };
    assert_eq!(search(Err(Error::NotFound)).unwrap().removed, ["m"]);
    assert_eq!(search(Ok(json!({"id":"other"}))), Err(Error::Protocol));
    let page = search(Ok(json!({"id":"m","subject":"Still here"}))).unwrap();
    assert_eq!(page.messages[0].subject, "Still here");
}

#[test]
fn listed_headers_do_not_mask_auth_or_throttling() {
    for (status, expected) in [
        (401, Error::Unauthorized),
        (403, Error::Forbidden),
        (429, Error::RateLimited { retry_after: 60 }),
    ] {
        let lookup = (status == 403).then_some(Err(Error::Forbidden));
        let mut client = mailbox(json!([search_item("m", "Old")]), lookup, false);
        client.transport.failure = Some(("/v1.0/me/messages/m/$value", Ok(status)));
        assert_eq!(
            client.skip_failing_content().search("receipt", None, 50),
            Err(expected)
        );
    }
}

#[test]
fn state_only_search_and_delta_still_load_missing_headers() {
    for delta in [false, true] {
        let entry = if delta {
            search_item("m", "Ignored")
        } else {
            item("In", "listed")
        };
        let lookup = Ok(
            json!({"id":"m","subject":"Fetched","internetMessageHeaders":[
                {"name":"In-Reply-To","value":"<parent@test>"},
                {"name":"References","value":"<root@test> <parent@test>"},
                {"name":"Auto-Submitted","value":"no"}
            ]}),
        );
        let mut client = mailbox(json!([entry]), Some(lookup), false);
        client.transport.failure = Some(("/v1.0/me/messages/m/$value", Ok(413)));
        let page = if delta {
            client.changes("inbox", Some(OLD), None, 50).unwrap()
        } else {
            client.search("receipt", None, 50).unwrap()
        };
        let message = &page.messages[0];
        assert_eq!(message.subject, "Fetched");
        assert_eq!(message.in_reply_to, "parent@test");
        assert_eq!(message.references, ["root@test", "parent@test"]);
        assert!(!message.auto_submitted);
        let requests = client.transport.requests.lock().unwrap();
        assert!(requests.last().unwrap().query_pairs().any(|(key, fields)| {
            key == "$select"
                && fields
                    .split(',')
                    .any(|field| field == "internetMessageHeaders")
        }));
    }
}

#[test]
fn envelope_header_values_cannot_add_other_fields() {
    let message = Client::<Mailbox>::envelope(&json!({"internetMessageHeaders":[
        {"name":"In-Reply-To","value":null},
        {"name":"References","value":"<root@test>\r\nIn-Reply-To: forged@test\r\nAuto-Submitted: auto-replied"}
    ]}));
    assert_eq!(message.references, ["root@test"]);
    assert!(message.in_reply_to.is_empty());
    assert!(!message.auto_submitted);
}

#[test]
fn delta_still_loads_last_listed_ids_first_and_restores_page_order() {
    let client = mailbox(
        json!([search_item("m", "First"), search_item("n", "Second")]),
        None,
        false,
    );
    let page = client.changes("inbox", Some(OLD), None, 50).unwrap();
    let requests = client.transport.requests.lock().unwrap();
    assert_eq!(requests[1].path(), "/v1.0/me/messages/n/$value");
    assert_eq!(requests[2].path(), "/v1.0/me/messages/m/$value");
    assert_eq!(page.messages[0].id, "m");
    assert_eq!(page.messages[1].id, "n");
}

#[test]
fn inbox_head_skips_cached_bodies_and_metadata_and_discards_links() {
    for more in [false, true] {
        let entries = json!([
            search_item("n", "New"),
            item("In", "cached"),
            {"id":"moved", "@removed":{}}
        ]);
        let client = mailbox(entries, None, more);
        let page = client
            .graph_inbox_head(&["m".into(), "moved".into()], 10)
            .unwrap();
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.messages[0].id, "n");
        assert!(page.removed.is_empty());
        assert!(page.next.is_none() && page.cursor.is_none());
        let requests = client.transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].path(), "/v1.0/me/mailFolders/In/messages/delta");
        assert!(
            requests[0]
                .query_pairs()
                .any(|(key, value)| key == "$orderby" && value == "receivedDateTime desc")
        );
        assert_eq!(requests[1].path(), "/v1.0/me/messages/n/$value");
    }
}

#[test]
fn inbox_head_drains_twenty_arrivals_in_two_probes() {
    let mut known: Vec<_> = (1..=32).rev().map(|i| format!("probe-{i}")).collect();
    let mut rows: Vec<_> = (22..=52)
        .rev()
        .map(|i| search_item(&format!("probe-{i}"), "Arrival"))
        .collect();
    rows.insert(1, rows[0].clone());
    let mut client = mailbox(Value::Array(rows), None, true);
    client.transport.expected_delta_size = Some(32);

    for range in [41..=52, 33..=40] {
        let page = client.graph_inbox_head(&known, 12).unwrap();
        assert!(page.next.is_none() && page.cursor.is_none());
        assert!(page.removed.is_empty());
        let expected: Vec<_> = range.map(|i| format!("probe-{i}")).collect();
        let ids: Vec<_> = page.messages.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids, expected);

        let mut requests = client.transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 1 + expected.len());
        assert_eq!(requests[0].path(), "/v1.0/me/mailFolders/In/messages/delta");
        for (request, id) in requests[1..].iter().zip(expected.iter().rev()) {
            assert_eq!(request.path(), format!("/v1.0/me/messages/{id}/$value"));
        }
        requests.clear();
        known = ids.into_iter().rev().chain(known).take(32).collect();
    }
}

#[test]
fn inbox_head_never_reads_past_a_full_cached_window() {
    let known: Vec<_> = (1..=32).rev().map(|i| format!("probe-{i}")).collect();
    let mut rows: Vec<_> = known.iter().map(|id| search_item(id, "Cached")).collect();
    // A server may return more than the preferred number of rows.
    rows.push(search_item("probe-0", "Older"));
    let mut client = mailbox(Value::Array(rows), None, false);
    client.transport.expected_delta_size = Some(32);
    for _ in 0..2 {
        let page = client.graph_inbox_head(&known, 12).unwrap();
        assert_eq!(page, Page::default());
    }
    let requests = client.transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|req| req.path() == "/v1.0/me/mailFolders/In/messages/delta")
    );
}

fn timed_row(id: &str, at: &str) -> Value {
    let mut entry = search_item(id, "Inbox");
    entry["receivedDateTime"] = json!(at);
    entry
}

#[test]
fn a_tie_beyond_the_requested_window_is_read_without_repeating_the_burst() {
    let at = "2025-05-01T12:00:00Z";
    let mut rows: Vec<_> = (0..31)
        .map(|i| timed_row(&format!("probe-{i}"), "2025-05-01T12:01:00Z"))
        .collect();
    rows.push(timed_row("probe-seen", at));
    rows.push(timed_row("probe-tie", at));
    rows.push(timed_row("probe-history", "2025-05-01T11:59:00Z"));
    let listing = mailbox(Value::Array(rows), None, true);
    let known = ["probe-seen".into()];
    let mut scan = None;
    let mut seen = HashSet::new();
    for count in [12, 12, 8] {
        let (page, saved) = listing
            .graph_inbox_batch(&known, Some(1), scan.as_ref(), 12)
            .unwrap();
        assert_eq!(page.messages.len(), count);
        for message in page.messages {
            assert!(seen.insert(message.id));
        }
        scan = Some(saved);
    }
    assert!(seen.contains("probe-tie"));
    assert!(!seen.contains("probe-history"));
    let completed = scan.unwrap();
    assert!(!completed.pending());
    let (known, cutoff) = completed.boundary();
    assert_eq!(known.len(), 32);
    let (page, saved) = listing.graph_inbox_batch(&known, cutoff, None, 12).unwrap();
    assert!(page.messages.is_empty());
    assert!(!saved.pending());
}

#[test]
fn a_short_or_duplicated_page_ends_on_the_real_tie_and_keeps_the_old_cutoff() {
    let at = "2025-05-01T12:00:00Z";
    let known = ["probe-seen".into()];
    for (count, duplicate) in [(2, false), (30, true)] {
        let mut rows: Vec<_> = (0..count)
            .map(|i| timed_row(&format!("probe-{i}"), "2025-05-01T12:01:00Z"))
            .collect();
        rows.push(timed_row("probe-seen", at));
        if duplicate {
            rows.push(timed_row("probe-seen", at));
        }
        let first = mailbox(Value::Array(rows), None, true);
        let (page, saved) = first.graph_inbox_batch(&known, Some(1), None, 32).unwrap();
        assert_eq!(page.messages.len(), count);
        assert!(saved.pending());
        let resume = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let last = mailbox(
            json!([
                timed_row("probe-tie", at),
                timed_row("probe-old", "2025-05-01T11:00:00Z")
            ]),
            None,
            false,
        );
        let (page, saved) = last
            .graph_inbox_batch(&known, Some(1), Some(&resume), 12)
            .unwrap();
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.messages[0].id, "probe-tie");
        assert!(!saved.pending());
        let (_, cutoff) = saved.boundary();
        assert_eq!(cutoff, Some(1));
        assert_eq!(first.transport.requests.lock().unwrap().len(), 1 + count);
        // The continuation rechecks the folder before fetching the body.
        let requests = last.transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].path(), "/v1.0/me/messages/probe-tie");
        assert_eq!(requests[2].path(), "/v1.0/me/messages/probe-tie/$value");
    }
}

#[test]
fn folder_discovery_stops_at_a_cycle_instead_of_fetching_the_same_pages_again() {
    let client = mailbox(json!([]), None, true);
    assert!(matches!(client.graph_folders(), Err(Error::Protocol)));
    assert_eq!(client.transport.requests.lock().unwrap().len(), 3);
}

#[test]
fn inbox_arrivals_and_the_older_walk_track_their_own_links() {
    let client = mailbox(json!([]), None, true);
    let (_, mut scan) = client.graph_inbox_batch(&[], Some(1), None, 12).unwrap();
    // Two separate listings may legitimately return the same continuation.
    (_, scan) = client.graph_inbox_arrivals(&scan, true, 12).unwrap();
    (_, scan) = client
        .graph_inbox_batch(&[], Some(1), Some(&scan), 12)
        .unwrap();
    (_, scan) = client.graph_inbox_arrivals(&scan, false, 12).unwrap();
    let saved: InboxScan = serde_json::from_slice(&serde_json::to_vec(&scan).unwrap()).unwrap();
    assert!(matches!(
        client.graph_inbox_arrivals(&saved, false, 12),
        Err(Error::Protocol)
    ));
    assert!(matches!(
        client.graph_inbox_batch(&[], Some(1), Some(&saved), 12),
        Err(Error::Protocol)
    ));
    // A new listing can use the earlier link again after expiry.
    scan.restart();
    client
        .graph_inbox_batch(&[], Some(1), Some(&scan), 12)
        .unwrap();
}

#[test]
fn inbox_tie_after_a_page_larger_than_requested() {
    let at = "2025-05-01T12:00:00Z";
    let mut rows: Vec<_> = (0..40)
        .map(|i| timed_row(&format!("probe-{i}"), "2025-05-01T12:01:00Z"))
        .collect();
    rows.push(timed_row("probe-seen", at));
    let known = ["probe-seen".into()];
    let first = mailbox(Value::Array(rows), None, true);
    let (page, scan) = first.graph_inbox_batch(&known, Some(1), None, 50).unwrap();
    assert_eq!(page.messages.len(), 40);
    assert!(scan.pending());
    let last = mailbox(json!([timed_row("probe-tie", at)]), None, false);
    let (page, end) = last
        .graph_inbox_batch(&known, Some(1), Some(&scan), 12)
        .unwrap();
    assert_eq!(page.messages[0].id, "probe-tie");
    assert!(!end.pending());
}

#[test]
fn inbox_tie_survives_expiry_and_a_known_only_continuation() {
    let at = "2025-05-01T12:00:00Z";
    let cached = timed_row("probe-seen", at);
    let known = ["probe-seen".into()];
    let first = mailbox(
        json!([timed_row("probe-new", "2025-05-01T12:01:00Z"), cached]),
        None,
        true,
    );
    let (_, mut restarted) = first.graph_inbox_batch(&known, Some(1), None, 12).unwrap();
    assert!(restarted.pending());
    restarted.restart();
    // The new message has been archived while the link was being renewed.
    // The only row left on this short page is known.
    let partial = mailbox(json!([cached]), None, true);
    let mut continued = InboxScan::default();
    continued.current.next = Some(OLD.to_owned());
    continued.current.oldest = Some(1);
    for scan in [restarted, continued] {
        let (page, scan) = partial
            .graph_inbox_batch(&known, Some(1), Some(&scan), 12)
            .unwrap();
        assert!(page.messages.is_empty());
        assert!(scan.pending());
        let last = mailbox(
            json!([
                timed_row("probe-tie", at),
                timed_row("probe-old", "2025-05-01T11:59:00Z")
            ]),
            None,
            false,
        );
        let (page, end) = last
            .graph_inbox_batch(&known, Some(1), Some(&scan), 12)
            .unwrap();
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.messages[0].id, "probe-tie");
        assert!(!end.pending());
        assert_eq!(end.boundary().1, Some(1));
    }
}

#[test]
fn a_short_unchanged_page_can_split_a_group_after_the_first_row() {
    let at = "2025-05-01T12:00:00Z";
    let known = ["probe-seen".into()];
    let first = mailbox(json!([timed_row("probe-seen", at)]), None, true);
    let (page, scan) = first
        .graph_inbox_batch(&known, Some(1), Some(&InboxScan::check_ties(Some(1))), 12)
        .unwrap();
    assert!(page.messages.is_empty());
    assert!(scan.pending());
    let last = mailbox(json!([timed_row("probe-tie", at)]), None, false);
    let (page, done) = last
        .graph_inbox_batch(&known, Some(1), Some(&scan), 12)
        .unwrap();
    assert_eq!(page.messages[0].id, "probe-tie");
    assert!(!done.pending());
}

#[test]
fn an_oversized_unchanged_page_stops_at_the_end_of_the_tie_even_with_duplicates() {
    let at = "2025-05-01T12:00:00Z";
    let known: Vec<_> = (1..=32).map(|i| format!("probe-{i}")).collect();
    for include_tie in [false, true] {
        let mut rows: Vec<_> = known.iter().map(|id| timed_row(id, at)).collect();
        rows.insert(1, rows[0].clone());
        if include_tie {
            rows.push(timed_row("probe-extra", at));
        }
        rows.push(json!({"receivedDateTime": "2025-05-01T11:59:00Z"}));
        let edge = Some(
            OffsetDateTime::parse(at, &Rfc3339)
                .unwrap()
                .unix_timestamp(),
        );
        let client = mailbox(Value::Array(rows), None, false);
        let (page, complete) = client
            .graph_inbox_batch(&known, edge, Some(&InboxScan::check_ties(edge)), 12)
            .unwrap();
        assert!(!complete.pending());
        assert_eq!(page.messages.len(), usize::from(include_tie));
        if include_tie {
            assert_eq!(page.messages[0].id, "probe-extra");
        }
    }
}

#[test]
fn a_full_page_of_arrivals_cannot_hide_an_older_tie() {
    // The first match on the second page is newer than the displaced edge.
    // A late message with that edge's time is on the third page.
    let edge = "2025-05-01T12:00:00Z";
    let cutoff = Some(
        OffsetDateTime::parse(edge, &Rfc3339)
            .unwrap()
            .unix_timestamp(),
    );
    let known: Vec<_> = (0..32).map(|i| format!("probe-old-{i}")).collect();
    let resume =
        |scan: &InboxScan| serde_json::from_str(&serde_json::to_string(scan).unwrap()).unwrap();
    for count in [32usize, 40] {
        let mut items: Vec<_> = (0..count)
            .map(|i| timed_row(&format!("probe-new-{i}"), "2025-05-01T12:02:00Z"))
            .collect();
        items.extend(
            known
                .iter()
                .enumerate()
                .map(|(i, id)| timed_row(id, if i < 20 { "2025-05-01T12:01:00Z" } else { edge })),
        );
        let first = mailbox(json!(&items[..32]), None, true);
        let second = mailbox(json!(&items[32..64]), None, true);
        let mut scan = InboxScan::check_ties(cutoff);
        for n in [12, 12, 8] {
            let (batch, saved) = first
                .graph_inbox_batch(&known, cutoff, Some(&scan), 12)
                .unwrap();
            assert_eq!(batch.messages.len(), n);
            scan = resume(&saved);
        }
        assert!(!scan.at_front());
        let (batch, saved) = second
            .graph_inbox_batch(&known, cutoff, Some(&scan), 12)
            .unwrap();
        assert_eq!(batch.messages.len(), count - 32);
        assert!(!saved.pending());
        let (front, oldest) = saved.boundary();
        assert_eq!(oldest, cutoff, "lost the edge after {count} arrivals");

        // The next full check must pass both cached pages without reading
        // their bodies again, even after a restart.
        let cached = |ids: &[&str]| {
            ids.iter()
                .filter(|id| **id != "probe-late")
                .map(|id| id.to_string())
                .collect()
        };
        let mut scan = InboxScan::check_ties(oldest);
        for listing in [&first, &second] {
            let (batch, saved) = listing
                .graph_inbox_batch_cached(&front, oldest, Some(&scan), 12, &cached)
                .unwrap();
            assert!(batch.messages.is_empty());
            assert!(saved.pending());
            scan = resume(&saved);
        }
        let mut tail = items[64..].to_vec();
        tail.push(timed_row("probe-late", edge));
        let last = mailbox(json!(tail), None, false);
        let (batch, saved) = last
            .graph_inbox_batch_cached(&front, oldest, Some(&scan), 12, &cached)
            .unwrap();
        assert_eq!(batch.messages.len(), 1);
        assert_eq!(batch.messages[0].id, "probe-late");
        assert!(!saved.pending());
        assert!(saved.boundary().1 > cutoff);
    }
}

#[test]
fn an_oversized_page_covers_the_displaced_edge_before_ignoring_history() {
    let at = "2025-05-01T11:59:00Z";
    let previous = Some(
        OffsetDateTime::parse(at, &Rfc3339)
            .unwrap()
            .unix_timestamp(),
    );
    let known: Vec<_> = (1..=32).map(|i| format!("probe-{i}")).collect();
    let mut rows: Vec<_> = known
        .iter()
        .map(|id| timed_row(id, "2025-05-01T12:00:00Z"))
        .collect();
    rows.push(timed_row("probe-late", at));
    rows.push(json!({"receivedDateTime": "2025-05-01T11:58:59Z"}));
    let client = mailbox(Value::Array(rows), None, false);
    let (page, complete) = client
        .graph_inbox_batch(&known, previous, Some(&InboxScan::check_ties(previous)), 12)
        .unwrap();
    assert!(!complete.pending());
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, "probe-late");
}

#[test]
fn a_bad_row_outside_an_unchanged_inbox_window_does_not_block_refresh() {
    let known: Vec<_> = (1..=32).map(|i| format!("probe-{i}")).collect();
    let mut rows: Vec<_> = known.iter().map(|id| search_item(id, "Cached")).collect();
    rows.push(json!({"isRead":true}));
    let client = mailbox(Value::Array(rows), None, true);
    let (page, saved) = client.graph_inbox_batch(&known, Some(1), None, 12).unwrap();
    assert!(page.messages.is_empty());
    assert!(!saved.pending());
    assert_eq!(client.transport.requests.lock().unwrap().len(), 1);
}

#[test]
fn inbox_head_limits_bodies_even_before_the_first_id_is_cached() {
    let client = mailbox(
        json!([search_item("m", "Newer"), search_item("n", "Older")]),
        None,
        false,
    );
    let page = client.graph_inbox_head(&[], 1).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, "m");
    assert_eq!(client.transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn inbox_arrivals_check_the_front_even_with_two_pending_links() {
    // Restart with both walks below their first page, as in a busy inbox
    // receiving a second burst while the first one is still downloading.
    let mut saved: InboxScan = serde_json::from_value(json!({
        "newest":["first"],"oldest":null,"read":[],"next":NEXT,
        "arrivals":{"newest":["second"],"oldest":null,"read":[],"next":NEXT},
        "rechecked":false
    }))
    .unwrap();
    let latest = mailbox(
        json!([
            search_item("probe-late", "Late"),
            search_item("second", "Seen")
        ]),
        None,
        true,
    );
    let (page, newer) = latest.graph_inbox_arrivals(&saved, true, 12).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, "probe-late");
    assert_eq!(newer.current.next.as_deref(), Some(NEXT));
    let arrival = newer.arrivals.as_ref().unwrap();
    assert_eq!(arrival.next.as_deref(), Some(NEXT));
    assert_eq!(arrival.newest, ["probe-late", "second"]);
    assert!(!newer.needs_front(true));
    saved = serde_json::from_value(serde_json::to_value(newer).unwrap()).unwrap();
    assert_eq!(
        saved.take_arrivals().unwrap().current.newest,
        ["probe-late", "second"]
    );
}

#[test]
fn an_interrupted_third_wave_resumes_after_either_link_finishes() {
    let mut saved = InboxScan::default();
    saved.current.newest = vec!["first".into()];
    saved.current.next = Some(NEXT.into());
    saved.arrivals = Some(InboxWindow {
        newest: vec!["second".into()],
        next: Some(NEXT.into()),
        ..Default::default()
    });
    let mut burst = (0..20)
        .map(|i| search_item(&format!("probe-{i}"), "Now"))
        .collect::<Vec<_>>();
    burst.push(search_item("second", "Seen"));
    let top = mailbox(json!(burst), None, true);
    let (first, saved) = top.graph_inbox_arrivals(&saved, true, 12).unwrap();
    assert_eq!(first.messages.len(), 12);
    assert_eq!(saved.prefetched.len(), 12);
    let saved: InboxScan = serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap();
    let mut restarted = saved.clone();
    restarted.restart();
    assert!(restarted.at_front());
    assert_eq!(restarted.current.read.len(), 14);

    let end = mailbox(json!([]), None, false);
    for original_first in [false, true] {
        let newer = if original_first {
            let (_, mut done) = end.graph_inbox_batch(&[], None, Some(&saved), 12).unwrap();
            assert!(!done.pending());
            done.take_arrivals().unwrap()
        } else {
            let (_, recovered) = end.graph_inbox_arrivals(&saved, false, 12).unwrap();
            recovered
        };
        // The next head check must skip the 12 committed IDs without treating
        // their presence as permission to stop before the other eight.
        let (rest, done) = top.graph_inbox_arrivals(&newer, false, 12).unwrap();
        assert_eq!(rest.messages.len(), 8);
        let ids = first
            .messages
            .iter()
            .chain(&rest.messages)
            .map(|m| &m.id)
            .collect::<HashSet<_>>();
        assert_eq!(ids.len(), 20);
        assert!(done.arrivals.is_none());
        assert!(done.prefetched.is_empty());
        assert_eq!(done.current.next.as_deref(), Some(NEXT));
    }
}

#[test]
fn a_completed_burst_does_not_download_the_second_page_again_after_archiving_the_first() {
    let item_at = |i: usize| {
        let mut row = search_item(&format!("probe-{i}"), "Delivered");
        row["receivedDateTime"] = json!(format!("2025-05-01T12:{:02}:{:02}Z", i / 60, i % 60));
        row
    };
    let batch = |rows, more| mailbox(Value::Array(rows), None, more);
    let first = batch((33..=64).rev().map(item_at).collect(), true);
    let (_, saved) = first
        .graph_inbox_batch(&["old".into()], Some(1), None, 32)
        .unwrap();
    assert!(saved.pending());
    let second = batch((1..=32).rev().map(item_at).collect(), false);
    let (page, saved) = second
        .graph_inbox_batch(&["old".into()], Some(1), Some(&saved), 32)
        .unwrap();
    assert_eq!(page.messages.len(), 32);
    assert!(!saved.pending());
    let (known, oldest) = saved.boundary();
    let top = batch(
        std::iter::once(65)
            .chain((2..=32).rev())
            .map(item_at)
            .collect(),
        true,
    );
    let (page, end) = top.graph_inbox_batch(&known, oldest, None, 12).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, "probe-65");
    assert!(!end.pending());
}

#[test]
fn short_front_pages_keep_restored_messages_eligible_after_the_walk_finishes() {
    let mut new = search_item("probe-new", "New");
    new["receivedDateTime"] = json!("2025-05-01T09:00:00Z");
    let mut restored = search_item("probe-back", "Restored");
    restored["receivedDateTime"] = json!("2025-05-01T08:00:00Z");
    for more in [false, true] {
        let first = mailbox(json!([new]), None, more);
        let (_, mut saved) = first
            .graph_inbox_batch(&["old".into()], Some(1), None, 12)
            .unwrap();
        if more {
            let end = mailbox(json!([]), None, false);
            (_, saved) = end
                .graph_inbox_batch(&["old".into()], Some(1), Some(&saved), 12)
                .unwrap();
        }
        assert!(!saved.pending());
        let (known, oldest) = saved.boundary();
        let next = mailbox(json!([new, restored]), None, false);
        let (page, _) = next.graph_inbox_batch(&known, oldest, None, 12).unwrap();
        assert_eq!(
            page.messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["probe-back"]
        );
    }
}

#[test]
fn inbox_arrival_cutoff_does_not_hide_ties_or_unknown_dates() {
    let rows = (0..INBOX_HEAD_ROWS)
        .map(|i| {
            let mut row = search_item(&format!("probe-edge-{i}"), "Latest");
            row["receivedDateTime"] = json!("2025-05-01T12:00:00Z");
            row
        })
        .collect();
    let (_, saved) = mailbox(Value::Array(rows), None, true)
        .graph_inbox_batch(&["original".into()], None, None, INBOX_HEAD_ROWS)
        .unwrap();
    let mut same = search_item("probe-tie", "Same second");
    same["receivedDateTime"] = json!("2025-05-01T12:00:00.500Z");
    let mut older = search_item("probe-older", "From older page");
    older["receivedDateTime"] = json!("2025-05-01T11:59:59Z");
    let top = mailbox(
        json!([same, search_item("probe-undated", "Undated"), older]),
        None,
        true,
    );
    let (page, saved) = top.graph_inbox_arrivals(&saved, true, 12).unwrap();
    assert_eq!(
        page.messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["probe-undated", "probe-tie"]
    );
    assert!(saved.arrivals.is_none());
    assert!(saved.current.front_oldest.is_none());
    assert!(saved.current.next.is_some());
    assert_eq!(saved.current.oldest, None);
}

#[test]
fn inbox_head_rejects_other_providers_before_requesting_mail() {
    let mut client = mailbox(json!([]), None, false);
    client.account.provider = Provider::Gmail;
    assert_eq!(client.graph_inbox_head(&[], 10), Err(Error::Unsupported));
    assert!(client.transport.requests.lock().unwrap().is_empty());
}

const ARCHIVE: &str = "/v1.0/me/mailFolders/archive/messages";

fn failing_collection(path: &'static str, status: Result<u16>) -> Client<Mailbox> {
    let mut client = mailbox(Value::Null, None, false);
    client.transport.failure = Some((path, status));
    client
}

#[test]
fn missing_archive_is_empty_for_initial_search_and_filter() {
    let client = failing_collection(ARCHIVE, Ok(404));
    let filter = MessageFilter {
        folder: Some("archive".into()),
        unread: true,
        ..Default::default()
    };
    for (page, coverage) in [
        client
            .search_collection("renewal", Some("archive"), None, 50)
            .unwrap(),
        client.filtered(&filter, None, 50).unwrap(),
    ] {
        assert_eq!(page, Page::default());
        assert!(!coverage.limited);
    }
}

#[test]
fn folder_search_preserves_transport_auth_and_metadata_errors() {
    let search = |client: Client<Mailbox>| {
        client
            .search_collection("renewal", Some("archive"), None, 50)
            .map(|(page, _)| page)
    };
    for (status, expected) in [
        (Err(Error::NotFound), Error::NotFound),
        (Err(Error::Unauthorized), Error::Unauthorized),
        (Err(Error::NotConnected), Error::Offline),
        (Ok(401), Error::Unauthorized),
        (Ok(403), Error::Forbidden),
        (Ok(500), Error::Server),
    ] {
        assert_eq!(search(failing_collection(ARCHIVE, status)), Err(expected));
    }
    let metadata = |error| mailbox(json!([{"id":"m"}]), Some(Err(error)), false);
    assert_eq!(search(metadata(Error::Offline)), Err(Error::Offline));
    assert_eq!(search(metadata(Error::NotFound)).unwrap().removed, ["m"]);
}

#[test]
fn missing_continuations_expire_and_other_collections_still_fail() {
    let client = failing_collection(ARCHIVE, Ok(404));
    let next = "https://graph.microsoft.com/v1.0/me/mailFolders/archive/messages?$skip=1";
    let token = json!([1, next]).to_string();
    let filter = MessageFilter {
        folder: Some("archive".into()),
        ..Default::default()
    };
    assert!(matches!(
        client.search_collection("renewal", Some("archive"), Some(&token), 50),
        Err(Error::Expired)
    ));
    assert!(matches!(
        client.filtered(&filter, Some(next), 50),
        Err(Error::Expired)
    ));
    let global = failing_collection("/v1.0/me/messages", Ok(404));
    assert_eq!(global.search("renewal", None, 50), Err(Error::NotFound));
    let delta = failing_collection("/v1.0/me/mailFolders/Out/messages/delta", Ok(404));
    assert_eq!(
        delta.changes("archive", None, None, 50),
        Err(Error::NotFound)
    );
}

#[test]
fn resumed_search_uses_current_state_after_a_move() {
    let old = item("In", "old");
    let first = mailbox(json!([old, old]), None, true)
        .search("receipt", None, 50)
        .unwrap();
    assert_eq!(first.messages.len(), 1);
    assert_eq!(first.messages[0].folder, "inbox");
    let next = first.next.unwrap();

    // Resume with a fresh client after the message moved and became unread.
    let mut current = item("Out", "current");
    current["isRead"] = json!(false);
    let page = mailbox(json!([old, old]), Some(Ok(current)), false)
        .search("receipt", Some(&next), 50)
        .unwrap();
    assert!(page.next.is_none());
    assert_eq!(page.messages.len(), 1);
    let message = &page.messages[0];
    assert_eq!(message.folder, "archive");
    assert_eq!(message.revision, "current");
    assert!(message.unread);
}

#[test]
fn resumed_filter_cannot_restore_deleted_mail_or_ignore_lookup_errors() {
    let filter = MessageFilter {
        folder: Some("inbox".into()),
        ..Default::default()
    };
    let next = "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?$skip=1";
    let read = |lookup| {
        mailbox(json!([item("In", "old")]), Some(lookup), false)
            .filtered(&filter, Some(next), 50)
            .map(|(page, _)| page)
    };
    for lookup in [Err(Error::NotFound), Ok(item("Hidden", "deleted"))] {
        let page = read(lookup).unwrap();
        assert!(page.messages.is_empty());
        assert_eq!(page.removed, ["m"]);
    }
    assert_eq!(read(Err(Error::Offline)), Err(Error::Offline));
}

#[test]
fn first_search_page_checks_visibility_of_complete_rows() {
    let page = mailbox(json!([item("Hidden", "deleted")]), None, false)
        .search("receipt", None, 50)
        .unwrap();
    assert!(page.messages.is_empty());
    assert_eq!(page.removed, ["m"]);
}

#[test]
fn conflicting_search_rows_require_current_metadata() {
    let entries = json!([item("In", "old"), item("In", "older")]);
    let page = mailbox(entries, Some(Ok(item("Out", "current"))), false)
        .search("receipt", None, 50)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].folder, "archive");
    assert_eq!(page.messages[0].revision, "current");
}

#[test]
fn conflicting_delta_entries_keep_the_current_folder_in_either_order() {
    let old = item("In", "old");
    let removed = json!({"id":"m", "@removed":{"reason":"deleted"}});
    for entries in [
        json!([removed, old]),
        json!([old, removed]),
        json!([old, item("In", "older"), old]),
    ] {
        let page = resume(entries, Some(Ok(item("Out", "current")))).unwrap();
        assert_eq!(page.cursor.as_deref(), Some(NEW));
        assert!(page.removed.is_empty());
        assert_eq!(page.messages.len(), 1);
        let message = &page.messages[0];
        assert_eq!(message.id, "m");
        assert_eq!(message.folder, "archive");
        assert_eq!(message.revision, "current");
    }
}

#[test]
fn conflicting_delta_entries_require_a_definitive_lookup() {
    let entries = json!([{"id":"m", "@removed":{}}, item("In", "old")]);
    assert_eq!(
        resume(entries.clone(), Some(Err(Error::Offline))),
        Err(Error::Offline)
    );
    let page = resume(entries, Some(Err(Error::NotFound))).unwrap();
    assert_eq!(page.cursor.as_deref(), Some(NEW));
    assert_eq!(page.removed, ["m"]);
    assert!(page.messages.is_empty());
}

#[test]
fn first_delta_page_rechecks_a_move_out_of_the_cursor_folder() {
    let stale = json!([item("Out", "archived")]);
    let page = resume(stale.clone(), Some(Ok(item("In", "restored")))).unwrap();
    assert_eq!(page.cursor.as_deref(), Some(NEW));
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].folder, "inbox");
    assert_eq!(page.messages[0].revision, "restored");
    assert!(page.removed.is_empty());

    let gone = resume(stale.clone(), Some(Ok(item("Hidden", "deleted")))).unwrap();
    assert!(gone.messages.is_empty());
    assert_eq!(gone.removed, ["m"]);
    assert_eq!(
        resume(stale, Some(Err(Error::Offline))),
        Err(Error::Offline)
    );
}

#[test]
fn reset_after_expiry_keeps_new_mail_and_rechecks_a_stale_move() {
    let mut new_mail = item("In", "new");
    new_mail["id"] = json!("n");
    let mut client = mailbox(
        json!([new_mail, item("Hidden", "stale")]),
        Some(Ok(item("Out", "current"))),
        false,
    );
    client.transport.failure = Some(("/v1.0/me/mailFolders/In/messages/delta", Ok(410)));
    assert_eq!(
        client.changes("inbox", Some(OLD), None, 50),
        Err(Error::Expired)
    );
    client.transport.failure = None;
    let page = client.backfill("inbox", None, 50).unwrap();
    let requests = client.transport.requests.lock().unwrap();
    assert_eq!(requests[0].as_str(), OLD);
    let reset = requests
        .iter()
        .skip(1)
        .find(|url| url.path().ends_with("/messages/delta"))
        .unwrap();
    assert!(reset.query_pairs().any(|(key, _)| key == "$select"));
    assert!(!reset.query_pairs().any(|(key, _)| key == "$deltatoken"));
    assert!(page.removed.is_empty());
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0].id, "n");
    assert_eq!(page.messages[0].folder, "inbox");
    assert_eq!(page.messages[1].id, "m");
    assert_eq!(page.messages[1].folder, "archive");
    assert_eq!(page.messages[1].revision, "current");
    assert_eq!(page.cursor.as_deref(), Some(NEW));
}

#[test]
fn backfill_skips_a_message_already_in_recoverable_items() {
    let deleted = item("Hidden", "deleted");
    let client = mailbox(json!([deleted]), Some(Ok(deleted)), false);
    let page = client.backfill("inbox", None, 50).unwrap();
    assert!(page.messages.is_empty());
    assert_eq!(page.removed, ["m"]);
    assert_eq!(page.cursor.as_deref(), Some(NEW));
}

#[test]
fn identical_delta_entries_need_no_metadata_lookup() {
    let copy = item("In", "same");
    let page = resume(json!([copy, copy]), None).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].folder, "inbox");
}

#[test]
fn resumed_delta_cannot_restore_a_stale_folder_or_deleted_message() {
    let removed = json!([{"id":"m","@removed":{"reason":"deleted"}}]);
    let stale = json!([item("In", "old")]);
    let moved = item("Out", "current");
    let first = read_page(removed, Some(Ok(moved.clone())), None, true).unwrap();
    assert_eq!(first.next.as_deref(), Some(NEXT));
    assert!(first.cursor.is_none());
    assert_eq!(first.messages[0].folder, "archive");
    // The new process cannot rely on the previous page's in-memory state.
    let replay = read_page(stale.clone(), Some(Ok(moved)), first.next.as_deref(), false).unwrap();
    assert_eq!(replay.messages, first.messages);
    assert_eq!(replay.cursor.as_deref(), Some(NEW));
    assert!(replay.next.is_none());
    let gone = read_page(
        stale.clone(),
        Some(Err(Error::NotFound)),
        first.next.as_deref(),
        false,
    )
    .unwrap();
    assert_eq!(gone.removed, ["m"]);
    assert!(gone.messages.is_empty());
    assert_eq!(
        read_page(
            stale,
            Some(Err(Error::Offline)),
            first.next.as_deref(),
            false
        ),
        Err(Error::Offline)
    );
}
