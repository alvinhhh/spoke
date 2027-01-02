use super::gmail_relist::metadata;
use super::*;

fn status(f: &Fixture) -> Value {
    f.engine
        .execute(Request::Status {
            account_id: f.account.id.clone(),
        })
        .unwrap()
}

fn refresh(f: &mut Fixture) -> Result<Value> {
    f.engine.foreground_page(
        &f.account,
        &mut f.client,
        None,
        &Arc::default(),
        SyncMode::Foreground,
    )
}

// Advance only the fictional mailbox's debit timestamps, preserving its
// balance, feed, import attempt and saved continuation across the restart.
fn next_minute(f: &Fixture) {
    let state = f.engine.lock().unwrap();
    let mailbox = state.store.mailbox(&f.account.id).unwrap();
    let mut reads = mailbox
        .get::<Vec<(i64, usize)>>("gmailReads")
        .unwrap()
        .unwrap();
    for (at, _) in &mut reads {
        *at -= 61;
    }
    mailbox.set("gmailReads", &reads).unwrap();
}

#[test]
fn one_broken_listing_link_restarts_after_the_content_retries() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"41"})),
        get("messages", json!({"nextPageToken":"same"})),
    ]);
    assert_eq!(refresh(&mut f).unwrap()["more"], true);
    for attempt in 1..=5 {
        if attempt == 3 {
            f.wire
                .expect([get("history?startHistoryId=41", json!({"historyId":"42"}))]);
            assert_eq!(refresh(&mut f).unwrap()["more"], true);
            assert_eq!(status(&f)["historyStalled"], true);
            next_minute(&f);
        }
        f.restart();
        f.wire.expect([get(
            "messages?pageToken=same",
            json!({"nextPageToken":"same"}),
        )]);
        let page = refresh(&mut f);
        if attempt < 5 {
            assert!(page.is_err());
        } else {
            assert_eq!(page.unwrap()["recovering"], true);
        }
    }
    f.restart();
    next_minute(&f);
    f.wire.expect([
        get("profile", json!({"historyId":"43"})),
        get("messages", json!({"messages":[{"id":"last"}]})),
        get("messages/last?format=raw", raw("last", "Last receipt")),
    ]);
    let finished = refresh(&mut f).unwrap();
    assert_eq!(finished["changed"], 1);
    assert_eq!(finished["incomplete"], false);
    assert_eq!(status(&f)["historyStalled"], false);
    f.wire.done();
}

#[test]
fn repeated_listing_cycles_pause_older_mail_but_history_keeps_delivering() {
    let mut f = Fixture::gmail();
    let first = || {
        get(
            "messages",
            json!({"messages":[{"id":"old"}],"nextPageToken":"A"}),
        )
    };
    let second = || get("messages?pageToken=A", json!({"nextPageToken":"B"}));
    let cycle = || {
        get(
            "messages?pageToken=B",
            json!({"messages":[{"id":"discard"}],"nextPageToken":"A"}),
        )
    };
    let discarded = || {
        get(
            "messages/discard?format=raw",
            raw("discard", "Discarded page"),
        )
    };
    f.wire.expect([
        get("profile", json!({"historyId":"22"})),
        first(),
        get("messages/old?format=raw", raw("old", "Invoice")),
        second(),
        cycle(),
        discarded(),
        get("profile", json!({"historyId":"41"})),
        first(),
        get("messages/old?format=metadata", metadata("old")),
        second(),
        cycle(),
        discarded(),
    ]);
    assert_eq!(f.sync(None).unwrap()["changed"], 1);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.restart();
    let recovery = f.sync(None).unwrap();
    assert_eq!(recovery["recovering"], true);
    assert_eq!(recovery["more"], true);
    assert_eq!(recovery["changed"], 0);
    f.restart();
    assert_eq!(status(&f)["historyMessages"], 1);
    assert_eq!(status(&f)["historyChecked"], 0);
    assert_eq!(f.sync(None).unwrap()["checked"], 1);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.restart();
    let before = now();
    let paused = f.sync(None).unwrap();
    assert_eq!(paused["changed"], 0);
    assert_eq!(paused["more"], false);
    assert_eq!(paused["incomplete"], true);
    assert!(paused.get("resumeAt").is_none());
    f.wire.done();
    f.restart();
    let current = status(&f);
    assert_eq!(current["historyStalled"], true);
    assert_eq!(current["historyPending"], false);
    assert!(current["retryAfter"].is_null());
    assert!(current["historyRetryAfter"].as_i64().unwrap() >= before + 60);

    let mut arrival = raw("new", "Receipt");
    arrival["historyId"] = json!("49");
    f.wire.expect([
        get(
            "history?startHistoryId=41",
            json!({"historyId":"49","history":[{"id":"49","messagesAdded":[{"message":{"id":"new"}}]}]}),
        ),
        get("messages/new?format=raw", arrival),
    ]);
    let live = f.sync(None).unwrap();
    assert_eq!(live["changed"], 1);
    assert_eq!(live["more"], false);
    assert_eq!(live["incomplete"], true);
    f.wire.done();
    f.restart();
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.message("old").unwrap().subject, "Invoice");
        assert_eq!(m.message("new").unwrap().subject, "Receipt");
        assert_eq!(m.count().unwrap(), 2);
        let mut sync = m.get::<SyncState>("sync").unwrap().unwrap();
        let listing = &mut sync.streams[0];
        assert!(listing.next.is_none());
        assert_eq!(listing.expirations, 2);
        assert_eq!(current["historyRetryAfter"], listing.retry_after);
        listing.retry_after = now() - 1;
        m.set("sync", &sync).unwrap();
    }

    f.wire.expect([
        get("profile", json!({"historyId":"53"})),
        first(),
        get("messages/old?format=metadata", metadata("old")),
        second(),
        get("messages?pageToken=B", json!({"messages":[{"id":"last"}]})),
        get("messages/last?format=raw", raw("last", "Last invoice")),
    ]);
    assert_eq!(f.sync(None).unwrap()["checked"], 1);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.restart();
    let finished = f.sync(None).unwrap();
    assert_eq!(finished["changed"], 1);
    assert_eq!(finished["more"], false);
    assert_eq!(finished["incomplete"], false);
    assert_eq!(status(&f)["historyStalled"], false);
    assert!(status(&f)["historyRetryAfter"].is_null());
    f.wire.done();
}

#[test]
fn live_history_replays_a_broken_continuation_from_the_last_complete_anchor() {
    for single in [false, true] {
        let mut f = Fixture::gmail();
        f.wire.expect([
            get("profile", json!({"historyId":"41"})),
            get("messages", json!({})),
            get(
                "history?startHistoryId=41",
                json!({"historyId":"49","nextPageToken":"A"}),
            ),
        ]);
        assert_eq!(f.sync(None).unwrap()["more"], false);
        assert_eq!(f.sync(None).unwrap()["more"], true);
        if !single {
            f.wire.expect([get(
                "history?startHistoryId=41&pageToken=A",
                json!({"historyId":"49","nextPageToken":"B"}),
            )]);
            assert_eq!(f.sync(None).unwrap()["more"], true);
        }
        for attempt in 0..5 {
            f.restart();
            if single && attempt == 4 {
                // The fourth attempt fits a smaller change page. After that
                // even a one-message reservation must wait for the next minute.
                let reads = f
                    .engine
                    .lock()
                    .unwrap()
                    .store
                    .mailbox(&f.account.id)
                    .unwrap()
                    .get::<Vec<(i64, usize)>>("gmailReads")
                    .unwrap()
                    .unwrap();
                assert_eq!(reads.iter().map(|&(_, cost)| cost).sum::<usize>(), 4_768);
                let paused = refresh(&mut f).unwrap();
                assert!(paused["resumeAt"].is_number(), "{paused}");
                assert_eq!(paused["changed"], 0);
                next_minute(&f);
            }
            let path = if single {
                "history?startHistoryId=41&pageToken=A"
            } else {
                "history?startHistoryId=41&pageToken=B"
            };
            f.wire
                .expect([get(path, json!({"historyId":"49","nextPageToken":"A"}))]);
            assert!(refresh(&mut f).is_err());
        }
        f.restart();
        let mut arrival = raw("late", "Replayed change");
        arrival["historyId"] = json!("50");
        f.wire.expect([
            get(
                "history?startHistoryId=41",
                json!({"historyId":"50","history":[
                {"id":"50","messagesAdded":[{"message":{"id":"late"}}]}]}),
            ),
            get("messages/late?format=raw", arrival),
            get("history?startHistoryId=50", json!({"historyId":"51"})),
        ]);
        let recovered = refresh(&mut f).unwrap();
        assert_eq!(recovered["changed"], 1);
        assert_eq!(recovered["incomplete"], false);
        assert_eq!(f.sync(None).unwrap()["more"], false);
        f.wire.done();
    }
}

fn first_arrival(token: &str) -> [Exchange; 2] {
    [
        get(
            "history?startHistoryId=20",
            json!({"historyId":"23","nextPageToken":token,"history":[
                {"id":"21","messagesAdded":[{"message":{"id":"first"}}]}
            ]}),
        ),
        get("messages/first?format=raw", raw("first", "Invoice")),
    ]
}

fn expired_live_continuation(code: u16) -> Fixture {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], false);
    f.wire.expect(first_arrival("stale"));
    let page = f.sync(None).unwrap();
    assert_eq!(page["changed"], 1);
    assert_eq!(page["more"], true);
    f.restart();
    f.wire.expect([reply(
        Method::GET,
        "history?startHistoryId=20&pageToken=stale",
        code,
        json!({}),
    )]);
    let recovery = f.sync(None).unwrap();
    assert_eq!(recovery["recovering"], true);
    assert_eq!(recovery["more"], true);
    assert_eq!(recovery["changed"], 0);
    f.wire.done();
    f.restart();
    assert_eq!(status(&f)["historyPending"], false);
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.message("first").unwrap().subject, "Invoice");
        assert_eq!(m.next_recheck(now()).unwrap(), None);
    }
    f
}

#[test]
fn expired_live_history_continuation_replays_without_a_relist() {
    for code in [404, 400] {
        let mut f = expired_live_continuation(code);
        f.wire.expect(first_arrival("fresh"));
        assert_eq!(f.sync(None).unwrap()["more"], true);
        f.restart();
        let mut second = raw("second", "Receipt");
        second["historyId"] = json!("23");
        f.wire.expect([
            get(
                "history?startHistoryId=20&pageToken=fresh",
                json!({"historyId":"23","history":[
                    {"id":"23","messagesAdded":[{"message":{"id":"second"}}]}
                ]}),
            ),
            get("messages/second?format=raw", second),
            get("history?startHistoryId=23", json!({"historyId":"24"})),
        ]);
        let settled = f.sync(None).unwrap();
        assert_eq!(settled["changed"], 1);
        assert_eq!(settled["more"], false);
        assert_eq!(settled["incomplete"], false);
        f.restart();
        assert_eq!(f.sync(None).unwrap()["changed"], 0);
        f.wire.done();
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.count().unwrap(), 2);
        assert_eq!(m.message("first").unwrap().subject, "Invoice");
        assert_eq!(m.message("second").unwrap().subject, "Receipt");
    }
}

#[test]
fn expired_live_history_continuation_relists_if_replay_expires() {
    for retry_token in [false, true] {
        let mut f = expired_live_continuation(404);
        let path = if retry_token {
            f.wire.expect(first_arrival("fresh"));
            assert_eq!(f.sync(None).unwrap()["more"], true);
            f.restart();
            "history?startHistoryId=20&pageToken=fresh"
        } else {
            "history?startHistoryId=20"
        };
        f.wire.expect([reply(Method::GET, path, 404, json!({}))]);
        assert_eq!(f.sync(None).unwrap()["recovering"], true);
        f.restart();
        assert_eq!(status(&f)["historyPending"], true);
        f.wire.expect([
            get("profile", json!({"historyId":"41"})),
            get("messages", json!({"messages":[{"id":"first"}]})),
            get("messages/first?format=metadata", metadata("first")),
            get("history?startHistoryId=41", json!({"historyId":"42"})),
        ]);
        assert_eq!(f.sync(None).unwrap()["more"], false);
        assert_eq!(f.sync(None).unwrap()["incomplete"], false);
        f.wire.done();
    }
}

#[test]
fn a_fresh_listing_can_reuse_the_same_anchor_and_tokens_after_expiry() {
    let mut f = Fixture::gmail();
    // An expired page token need not mean the mailbox history has advanced.
    let start = |f: &mut Fixture| {
        f.wire.expect([
            get("profile", json!({"historyId":"22"})),
            get("messages", json!({"nextPageToken":"A"})),
            get("messages?pageToken=A", json!({"nextPageToken":"B"})),
        ]);
        assert_eq!(f.sync(None).unwrap()["more"], true);
        f.restart();
        assert_eq!(f.sync(None).unwrap()["more"], true);
        f.restart();
        f.wire.done();
    };
    start(&mut f);
    f.wire
        .expect([reply(Method::GET, "messages?pageToken=B", 404, json!({}))]);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.restart();
    start(&mut f);
    f.wire.expect([
        get("messages?pageToken=B", json!({"messages":[{"id":"last"}]})),
        get("messages/last?format=raw", raw("last", "Last invoice")),
        get("history?startHistoryId=22", json!({"historyId":"23"})),
    ]);
    let finished = f.sync(None).unwrap();
    assert_eq!(finished["changed"], 1);
    assert_eq!(finished["more"], false);
    assert_eq!(finished["incomplete"], false);
    f.restart();
    assert_eq!(f.sync(None).unwrap()["incomplete"], false);
    f.wire.done();
}
