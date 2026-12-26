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

// Optional status of an unreadable raw part. Metadata remains available.
struct Gmail<F>(F, Option<u16>);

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
            "/gmail/v1/users/me/messages/busy" => {
                return Ok(Response {
                    status: 503,
                    retry_after: None,
                    body: vec![],
                });
            }
            path @ ("/gmail/v1/users/me/messages/first" | "/gmail/v1/users/me/messages/last") => {
                let id = path.rsplit('/').next().unwrap();
                let raw = format!(
                    "From: Sender <sender@example.org>\r\nSubject: Filing renewal\r\nMessage-ID: <{id}@example.org>\r\n\r\nDue today.\r\n"
                );
                json!({"id":id,"threadId":id,"internalDate":"1712000000000",
                    "labelIds":["INBOX"],"historyId":"19","raw":URL_SAFE_NO_PAD.encode(raw)})
            }
            "/gmail/v1/users/me/messages/notice" if self.1.is_some() => {
                match url
                    .query_pairs()
                    .find(|(k, _)| k == "format")
                    .unwrap()
                    .1
                    .as_ref()
                {
                    "raw" if self.1 == Some(0) => return Err(Remote::Offline),
                    "raw" => {
                        return Ok(Response {
                            status: self.1.unwrap(),
                            retry_after: None,
                            body: br#"{"id":"notice","raw":"!"}"#.to_vec(),
                        });
                    }
                    "metadata" => {
                        json!({"id":"notice","threadId":"filing","internalDate":"1712000000000",
                        "labelIds":["CATEGORY_PROMOTIONS"],"historyId":"21",
                        "payload":{"headers":[
                            {"name":"From","value":"Notices <notices@example.org>"},
                            {"name":"Subject","value":"Filing reminder"},
                            {"name":"Message-ID","value":"<notice@example.org>"}
                        ]}})
                    }
                    _ => panic!("unexpected Gmail format"),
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
    Client::with_transport_bound(account.clone(), Gmail(search, None), SUBJECT).unwrap()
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

#[test]
fn a_provider_match_survives_a_missing_body_until_search_or_content_replaces_it() {
    let (dir, engine, account) = mailbox();
    let hits = |_: Option<&str>| Ok(json!({"messages":[{"id":"notice"}]}));
    let unavailable =
        Client::with_transport_bound(account.clone(), Gmail(hits, Some(200)), SUBJECT).unwrap();
    let cancel = Arc::default();
    let found = engine
        .pull(&account, &unavailable, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(found["incomplete"], true);
    let list = |engine: &Engine, query: &str| {
        engine
            .execute(Request::List {
                account_id: None,
                query: Some(query.into()),
                view: Some(View::Important),
                limit: None,
                offset: None,
            })
            .unwrap()
    };
    let result = list(&engine, QUERY);
    assert_eq!(result["incomplete"], true);
    let hit = &result["rows"][0]["searchMatch"];
    assert_eq!(result["rows"][0]["threadId"], "filing");
    assert_eq!(hit["messageId"], "notice");
    assert_eq!(hit["field"], "provider");
    assert_eq!(hit["text"], "Gmail match · Message text unavailable");
    assert_eq!(hit["highlights"], json!([]));
    assert!(hit.get("bodyRange").is_none());
    assert_eq!(list(&engine, "renewal")["rows"], json!([]));
    drop(engine);
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(list(&engine, QUERY)["rows"], result["rows"]);
    let empty = client(&account, |_| Ok(json!({"messages":[]})));
    engine
        .pull(&account, &empty, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(list(&engine, QUERY)["rows"], json!([]));
    engine
        .pull(&account, &unavailable, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(list(&engine, QUERY)["rows"], result["rows"]);
    engine
        .pull(
            &account,
            &client(&account, hits),
            Some(QUERY.into()),
            &cancel,
        )
        .unwrap();
    let full = list(&engine, "renewal");
    assert_eq!(full["rows"].as_array().unwrap().len(), 1);
    assert_eq!(full["rows"][0]["searchMatch"]["field"], "body");
    assert_eq!(full["rows"][0]["searchMatch"]["messageId"], "notice");
}

#[test]
fn search_transfer_failure_does_not_downgrade_a_verified_cached_message() {
    let (_dir, engine, account) = mailbox();
    let hits = |_: Option<&str>| Ok(json!({"messages":[{"id":"notice"}]}));
    let cancel = Arc::default();
    engine
        .pull(
            &account,
            &client(&account, hits),
            Some(QUERY.into()),
            &cancel,
        )
        .unwrap();
    let before = engine
        .lock()
        .unwrap()
        .store
        .mailbox(&account.id)
        .unwrap()
        .message("notice")
        .unwrap();
    assert!(before.body.contains("Renewal due Friday"));
    let broken =
        Client::with_transport_bound(account.clone(), Gmail(hits, Some(500)), SUBJECT).unwrap();
    let found = engine
        .pull(&account, &broken, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(found["incomplete"], false);
    assert_eq!(found["changed"], 0);
    let state = engine.lock().unwrap();
    let m = state.store.mailbox(&account.id).unwrap();
    let after = m.message("notice").unwrap();
    assert_eq!(after, before);
    assert!(!spoke_sync::body_unavailable(&after));
    let checkpoint = m.get::<Search>("remoteSearch").unwrap().unwrap();
    assert_eq!(checkpoint.hits, 1);
    assert!(!checkpoint.limited);
    let mut candidate = after.clone();
    candidate.labels.push(spoke_sync::BODY_UNAVAILABLE.into());
    assert!(cached_revision(m, &candidate).unwrap());
    for change in [
        |m: &mut spoke_model::Message| m.revision.clear(),
        |m: &mut spoke_model::Message| m.revision = "22".into(),
        |m: &mut spoke_model::Message| m.folder = "drafts".into(),
        |m: &mut spoke_model::Message| m.thread_id = "another".into(),
        |m: &mut spoke_model::Message| m.internet_id = "<other@example.org>".into(),
        |m: &mut spoke_model::Message| m.account_id = "other".into(),
    ] {
        let mut altered = candidate.clone();
        change(&mut altered);
        assert!(!cached_revision(m, &altered).unwrap());
    }
}

#[test]
fn a_broken_body_transfer_can_use_headers_but_a_failed_search_cannot() {
    let (_dir, engine, account) = mailbox();
    let cancel = Arc::default();
    for code in [401, 429, 500, 503, 0] {
        let hits = |_: Option<&str>| Ok(json!({"messages":[{"id":"notice"}]}));
        let transport = Gmail(hits, Some(code));
        let wire = Client::with_transport_bound(account.clone(), transport, SUBJECT).unwrap();
        let result = engine.pull(&account, &wire, Some(QUERY.into()), &cancel);
        if code == 401 || code == 429 {
            assert!(result.is_err());
            assert_eq!(
                engine
                    .lock()
                    .unwrap()
                    .store
                    .mailbox(&account.id)
                    .unwrap()
                    .count()
                    .unwrap(),
                0
            );
            continue;
        }
        assert_eq!(result.unwrap()["incomplete"], true);
        let list = engine
            .execute(Request::List {
                account_id: Some(account.id.clone()),
                query: Some(QUERY.into()),
                view: None,
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(list["rows"][0]["searchMatch"]["messageId"], "notice");
    }
    let wire = client(&account, |_| Err(Remote::Offline));
    assert_eq!(
        engine.pull(&account, &wire, Some(QUERY.into()), &cancel),
        Err(Error::Offline)
    );
    let state = engine.lock().unwrap();
    let m = state.store.mailbox(&account.id).unwrap();
    assert_eq!(m.get::<Search>("remoteSearch").unwrap().unwrap().hits, 1);
}

#[test]
fn a_cancelled_search_respects_backoff_and_preserves_the_previous_page() {
    let (_dir, engine, account) = mailbox();
    let cancel = Cancel::default();
    let first = client(&account, |_| {
        Ok(json!({"messages":[],"nextPageToken":"older-page"}))
    });
    engine
        .pull(&account, &first, Some(QUERY.into()), &cancel)
        .unwrap();
    let start = now();
    for response in [
        Ok(json!({"messages":[]})),
        Err(Remote::RateLimited { retry_after: 180 }),
    ] {
        cancel.store(false, Ordering::Release);
        let late = client(&account, |next| {
            assert_eq!(next, Some("older-page"));
            cancel.store(true, Ordering::Release);
            response.clone()
        });
        assert_eq!(
            engine.pull(&account, &late, Some(QUERY.into()), &cancel),
            Err(Error::Cancelled)
        );
        let state = engine.lock().unwrap();
        let m = state.store.mailbox(&account.id).unwrap();
        assert_eq!(
            m.get::<Search>("remoteSearch")
                .unwrap()
                .unwrap()
                .next
                .as_deref(),
            Some("older-page")
        );
        assert_eq!(
            m.get::<i64>("retryAfter")
                .unwrap()
                .is_some_and(|t| t >= start + 180),
            response.is_err()
        );
    }
}

#[test]
fn a_deferred_search_resumes_before_the_provider_cursor_even_after_restart() {
    for with_cursor in [false, true] {
        let (dir, engine, account) = mailbox();
        let next = with_cursor.then_some("more-hits");
        {
            let state = engine.lock().unwrap();
            let m = state.store.mailbox(&account.id).unwrap();
            m.set("incomplete", &false).unwrap();
            m.set(
                "remoteSearch",
                &json!({"query":QUERY,"limited":false,"hits":1,"next":next,"deferred":["notice"]}),
            )
            .unwrap();
        }
        drop(engine);
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let list = || {
            engine
                .execute(Request::List {
                    account_id: Some(account.id.clone()),
                    query: Some(QUERY.into()),
                    view: None,
                    limit: None,
                    offset: None,
                })
                .unwrap()
        };
        assert_eq!(list()["incomplete"], true);
        let pending = client(&account, |_| {
            panic!("must not repeat or advance the provider list")
        });
        let resumed = engine
            .pull(&account, &pending, Some(QUERY.into()), &Arc::default())
            .unwrap();
        assert_eq!(resumed["more"], with_cursor);
        assert_eq!(resumed["changed"], 1);
        assert_eq!(list()["rows"][0]["threadId"], "filing");
        assert_eq!(list()["incomplete"], with_cursor);
        let search = engine
            .lock()
            .unwrap()
            .store
            .mailbox(&account.id)
            .unwrap()
            .get::<Search>("remoteSearch")
            .unwrap()
            .unwrap();
        assert!(search.deferred.is_empty());
        assert_eq!(search.hits, 2);
        assert_eq!(search.next.as_deref(), next);
        if with_cursor {
            let final_page = client(&account, |token| {
                assert_eq!(token, Some("more-hits"));
                Ok(json!({"messages":[]}))
            });
            let done = engine
                .pull(&account, &final_page, Some(QUERY.into()), &Arc::default())
                .unwrap();
            assert_eq!(done["more"], false);
            assert_eq!(list()["incomplete"], false);
        }
    }
}

#[test]
fn deferred_results_do_not_leak_into_another_query_or_consume_a_failing_cursor() {
    let (_dir, engine, account) = mailbox();
    let checkpoint =
        json!({"query":QUERY,"hits":0,"next":"still-needed","deferred":["notice"],"limited":false});
    let cursor = || {
        engine
            .lock()
            .unwrap()
            .store
            .mailbox(&account.id)
            .unwrap()
            .get::<Value>("remoteSearch")
            .unwrap()
            .unwrap()
    };
    engine
        .lock()
        .unwrap()
        .store
        .mailbox(&account.id)
        .unwrap()
        .set("remoteSearch", &checkpoint)
        .unwrap();
    let denied = Client::with_transport_bound(
        account.clone(),
        Gmail(|_: Option<&str>| panic!("unexpected advance"), Some(401)),
        SUBJECT,
    )
    .unwrap();
    assert_eq!(
        engine.pull(&account, &denied, Some(QUERY.into()), &Arc::default()),
        Err(Error::Unauthorized)
    );
    assert_eq!(cursor(), checkpoint);
    let other = json!({"query":"other","next":"unrelated","hits":1,"deferred":["other-message"],"retry":["other-retry"]});
    engine
        .lock()
        .unwrap()
        .store
        .mailbox(&account.id)
        .unwrap()
        .set("remoteSearch", &other)
        .unwrap();
    let fresh = client(&account, |token| {
        assert_eq!(token, None);
        Ok(json!({"messages":[]}))
    });
    engine
        .pull(&account, &fresh, Some(QUERY.into()), &Arc::default())
        .unwrap();
    assert!(cursor()["deferred"].is_null());
    assert!(cursor()["retry"].is_null());
    assert_eq!(cursor()["hits"], 0);
}

#[test]
fn a_failing_item_retries_after_its_siblings_and_later_pages_across_a_restart() {
    let (dir, engine, account) = mailbox();
    let cancel = Arc::default();
    let list = |engine: &Engine| {
        engine
            .execute(Request::List {
                account_id: Some(account.id.clone()),
                query: Some(QUERY.into()),
                view: None,
                limit: None,
                offset: None,
            })
            .unwrap()
    };
    engine
        .lock()
        .unwrap()
        .store
        .mailbox(&account.id)
        .unwrap()
        .set("incomplete", &false)
        .unwrap();
    let initial = client(&account, |token| {
        assert_eq!(token, None);
        Ok(
            json!({"messages":[{"id":"first"},{"id":"busy"},{"id":"last"}],"nextPageToken":"second"}),
        )
    });
    let first = engine
        .pull(&account, &initial, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(first["changed"], 2);
    assert_eq!(first["more"], true);
    assert_eq!(first["incomplete"], true);
    assert_eq!(list(&engine)["rows"].as_array().unwrap().len(), 2);
    drop(engine);
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    let next = client(&account, |token| {
        assert_eq!(token, Some("second"));
        Ok(json!({"messages":[{"id":"notice"}]}))
    });
    let second = engine
        .pull(&account, &next, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(second["more"], true);
    assert_eq!(second["changed"], 1);
    assert!(second["limited"].is_null());
    assert_eq!(list(&engine)["incomplete"], true);
    drop(engine);
    let engine = Engine::open(dir.path(), &KEY).unwrap();
    let retry = client(&account, |_| panic!("must retry only the failed message"));
    let last = engine
        .pull(&account, &retry, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(last["more"], false);
    assert_eq!(last["limited"], true);
    assert_eq!(last["incomplete"], true);
    let rows = list(&engine);
    assert_eq!(rows["rows"].as_array().unwrap().len(), 3);
    assert_eq!(rows["incomplete"], true);
    // An explicit new search replaces the error, including a now deleted hit.
    let fresh = client(&account, |token| {
        assert_eq!(token, None);
        Ok(json!({"messages":[]}))
    });
    let result = engine
        .pull(&account, &fresh, Some(QUERY.into()), &cancel)
        .unwrap();
    assert_eq!(result["more"], false);
    assert_eq!(result["incomplete"], false);
    assert_eq!(list(&engine)["incomplete"], false);
}

#[test]
fn a_deferred_item_that_fails_does_not_consume_the_next_page() {
    let (_dir, engine, account) = mailbox();
    let cursor = json!({"query":QUERY, "next":"page-two", "deferred":["busy"],"hits":1});
    engine
        .lock()
        .unwrap()
        .store
        .mailbox(&account.id)
        .unwrap()
        .set("remoteSearch", &cursor)
        .unwrap();
    let wire = client(&account, |_| {
        panic!("resume single message before the next page")
    });
    let page = engine
        .pull(&account, &wire, Some(QUERY.into()), &Arc::default())
        .unwrap();
    assert_eq!(page["more"], true);
    let state = engine.lock().unwrap();
    let search = state
        .store
        .mailbox(&account.id)
        .unwrap()
        .get::<Search>("remoteSearch")
        .unwrap()
        .unwrap();
    assert_eq!(search.next.as_deref(), Some("page-two"));
    assert!(search.deferred.is_empty());
    assert_eq!(search.retry, ["busy"]);
    assert!(!search.limited);
}

#[test]
fn a_retry_that_succeeds_clears_incomplete_and_an_expired_cursor_retires_old_failures() {
    for expired in [false, true] {
        let (_dir, engine, account) = mailbox();
        let next = expired.then_some("old");
        let failed = if expired { "stale" } else { "notice" };
        let cursor = json!({"query":QUERY, "next":next, "retry":[failed], "hits":0});
        engine
            .lock()
            .unwrap()
            .store
            .mailbox(&account.id)
            .unwrap()
            .set("remoteSearch", &cursor)
            .unwrap();
        let wire = client(&account, |token| {
            assert!(expired);
            match token {
                Some("old") => Err(Remote::Expired),
                None => Ok(json!({"messages":[{"id":"notice"}]})),
                _ => unreachable!(),
            }
        });
        let result = engine
            .pull(&account, &wire, Some(QUERY.into()), &Arc::default())
            .unwrap();
        assert_eq!(result["more"], false);
        assert_eq!(result["incomplete"], false);
        assert_eq!(result["changed"], 1);
    }
}

#[test]
fn an_outage_cannot_grow_the_retry_checkpoint_without_bound() {
    let mut search = Search::default();
    let ids: Vec<_> = (0..spoke_sync::MAX_SEARCH_IDS)
        .map(|i| i.to_string())
        .collect();
    let mut page = spoke_model::Page::default();
    search.remember_failures(&page, &ids);
    search.remember_failures(&page, &ids);
    assert_eq!(search.retry, ids);
    assert!(!search.limited);
    page.removed.push("0".to_owned());
    search.remember_failures(&page, &["next".into()]);
    assert!(!search.limited);
    assert!(!search.retry.contains(&"0".to_owned()));
    assert_eq!(search.retry.last().unwrap(), "next");
    search.remember_failures(&page, &["overflow".into()]);
    assert!(search.limited);
    assert_eq!(search.retry.len(), spoke_sync::MAX_SEARCH_IDS);
}
