use super::*;

fn queued(app: &Engine, id: &str, needs_sign_in: bool) -> (Value, Value) {
    let state = app.lock().unwrap();
    let m = state.store.mailbox(id).unwrap();
    let outbox = m.outbox().unwrap();
    assert!(m.drafts().unwrap().is_empty());
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, "queued");
    let draft = m.draft(&outbox[0].draft_id).unwrap().unwrap();
    assert_eq!(draft.account_id, id);
    let mut rows = serde_json::to_value(outbox).unwrap();
    // Only the sign-in prompt can change without replacing the ticket.
    assert_eq!(
        rows[0].as_object_mut().unwrap().remove("needsSignIn"),
        needs_sign_in.then_some(json!(true))
    );
    (rows, serde_json::to_value(draft).unwrap())
}

#[test]
fn incoming_login_failure_pauses_only_that_accounts_send_timer() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let key = [86; 32];
        let app = Engine::open_connected(dir.path(), &key).unwrap();
        let mut first = fake(provider);
        first.send_failure = None;
        let mut second = fake(provider);
        second.send_failure = None;
        second.settings.email = "other@example.test".into();
        let id = first.register(&app);
        let other_id = second.register(&app);
        queue_delivery(&app, &id);
        queue_delivery(&app, &other_id);
        let schedule = |app: &Engine| app.execute(crate::Request::DeliverySchedule).unwrap();
        let status = |app: &Engine| {
            app.execute(crate::Request::Status {
                account_id: id.clone(),
            })
            .unwrap()
        };
        let before = schedule(&app);
        let pending = queued(&app, &id, false);
        assert!(before[&id].is_number() && before[&other_id].is_number());
        assert_eq!(
            app.refresh_servers::<Fake>(&id, SyncMode::ReceiveOnly, &Arc::default(), |_, _| {
                Err(Remote::Unauthorized)
            }),
            Err(Error::Unauthorized)
        );
        drop(app);

        let app = Engine::open_connected(dir.path(), &key).unwrap();
        assert_eq!(first.refresh(&app, &id), Err(Error::Unauthorized));
        assert_eq!(first.sent.load(Ordering::Relaxed), 0);
        assert_eq!(status(&app)["outgoingError"], Value::Null);
        assert_eq!(status(&app)["nextSendAt"], Value::Null);
        assert_eq!(schedule(&app), json!({&other_id: before[&other_id]}));
        second.refresh(&app, &other_id).unwrap();
        assert_eq!(second.sent.load(Ordering::Relaxed), 1);
        assert_eq!(schedule(&app), json!({}));

        let prepared = app
            .prepare_servers(&first, Some(&id), &Arc::default())
            .unwrap();
        assert_eq!(schedule(&app), json!({}));
        assert_eq!(queued(&app, &id, true), pending);
        app.execute(
            serde_json::from_value(json!({
                "op": "resumeStandard", "accountId": id, "receipt": prepared["receipt"]
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(schedule(&app), json!({&id: before[&id]}));
        assert_eq!(status(&app)["nextSendAt"], before[&id]);
        assert_eq!(queued(&app, &id, false), pending);
        first.refresh(&app, &id).unwrap();
        assert_eq!(first.sent.load(Ordering::Relaxed), 1);
        assert_eq!(schedule(&app), json!({}));
    }
}

#[test]
fn failed_reauth_preserves_queued_delivery_and_only_the_bound_account_retries() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let key = [85; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut first = fake(provider);
        let mut second = fake(provider);
        second.settings.email = "other@fastmail.com".into();
        let first_id = first.register(&app);
        let second_id = second.register(&app);
        assert_ne!(first_id, second_id);
        assert_eq!(app.lock().unwrap().store.accounts().len(), 2);

        // Both queues already exist when the outgoing server rejects sign-in.
        for (server, id) in [(&mut first, &first_id), (&mut second, &second_id)] {
            queue_delivery(&app, id);
            server.send_failure = Some(Remote::Unauthorized);
            assert_eq!(
                server.refresh(&app, id).unwrap()["outgoingError"],
                "smtpLogin"
            );
            assert_eq!(server.sent.load(Ordering::Relaxed), 1);
        }
        // Let the ordinary one-second auth retry become due. Both accounts
        // must then remain blocked solely by their saved login failure.
        let ready = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now() as u64 + 1);
        let first_queue = queued(&app, &first_id, true);
        let second_queue = queued(&app, &second_id, true);

        assert_eq!(
            app.connect_servers(&second, Some(&first_id), &Arc::default()),
            Err(Error::WrongAccount)
        );
        first.refused = true;
        assert_eq!(
            app.connect_servers(&first, Some(&first_id), &Arc::default()),
            Err(Error::Unauthorized)
        );
        assert_eq!(queued(&app, &first_id, true), first_queue);
        assert_eq!(queued(&app, &second_id, true), second_queue);
        assert_eq!(app.lock().unwrap().store.accounts().len(), 2);
        drop(app);

        let app = Engine::open(dir.path(), &key).unwrap();
        first.refused = false;
        first.send_failure = None;
        second.send_failure = None;
        if let Ok(remaining) = ready.duration_since(std::time::SystemTime::now()) {
            std::thread::sleep(remaining);
        }
        // A working server alone cannot release either persisted login block.
        for (server, id) in [(&first, &first_id), (&second, &second_id)] {
            assert_eq!(
                server.refresh(&app, id).unwrap()["outgoingError"],
                "smtpLogin"
            );
            assert_eq!(server.sent.load(Ordering::Relaxed), 1);
        }
        assert_eq!(queued(&app, &first_id, true), first_queue);
        assert_eq!(queued(&app, &second_id, true), second_queue);

        // Re-entering the same address through Add Account also needs a
        // vault commit. Dropping the first response must not release SMTP.
        let preview = app.prepare_servers(&first, None, &Arc::default()).unwrap();
        assert_eq!(preview["account"]["id"], first_id);
        assert_eq!(
            first.refresh(&app, &first_id).unwrap()["outgoingError"],
            "smtpLogin"
        );
        assert_eq!(first.sent.load(Ordering::Relaxed), 1);
        let approved = app
            .prepare_servers(&first, Some(&first_id), &Arc::default())
            .unwrap();
        let confirm = |id: &str, value: &Value| {
            app.execute(
                serde_json::from_value(json!({
                    "op": "resumeStandard", "accountId": id, "receipt": value["receipt"]
                }))
                .unwrap(),
            )
        };
        assert_eq!(confirm(&first_id, &preview), Err(Error::Conflict));
        assert_eq!(confirm(&second_id, &approved), Err(Error::Conflict));
        assert_eq!(confirm(&first_id, &approved), Ok(Value::Null));
        assert_eq!(confirm(&first_id, &approved), Err(Error::Conflict));
        assert_eq!(queued(&app, &first_id, false), first_queue);
        assert_eq!(queued(&app, &second_id, true), second_queue);
        assert_eq!(first.sent.load(Ordering::Relaxed), 1);
        first.refresh(&app, &first_id).unwrap();
        second.refresh(&app, &second_id).unwrap();
        assert_eq!(first.sent.load(Ordering::Relaxed), 2);
        assert_eq!(second.sent.load(Ordering::Relaxed), 1);
        assert_eq!(queued(&app, &second_id, true), second_queue);
        {
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&first_id).unwrap();
            assert!(m.outbox().unwrap().is_empty());
            assert!(m.drafts().unwrap().is_empty());
            assert!(m.get::<String>("outgoingError").unwrap().is_none());
            let other = state.store.mailbox(&second_id).unwrap();
            assert_eq!(
                other.get::<String>("outgoingError").unwrap().as_deref(),
                Some("smtpLogin")
            );
        }

        app.connect_servers(&second, Some(&second_id), &Arc::default())
            .unwrap();
        assert_eq!(queued(&app, &second_id, false), second_queue);
        second.refresh(&app, &second_id).unwrap();
        for (server, id) in [(&first, &first_id), (&second, &second_id)] {
            server.refresh(&app, id).unwrap();
            assert_eq!(server.sent.load(Ordering::Relaxed), 2);
            let state = app.lock().unwrap();
            let m = state.store.mailbox(id).unwrap();
            assert!(m.outbox().unwrap().is_empty());
            assert!(m.drafts().unwrap().is_empty());
            assert!(m.get::<String>("outgoingError").unwrap().is_none());
        }
    }
}

#[test]
fn add_account_recovers_a_registration_interrupted_before_settings_were_saved() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let key = [34; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut server = fake(provider);
        let id = server.register(&app);
        {
            let s = app.lock().unwrap();
            let m = s.store.mailbox(&id).unwrap();
            m.clear("serverSettings").unwrap();
            m.set("loginRequired", &true).unwrap();
        }
        drop(app);
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut other = server.clone();
        other.settings.smtp_host = "different.example.test".into();
        assert_eq!(
            app.prepare_servers(&other, None, &Arc::default()),
            Err(Error::WrongAccount)
        );
        server.refused = true;
        assert_eq!(
            app.prepare_servers(&server, None, &Arc::default()),
            Err(Error::Unauthorized)
        );
        assert!(matches!(app.server_settings(&id), Err(Error::Unavailable)));
        server.refused = false;
        let verified = app.prepare_servers(&server, None, &Arc::default()).unwrap();
        assert!(app.server_settings(&id).unwrap() == server.settings);
        assert_eq!(server.refresh(&app, &id), Err(Error::Unauthorized));
        app.resume_servers(&id, verified["receipt"].as_str().unwrap(), &Arc::default())
            .unwrap();
        server.refresh(&app, &id).unwrap();
        assert_eq!(app.lock().unwrap().store.accounts().len(), 1);
    }
}

#[test]
fn preparing_a_reconnect_leaves_all_pauses_in_place_across_cancel_and_restart() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let key = [37; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let server = fake(provider);
        let created = app.prepare_servers(&server, None, &Arc::default()).unwrap();
        assert_eq!(created.get("receipt"), Some(&Value::Null));
        let id = created["account"]["id"].as_str().unwrap();
        let pauses = [
            ("loginRequired", json!(true)),
            ("offline", json!(true)),
            ("retryAfter", json!(now() + 300)),
            ("outgoingError", json!("smtpUnavailable")),
            ("smtpFailures", json!(2)),
            ("smtpRetryAfter", json!(now() + 600)),
        ];
        {
            let s = app.lock().unwrap();
            let m = s.store.mailbox(id).unwrap();
            for (name, value) in &pauses {
                m.set(name, value).unwrap();
            }
        }
        let prepare = |engine: &Engine| {
            let ready = engine
                .prepare_servers(&server, Some(id), &Arc::default())
                .unwrap();
            assert_eq!(ready["account"], created["account"]);
            ready["receipt"].as_str().unwrap().to_owned()
        };
        let version = app.version.load(Ordering::Acquire);
        let receipt = prepare(&app);
        let cancel = Arc::new(AtomicBool::new(true));
        assert_eq!(
            app.resume_servers(id, &receipt, &cancel),
            Err(Error::Cancelled)
        );
        assert_eq!(app.version.load(Ordering::Acquire), version);
        drop(app);
        let app = Engine::open(dir.path(), &key).unwrap();
        assert_eq!(
            app.resume_servers(id, &receipt, &Arc::default()),
            Err(Error::Conflict)
        );
        let timed_out = prepare(&app);
        app.lock().unwrap().reconnects.get_mut(id).unwrap().expires = Instant::now();
        assert_eq!(
            app.resume_servers(id, &timed_out, &Arc::default()),
            Err(Error::Conflict)
        );
        assert_eq!(server.refresh(&app, id), Err(Error::Unauthorized));
        {
            let s = app.lock().unwrap();
            let m = s.store.mailbox(id).unwrap();
            for (name, value) in &pauses {
                assert_eq!(m.get::<Value>(name).unwrap().as_ref(), Some(value));
            }
        }
        let fresh = prepare(&app);
        app.resume_servers(id, &fresh, &Arc::default()).unwrap();
        {
            let s = app.lock().unwrap();
            let m = s.store.mailbox(id).unwrap();
            for (name, _) in &pauses {
                assert_eq!(m.get::<Value>(name).unwrap(), None);
            }
        }
        let old = prepare(&app);
        app.remove(id, false).unwrap();
        assert_eq!(server.register(&app), id);
        assert_eq!(
            app.resume_servers(id, &old, &Arc::default()),
            Err(Error::Conflict)
        );
    }
}
