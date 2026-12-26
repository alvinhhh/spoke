use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use spoke_store::View;
use spoke_sync::{Method, Request as WireRequest, Response};

const SUBJECT: &str = "search-owner";
const EMAIL: &str = "owner@example.org";
const QUERY: &str = "filing renewal";
const KEY: [u8; 32] = [43; 32];

fn mailbox() -> (tempfile::TempDir, Engine, Account) {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    let profile = spoke_sync::Profile {
        id: SUBJECT.into(),
        email: EMAIL.into(),
        name: "Owner".into(),
    };
    let account = engine
        .accept_profile(Provider::Gmail, profile, None, &Arc::default())
        .unwrap();
    (dir, engine, serde_json::from_value(account).unwrap())
}

struct Gmail<F>(F);

impl<F> Transport for Gmail<F>
where
    F: Fn(Option<&str>) -> spoke_sync::Result<Value> + Send + Sync,
{
    fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
        assert_eq!(request.method(), Method::GET);
        let url = request.url();
        let body = match url.path() {
            "/v1/userinfo" => json!({"sub":SUBJECT}),
            "/gmail/v1/users/me/profile" => json!({"emailAddress":EMAIL,"historyId":"20"}),
            "/gmail/v1/users/me/messages" => {
                let params = url.query_pairs().collect::<BTreeMap<_, _>>();
                if let Some(query) = params.get("q") {
                    assert_eq!(query, QUERY);
                    (self.0)(params.get("pageToken").map(|s| s.as_ref()))?
                } else {
                    assert!(!params.contains_key("pageToken"));
                    json!({"messages":[],"nextPageToken":"older-mail"})
                }
            }
            "/gmail/v1/users/me/messages/notice" => {
                let raw = "From: Notices <notices@example.org>\r\n\
                    To: owner@example.org\r\nSubject: Filing reminder\r\n\
                    Message-ID: <notice@example.org>\r\n\r\nRenewal due Friday.\r\n";
                json!({"id":"notice","threadId":"filing","internalDate":"1712000000000",
                    "labelIds":["CATEGORY_PROMOTIONS"],"historyId":"21",
                    "raw":URL_SAFE_NO_PAD.encode(raw)})
            }
            other => panic!("unexpected request {other}"),
        };
        Ok(Response {
            status: 200,
            body: serde_json::to_vec(&body).unwrap(),
            retry_after: None,
        })
    }
}

fn client<F>(account: &Account, search: F) -> Client<Gmail<F>>
where
    F: Fn(Option<&str>) -> spoke_sync::Result<Value> + Send + Sync,
{
    Client::with_transport_bound(account.clone(), Gmail(search), SUBJECT).unwrap()
}

#[test]
fn archived_renewal_on_a_later_search_page_survives_restart_mid_backfill() {
    let (dir, engine, account) = mailbox();
    let client = client(&account, |token| match token {
        None => Ok(json!({"messages":[],"nextPageToken":"more-hits"})),
        Some("more-hits") => Ok(json!({"messages":[{"id":"notice"}]})),
        other => panic!("wrong search continuation {other:?}"),
    });
    let list = |engine: &Engine, query: &str| {
        engine
            .execute(Request::List {
                account_id: Some(account.id.clone()),
                query: Some(query.into()),
                view: Some(View::Important),
                limit: None,
                offset: None,
            })
            .unwrap()
    };
    let sync = |engine: &Engine| {
        let state = engine.lock().unwrap();
        let m = state.store.mailbox(&account.id).unwrap();
        m.get::<Value>("sync").unwrap().unwrap()
    };
    let cancel = Arc::default();
    let page = engine.pull(&account, &client, None, &cancel).unwrap();
    assert_eq!(page["more"], true);
    let checkpoint = sync(&engine);
    let search = |engine: &Engine| {
        engine
            .pull(&account, &client, Some(QUERY.into()), &cancel)
            .unwrap()
    };
    assert_eq!(search(&engine)["more"], true);
    assert_eq!(list(&engine, QUERY)["rows"], json!([]));
    drop(engine);
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(search(&engine)["more"], false);
    assert_eq!(sync(&engine), checkpoint);
    assert_eq!(list(&engine, "")["rows"], json!([]));
    let found = list(&engine, QUERY);
    assert_eq!(found["incomplete"], true);
    assert_eq!(found["rows"].as_array().unwrap().len(), 1);
    let row = &found["rows"][0];
    assert_eq!(row["accountId"], account.id);
    assert_eq!(row["threadId"], "filing");
    assert_eq!(row["folder"], "archive");
    assert_eq!(row["category"], "newsletters");
    drop(engine);
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(list(&engine, QUERY)["rows"], found["rows"]);
    assert_eq!(sync(&engine), checkpoint);
}

#[test]
fn a_late_search_cannot_write_mail_a_cursor_or_a_throttle_to_a_readded_account() {
    for reply in [
        Ok(json!({"messages":[{"id":"notice"}],"nextPageToken":"old-page"})),
        Err(Remote::RateLimited { retry_after: 180 }),
    ] {
        let (_dir, engine, account) = mailbox();
        let client = client(&account, |_| {
            // Swap stores inside the transport to exercise the commit guard
            // independently of the account lease held by a foreground sync.
            let mut state = engine.local.try_lock().unwrap();
            state.store.remove(&account.id, true).unwrap();
            state.store.register(account.clone()).unwrap();
            reply.clone()
        });
        let before = engine.version.load(Ordering::Acquire);
        let result = engine.pull(&account, &client, Some(QUERY.into()), &Arc::default());
        assert_eq!(result, Err(Error::WrongAccount));
        let state = engine.lock().unwrap();
        let m = state.store.mailbox(&account.id).unwrap();
        assert_eq!(m.count().unwrap(), 0);
        assert_eq!(m.get::<Value>("remoteSearch").unwrap(), None);
        assert_eq!(m.get::<i64>("retryAfter").unwrap(), None);
        assert_eq!(state.changes(before)["version"], before);
    }
}
