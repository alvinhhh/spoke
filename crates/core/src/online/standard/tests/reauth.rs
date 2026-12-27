use super::*;

fn queued(app: &Engine, id: &str) -> (Value, Value) {
    let state = app.lock().unwrap();
    let m = state.store.mailbox(id).unwrap();
    let outbox = m.outbox().unwrap();
    assert!(m.drafts().unwrap().is_empty());
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].state, "queued");
    let draft = m.draft(&outbox[0].draft_id).unwrap().unwrap();
    assert_eq!(draft.account_id, id);
    (
        serde_json::to_value(outbox).unwrap(),
        serde_json::to_value(draft).unwrap(),
    )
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
        let first_queue = queued(&app, &first_id);
        let second_queue = queued(&app, &second_id);

        assert_eq!(
            app.connect_servers(&second, Some(&first_id), &Arc::default()),
            Err(Error::WrongAccount)
        );
        first.refused = true;
        assert_eq!(
            app.connect_servers(&first, Some(&first_id), &Arc::default()),
            Err(Error::Unauthorized)
        );
        assert_eq!(queued(&app, &first_id), first_queue);
        assert_eq!(queued(&app, &second_id), second_queue);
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
        assert_eq!(queued(&app, &first_id), first_queue);
        assert_eq!(queued(&app, &second_id), second_queue);

        assert_eq!(
            app.connect_servers(&first, Some(&first_id), &Arc::default())
                .unwrap()["id"],
            first_id
        );
        assert_eq!(queued(&app, &first_id), first_queue);
        assert_eq!(queued(&app, &second_id), second_queue);
        assert_eq!(first.sent.load(Ordering::Relaxed), 1);
        first.refresh(&app, &first_id).unwrap();
        second.refresh(&app, &second_id).unwrap();
        assert_eq!(first.sent.load(Ordering::Relaxed), 2);
        assert_eq!(second.sent.load(Ordering::Relaxed), 1);
        assert_eq!(queued(&app, &second_id), second_queue);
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
        assert_eq!(queued(&app, &second_id), second_queue);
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
