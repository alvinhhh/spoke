//! Deterministic provider exchanges over the actual scheduler, store and adapter.
//! Unlisted requests fail the test. The transport has no network fallback.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use spoke_model::Draft;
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
        let call = self
            .0
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        assert_eq!(request.method(), &call.verb);
        assert_eq!(request.url().host_str(), Some("gmail.googleapis.com"));
        assert_eq!(
            request.url().path(),
            format!("/gmail/v1/users/me/{}", call.suffix)
        );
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
        let client =
            Client::with_transport_bound(account.clone(), TransportFixture(wire.clone()), email)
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
        get("messages", json!({})),
        get("messages", json!({})),
        Exchange {
            verb: Method::POST,
            suffix: "messages/send",
            reply: Err(Remote::Offline),
        },
        get("messages", json!({})),
        get("messages", json!({})),
        get("profile", json!({"historyId":"22"})),
        get("messages", json!({})),
    ]);
    assert_eq!(f.sync(None), Err(Error::Uncertain));
    f.restart();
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
        get("messages/sent1",json!({"id":"sent1","labelIds":["SENT"],"payload":{"headers":[{"name":"Message-ID","value":format!("<{}>",sent[0].internet_id)}]}})),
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
