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
    let mut cursor: Value = saved(&f, "sync").unwrap();
    assert_eq!(cursor["gmail_history"]["listed"], 1);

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
    // Only the reserved listing turn changes, even if cancellation wins.
    cursor["gmail_history"]["listed"] = json!(2);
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

#[test]
fn interrupted_foreground_listings_yield_to_history_after_three_attempts() {
    for throttled in [true, false] {
        let mut f = Fixture::gmail();
        f.wire.expect([
            get("profile", json!({"historyId":"20"})),
            get("messages", json!({"nextPageToken":"older"})),
        ]);
        f.sync(None).unwrap();
        let mut cursor = saved::<Value>(&f, "sync").unwrap();
        assert_eq!(cursor["gmail_history"]["listed"], 1);

        for listed in [2, 3] {
            let path = "messages?pageToken=older";
            if throttled {
                f.wire.expect([reply(Method::GET, path, 429, json!({}))]);
                assert_eq!(f.sync(None), Err(Error::RateLimited));
            } else {
                f.wire.expect([Exchange {
                    verb: Method::GET,
                    suffix: path,
                    reply: Err(Remote::WindowClosed),
                }]);
                assert_eq!(f.sync(None), Err(Error::Cancelled));
            }
            f.restart();
            cursor["gmail_history"]["listed"] = json!(listed);
            assert_eq!(saved::<Value>(&f, "sync").unwrap(), cursor);
            if throttled {
                assert_commands(&f, Error::RateLimited);
                let state = f.engine.lock().unwrap();
                let mailbox = state.store.mailbox(&f.account.id).unwrap();
                mailbox.set("retryAfter", &(now() - 1)).unwrap();
            }
        }

        f.wire.expect([
            get(
                "history?startHistoryId=20",
                json!({"historyId":"21","history":[
                    {"id":"21","messagesAdded":[{"message":{"id":"arrival"}}]}
                ]}),
            ),
            get("messages/arrival", raw("arrival", "Fresh invoice")),
            get("messages?pageToken=older", json!({})),
        ]);
        assert_eq!(f.sync(None).unwrap()["changed"], 1);
        assert_eq!(f.page("fresh invoice")["rows"][0]["threadId"], "arrival");
        let after_history = saved::<Value>(&f, "sync").unwrap();
        assert_eq!(after_history["gmail_history"]["listed"], 0);
        assert_eq!(f.sync(None).unwrap()["more"], false);
        f.wire.done();
    }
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

fn paused_listing_with_missing(added: &[&str]) -> (Fixture, i64) {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"older"})),
    ]);
    f.sync(None).unwrap();
    let retry = now() + 3600;
    {
        let mut state = f.engine.lock().unwrap();
        let m = state.store.mailbox_mut(&f.account.id).unwrap();
        let mut cursor = m.get::<SyncState>("sync").unwrap().unwrap();
        cursor.streams[0].retry_after = retry;
        cursor.streams[0].failures = 2;
        m.apply_sync(
            &model::Page {
                deferred: vec!["first".into(), "second".into()],
                gmail_added: added.iter().map(|id| (*id).to_owned()).collect(),
                ..Default::default()
            },
            &serde_json::to_string(&cursor).unwrap(),
            false,
        )
        .unwrap();
    }
    (f, retry)
}

#[test]
fn a_paused_listing_can_recover_one_absent_message_after_an_affordable_history_check() {
    let (mut f, retry) = paused_listing_with_missing(&["first", "second"]);
    // A quiet check leaves exactly one read. Save it for the next
    // history request, and finish a paged feed before spending spare units.
    spent(&f, now(), 4704);
    f.wire
        .expect([get("history?startHistoryId=20", json!({"historyId":"21"}))]);
    assert_eq!(f.sync(None).unwrap()["changed"], 0);
    f.wire.done();
    f.restart();
    spent(&f, now() - 60, 4704);
    f.wire.expect([get(
        "history?startHistoryId=21",
        json!({"historyId":"22","nextPageToken":"part2"}),
    )]);
    assert_eq!(f.sync(None).unwrap()["changed"], 0);
    f.wire.done();
    f.restart();
    f.wire.expect([
        get(
            "history?startHistoryId=21&pageToken=part2",
            json!({"historyId":"22"}),
        ),
        get("messages/first?format=raw", raw("first", "Blue notebook")),
    ]);
    let recovered = f.sync(None).unwrap();
    assert_eq!(recovered["changed"], 1);
    assert_eq!(recovered["more"], false);
    assert_eq!(recovered["incomplete"], true);
    assert_eq!(count(&f), 1);
    let cursor = saved::<SyncState>(&f, "sync").unwrap();
    assert_eq!(cursor.streams[0].retry_after, retry);
    f.wire.done();
}

#[test]
fn an_interrupted_arrival_retry_leaves_the_next_turn_for_a_healthy_message_after_restart() {
    for offline in [false, true] {
        let (mut f, retry) = paused_listing_with_missing(&["first", "second"]);
        f.wire.expect([
            get("history?startHistoryId=20", json!({"historyId":"21"})),
            Exchange {
                verb: Method::GET,
                suffix: "messages/first?format=raw",
                reply: Err(if offline {
                    Remote::Offline
                } else {
                    Remote::WindowClosed
                }),
            },
        ]);
        if offline {
            f.wire.expect([Exchange {
                verb: Method::GET,
                suffix: "messages/first?format=metadata",
                reply: Err(Remote::Offline),
            }]);
        }
        let first = f.sync(None).unwrap();
        assert_eq!(first["changed"], 0);
        assert_eq!(first["more"], false);
        f.wire.done();
        f.restart();
        f.wire.expect([
            get("history?startHistoryId=21", json!({"historyId":"22"})),
            get("messages/second?format=raw", raw("second", "April order")),
            get("history?startHistoryId=22", json!({"historyId":"23"})),
        ]);
        assert_eq!(f.sync(None).unwrap()["changed"], 1);
        assert_eq!(f.sync(None).unwrap()["changed"], 0);
        f.wire.done();
        let cursor = saved::<SyncState>(&f, "sync").unwrap();
        assert_eq!(cursor.streams[0].retry_after, retry);
        let state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(mailbox.next_deferred_arrival(now()).unwrap(), None);
        assert_eq!(
            mailbox
                .next_deferred_arrival(now() + 61)
                .unwrap()
                .as_deref(),
            Some("first")
        );
    }
}

#[test]
fn arrival_priority_does_not_strand_unmarked_mail_behind_a_paused_listing() {
    let (mut f, retry) = paused_listing_with_missing(&["second"]);
    f.restart();
    f.wire.expect([
        get("history?startHistoryId=20", json!({"historyId":"21"})),
        get("messages/second?format=raw", raw("second", "New delivery")),
        get("history?startHistoryId=21", json!({"historyId":"22"})),
        get("messages/first?format=raw", raw("first", "Old invoice")),
    ]);
    for _ in 0..2 {
        let stamp = f.sync(None).unwrap();
        assert_eq!(stamp["changed"], 1);
        assert_eq!(stamp["more"], false);
    }
    f.wire.done();
    let inbox = f
        .engine
        .execute(Request::List {
            account_id: None,
            view: Some(View::Inbox),
            query: None,
            limit: None,
            offset: None,
        })
        .unwrap();
    let rows = inbox["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            row.get("inboxArrival").is_some(),
            row["threadId"] == "second"
        );
    }
    assert_eq!(
        saved::<SyncState>(&f, "sync").unwrap().streams[0].retry_after,
        retry
    );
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
    // One unit short of the smallest history read, even on a wake.
    spent(&f, at, 4713);
    let waiting = json!({"changed":0,"incomplete":true,"more":false,"resumeAt":at + 60});
    assert_eq!(f.sync(None).unwrap(), waiting);
    f.restart();
    assert_eq!(f.wake_page().unwrap(), waiting);
    spent(&f, at, 4800);
    assert_eq!(f.wake_page().unwrap(), waiting);
    assert_eq!(saved::<Value>(&f, "sync").unwrap(), cursor);
    assert_eq!(saved::<i64>(&f, "retryAfter"), None);
    assert_commands(&f, Error::Unauthorized);
    f.wire.done();

    spent(&f, now() - 60, 4800);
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
fn arrival_with_an_unreadable_sibling_is_delivered_on_the_first_import_turn() {
    for background in [false, true] {
        let mut f = Fixture::gmail();
        f.wire.expect([
            get("profile", json!({"historyId":"20"})),
            get("messages", json!({"nextPageToken":"older"})),
        ]);
        f.sync(None).unwrap();
        let listing = saved::<SyncState>(&f, "sync").unwrap();
        // Enough for changes but not another listing. An unreadable message
        // must not hold the other delivery hostage across multiple wakes.
        spent(&f, now(), 4100);
        f.wire.expect([
            get(
                "history?startHistoryId=20",
                json!({"historyId":"21","history":[
                    {"id":"21","messagesAdded":[{"message":{"id":"bad"}},{"message":{"id":"good"}}]}
                ]}),
            ),
            reply(Method::GET, "messages/bad?format=raw", 500, json!({})),
            reply(Method::GET, "messages/bad?format=metadata", 500, json!({})),
            get("messages/good?format=raw", raw("good", "Ready for pickup")),
        ]);
        let cancel = Cancel::default();
        let result = if background {
            f.engine.background(
                &f.account,
                &mut f.client,
                &cancel,
                Instant::now() + Duration::from_secs(10),
                SyncMode::Background,
            )
        } else {
            f.engine.foreground_page(
                &f.account,
                &mut f.client,
                None,
                &cancel,
                SyncMode::Foreground,
            )
        }
        .unwrap();
        assert_eq!(result["changed"], 1);
        f.wire.done();
        let inbox = f
            .engine
            .execute(Request::List {
                account_id: None,
                view: Some(View::Inbox),
                query: None,
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(inbox["rows"][0]["threadId"], "good");
        assert!(inbox["rows"][0]["inboxArrival"].is_number());
        // Arrival markers are scoped to this session. The saved mail,
        // continuation and missing sibling must also survive reopening.
        f.restart();
        assert_eq!(count(&f), 1);
        let cursor = saved::<SyncState>(&f, "sync").unwrap();
        assert_eq!(cursor.streams[0].next, listing.streams[0].next);
        assert_eq!(
            cursor.gmail_history.unwrap().feed.cursor.as_deref(),
            Some("21")
        );
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(
            m.next_deferred_arrival(now()).unwrap().as_deref(),
            Some("bad")
        );
    }
}

#[test]
fn arrival_retries_headers_with_a_fresh_deadline_after_restart() {
    let (mut f, _) = paused_listing_with_missing(&["first"]);
    {
        let state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        // Simulate a previous wake that expired halfway through the raw GET.
        mailbox.start_import_retry("first", now() - 61).unwrap();
    }
    f.restart();
    f.wire.expect([
        get("history?startHistoryId=20", json!({"historyId":"21"})),
        get(
            "messages/first?format=metadata",
            gmail_relist::metadata("first"),
        ),
    ]);
    assert_eq!(f.sync(None).unwrap()["changed"], 1);
    f.wire.done();
    let state = f.engine.lock().unwrap();
    let mailbox = state.store.mailbox(&f.account.id).unwrap();
    let mail = mailbox.message("first").unwrap();
    assert!(spoke_sync::body_unavailable(&mail));
    assert_eq!(mailbox.next_deferred_arrival(i64::MAX).unwrap(), None);
}

#[test]
fn a_borrowed_foreground_turn_retries_only_its_own_arrivals() {
    for (listing_failures, feed_failures) in [(0, 2), (4, 0)] {
        let mut f = Fixture::gmail();
        f.wire.expect([
            get("profile", json!({"historyId":"20"})),
            get("messages", json!({"nextPageToken":"older"})),
        ]);
        assert_eq!(f.sync(None).unwrap()["more"], true);
        let mut sync = saved::<SyncState>(&f, "sync").unwrap();
        sync.streams[0].failures = listing_failures;
        sync.gmail_history.as_mut().unwrap().feed.failures = feed_failures;
        f.engine
            .lock()
            .unwrap()
            .store
            .mailbox(&f.account.id)
            .unwrap()
            .set("sync", &sync)
            .unwrap();
        spent(&f, now(), 3872);
        f.wire.expect([
            get(
                "history?startHistoryId=20",
                json!({"historyId":"21","history":[{"id":"21","messagesAdded":[
                    {"message":{"id":"arrival"}}
                ]}]}),
            ),
            reply(Method::GET, "messages/arrival", 500, json!({})),
        ]);
        f.wire.expect([if feed_failures == 2 {
            get(
                "messages/arrival?format=metadata",
                gmail_relist::metadata("arrival"),
            )
        } else {
            // A previous listing failure cannot give the first arrival
            // check permission to defer an entire page of refusals.
            reply(
                Method::GET,
                "messages/arrival?format=metadata",
                403,
                json!({}),
            )
        }]);
        let page = f.engine.foreground_page(
            &f.account,
            &mut f.client,
            None,
            &Cancel::default(),
            SyncMode::Foreground,
        );
        let saved = saved::<SyncState>(&f, "sync").unwrap();
        assert_eq!(saved.streams[0].next, sync.streams[0].next);
        assert_eq!(saved.streams[0].failures, listing_failures);
        let feed = saved.gmail_history.unwrap().feed;
        if feed_failures == 2 {
            assert_eq!(page.unwrap()["changed"], 1);
            assert_eq!(feed.cursor.as_deref(), Some("21"));
            assert_eq!(feed.failures, 0);
        } else {
            assert!(page.is_err());
            assert_eq!(feed.cursor.as_deref(), Some("20"));
            assert_eq!(feed.failures, 1);
        }
        f.wire.done();
    }
}

#[test]
fn a_listing_reservation_is_not_a_confirmed_pause() {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"older"})),
    ]);
    f.sync(None).unwrap();
    let status = || {
        f.engine
            .execute(Request::Status {
                account_id: f.account.id.clone(),
            })
            .unwrap()
    };
    let clock = now();
    spent(&f, clock, 2900);
    assert!(status()["historyResumeAt"].is_null());
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        let _page = gmail_budget::Reads::load(m, clock)
            .unwrap()
            .reserve_page(&f.engine, m, LISTING_LIMIT, clock)
            .unwrap();
        drop(state);
        assert!(status()["historyResumeAt"].is_null());
    }
    // After interruption the reservation must count until it ages out.
    assert_eq!(status()["historyResumeAt"], clock + 60);
    // A separate message open must not hide a real wait.
    f.engine.busy.lock().unwrap().insert(f.account.id.clone());
    let _open = Lease(&f.engine.busy, f.account.id.clone());
    assert_eq!(status()["historyResumeAt"], clock + 60);
    f.wire.done();
}

#[test]
fn a_partial_change_page_keeps_arrivals_and_the_older_listing_across_restart() {
    for (affordable, wake) in [(1_usize, true), (2, false)] {
        let mut f = Fixture::gmail();
        f.wire.expect([
            get("profile", json!({"historyId":"20"})),
            get("messages", json!({"nextPageToken":"older"})),
        ]);
        assert_eq!(f.sync(None).unwrap()["more"], true);
        let initial = saved::<SyncState>(&f, "sync").unwrap();
        let listing = initial.streams[0].next.as_deref().unwrap();
        let at = now();
        let used = 4800 - (8 + 80 * affordable);
        spent(&f, at, used);
        let waiting = json!({"changed":0,"incomplete":true,"more":false,"resumeAt":at + 60});
        let status = |f: &Fixture| {
            f.engine
                .execute(Request::Status {
                    account_id: f.account.id.clone(),
                })
                .unwrap()
        };
        assert_eq!(status(&f)["historyResumeAt"], at + 60);
        assert_eq!(status(&f)["historyStalled"], false);

        let mut arrivals = [
            get("messages/first", raw("first", "First arrival")),
            get("messages/second", raw("second", "Second arrival")),
            get("messages/third", raw("third", "Third arrival")),
        ]
        .into_iter();
        f.wire.expect([get(
            "history?startHistoryId=20",
            json!({"historyId":"21","history":[{"id":"21","messagesAdded":[
                {"message":{"id":"first"}},
                {"message":{"id":"second"}},
                {"message":{"id":"third"}}
            ]}]}),
        )]);
        f.wire.expect(arrivals.by_ref().take(affordable));
        let page = if wake { f.wake_page() } else { f.sync(None) }.unwrap();
        assert_eq!(page["changed"], affordable);
        assert_eq!(page["more"], true);
        assert_eq!(page["incomplete"], true);
        assert_eq!(count(&f), affordable as i64);
        let reads = saved::<Vec<(i64, usize)>>(&f, "gmailReads").unwrap();
        let charged: usize = reads.iter().map(|&(_, units)| units).sum();
        assert_eq!(charged, used + 8 + 60 * affordable);
        f.wire.done();

        let partial = saved::<Value>(&f, "sync").unwrap();
        f.restart();
        assert_eq!(status(&f)["historyResumeAt"], at + 60);
        let resumed = saved::<SyncState>(&f, "sync").unwrap();
        assert_eq!(resumed.streams[0].next.as_deref(), Some(listing));
        let feed = resumed.gmail_history.unwrap().feed;
        assert_eq!(feed.cursor.as_deref(), Some("20"));
        assert!(feed.next.as_deref().unwrap().starts_with(char::is_control));
        assert_eq!(f.sync(None).unwrap(), waiting);
        assert_eq!(saved::<Value>(&f, "sync").unwrap(), partial);
        f.wire.done();

        // The listing finishes first. Its original anchor must not replace
        // the saved history page or cause another request for the same IDs.
        spent(&f, now() - 60, used);
        assert!(status(&f)["historyResumeAt"].is_null());
        f.wire.expect([
            get(
                "messages?pageToken=older",
                json!({"messages":[{"id":"old"}]}),
            ),
            get("messages/old", raw("old", "Older letter")),
        ]);
        let older = f.sync(None).unwrap();
        assert_eq!(older["changed"], 1);
        assert_eq!(older["more"], true);
        f.wire.done();
        f.restart();
        f.wire.expect(arrivals);
        let last = f.sync(None).unwrap();
        assert_eq!(last["changed"], 3 - affordable);
        assert_eq!(last["more"], false);
        assert_eq!(last["incomplete"], false);
        assert!(status(&f)["historyResumeAt"].is_null());
        f.wire.done();

        f.wire
            .expect([get("history?startHistoryId=21", json!({"historyId":"22"}))]);
        assert_eq!(f.sync(None).unwrap()["changed"], 0);
        assert_eq!(count(&f), 4);
        let state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        for id in ["first", "second", "third", "old"] {
            assert_eq!(mailbox.message(id).unwrap().id, id);
        }
        f.wire.done();
    }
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

#[test]
fn all_accounts_settles_after_both_listings_even_when_one_body_needs_repair() {
    let mut f = Fixture::gmail();
    let home = Account {
        id: identity(Provider::Gmail, "home@example.org"),
        email: "home@example.org".into(),
        name: "Home".into(),
        ..f.account.clone()
    };
    f.engine
        .lock()
        .unwrap()
        .store
        .register(home.clone())
        .unwrap();
    let home_wire = Wire::new();
    home_wire.expect([
        get("profile", json!({"emailAddress":home.email})),
        get("profile", json!({"historyId":"30"})),
        get(
            "messages",
            json!({"messages":[{"id":"same"}],"nextPageToken":"home-more"}),
        ),
        get("messages/same", raw("same", "At home")),
        get(
            "messages?pageToken=home-more",
            json!({"messages":[{"id":"older"}]}),
        ),
        get("messages/older", raw("older", "Home receipt")),
    ]);
    let client = Client::with_transport(home.clone(), TransportFixture(home_wire.clone())).unwrap();
    let home_page = |f: &Fixture| {
        f.engine
            .pull(&home, &client, None, &Cancel::default())
            .unwrap()
    };
    let status = |f: &Fixture, id: &str| {
        f.engine
            .execute(Request::Status {
                account_id: id.into(),
            })
            .unwrap()
    };
    let all = |f: &Fixture| {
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
    let stub = || get("messages/same?format=raw", json!({"id":"same","raw":null}));
    let envelope = || {
        get(
            "messages/same?format=metadata",
            gmail_relist::metadata("same"),
        )
    };
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"same"}]})),
        stub(),
        envelope(),
        stub(),
        envelope(),
        get("history?startHistoryId=20", json!({"historyId":"21"})),
        get("messages/same?format=raw", raw("same", "Work receipt")),
    ]);
    assert_eq!(home_page(&f)["more"], true);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    f.restart();
    assert_eq!(status(&f, &home.id)["historyPending"], true);
    assert_eq!(status(&f, &f.account.id)["historyPending"], false);
    assert_eq!(all(&f)["rows"].as_array().unwrap().len(), 2);
    assert_eq!(home_page(&f)["more"], false);
    f.restart();
    assert_eq!(all(&f)["incomplete"], true);
    for id in [&home.id, &f.account.id] {
        let progress = status(&f, id);
        assert_eq!(progress["historyPending"], false);
        assert_eq!(progress["historyStalled"], false);
    }
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .defer_recheck("same", now())
        .unwrap();
    assert_eq!(f.sync(None).unwrap()["more"], false);
    let settled = all(&f);
    assert_eq!(settled["incomplete"], false);
    let rows = settled["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (id, subject) in [(&home.id, "At home"), (&f.account.id, "Work receipt")] {
        assert!(
            rows.iter()
                .any(|row| row["accountId"] == *id && row["subject"] == subject)
        );
    }
    f.wire.done();
    home_wire.done();
}

#[test]
fn history_progress_stops_at_the_end_of_the_listing_even_with_a_missing_body() {
    let mut f = Fixture::gmail();
    let status = |f: &Fixture| {
        f.engine
            .execute(Request::Status {
                account_id: f.account.id.clone(),
            })
            .unwrap()
    };
    let mut stub = raw("receipt", "Fictional receipt");
    stub["raw"] = Value::Null;
    let mut envelope = stub.clone();
    envelope["payload"] = json!({"headers":[{"name":"Subject","value":"Fictional receipt"}]});
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get(
            "messages",
            json!({"messages":[{"id":"letter"}],"nextPageToken":"older"}),
        ),
        get("messages/letter", raw("letter", "Travel letter")),
        get(
            "messages?pageToken=older",
            json!({"messages":[{"id":"receipt"}]}),
        ),
        get("messages/receipt", stub.clone()),
        get("messages/receipt", envelope.clone()),
        get("messages/receipt", stub),
        get("messages/receipt", envelope),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"22","nextPageToken":"live"}),
        ),
        get(
            "history?startHistoryId=20&pageToken=live",
            json!({"historyId":"23"}),
        ),
    ]);
    assert_eq!(status(&f)["historyPending"], false);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.restart();
    let listing = status(&f);
    assert_eq!(listing["historyPending"], true);
    assert_eq!(listing["historyMessages"], 1);
    let last = f.sync(None).unwrap();
    assert_eq!(last["more"], false);
    assert_eq!(last["incomplete"], true);
    f.restart();
    let gap = status(&f);
    assert_eq!(gap["incomplete"], true);
    assert_eq!(gap["historyPending"], false);
    assert!(gap["historyMessages"].is_null());
    assert_eq!(
        f.page("Fictional receipt")["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(status(&f)["historyPending"], false);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    assert_eq!(status(&f)["historyPending"], false);
    f.wire.done();
}

#[test]
fn a_bad_message_does_not_prevent_a_durable_listing_or_a_later_repair() {
    let mut f = Fixture::gmail();
    let first = || {
        get(
            "messages",
            json!({"messages":[{"id":"bad"},{"id":"normal"}],"nextPageToken":"next"}),
        )
    };
    let bad = || reply(Method::GET, "messages/bad", 500, json!({}));
    let profile = || get("profile", json!({"historyId":"20"}));
    f.wire.expect([
        profile(),
        first(),
        bad(),
        profile(),
        first(),
        bad(),
        profile(),
        first(),
        bad(),
        bad(),
        get("messages/normal", raw("normal", "Island timetable")),
        get(
            "messages?pageToken=next",
            json!({"messages":[{"id":"older"}]}),
        ),
        get("messages/older", raw("older", "Earlier timetable")),
        bad(),
        get(
            "messages/bad?format=metadata",
            gmail_relist::metadata("bad"),
        ),
        get("history?startHistoryId=20", json!({"historyId":"23"})),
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
    for _ in 0..2 {
        assert!(refresh(&mut f).is_err());
        f.restart();
    }
    assert_eq!(refresh(&mut f).unwrap()["more"], true);
    assert_eq!(count(&f), 1);
    f.restart();
    let complete = refresh(&mut f).unwrap();
    assert_eq!(complete["more"], false);
    assert_eq!(complete["incomplete"], true);
    assert_eq!(count(&f), 3);
    assert_eq!(f.page("invoice")["rows"][0]["threadId"], "bad");
    f.restart();
    assert_eq!(refresh(&mut f).unwrap()["more"], false);
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert!(m.next_recheck(now()).unwrap().is_none());
        assert_eq!(
            m.next_recheck(now() + 3610).unwrap().as_deref(),
            Some("bad")
        );
        m.defer_recheck("bad", now()).unwrap();
    }
    f.wire.expect([
        get("history?startHistoryId=23", json!({"historyId":"24"})),
        get("messages/bad", raw("bad", "Restored timetable")),
    ]);
    let fixed = refresh(&mut f).unwrap();
    assert_eq!(fixed["incomplete"], false);
    assert_eq!(fixed["more"], false);
    assert_eq!(count(&f), 3);
    f.wire.done();
}

#[test]
fn a_broken_body_yields_to_other_repairs_and_a_missing_id_clears_the_gap() {
    for reason in [
        Remote::Forbidden,
        Remote::Offline,
        Remote::Conflict,
        Remote::Protocol,
    ] {
        let mut f = Fixture::gmail();
        let repair = |f: &Fixture| {
            f.engine
                .recover_one(&f.account.id, &f.client, &Cancel::default())
        };
        {
            let mut state = f.engine.lock().unwrap();
            let m = state.store.mailbox_mut(&f.account.id).unwrap();
            m.set("incomplete", &false).unwrap();
            m.apply(
                &model::Page {
                    deferred: vec!["bad".into(), "next".into()],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        }
        f.wire.expect([Exchange {
            verb: Method::GET,
            suffix: "messages/bad?format=raw",
            reply: Err(reason),
        }]);
        if reason != Remote::Conflict {
            f.wire.expect([Exchange {
                verb: Method::GET,
                suffix: "messages/bad?format=metadata",
                reply: Err(reason),
            }]);
        }
        f.wire.expect([
            get("messages/next", raw("next", "Sunday lunch")),
            reply(Method::GET, "messages/bad", 404, json!({})),
        ]);
        assert_eq!(repair(&f).unwrap(), (0, true));
        f.restart();
        assert_eq!(repair(&f).unwrap(), (1, false));
        let version = {
            let state = f.engine.lock().unwrap();
            let m = state.store.mailbox(&f.account.id).unwrap();
            assert!(m.status().unwrap().0);
            assert!(m.next_recheck(now()).unwrap().is_none());
            assert_eq!(
                m.next_recheck(now() + 3610).unwrap().as_deref(),
                Some("bad")
            );
            assert_eq!(m.message("next").unwrap().subject, "Sunday lunch");
            m.defer_recheck("bad", now()).unwrap();
            state.version.load(Ordering::Relaxed)
        };
        assert_eq!(repair(&f).unwrap(), (0, false));
        let state = f.engine.lock().unwrap();
        assert!(
            !state
                .store
                .mailbox(&f.account.id)
                .unwrap()
                .status()
                .unwrap()
                .0
        );
        assert!(state.version.load(Ordering::Relaxed) > version);
        f.wire.done();
    }
}

#[test]
fn failed_body_repair_keeps_the_cached_text_and_applies_verified_flags() {
    let mut f = Fixture::gmail();
    let mut metadata = gmail_relist::metadata("copy");
    metadata["historyId"] = json!("22");
    metadata["labelIds"] = json!(["STARRED"]);
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"copy"}]})),
        get("messages/copy?format=raw", raw("copy", "Keep a copy")),
        reply(Method::GET, "messages/copy?format=raw", 503, json!({})),
        get("messages/copy?format=metadata", metadata),
    ]);
    f.sync(None).unwrap();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .mark_gap(None)
        .unwrap();
    assert_eq!(
        f.engine
            .recover_one(&f.account.id, &f.client, &Cancel::default())
            .unwrap(),
        (1, false)
    );
    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    let copy = m.message("copy").unwrap();
    assert!(copy.starred && !copy.unread && copy.folder == "archive");
    assert_eq!(copy.subject, "Keep a copy");
    assert!(copy.body.contains("Renew before Friday"));
    assert_eq!(m.next_recheck(now()).unwrap(), None);
    assert_eq!(
        m.next_recheck(now() + 3610).unwrap().as_deref(),
        Some("copy")
    );
    f.wire.done();
}

#[test]
fn repeated_timeout_verifying_a_cached_message_does_not_erase_it_or_spin() {
    let mut f = Fixture::gmail();
    let interrupted = || Exchange {
        verb: Method::GET,
        suffix: "messages/copy",
        reply: Err(Remote::Offline),
    };
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"copy"}]})),
        get("messages/copy", raw("copy", "Keep a copy")),
        interrupted(),
        interrupted(),
        interrupted(),
        interrupted(),
    ]);
    f.sync(None).unwrap();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox(&f.account.id)
        .unwrap()
        .mark_gap(None)
        .unwrap();
    let repair = |f: &Fixture| {
        f.engine
            .recover_one(&f.account.id, &f.client, &Cancel::default())
    };
    assert_eq!(repair(&f), Err(Error::Offline));
    f.restart();
    assert_eq!(repair(&f).unwrap(), (0, false));
    assert_eq!(repair(&f).unwrap(), (0, false));
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.message("copy").unwrap().subject, "Keep a copy");
    assert_eq!(
        m.next_recheck(now() + 3610).unwrap().as_deref(),
        Some("copy")
    );
    f.wire.done();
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
