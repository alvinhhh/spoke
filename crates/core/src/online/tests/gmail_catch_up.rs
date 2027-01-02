use super::*;

fn foreground(engine: &Engine, account: &Account, client: &mut Client<TransportFixture>) -> Value {
    engine
        .foreground_page(
            account,
            client,
            None,
            &Cancel::default(),
            SyncMode::Foreground,
        )
        .unwrap()
}

#[test]
fn a_short_wake_can_still_drain_live_pages_after_the_import() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({})),
    ]);
    foreground(&f.engine, &f.account, &mut f.client);
    f.wire.expect([
        get(
            "history?startHistoryId=20",
            json!({"historyId":"22","nextPageToken":"more"}),
        ),
        get(
            "history?startHistoryId=20&pageToken=more",
            json!({"historyId":"22","history":[
                {"id":"22","messagesAdded":[{"message":{"id":"today"}}]}
            ]}),
        ),
        get("messages/today", {
            let mut m = raw("today", "New mail on the second page");
            m["historyId"] = json!("22");
            m
        }),
    ]);
    let latest = f
        .engine
        .background(
            &f.account,
            &mut f.client,
            &Cancel::default(),
            Instant::now() + Duration::from_secs(4),
            SyncMode::Background,
        )
        .unwrap();
    assert_eq!(latest["changed"], 1);
    assert_eq!(latest["incomplete"], false);
    f.wire.done();
}

#[test]
fn a_short_wake_delivers_changes_then_waits_for_a_fresh_listing_turn() {
    let mut f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"nextPageToken":"older"})),
    ]);
    foreground(&f.engine, &f.account, &mut f.client);
    f.wire.expect([
        get(
            "history?startHistoryId=20",
            json!({"historyId":"21","history":[
                {"id":"21","messagesAdded":[{"message":{"id":"today"}}]}
            ]}),
        ),
        get("messages/today", {
            let mut m = raw("today", "Delivered during import");
            m["historyId"] = json!("21");
            m
        }),
    ]);
    let short = |f: &mut Fixture| {
        f.engine
            .background(
                &f.account,
                &mut f.client,
                &Cancel::default(),
                Instant::now() + Duration::from_secs(4),
                SyncMode::Background,
            )
            .unwrap()
    };
    let latest = short(&mut f);
    assert_eq!(latest["changed"], 1);
    assert_eq!(latest["more"], true);
    f.wire.done();
    // On the next wake, even a short one, the listing goes first.
    f.wire.expect([
        get(
            "messages?pageToken=older",
            json!({"messages":[{"id":"yesterday"}]}),
        ),
        get("messages/yesterday", raw("yesterday", "Saved receipt")),
    ]);
    let saved = short(&mut f);
    assert_eq!(saved["changed"], 1);
    assert_eq!(saved["incomplete"], false);
    f.wire.done();
}

#[test]
fn foreground_catches_up_across_a_read_window_without_blocking_another_account() {
    let mut f = Fixture::gmail();
    let next = |f: &mut Fixture| foreground(&f.engine, &f.account, &mut f.client);
    let status = |f: &Fixture, account: &Account| {
        f.engine
            .execute(Request::Status {
                account_id: account.id.clone(),
            })
            .unwrap()
    };
    let all = |f: &Fixture| {
        f.engine
            .execute(Request::List {
                account_id: None,
                view: Some(View::Inbox),
                query: None,
                limit: Some(100),
                offset: None,
            })
            .unwrap()
    };

    // Wire expects static paths. Keep each ID and its raw GET together.
    macro_rules! batch {
        ($prefix:literal) => { batch!($prefix; 0, 1, 2, 3, 4, 5, 6, 7, 8, 9) };
        ($prefix:literal; $($digit:literal),+) => {
            [$((
                concat!($prefix, $digit),
                concat!("messages/", $prefix, $digit, "?format=raw"),
            )),+]
        };
    }
    f.wire.expect([get("profile", json!({"historyId":"20"}))]);
    let pages = [
        ("messages", "b", batch!(1)),
        ("messages?pageToken=b", "c", batch!(2)),
        ("messages?pageToken=c", "d", batch!(3)),
        ("messages?pageToken=d", "e", batch!(4)),
        ("messages?pageToken=e", "f", batch!(5)),
        ("messages?pageToken=f", "g", batch!(6)),
        ("messages?pageToken=g", "last", batch!(7)),
    ];
    for (index, (path, token, batch)) in pages.into_iter().enumerate() {
        let messages = batch.map(|(id, _)| json!({"id":id}));
        f.wire.expect([get(
            path,
            json!({"messages":messages,"nextPageToken":token}),
        )]);
        f.wire
            .expect(batch.map(|(id, path)| get(path, raw(id, "Work letter"))));
        assert_eq!(next(&mut f)["changed"], 10);
        let check = match index {
            2 => get("history?startHistoryId=20", json!({"historyId":"21"})),
            5 => get("history?startHistoryId=21", json!({"historyId":"22"})),
            _ => continue,
        };
        f.wire.expect([check]);
        assert_eq!(next(&mut f)["changed"], 0);
    }

    // Seven listings and two checks cost 4,272. Only six of seven
    // arrivals fit in the remaining 528 units with metadata fallback.
    let arrivals = batch!(8; 0, 1, 2, 3, 4, 5, 6);
    let added = arrivals.map(|(id, _)| json!({"message":{"id":id}}));
    f.wire.expect([get(
        "history?startHistoryId=22",
        json!({"historyId":"23","history":[{"id":"23","messagesAdded":added}]}),
    )]);
    let mut bodies = arrivals.into_iter().map(|(id, path)| {
        let mut message = raw(id, "Work arrival");
        message["historyId"] = json!("23");
        get(path, message)
    });
    f.wire.expect(bodies.by_ref().take(6));
    assert_eq!(next(&mut f)["changed"], 6);
    f.wire.done();
    let paused = status(&f, &f.account);
    assert_eq!(paused["historyPending"], true);
    assert_eq!(paused["historyMessages"], 76);
    let resume = paused["historyResumeAt"].as_i64().unwrap();
    assert!(resume > now());
    f.restart();
    assert_eq!(status(&f, &f.account)["historyResumeAt"], resume);
    assert_eq!(next(&mut f)["resumeAt"], resume);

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
    let wire = Wire::new();
    wire.expect([
        get("profile", json!({"emailAddress":home.email})),
        get("profile", json!({"historyId":"30"})),
        get("messages", json!({"messages":[{"id":"10"},{"id":"80"}]})),
        get("messages/10?format=raw", raw("10", "Home letter")),
        get("messages/80?format=raw", raw("80", "Home arrival")),
    ]);
    let mut client = Client::with_transport(home.clone(), TransportFixture(wire.clone())).unwrap();
    assert_eq!(foreground(&f.engine, &home, &mut client)["changed"], 2);
    wire.done();
    let done = status(&f, &home);
    assert_eq!(done["historyPending"], false);
    assert!(done["historyResumeAt"].is_null());
    assert_eq!(status(&f, &f.account)["historyResumeAt"], resume);
    assert_eq!(all(&f)["incomplete"], true);

    // Age only the recorded charges. Leave both saved continuations intact.
    {
        let state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        let mut reads = mailbox
            .get::<Vec<(i64, usize)>>("gmailReads")
            .unwrap()
            .unwrap();
        assert_eq!(reads.iter().map(|(_, units)| units).sum::<usize>(), 4640);
        for (at, _) in &mut reads {
            *at -= 60;
        }
        mailbox.set("gmailReads", &reads).unwrap();
    }
    assert!(status(&f, &f.account)["historyResumeAt"].is_null());
    f.wire.expect([
        get(
            "messages?pageToken=last",
            json!({"messages":[{"id":"old"}]}),
        ),
        get("messages/old?format=raw", raw("old", "Old letter")),
    ]);
    assert_eq!(next(&mut f)["more"], true);
    assert_eq!(status(&f, &f.account)["historyPending"], false);
    assert_eq!(all(&f)["incomplete"], true);
    f.wire.expect(bodies);
    let last = next(&mut f);
    assert_eq!(last["changed"], 1);
    assert_eq!(last["more"], false);
    f.wire.done();
    let settled = all(&f);
    assert_eq!(settled["incomplete"], false);
    let rows = settled["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 80);
    for (account, subject) in [(&f.account, "Work arrival"), (&home, "Home arrival")] {
        assert!(rows.iter().any(|row| row["accountId"] == account.id
            && row["threadId"] == "80"
            && row["subject"] == subject));
    }
}

#[test]
fn deferred_arrival_confirms_an_earlier_search_hit_without_replaying_the_search() {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[],"nextPageToken":"older"})),
        get(
            "messages",
            json!({"messages":[{"id":"added"},{"id":"moved"}]}),
        ),
        get("messages/added?format=raw", raw("added", "Filing renewal")),
        get(
            "messages/moved?format=raw",
            raw("moved", "Filing renewal restored"),
        ),
    ]);
    f.sync(None).unwrap();
    f.sync(Some("filing renewal")).unwrap();
    f.wire.done();
    let inbox = || {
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
    let before = inbox();
    let rows = before["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let candidate = rows.iter().find(|r| r["threadId"] == "added").unwrap()["inboxCandidate"]
        .as_u64()
        .unwrap();

    // The two history GETs were deferred, but only one event was an
    // addition. Neither one is a new insertion in the local store.
    let commit = || {
        let mut state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox(&f.account.id).unwrap();
        let checkpoint = mailbox.get::<Value>("sync").unwrap().unwrap().to_string();
        let page = model::Page {
            deferred: vec!["added".into(), "moved".into()],
            gmail_added: ["added".to_owned()].into_iter().collect(),
            ..Default::default()
        };
        commit_mail_page(
            &mut state,
            &f.account.id,
            &page,
            &checkpoint,
            true,
            Some(&|mail| page.gmail_added.contains(&mail.id)),
        )
        .unwrap()
        .0
    };
    assert_eq!(commit(), 1);
    assert_eq!(commit(), 0);
    let after = inbox();
    let rows = after["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        if row["threadId"] == "added" {
            assert_eq!(row["inboxArrival"], candidate);
            assert!(row.get("inboxCandidate").is_none());
        } else {
            assert!(row.get("inboxArrival").is_none());
        }
    }
}

#[test]
fn gmail_search_first_retrieves_a_deferred_arrival_during_backfill() {
    let f = Fixture::gmail();
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        get(
            "messages",
            json!({"messages":[{"id":"listed"}],"nextPageToken":"older"}),
        ),
        get("messages/listed?format=raw", raw("listed", "Already here")),
    ]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    f.wire.done();

    // History confirmed only one addition. Neither message was readable yet.
    {
        let mut state = f.engine.lock().unwrap();
        let mailbox = state.store.mailbox_mut(&f.account.id).unwrap();
        let checkpoint = mailbox.get::<Value>("sync").unwrap().unwrap().to_string();
        let page = model::Page {
            deferred: vec!["arrival".into(), "ordinary".into()],
            gmail_added: ["arrival".to_owned()].into_iter().collect(),
            ..Default::default()
        };
        mailbox.apply_sync(&page, &checkpoint, false).unwrap();
    }
    assert_eq!(f.page("filing renewal")["rows"], json!([]));
    f.wire.expect([
        get(
            "messages",
            json!({"messages":[{"id":"arrival"},{"id":"ordinary"}]}),
        ),
        get(
            "messages/arrival?format=raw",
            raw("arrival", "Filing renewal"),
        ),
        get(
            "messages/ordinary?format=raw",
            raw("ordinary", "Filing renewal reminder"),
        ),
    ]);
    assert_eq!(f.sync(Some("filing renewal")).unwrap()["changed"], 2);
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
    assert_eq!(inbox["incomplete"], true);
    let rows = inbox["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for id in ["listed", "ordinary", "arrival"] {
        let row = rows.iter().find(|row| row["threadId"] == id).unwrap();
        if id == "arrival" {
            assert!(row["inboxArrival"].as_u64().is_some_and(|mark| mark > 0));
        } else {
            assert!(row.get("inboxArrival").is_none(), "{id}");
        }
    }
}

#[test]
fn deferred_gmail_arrival_recovers_on_the_next_clean_history_page_during_backfill() {
    for cached_recheck in [false, true] {
        let mut f = Fixture::gmail();
        let next = |f: &mut Fixture| foreground(&f.engine, &f.account, &mut f.client);
        let cached = || get("messages/a?format=raw", raw("a", "Cached letter"));
        let history = || {
            get(
                "history?startHistoryId=20",
                json!({"historyId":"21","nextPageToken":"more","history":[
                    {"id":"21","messagesAdded":[{"message":{"id":"arrival"}}]}
                ]}),
            )
        };
        let failed = |path| reply(Method::GET, path, 500, json!({}));
        let raw_path = "messages/arrival?format=raw";
        f.wire.expect([
            get("profile", json!({"historyId":"20"})),
            get(
                "messages",
                json!({"messages":[{"id":"a"}],"nextPageToken":"b"}),
            ),
            cached(),
            history(),
            failed(raw_path),
            get("messages?pageToken=b", json!({"nextPageToken":"c"})),
            history(),
            failed(raw_path),
            get("messages?pageToken=c", json!({"nextPageToken":"d"})),
            get("messages?pageToken=d", json!({"nextPageToken":"e"})),
            get("messages?pageToken=e", json!({"nextPageToken":"f"})),
            history(),
            failed(raw_path),
            failed("messages/arrival?format=metadata"),
        ]);
        // Each failed wake yields a listing turn. Three listings make the
        // next foreground turn retry history with a metadata fallback.
        for _ in 0..2 {
            assert_eq!(next(&mut f)["more"], true);
            assert_eq!(f.wake_page(), Err(Error::Offline));
        }
        for _ in 0..3 {
            assert_eq!(next(&mut f)["more"], true);
        }
        assert_eq!(next(&mut f)["changed"], 0);
        f.wire.done();
        assert_eq!(f.page("Fresh invoice")["rows"], json!([]));
        if cached_recheck {
            let mut state = f.engine.lock().unwrap();
            let mailbox = state.store.mailbox_mut(&f.account.id).unwrap();
            mailbox.mark_gap(None).unwrap();
            // Both an old listing miss and a cached recheck sort ahead of
            // the arrival. Neither should spend the live feed's turn.
            mailbox
                .apply(
                    &model::Page {
                        deferred: vec!["001".into()],
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
        }
        f.restart();
        f.wire.expect([
            get("messages?pageToken=f", json!({"nextPageToken":"last"})),
            get(
                "history?startHistoryId=20&pageToken=more",
                json!({"historyId":"22"}),
            ),
            get(raw_path, raw("arrival", "Fresh invoice")),
        ]);
        assert_eq!(next(&mut f)["changed"], 0);
        let recovered = next(&mut f);
        assert_eq!(recovered["changed"], 1);
        assert_eq!(recovered["more"], true);
        assert_eq!(f.page("Fresh invoice")["rows"][0]["threadId"], "arrival");
        f.wire.done();

        f.wire.expect([get("messages?pageToken=last", json!({}))]);
        if cached_recheck {
            f.wire.expect([
                get("messages/001?format=raw", raw("001", "Older order")),
                cached(),
            ]);
        }
        let last = next(&mut f);
        assert_eq!(last["more"], false);
        assert_eq!(last["incomplete"], false);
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
        assert_eq!(rows.len(), if cached_recheck { 3 } else { 2 });
        let marked: Vec<_> = rows
            .iter()
            .filter(|row| row.get("inboxArrival").is_some())
            .map(|row| row["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(marked, ["arrival"]);
        f.wire.done();
    }
}
