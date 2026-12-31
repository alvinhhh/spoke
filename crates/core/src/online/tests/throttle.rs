//! A provider's pause counts even if the user cancels while its reply arrives.
use super::*;

const PAUSE: i64 = 240;

#[test]
fn interrupted_history_body_retries_across_restart_without_blocking_later_mail() {
    let mut f = Fixture::gmail();
    let history = || {
        get(
            "history?startHistoryId=20",
            json!({
                "historyId":"21", "nextPageToken":"more",
                "history":[{"id":"21","messagesAdded":[
                    {"message":{"id":"early"}},{"message":{"id":"late"}}
                ]}]
            }),
        )
    };
    let interrupted = || Exchange {
        verb: Method::GET,
        suffix: "messages/early",
        reply: Err(Remote::Offline),
    };
    let mut metadata = raw("early", "Original order");
    metadata["raw"] = Value::Null;
    metadata["payload"] = json!({"headers":[{"name":"Subject", "value":"Original order"}]});
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
        history(),
        interrupted(),
        history(),
        interrupted(),
        history(),
        interrupted(),
        get("messages/early", metadata),
        get("messages/late", raw("late", "Revised order")),
        get(
            "history?startHistoryId=20&pageToken=more",
            json!({"historyId":"22"}),
        ),
        get("messages/early", raw("early", "Original order")),
        get("history?startHistoryId=22", json!({"historyId":"23"})),
    ]);
    let refresh = |f: &mut Fixture| {
        f.engine.foreground_page(
            &f.account,
            &mut f.client,
            None,
            &Cancel::default(),
            SyncMode::Foreground,
        )
    };
    refresh(&mut f).unwrap();
    for _ in 0..2 {
        assert_eq!(refresh(&mut f), Err(Error::Offline));
        assert!(f.page("order")["rows"].as_array().unwrap().is_empty());
        f.restart();
    }
    assert_eq!(refresh(&mut f).unwrap()["more"], true);
    assert_eq!(f.page("original order")["rows"][0]["threadId"], "early");
    assert_eq!(f.page("revised order")["rows"][0]["threadId"], "late");
    f.restart();
    refresh(&mut f).unwrap();
    assert_eq!(f.page("renew before")["rows"].as_array().unwrap().len(), 2);
    assert_eq!(refresh(&mut f).unwrap()["incomplete"], false);
    f.wire.done();
}

/// Cancels at the moment a 429 arrives, before the engine can look at the reply.
struct Interrupted {
    wire: TransportFixture,
    cancel: Option<Cancel>,
}
impl Transport for Interrupted {
    fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
        let reply = self.wire.execute(request)?;
        if reply.status == 429
            && let Some(cancel) = &self.cancel
        {
            cancel.store(true, Ordering::Release);
        }
        Ok(reply)
    }
}

fn saved<T: serde::de::DeserializeOwned>(f: &Fixture, key: &str) -> Option<T> {
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    m.get(key).unwrap()
}
fn count(f: &Fixture) -> i64 {
    let state = f.engine.lock().unwrap();
    state.store.mailbox(&f.account.id).unwrap().count().unwrap()
}
/// One page and its recorded outcome, like `Engine::online` once it has a client.
fn pull<T: Transport>(f: &Fixture, client: &Client<T>, cancel: &Cancel) -> Result<Value> {
    let result = f.engine.pull(&f.account, client, None, cancel);
    let id = &f.account.id;
    let mut state = f.engine.lock().unwrap();
    let generation = state.store.mailbox(id).unwrap().generation.clone();
    record_result(&mut state, id, &generation, &result).unwrap();
    result
}
/// The real commands. This account has no saved subject, so without a pause they
/// are refused as unauthorized. In neither case can they reach a network.
fn assert_commands(f: &Fixture, expected: Error) {
    for op in ["sync", "backgroundSync", "checkReplies"] {
        let command = json!({"op":op,"accountId":f.account.id,"token":""});
        let result = f.engine.execute(serde_json::from_value(command).unwrap());
        assert_eq!(result, Err(expected), "{op}");
    }
}

fn throttled_page_waits_and_resumes(cancelled: bool) {
    let mut f = Fixture::gmail();
    let listing = || {
        get(
            "messages?pageToken=a",
            json!({"messages":[{"id":"early"},{"id":"late"}]}),
        )
    };
    let early = || get("messages/early", raw("early", "Early"));
    f.wire.expect([
        get("profile", json!({"emailAddress":f.account.email})),
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"a"})),
        listing(),
        early(),
        Exchange {
            verb: Method::GET,
            suffix: "messages/late",
            reply: Ok(Response {
                status: 429,
                body: b"{}".to_vec(),
                retry_after: Some(PAUSE as u64),
            }),
        },
    ]);
    let cancel = Cancel::default();
    let transport = Interrupted {
        wire: TransportFixture(f.wire.clone()),
        cancel: cancelled.then(|| cancel.clone()),
    };
    let client =
        Client::with_transport_bound(f.account.clone(), transport, "google-subject-1").unwrap();
    pull(&f, &client, &cancel).unwrap();
    let cursor: Value = saved(&f, "sync").unwrap();

    let before = now();
    let expected = if cancelled {
        Error::Cancelled
    } else {
        Error::RateLimited
    };
    assert_eq!(pull(&f, &client, &cancel), Err(expected));
    f.wire.done();
    let until: i64 = saved(&f, "retryAfter").expect("the pause was lost");
    assert!((before + PAUSE..=now() + PAUSE).contains(&until));
    assert_eq!(saved::<Value>(&f, "sync").unwrap(), cursor);
    assert_eq!(count(&f), 0);

    // Asking again neither gets through nor extends the pause, even after a restart.
    assert_commands(&f, Error::RateLimited);
    f.restart();
    assert_commands(&f, Error::RateLimited);
    assert_eq!(saved::<i64>(&f, "retryAfter"), Some(until));
    assert_eq!(saved::<Value>(&f, "sync").unwrap(), cursor);

    // The time is up. The same page is read again, now in full.
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .set("retryAfter", &(now() - 1))
        .unwrap();
    assert_commands(&f, Error::Unauthorized);
    f.wire.expect([
        listing(),
        early(),
        get("messages/late", raw("late", "Late")),
    ]);
    pull(&f, &client, &Cancel::default()).unwrap();
    f.wire.done();
    assert_eq!(count(&f), 2);
    assert_eq!(saved::<i64>(&f, "retryAfter"), None);
}

#[test]
fn cancelling_as_a_throttle_arrives_still_keeps_the_pause() {
    throttled_page_waits_and_resumes(true);
}

#[test]
fn a_throttled_message_pauses_the_mailbox_and_resumes_the_same_page() {
    throttled_page_waits_and_resumes(false);
}

fn spent(f: &Fixture, at: i64, units: usize) {
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .set("gmailReads", &[(at, units)])
        .unwrap();
}

#[test]
fn a_read_budget_survives_restart_without_moving_the_cursor_or_pausing_sends() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"older"})),
    ]);
    f.sync(None).unwrap();
    let cursor = saved::<Value>(&f, "sync").unwrap();
    let at = now();
    spent(&f, at, 4320);
    let waiting = json!({"changed":0,"incomplete":true,"more":false,"resumeAt":at + 60});
    assert_eq!(f.sync(None).unwrap(), waiting);
    f.restart();
    assert_eq!(f.wake_page().unwrap(), waiting);
    assert_eq!(saved::<Value>(&f, "sync").unwrap(), cursor);
    assert_eq!(saved::<i64>(&f, "retryAfter"), None);
    assert_commands(&f, Error::Unauthorized);
    f.wire.done();

    spent(&f, now() - 60, 4320);
    f.wire.expect([
        get("messages?pageToken=older", json!({"messages":[{"id":"m"}]})),
        get("messages/m", raw("m", "First page after restart")),
    ]);
    let result = f.sync(None).unwrap();
    assert!(result.get("resumeAt").is_none());
    assert_eq!(count(&f), 1);
    let reads = saved::<Vec<(i64, usize)>>(&f, "gmailReads").unwrap();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].1, 68);
    f.wire.done();
}

#[test]
fn an_optional_sender_lookup_cannot_lose_its_pause_to_a_successful_page() {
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
    let before = now();
    let result = f
        .engine
        .refresh_senders(&f.account, &generation, before, || {
            Err(Remote::RateLimited {
                retry_after: PAUSE as u64,
            })
        });
    assert_eq!(result, Err(Error::RateLimited));
    record_result(
        &mut f.engine.lock().unwrap(),
        id,
        &generation,
        &Ok(json!({})),
    )
    .unwrap();
    assert!(saved::<i64>(&f, "retryAfter").unwrap() >= before + PAUSE);
    assert_commands(&f, Error::RateLimited);
}

#[test]
fn exiting_after_dispatch_keeps_the_reserved_reads_until_expiry() {
    let mut f = Fixture::gmail();
    let at = now();
    spent(&f, at, 3300);
    {
        let state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        let reads = gmail_budget::Reads::load(mailbox, at).unwrap();
        assert_eq!(reads.resume_at(16), None);
        reads.reserve(mailbox, 16, at).unwrap();
    }
    // Simulate termination after dispatch, before the page returns.
    f.restart();
    assert_eq!(f.sync(None).unwrap()["resumeAt"], at + 60);
    assert!(saved::<Value>(&f, "sync").is_none());
    f.wire.done();
}

fn inbox_checked_at(f: &Fixture) -> Value {
    let status = f
        .engine
        .execute(Request::Status {
            account_id: f.account.id.clone(),
        })
        .unwrap();
    status.get("inboxCheckedAt").unwrap().clone()
}

// Make a same-second rewrite observable without sleeping or moving the cursors.
fn backdate_inbox_check(f: &Fixture) -> i64 {
    let mut sync = saved::<Value>(f, "sync").unwrap();
    let earlier = sync["inbox_checked_at"].as_i64().unwrap() - 300;
    sync["inbox_checked_at"] = json!(earlier);
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .set("sync", &sync)
        .unwrap();
    assert_eq!(inbox_checked_at(f), earlier);
    earlier
}

#[test]
fn interrupted_listing_allows_a_fresh_history_check_on_the_next_wake() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"old"})),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"21","nextPageToken":"recent"}),
        ),
        Exchange {
            verb: Method::GET,
            suffix: "messages?pageToken=old",
            reply: Err(Remote::WindowClosed),
        },
        get(
            "history?startHistoryId=20&pageToken=recent",
            json!({
                "historyId":"21","history":[{"id":"21","messages":[{"id":"arrival"}]}]
            }),
        ),
        get("messages/arrival", raw("arrival", "An arrival")),
        get("messages?pageToken=old", json!({})),
    ]);
    assert_eq!(inbox_checked_at(&f), Value::Null);
    let before = now();
    f.sync(None).unwrap();
    assert!((before..=now()).contains(&inbox_checked_at(&f).as_i64().unwrap()));

    let earlier = backdate_inbox_check(&f);
    f.wake_page().unwrap();
    assert_eq!(inbox_checked_at(&f), earlier);
    assert_eq!(f.wake_page(), Err(Error::Cancelled));
    assert_eq!(inbox_checked_at(&f), earlier);
    f.restart();
    assert_eq!(inbox_checked_at(&f), earlier);

    let before = now();
    assert_eq!(f.wake_page().unwrap()["changed"], 1);
    assert_eq!(count(&f), 1);
    assert!((before..=now()).contains(&inbox_checked_at(&f).as_i64().unwrap()));

    let earlier = backdate_inbox_check(&f);
    f.wake_page().unwrap();
    assert_eq!(inbox_checked_at(&f), earlier);
    f.wire.done();
}

#[test]
fn gmail_search_and_failed_history_preserve_the_last_inbox_check() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
        get("messages", json!({})),
        Exchange {
            verb: Method::GET,
            suffix: "history?startHistoryId=20",
            reply: Err(Remote::Offline),
        },
        get("history?startHistoryId=20", json!({"historyId":"21"})),
    ]);
    f.sync(None).unwrap();
    let earlier = backdate_inbox_check(&f);
    f.sync(Some("renewal")).unwrap();
    assert_eq!(inbox_checked_at(&f), earlier);
    assert_eq!(f.sync(None), Err(Error::Offline));
    assert_eq!(inbox_checked_at(&f), earlier);

    let before = now();
    f.sync(None).unwrap();
    f.restart();
    assert!((before..=now()).contains(&inbox_checked_at(&f).as_i64().unwrap()));
    f.wire.done();
}

#[test]
fn a_gap_repair_waits_for_its_own_quota_and_survives_a_restart() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"missing"}]})),
        get("messages/missing", raw("missing", "Check me")),
        reply(Method::GET, "history", 404, json!({})),
    ]);
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    let repair = |f: &Fixture| {
        f.engine
            .recover_one(&f.account.id, &f.client, &Cancel::default())
    };
    spent(&f, now(), 4780);
    assert_eq!(repair(&f).unwrap(), (0, true));
    assert_eq!(count(&f), 1);
    f.restart();
    spent(&f, now() - 61, 4780);
    f.wire
        .expect([reply(Method::GET, "messages/missing", 404, json!({}))]);
    assert_eq!(repair(&f).unwrap().0, 1);
    assert_eq!(count(&f), 0);
    assert!(saved::<Vec<(i64, usize)>>(&f, "gmailReads").unwrap()[0].1 >= 80);
    f.wire.done();
}
