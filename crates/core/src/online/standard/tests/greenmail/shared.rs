//! Two addresses in a single local store receive the same Message-ID.
use super::*;

fn send_original(sender: &Login<'_>, to: &str, cc: &str) {
    let cache = tempfile::tempdir().unwrap();
    let app = Engine::open_connected(cache.path(), &[61; 32]).unwrap();
    let id = sender.connect(&app);
    // Give the original an expired undo deadline. The replies use real time.
    {
        let mut state = app.lock().unwrap();
        let m = state.store.mailbox_mut(&id).unwrap();
        let mut original = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
        original.to = to.into();
        original.cc = cc.into();
        original.subject = "Confirm delivery date".into();
        original.body = "Can both addresses confirm?".into();
        original.revision = 1;
        m.save(&original, now() - 50).unwrap();
        m.queue(&original, now() - 30).unwrap();
    }
    sender.sync(&app, &id, SyncMode::Foreground);
    assert_eq!(dispatch(&app, json!({"op":"outbox"})).unwrap(), json!([]));
}

fn verify_replies(sender: &Login<'_>, parent: &Value, replies: [(&str, &str, &str, bool); 2]) {
    let cache = tempfile::tempdir().unwrap();
    let app = Engine::open_connected(cache.path(), &[62; 32]).unwrap();
    let id = sender.connect(&app);
    sender.sync(&app, &id, SyncMode::Background);
    let messages = dispatch(
        &app,
        json!({"op":"thread","accountId":id,"threadId":parent["threadId"]}),
    )
    .unwrap();
    let messages = messages.as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_ne!(messages[0]["internetId"], messages[1]["internetId"]);
    for (from, cc, body, footer) in replies {
        let reply = messages
            .iter()
            .find(|m| m["from"] == from)
            .expect("reply from receiving address");
        assert_eq!(reply["inReplyTo"], parent["internetId"]);
        assert!(reply["to"] == json!([sender.email]));
        assert!(reply["cc"] == json!([cc]));
        assert_eq!(reply["bcc"], json!([]));
        assert_body(reply, body, footer);
    }
}

fn exchange(name: &str, run: impl FnOnce(Login<'_>, Login<'_>, Login<'_>)) {
    let dir = PathBuf::from(std::env::var_os("SPOKE_MAIL_TEST_DIR").unwrap());
    let users = Zeroizing::new(fs::read_to_string(dir.join(name)).unwrap());
    let fields = users.lines().collect::<Vec<_>>();
    let &[origin, origin_key, to, to_key, cc, cc_key] = fields.as_slice() else {
        panic!("missing test mailboxes");
    };
    let ports = fs::read_to_string(dir.join("ports")).unwrap();
    let ports: Vec<u16> = ports.lines().map(|s| s.parse().unwrap()).collect();
    let &[smtp, imap, pop] = ports.as_slice() else {
        panic!("invalid test ports")
    };
    let certificate = &fs::read(dir.join("server.der")).unwrap();
    let sender = Login {
        email: origin,
        password: origin_key,
        incoming: imap,
        smtp,
        provider: Provider::Imap,
        certificate,
    };
    let first = Login {
        email: to,
        password: to_key,
        ..sender
    };
    let second = Login {
        email: cc,
        password: cc_key,
        incoming: pop,
        provider: Provider::Pop3,
        ..sender
    };
    run(sender, first, second);
}

#[test]
#[ignore = "run python3 scripts/mail-server/test.py"]
fn reply_all_after_one_account_loses_access() {
    exchange("shared", check_replies);
}

fn check_replies(sender: Login<'_>, first: Login<'_>, second: Login<'_>) {
    let (origin, to, cc) = (sender.email, first.email, second.email);
    send_original(&sender, to, cc);

    let cache = tempfile::tempdir().unwrap();
    let open = || Engine::open_connected(cache.path(), &[63; 32]).unwrap();
    let app = open();
    let a = first.connect(&app);
    let b = second.connect(&app);
    // Disabling the footer on only one account must leave the other one alone.
    dispatch(
        &app,
        json!({"op":"tracking","accountId":b,"action":"configure",
        "origin":null,"pixel":false,"receipt":false,"spokeFooter":false,"confirmed":true}),
    )
    .unwrap();
    first.sync(&app, &a, SyncMode::Foreground);
    second.sync(&app, &b, SyncMode::Foreground);
    let parent = only_message(&app, &a);
    let copy = only_message(&app, &b);
    assert_ne!(a, b);
    assert!(parent["from"] == origin && copy["from"] == origin);
    assert_eq!(parent["internetId"], copy["internetId"]);
    assert_eq!(parent["threadId"], copy["threadId"]);

    let reply = |id: &str, other: &str, text: &str| {
        let mut draft = dispatch(
            &app,
            json!({
                "op":"compose","accountId":id,"threadId":parent["threadId"],"mode":"replyAll"
            }),
        )
        .unwrap();
        assert_eq!(draft["accountId"], id);
        assert!(draft["to"] == origin && draft["cc"] == other);
        assert_eq!(draft["bcc"], "");
        draft["revision"] = json!(1);
        draft["body"] = json!(text);
        draft
    };
    let a_text = "I can accept it on Monday.";
    let b_text = "Tuesday works here.";
    let one = reply(&a, cc, a_text);
    let two = reply(&b, to, b_text);
    let queue =
        |d: &Value, from: &str| dispatch(&app, json!({"op":"queue","draft":d,"sender":from}));
    let outbox = |app: &Engine| dispatch(app, json!({"op":"outbox"})).unwrap();
    assert_eq!(queue(&one, cc), Err(Error::WrongAccount));
    let mut changed = one.clone();
    changed["accountId"] = json!(b);
    assert_eq!(
        queue(&changed, cc),
        Err(Error::Store(spoke_store::Error::WrongAccount))
    );
    assert_eq!(outbox(&app), json!([]));
    let pending_a = queue(&one, to).unwrap();
    let pending_b = queue(&two, cc).unwrap();
    assert!(pending_a["fromPreview"] == to && pending_b["fromPreview"] == cc);
    drop(app);

    wait_for_delivery(&pending_b);
    let app = open();
    let schedule = |app: &Engine| dispatch(app, json!({"op":"deliverySchedule"})).unwrap();
    let queued = outbox(&app);
    assert_eq!(queued.as_array().unwrap().len(), 2);
    for pending in [&pending_a, &pending_b] {
        assert!(queued.as_array().unwrap().contains(pending));
    }
    // A check for incoming replies can fail before SMTP has been tried.
    first.refuse_login(&app, &a, SyncMode::ReceiveOnly);
    drop(app);
    let app = open();
    assert_eq!(schedule(&app), json!({&b: pending_b["due"]}));
    let mut held = pending_a.clone();
    held["needsSignIn"] = json!(true);
    let after = outbox(&app);
    let items = after.as_array().unwrap();
    assert!(items.len() == 2 && items.contains(&held) && items.contains(&pending_b));
    first.reconnect(&app, &a);
    assert_eq!(outbox(&app), queued);
    assert_eq!(
        schedule(&app),
        json!({&a: pending_a["due"], &b: pending_b["due"]})
    );
    first.refuse_login(&app, &a, SyncMode::Foreground);
    drop(app);

    let app = open();
    let wrong = second
        .server(
            app.server_settings(&b).unwrap(),
            Instant::now() + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        app.prepare_servers(&wrong, Some(&a), &Arc::default()),
        Err(Error::WrongAccount)
    );
    // Only the other mailbox should wake while SMTP needs a new password.
    assert!(schedule(&app) == json!({&b: pending_b["due"]}));
    second.sync(&app, &b, SyncMode::Background);
    assert!(outbox(&app) == json!([held]));
    assert_eq!(schedule(&app), json!({}));
    first.reconnect(&app, &a);
    let resumed = schedule(&app);
    let retry = resumed[&a].as_i64().unwrap();
    assert_eq!(resumed, json!({&a: retry}));
    drop(app);

    // Reconnecting clears the login block. The rejected attempt still has
    // a short retry deadline, which a delivery worker must respect.
    let delay = retry - now();
    assert!(delay <= 1);
    std::thread::sleep(Duration::from_secs(delay.max(0) as u64));

    for mode in [SyncMode::Background, SyncMode::Foreground] {
        let app = open();
        first.sync(&app, &a, mode);
        second.sync(&app, &b, mode);
        assert_eq!(outbox(&app), json!([]));
    }
    verify_replies(
        &sender,
        &parent,
        [(to, cc, a_text, true), (cc, to, b_text, false)],
    );
}

#[test]
#[ignore = "run python3 scripts/mail-server/test.py"]
fn separate_deliveries_across_restarts() {
    exchange("individual", |sender, first, second| {
        let cache = tempfile::tempdir().unwrap();
        let open = || Engine::open_connected(cache.path(), &[64; 32]).unwrap();
        let app = open();
        let id = sender.connect(&app);
        let mut draft =
            dispatch(&app, json!({"op":"compose","accountId":id,"mode":"new"})).unwrap();
        assert_eq!(draft["newComposition"], true);
        draft["to"] = json!(format!("Guest <{}>, {}", first.email, second.email));
        draft["body"] = json!("Can you be there at five?");
        draft["subject"] = json!("Studio invitation");
        draft["revision"] = json!(1);
        let saved = dispatch(&app, json!({"op":"save","draft":draft})).unwrap();
        drop(app);

        let app = open();
        let reopened = dispatch(
            &app,
            json!({"op":"openDraft","accountId":id,"draftId":draft["id"]}),
        )
        .unwrap();
        assert_eq!(reopened, saved);
        let queued = dispatch(
            &app,
            json!({"op":"queueSeparately","draft":reopened,"sender":sender.email,
            "expectedRevision":1,"recipientCount":2,"undoSeconds":5,
            "delivery":{"pixel":false,"origin":null,"spokeFooter":true,"receipt":false}}),
        )
        .unwrap();
        assert_eq!(queued["separateCount"], 2);
        drop(app);
        wait_for_delivery(&queued);

        // Interrupt between pickups. Repeated syncs must not duplicate either message.
        for _ in 0..4 {
            let app = open();
            sender.sync(&app, &id, SyncMode::Foreground);
        }
        let app = open();
        assert_eq!(
            dispatch(&app, json!({"op":"outbox","accountId":id})).unwrap(),
            json!([])
        );
        let one = server_message(&first);
        let two = server_message(&second);
        for (mail, guest, other) in [
            (&one, first.email, second.email),
            (&two, second.email, first.email),
        ] {
            assert_eq!(mail["from"], sender.email);
            assert_eq!(mail["to"], json!([guest]));
            assert_eq!(mail["cc"], json!([]));
            assert_eq!(mail["bcc"], json!([]));
            assert_eq!(mail["subject"], draft["subject"]);
            assert_body(mail, draft["body"].as_str().unwrap(), true);
            assert!(!mail.to_string().contains(other));
            assert!(!mail["internetId"].as_str().unwrap().is_empty());
        }
        assert_ne!(one["internetId"], two["internetId"]);
    });
}
