//! Deterministic provider exchanges over the actual scheduler, store and adapter.
//! Unlisted requests fail the test. The transport has no network fallback.
mod address;
mod gmail_catch_up;
mod gmail_page_cycle;
mod gmail_relist;
mod graph;
mod reconcile;
mod scheduled_graph;
mod throttle;
mod tracked_send;
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use spoke_model::Draft;
use spoke_store::View;
use spoke_sync::{Method, Request as WireRequest, Response};
use tempfile::TempDir;

struct Exchange {
    verb: Method,
    suffix: &'static str,
    reply: spoke_sync::Result<Response>,
}
fn reply(verb: Method, suffix: &'static str, status: u16, body: Value) -> Exchange {
    Exchange {
        verb,
        suffix,
        reply: Ok(Response {
            status,
            body: serde_json::to_vec(&body).unwrap(),
            retry_after: (status == 429).then_some(241),
        }),
    }
}
fn get(suffix: &'static str, body: Value) -> Exchange {
    reply(Method::GET, suffix, 200, body)
}
struct Wire(Mutex<VecDeque<Exchange>>);
impl Wire {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::default()))
    }
    fn expect(&self, calls: impl IntoIterator<Item = Exchange>) {
        self.0.lock().unwrap().extend(calls);
    }
    fn done(&self) {
        assert!(
            self.0.lock().unwrap().is_empty(),
            "missing provider request"
        );
    }
}
struct TransportFixture(Arc<Wire>);
impl Transport for TransportFixture {
    fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
        if request.url().as_str() == "https://openidconnect.googleapis.com/v1/userinfo" {
            assert_eq!(request.method(), Method::GET);
            assert!(request.body().is_empty());
            return get("userinfo", json!({"sub":"google-subject-1"})).reply;
        }
        let call = self
            .0
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        assert_eq!(request.method(), &call.verb);
        assert_eq!(request.url().host_str(), Some("gmail.googleapis.com"));
        let (path, query) = call.suffix.split_once('?').unwrap_or((call.suffix, ""));
        assert_eq!(request.url().path(), format!("/gmail/v1/users/me/{path}"));
        if !query.is_empty() {
            for key in ["pageToken", "startHistoryId", "format"] {
                let expected = query
                    .split('&')
                    .filter_map(|part| part.split_once('='))
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v);
                let actual = request.url().query_pairs().find(|(k, _)| k == key);
                assert_eq!(actual.map(|(_, v)| v).as_deref(), expected, "{key}");
            }
        }
        call.reply
    }
}
fn raw(id: &str, subject: &str) -> Value {
    let msg = format!(
        "From: May <may@news.example>\r\nTo: local@example.org\r\nSubject: {subject}\r\nMessage-ID: <{id}@news.example>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nRenew before Friday. Unsubscribe below.\r\n"
    );
    json!({"id":id,"threadId":id,"internalDate":"1712000000000","labelIds":["INBOX","CATEGORY_PROMOTIONS"],"historyId":"21","raw":URL_SAFE_NO_PAD.encode(msg)})
}
struct Fixture {
    engine: Engine,
    client: Client<TransportFixture>,
    account: Account,
    wire: Arc<Wire>,
    dir: TempDir,
}
impl Fixture {
    fn gmail() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[35; 32]).unwrap();
        let email = "local@example.org";
        let account = Account {
            id: identity(Provider::Gmail, email),
            email: email.into(),
            name: "Local".into(),
            provider: Provider::Gmail,
            aliases: vec![],
            signature: String::new(),
            sample: false,
        };
        engine
            .lock()
            .unwrap()
            .store
            .register(account.clone())
            .unwrap();
        let wire = Wire::new();
        wire.expect([get("profile", json!({"emailAddress":email}))]);
        let client = Client::with_transport_bound(
            account.clone(),
            TransportFixture(wire.clone()),
            "google-subject-1",
        )
        .unwrap();
        Self {
            engine,
            client,
            account,
            wire,
            dir,
        }
    }
    fn sync(&self, q: Option<&str>) -> Result<Value> {
        self.engine.pull(
            &self.account,
            &self.client,
            q.map(str::to_owned),
            &Arc::default(),
        )
    }
    fn wake_page(&self) -> Result<Value> {
        self.engine.pull_page(
            &self.account,
            &self.client,
            None,
            &Arc::default(),
            Poll::Wake,
        )
    }
    fn page(&self, q: &str) -> Value {
        self.engine
            .execute(Request::List {
                account_id: Some(self.account.id.clone()),
                query: Some(q.into()),
                view: Some(View::Important),
                limit: None,
                offset: None,
            })
            .unwrap()
    }
    fn draft(&self) -> Draft {
        let s = self.engine.lock().unwrap();
        let m = s.store.mailbox(&self.account.id).unwrap();
        let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
        draft.to = "foo@example.org".into();
        draft.subject = "Review".into();
        draft.body = "Please check.".into();
        draft.revision = 1;
        m.save(&draft, now() - 50).unwrap();
        draft
    }
    fn restart(&mut self) {
        let temp = tempfile::tempdir().unwrap();
        let blank = Engine::open(temp.path(), &[0; 32]).unwrap();
        drop(std::mem::replace(&mut self.engine, blank));
        self.engine = Engine::open(self.dir.path(), &[35; 32]).unwrap();
    }
}

#[test]
fn continuation_cycles_are_bounded_even_after_a_long_distinct_prefix() {
    for prefix in [0, 7, 64, 259] {
        for length in [2, 3, 4, 7, 31, 78] {
            let mut stream = Stream::default();
            let mut turns = 0;
            for i in 0..4 * (prefix + length) {
                let token = if i < prefix {
                    i
                } else {
                    prefix + (i - prefix) % length
                };
                let next = token.to_string();
                if let Err(error) = stream.advance(Some(&next)) {
                    assert_eq!(error, Remote::Expired);
                    break;
                }
                stream.next = Some(next);
                turns += 1;
            }
            assert!(turns >= prefix + length && turns < 4 * (prefix + length));
        }
    }
}

#[test]
fn a_finished_feed_forgets_its_links_and_a_cycle_keeps_its_committed_anchor() {
    let mut stream = Stream {
        cursor: Some("saved".into()),
        ..Stream::default()
    };
    for token in ["one", "two"] {
        stream.advance(Some(token)).unwrap();
        stream.next = Some(token.into());
    }
    assert_eq!(stream.advance(Some("one")), Err(Remote::Protocol));
    assert_eq!(stream.cursor.as_deref(), Some("saved"));
    stream.advance(None).unwrap();
    assert!(stream.checkpoint.is_none());
    stream.next = None;
    stream.advance(Some("one")).unwrap();
}

#[test]
fn tied_inbox_gmail_label_change_and_own_copy_are_not_arrivals() {
    let f = Fixture::gmail();
    let mut own = raw("own", "Sent to myself");
    own["labelIds"] = json!(["INBOX", "SENT"]);
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"21","history":[{
                "id":"21",
                "labelsAdded":[{"message":{"id":"restored"},"labelIds":["INBOX"]}],
                "messagesAdded":[{"message":{"id":"own"}},{"message":{"id":"received"}}]
            }]}),
        ),
        get("messages/own", own),
        get("messages/received", raw("received", "Just delivered")),
        get("messages/restored", raw("restored", "Moved back to Inbox")),
    ]);
    f.sync(None).unwrap();
    f.sync(None).unwrap();
    let page = f
        .engine
        .execute(Request::List {
            account_id: None,
            view: Some(View::Inbox),
            query: None,
            limit: None,
            offset: None,
        })
        .unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let marked: Vec<_> = rows
        .iter()
        .filter(|r| r.get("inboxArrival").is_some())
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(marked, ["received"]);
    f.wire.done();
}

#[test]
fn tied_inbox_search_before_gmail_history_distinguishes_arrivals_from_moves() {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"known"}]})),
        get("messages/known", raw("known", "Already here")),
        get(
            "messages",
            json!({"messages":[{"id":"new"},{"id":"moved"}]}),
        ),
        get("messages/new", raw("new", "Filing renewal")),
        get("messages/moved", raw("moved", "Filing renewal restored")),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"21","history":[{
                "id":"21",
                "messagesAdded":[{"message":{"id":"new"}}],
                "labelsAdded":[{"message":{"id":"moved"},"labelIds":["INBOX"]}]
            }]}),
        ),
        get("messages/new", raw("new", "Filing renewal")),
        get("messages/moved", raw("moved", "Filing renewal restored")),
    ]);
    f.sync(None).unwrap();
    let page = || {
        f.engine
            .execute(Request::List {
                account_id: None,
                view: Some(View::Inbox),
                query: None,
                limit: None,
                offset: None,
            })
            .unwrap()
    };
    f.sync(Some("filing renewal")).unwrap();
    let found = page();
    let rows = found["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.get("inboxArrival").is_none()));
    let pending = rows.iter().find(|r| r["threadId"] == "new").unwrap()["inboxCandidate"]
        .as_u64()
        .unwrap();
    f.sync(None).unwrap();
    f.wire.done();
    let page = page();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row["at"], rows[0]["at"]);
        if row["threadId"] == "new" {
            assert_eq!(row["inboxArrival"], pending);
            assert!(row.get("inboxCandidate").is_none());
        }
        assert_eq!(row.get("inboxArrival").is_some(), row["threadId"] == "new");
    }
}

#[test]
fn tied_inbox_deliveries_have_distinct_marks_even_in_one_gmail_thread() {
    let mut f = Fixture::gmail();
    let mut reply = raw("a", "Reply");
    reply["threadId"] = json!("z");
    reply["historyId"] = json!("22");
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"baseline"}]})),
        get("messages/baseline", raw("baseline", "Already here")),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"21","history":[
                {"id":"21","messagesAdded":[{"message":{"id":"z"}}]}
            ]}),
        ),
        get("messages/z", raw("z", "Invitation")),
        get(
            "history?startHistoryId=21",
            json!({"historyId":"22","history":[
                {"id":"22","messagesAdded":[{"message":{"id":"a"}}]}
            ]}),
        ),
        get("messages/a", reply),
        get("history?startHistoryId=22", json!({"historyId":"23"})),
    ]);
    let inbox = |f: &Fixture| {
        f.engine
            .execute(Request::List {
                account_id: None,
                view: Some(View::Inbox),
                query: None,
                limit: None,
                offset: None,
            })
            .unwrap()["rows"]
            .as_array()
            .unwrap()
            .clone()
    };
    f.sync(None).unwrap();
    assert!(inbox(&f)[0].get("inboxArrival").is_none());
    f.sync(None).unwrap();
    let rows = inbox(&f);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["at"], rows[1]["at"]);
    assert_eq!(rows[1]["threadId"], "z");
    let mark = rows[1]["inboxArrival"]
        .as_u64()
        .expect("new inbox delivery");
    assert!(mark > 0);
    let front = f
        .engine
        .execute(Request::List {
            account_id: None,
            view: Some(View::Inbox),
            query: None,
            limit: Some(1),
            offset: None,
        })
        .unwrap();
    assert_eq!(front["rows"].as_array().unwrap().len(), 1);
    assert!(front["rows"][0].get("inboxArrival").is_none());
    assert_eq!(front["rows"][0]["inboxThrough"], mark);
    f.sync(None).unwrap();
    let updated = inbox(&f);
    assert_eq!(updated[1]["count"], 2);
    assert!(updated[1]["inboxArrival"].as_u64().unwrap() > mark);
    assert!(updated[0].get("inboxArrival").is_none());
    f.sync(None).unwrap();
    assert_eq!(inbox(&f), updated);
    f.wire.done();
    f.restart();
    assert!(
        inbox(&f)
            .iter()
            .all(|row| row.get("inboxArrival").is_none())
    );
}

#[test]
fn gmail_delivers_new_mail_before_backfill_finishes_and_resumes_both_feeds() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        get("messages?pageToken=a", json!({"nextPageToken":"b"})),
        get("messages?pageToken=b", json!({"nextPageToken":"c"})),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"24","nextPageToken":"delta","history":[
                {"id":"21","messagesAdded":[{"message":{"id":"arrival"}}]}
            ]}),
        ),
        get("messages/arrival", raw("arrival", "Fresh invoice")),
        get("messages?pageToken=c", json!({"nextPageToken":"d"})),
        get(
            "history?startHistoryId=20&pageToken=delta",
            json!({"historyId":"24","nextPageToken":"last"}),
        ),
        get("messages?pageToken=d", json!({})),
        get(
            "history?startHistoryId=20&pageToken=last",
            json!({"historyId":"25"}),
        ),
        get("history?startHistoryId=25", json!({"historyId":"26"})),
    ]);
    for _ in 0..3 {
        assert_eq!(f.sync(None).unwrap()["more"], true);
    }
    f.restart();
    let arrival = f.sync(None).unwrap();
    assert_eq!(arrival["changed"], 1);
    assert_eq!(arrival["incomplete"], true);
    assert_eq!(f.page("fresh invoice")["rows"][0]["threadId"], "arrival");
    f.restart();
    // Even endless history must give the older list a turn. Ending the
    // listing cannot finish the sync while the last delta is outstanding.
    for _ in 0..3 {
        let result = f.sync(None).unwrap();
        assert_eq!(result["more"], true);
        assert_eq!(result["incomplete"], true);
    }
    f.restart();
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert_eq!(f.sync(None).unwrap()["incomplete"], false);
    f.wire.done();
}

#[test]
fn gmail_reply_check_shares_eight_pages_and_keeps_the_advanced_anchor() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        get("history?startHistoryId=20", json!({"historyId":"22"})),
        get("messages?pageToken=a", json!({"nextPageToken":"b"})),
        get("messages?pageToken=b", json!({"nextPageToken":"c"})),
        get("messages?pageToken=c", json!({"nextPageToken":"d"})),
        get("history?startHistoryId=22", json!({"historyId":"23"})),
        get("messages?pageToken=d", json!({"nextPageToken":"e"})),
        get("messages?pageToken=e", json!({"nextPageToken":"f"})),
        get("messages?pageToken=f", json!({"nextPageToken":"g"})),
    ]);
    f.sync(None).unwrap();
    let result = f
        .engine
        .background(
            &f.account,
            &mut f.client,
            &Arc::default(),
            Instant::now() + Duration::from_secs(20),
            SyncMode::ReceiveOnly,
        )
        .unwrap();
    f.wire.done();
    assert_eq!(result["more"], true);
    assert_eq!(result["incomplete"], true);
    f.restart();
    f.wire.expect([
        get("history?startHistoryId=23", json!({"historyId":"26"})),
        get("messages?pageToken=g", json!({})),
        get("history?startHistoryId=26", json!({"historyId":"27"})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["more"], false);
    f.sync(None).unwrap();
    f.wire.done();
}

#[test]
fn an_interrupted_history_request_leaves_the_next_wake_for_the_saved_list() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        Exchange {
            verb: Method::GET,
            suffix: "history?startHistoryId=20",
            reply: Err(Remote::WindowClosed),
        },
        get("messages?pageToken=a", json!({"nextPageToken":"b"})),
        get("history?startHistoryId=20", json!({"historyId":"21"})),
        get("messages?pageToken=b", json!({})),
        get("history?startHistoryId=21", json!({"historyId":"22"})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.wake_page(), Err(Error::Cancelled));
    f.restart();
    assert_eq!(f.wake_page().unwrap()["more"], true);
    assert_eq!(f.wake_page().unwrap()["more"], true);
    assert_eq!(f.wake_page().unwrap()["more"], false);
    assert_eq!(f.wake_page().unwrap()["incomplete"], false);
    f.wire.done();
}

#[test]
fn a_failed_gmail_history_check_yields_to_the_list_and_keeps_its_retry() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        reply(Method::GET, "history?startHistoryId=20", 503, json!({})),
        get("messages?pageToken=a", json!({})),
        get("history?startHistoryId=20", json!({"historyId":"24"})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.wake_page(), Err(Error::Offline));
    f.restart();
    let result = f.wake_page().unwrap();
    assert_eq!(result["more"], true);
    assert_eq!(result["incomplete"], true);
    assert_eq!(f.wake_page().unwrap()["more"], false);
    f.wire.done();
}

#[test]
fn expired_gmail_history_page_retries_the_anchor_without_losing_the_list() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"23","nextPageToken":"stale"}),
        ),
        get("messages?pageToken=a", json!({"nextPageToken":"b"})),
        reply(
            Method::GET,
            "history?startHistoryId=20&pageToken=stale",
            404,
            json!({}),
        ),
        get("history?startHistoryId=20", json!({"historyId":"24"})),
        get("messages?pageToken=b", json!({})),
        get("history?startHistoryId=24", json!({"historyId":"25"})),
    ]);
    f.sync(None).unwrap();
    f.wake_page().unwrap();
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    f.sync(None).unwrap();
    f.wire.done();
}

#[test]
fn expired_gmail_anchor_during_backfill_replaces_both_checkpoints() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get(
            "messages",
            json!({"nextPageToken":"a","messages":[{"id":"kept"}]}),
        ),
        get("messages/kept", raw("kept", "Saved invoice")),
        reply(Method::GET, "history?startHistoryId=20", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get("messages", json!({"nextPageToken":"new"})),
        get("history?startHistoryId=41", json!({"historyId":"42"})),
        get(
            "messages?pageToken=new",
            json!({"messages":[{"id":"kept"}]}),
        ),
        get(
            "messages/kept?format=metadata",
            gmail_relist::metadata("kept"),
        ),
        get("history?startHistoryId=42", json!({"historyId":"43"})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.wake_page().unwrap()["recovering"], true);
    f.restart();
    let page = f.page("saved invoice");
    assert_eq!(page["rows"][0]["threadId"], "kept");
    assert_eq!(page["incomplete"], true);
    assert_eq!(f.wake_page().unwrap()["more"], true);
    assert_eq!(f.wake_page().unwrap()["more"], true);
    assert_eq!(f.wake_page().unwrap()["more"], false);
    assert_eq!(f.wake_page().unwrap()["incomplete"], false);
    f.wire.done();
}

#[test]
fn provider_search_surfaces_low_priority_mail_during_backfill_and_after_restart() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get(
            "messages",
            json!({"messages":[{"id":"fresh"}],"nextPageToken":"next"}),
        ),
        get("messages/fresh", raw("fresh", "New issue")),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", raw("filing", "Filing renewal")),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", raw("filing", "Filing renewal")),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(f.page("filing renewal")["rows"], json!([]));
    assert_eq!(f.page("filing renewal")["incomplete"], true);
    assert_eq!(f.sync(Some("filing renewal")).unwrap()["changed"], 1);
    let p = f.page("filing renewal");
    assert_eq!(p["rows"][0]["category"], "newsletters");
    assert_eq!(p["incomplete"], true);
    f.restart();
    assert_eq!(f.sync(None).unwrap()["more"], false);
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .set("offline", &true)
        .unwrap();
    let p = f.page("filing renewal");
    assert_eq!(p["rows"].as_array().unwrap().len(), 1);
    assert_eq!(p["rows"][0]["threadId"], "filing");
    assert_eq!(p["incomplete"], false);
    assert_eq!(p["offline"], true);
    f.wire.done();
}

#[test]
fn cancelled_search_preserves_the_last_connection_result() {
    let f = Fixture::gmail();
    let id = &f.account.id;
    let generation = f
        .engine
        .lock()
        .unwrap()
        .store
        .mailbox(id)
        .unwrap()
        .generation
        .clone();
    let report = |result| {
        let before = f.page("")["version"].as_u64().unwrap();
        record_result(&mut f.engine.lock().unwrap(), id, &generation, &result).unwrap();
        let page = f.page("");
        let changes = f
            .engine
            .execute(Request::Changes { since: before })
            .unwrap();
        assert_eq!(changes["version"], page["version"]);
        (
            page["offline"].as_bool().unwrap(),
            changes["reset"].as_bool().unwrap(),
        )
    };
    assert_eq!(report(Err(Error::Offline)), (true, true));
    assert_eq!(report(Err(Error::Offline)), (true, false));
    assert_eq!(report(Err(Error::Cancelled)), (true, false));
    assert_eq!(report(Ok(Value::Null)), (false, true));
    assert_eq!(report(Ok(Value::Null)), (false, false));
    f.wire.done();
}

#[test]
fn empty_pages_publish_coverage_and_a_failed_search_restart_stays_partial() {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[]})),
        get("messages", json!({"nextPageToken":"next","messages":[]})),
        reply(Method::GET, "messages", 404, json!({})),
        reply(Method::GET, "messages", 503, json!({})),
        reply(Method::GET, "messages", 404, json!({})),
        get("messages", json!({"messages":[]})),
        reply(Method::GET, "history", 404, json!({})),
    ]);

    let check = |since: u64, incomplete: bool| {
        let page = f.page("renewal");
        assert_eq!(page["incomplete"], incomplete);
        let changes = f.engine.execute(Request::Changes { since }).unwrap();
        assert_eq!(changes["version"], page["version"]);
        assert_eq!(changes["reset"], true);
        assert!(page["version"].as_u64().unwrap() > since);
        page["version"].as_u64().unwrap()
    };
    let since = f.page("renewal")["version"].as_u64().unwrap();
    assert_eq!(f.sync(None).unwrap()["changed"], 0);
    let since = check(since, false);
    assert_eq!(f.sync(Some("renewal")).unwrap()["more"], true);
    let since = check(since, true);
    assert_eq!(f.sync(Some("renewal")), Err(Error::Offline));
    assert_eq!(f.page("renewal")["incomplete"], true);
    assert_eq!(f.page("other")["incomplete"], false);
    assert_eq!(f.sync(Some("renewal")).unwrap()["more"], false);
    let since = check(since, false);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    check(since, true);
    f.wire.done();
}

#[test]
fn expired_history_keeps_cache_restores_checkpoint_and_honors_retry_after() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", raw("filing", "Filing renewal")),
        reply(Method::GET, "history", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", raw("filing", "Filing renewal")),
        reply(Method::GET, "history", 429, json!({})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    assert_eq!(f.page("filing")["incomplete"], true);
    assert_eq!(f.page("filing")["rows"][0]["threadId"], "filing");
    f.restart();
    f.sync(None).unwrap();
    assert_eq!(f.page("filing")["incomplete"], false);
    let before = now();
    assert_eq!(f.sync(None), Err(Error::RateLimited));
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(
        m.get::<SyncState>("sync").unwrap().unwrap().streams[0]
            .cursor
            .as_deref(),
        Some("41")
    );
    assert!(m.get::<i64>("retryAfter").unwrap().unwrap() >= before + 241);
    f.wire.done();
}

#[test]
fn only_reply_checks_are_read_only_on_both_transports() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[35; 32]).unwrap();
    for (op, standard, background, expected) in [
        ("checkReplies", false, None, SyncMode::ReceiveOnly),
        ("checkReplies", true, None, SyncMode::ReceiveOnly),
        ("sync", false, None, SyncMode::Foreground),
        ("backgroundSync", false, None, SyncMode::Background),
        ("syncStandard", true, None, SyncMode::Foreground),
        ("syncStandard", true, Some(false), SyncMode::Foreground),
        ("syncStandard", true, Some(true), SyncMode::Background),
    ] {
        let mut request = json!({"op":op,"accountId":"work"});
        request[if standard { "appPassword" } else { "token" }] = json!("fixture");
        if let Some(background) = background {
            request["background"] = json!(background);
        }
        let parsed = serde_json::from_value(request).unwrap();
        let result = app.dispatch(parsed, Arc::default(), |id, access, mode, _| {
            assert_eq!(id, "work");
            assert_eq!(matches!(access, ReplyAccess::Standard { .. }), standard);
            assert!(mode == expected, "{op}");
            Ok(json!("refreshed"))
        });
        assert_eq!(result, Ok(json!("refreshed")));
    }
}

#[test]
fn reply_check_requires_exactly_one_credential_and_the_right_mailbox_kind() {
    let f = Fixture::gmail();
    let request = |fields: Value| {
        let mut input = json!({"op":"checkReplies", "accountId":f.account.id});
        input
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value::<Request>(input)
    };
    for bad in [
        json!({}),
        json!({"token":"fixture","appPassword":"fixture"}),
        json!({"token":"fixture","send":true}),
        json!({"appPassword":"fixture","background":true}),
    ] {
        assert!(request(bad).is_err());
    }
    assert!(matches!(
        request(json!({"token":"fixture"})).unwrap(),
        Request::CheckReplies {
            access: ReplyAccess::Provider { .. },
            ..
        }
    ));
    let wrong = request(json!({"appPassword":"fixture"})).unwrap();
    assert_eq!(f.engine.execute(wrong), Err(Error::WrongAccount));
    f.wire.done();
}

#[test]
fn reply_check_gets_gmail_without_flushing_a_due_send_or_a_local_draft() {
    let mut f = Fixture::gmail();
    let draft = f.draft();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut(&f.account.id)
        .unwrap()
        .queue(&draft, now() - 40)
        .unwrap();
    let other = f.draft();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"reply"}]})),
        get("messages/reply", raw("reply", "Corrected estimate")),
    ]);
    let request = serde_json::from_value(json!({
        "op":"checkReplies", "accountId": f.account.id, "token": "fixture"
    }))
    .unwrap();
    let result = f
        .engine
        .dispatch(request, Arc::default(), |id, access, mode, cancel| {
            assert_eq!(id, f.account.id);
            assert!(matches!(access, ReplyAccess::Provider { token } if token == "fixture"));
            assert!(mode == SyncMode::ReceiveOnly);
            f.engine.background(
                &f.account,
                &mut f.client,
                cancel,
                Instant::now() + Duration::from_secs(20),
                mode,
            )
        })
        .unwrap();
    f.wire.done();
    assert_eq!(result["changed"], 1);
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.message("reply").unwrap().subject, "Corrected estimate");
    assert_eq!(m.outbox().unwrap()[0].state, "queued");
    assert_eq!(m.draft(&other.id).unwrap(), Some(other));
}

#[test]
fn dropped_send_response_survives_restart_and_no_negative_lookup_resends() {
    let mut f = Fixture::gmail();
    let draft = f.draft();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut(&f.account.id)
        .unwrap()
        .queue(&draft, now() - 40)
        .unwrap();
    f.wire.expect([
        Exchange {
            verb: Method::POST,
            suffix: "messages/send",
            reply: Err(Remote::Offline),
        },
        get("profile", json!({"historyId":"21"})),
        get("messages", json!({})),
    ]);
    assert_eq!(f.sync(None), Err(Error::Uncertain));
    f.restart();
    // The first sync after a lost response is reserved for incoming mail.
    f.sync(None).unwrap();
    f.wire.done();
    f.wire.expect([
        get("messages", json!({})),
        get("messages", json!({})),
        get("history", json!({"historyId":"22"})),
    ]);
    f.sync(None).unwrap();
    let sent = f
        .engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .uncertain_sends()
        .unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].draft_id, draft.id);
    f.wire.expect([
        get("messages",json!({"messages":[{"id":"sent1"}]})),
        get("messages/sent1",json!({"id":"sent1","labelIds":["SENT"],"payload":{"headers":[{"name":"From","value":f.account.email},{"name":"Message-ID","value":format!("<{}>",sent[0].internet_id)}]}})),
        get("history",json!({"historyId":"23"})),
    ]);
    f.sync(None).unwrap();
    assert!(
        f.engine
            .lock()
            .unwrap()
            .store
            .mailbox(&f.account.id)
            .unwrap()
            .outbox()
            .unwrap()
            .is_empty()
    );
    f.wire.done();
}

#[test]
fn ambiguous_draft_create_and_a_new_edit_do_not_post_a_second_copy() {
    let mut f = Fixture::gmail();
    let mut draft = f.draft();
    f.wire.expect([
        reply(Method::POST, "drafts", 502, json!({})),
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
        get("drafts", json!({})),
        get("drafts", json!({})),
        get("history", json!({"historyId":"21"})),
    ]);
    f.sync(None).unwrap();
    f.restart();
    draft.body = "Edited locally.".into();
    draft.revision += 1;
    {
        let s = f.engine.lock().unwrap();
        let m = s.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.draft_troubles().unwrap()[0].state, "unconfirmed");
        m.save(&draft, now() - 10).unwrap();
        m.retry_draft(&draft.id).unwrap();
    }
    f.sync(None).unwrap();
    let s = f.engine.lock().unwrap();
    let m = s.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.draft(&draft.id).unwrap().unwrap(), draft);
    assert_eq!(m.draft_troubles().unwrap()[0].state, "unconfirmed");
    f.wire.done();
}

#[test]
fn a_history_gap_rechecks_ids_missing_from_the_new_listing_before_removal() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", raw("filing", "Filing renewal")),
        reply(Method::GET, "history", 404, json!({})),
        get("profile", json!({"historyId":"41"})),
        get("messages", json!({})),
        Exchange {
            verb: Method::GET,
            suffix: "messages/filing",
            reply: Err(Remote::Offline),
        },
        Exchange {
            verb: Method::GET,
            suffix: "messages/filing?format=metadata",
            reply: Err(Remote::Offline),
        },
        get("history", json!({"historyId":"44"})),
        reply(Method::GET, "messages/filing", 404, json!({})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    assert_eq!(f.sync(None), Err(Error::Offline));
    assert_eq!(f.page("filing")["incomplete"], true);
    assert_eq!(f.page("filing")["rows"][0]["threadId"], "filing");
    f.restart();
    assert_eq!(f.sync(None).unwrap()["changed"], 1);
    assert_eq!(f.page("filing")["rows"], json!([]));
    assert_eq!(f.page("filing")["incomplete"], false);
    f.wire.done();
}

#[test]
fn an_unavailable_body_retries_without_losing_the_envelope() {
    let f = Fixture::gmail();
    let mut stub = raw("filing", "Filing renewal");
    stub["raw"] = json!(null);
    let mut envelope = stub.clone();
    envelope["payload"] = json!({"headers":[{"name":"Subject","value":"Filing renewal"}]});
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"filing"}]})),
        get("messages/filing", stub),
        get("messages/filing", envelope),
        get("messages/filing", raw("filing", "Filing renewal")),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.page("renew before")["rows"][0]["threadId"], "filing");
    assert_eq!(f.page("filing")["incomplete"], false);
    f.wire.done();
}

#[test]
fn deleted_provider_draft_preserves_edits_until_explicit_reupload() {
    let mut f = Fixture::gmail();
    let mut draft = f.draft();
    f.wire.expect([
        reply(
            Method::POST,
            "drafts",
            200,
            json!({"id":"abc","message":{"id":"msg1"}}),
        ),
        get("profile", json!({"historyId":"14"})),
        get("messages", json!({})),
        reply(Method::GET, "drafts/abc", 404, json!({})),
        reply(Method::GET, "drafts/abc", 404, json!({})),
        get("history", json!({"historyId":"15"})),
        get("history", json!({"historyId":"16"})),
        reply(
            Method::POST,
            "drafts",
            200,
            json!({"id":"xyz","message":{"id":"msg2"}}),
        ),
        get("history", json!({"historyId":"17"})),
    ]);
    f.sync(None).unwrap();
    draft.revision += 1;
    draft.body.push_str(" Change one.");
    {
        let s = f.engine.lock().unwrap();
        s.store
            .mailbox(&f.account.id)
            .unwrap()
            .save(&draft, now() - 10)
            .unwrap();
    }
    f.sync(None).unwrap();
    f.restart();
    draft.revision += 1;
    draft.body.push_str(" Change two.");
    {
        let s = f.engine.lock().unwrap();
        let mailbox = s.store.mailbox(&f.account.id).unwrap();
        let issues = mailbox.draft_troubles().unwrap();
        assert_eq!(issues[0].state, "missing");
        assert_eq!(issues[0].retry_at, 0);
        mailbox.save(&draft, now() - 7).unwrap();
    }
    f.sync(None).unwrap();
    {
        let s = f.engine.lock().unwrap();
        let mailbox = s.store.mailbox(&f.account.id).unwrap();
        assert_eq!(mailbox.draft(&draft.id).unwrap().unwrap(), draft);
        assert_eq!(mailbox.draft_troubles().unwrap()[0].state, "missing");
        mailbox.retry_draft(&draft.id).unwrap();
    }
    f.sync(None).unwrap();
    let s = f.engine.lock().unwrap();
    let mailbox = s.store.mailbox(&f.account.id).unwrap();
    assert!(mailbox.draft_troubles().unwrap().is_empty());
    assert_eq!(mailbox.draft(&draft.id).unwrap().unwrap(), draft);
    f.wire.done();
}

#[test]
fn draft_fingerprint_and_provider_comparison_agree_on_wire_changes() {
    use spoke_model::Attachment;
    let f = Fixture::gmail();
    let mut draft = f.draft();
    draft.to = "Foo@example.org, other@example.org".into();
    draft.cc = "edit@example.org".into();
    draft.body = "First.\nSecond.".into();
    draft.attachments.push(Attachment {
        name: "report.txt".into(),
        mime: "text/plain".into(),
        data: "YQ==".into(),
    });
    draft.revision += 1;
    let mut s = f.engine.lock().unwrap();
    let mailbox = s.store.mailbox_mut(&f.account.id).unwrap();
    mailbox.save(&draft, now() - 6).unwrap();
    let job = mailbox.claim_draft(now()).unwrap().unwrap();
    let mut copy = draft.clone();
    copy.to = "Other@example.org, FOO@example.org".into();
    copy.body = "First. \r\nSecond.\r\n".into();
    copy.subject = " Review ".into();
    copy.attachments[0].mime = "application/octet-stream".into();
    copy.attachments[0].data = "YQ".into();
    let compare = |copy: &Draft, expected| {
        assert_eq!(spoke_sync::same_draft(&draft, copy), expected);
        assert_eq!(job.wrote_draft(copy), expected);
    };
    compare(&copy, true);
    for edit in 0..6 {
        let mut changed = copy.clone();
        match edit {
            0 => changed.body.push_str("New text"),
            1 => changed.attachments[0].name = "another.txt".into(),
            2 => changed.attachments[0].data = "Yg==".into(),
            3 => changed.cc.clear(),
            4 => changed.bcc = "extra@example.org".into(),
            _ => changed.subject.push('?'),
        }
        compare(&changed, false);
    }
}
