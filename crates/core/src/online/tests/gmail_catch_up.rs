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
