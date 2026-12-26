use super::*;
use spoke_model::Draft;
use spoke_store::SendOutcome;

const ROOT: &str = "https://images.example.org";
const KEY: [u8; 32] = [84; 32];

fn prepare(sample: bool) -> (tempfile::TempDir, Engine, Draft) {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let d = Draft {
        account_id: "work".into(),
        id: "one".into(),
        to: "attendee@example.test".into(),
        body: "Could you confirm today's time?".into(),
        subject: "Schedule".into(),
        revision: 1,
        ..Default::default()
    };
    let mut state = app.lock().unwrap();
    for id in ["work", "home"] {
        let sender = format!("{id}@mail.test");
        state
            .store
            .register(Account {
                id: id.into(),
                email: sender.clone(),
                name: "Kim".into(),
                signature: String::new(),
                aliases: vec![],
                provider: Provider::Imap,
                sample,
            })
            .unwrap();
        state
            .store
            .mailbox(id)
            .unwrap()
            .origin(
                &Draft {
                    account_id: id.into(),
                    ..d.clone()
                },
                &sender,
                None,
                now(),
            )
            .unwrap();
    }
    drop(state);
    (dir, app, d)
}
fn run(app: &Engine, mut request: Value) -> Result<Value> {
    request["op"] = json!("tracking");
    if request.get("accountId").is_none() {
        request["accountId"] = json!("work")
    }
    app.execute(serde_json::from_value(request)?)
}
fn configure(app: &Engine) {
    let cfg = run(
        app,
        json!({"action":"configure","confirmed":true,"origin":ROOT,"pixel":true,"receipt":true}),
    )
    .unwrap();
    assert_eq!(cfg["pixel"], true);
    assert_eq!(cfg["origin"], ROOT);
}
fn claim(app: &Engine, d: &Draft) -> Delivery {
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(&d.account_id).unwrap();
    m.queue(d, now() - 20).unwrap();
    m.claim(now()).unwrap().unwrap()
}

fn outgoing(app: &Engine, job: &Delivery, options: &DeliveryOptions) -> spoke_model::Message {
    let state = app.lock().unwrap();
    let account = &state.store.mailbox(&job.draft.account_id).unwrap().account;
    let raw = spoke_sync::outgoing_from(
        account,
        &job.sender,
        &job.draft,
        None,
        &job.internet_id,
        options,
    )
    .unwrap();
    spoke_sync::parse_mime(&raw).unwrap()
}

#[test]
fn offline_edits_keep_same_id_drafts_independent_through_mime_encoding() {
    for work_receipt in [false, true] {
        let choices = [("work", false, work_receipt), ("home", true, !work_receipt)];
        let (dir, app, d) = prepare(false);
        for (id, pixel, receipt) in choices {
            let mut draft = Draft {
                account_id: id.into(),
                ..d.clone()
            };
            app.execute(Request::Save {
                draft: draft.clone(),
                expected_revision: Some(-1),
            })
            .unwrap();
            run(
                &app,
                json!({"accountId":id,"action":"configure","confirmed":true,
                   "origin":ROOT,"pixel":!pixel,"receipt":!receipt}),
            )
            .unwrap();
            run(
                &app,
                json!({"accountId":id,"action":"choose","draftId":draft.id,
                   "origin":ROOT,"pixel":pixel,"receipt":receipt}),
            )
            .unwrap();
            draft.revision += 1;
            draft.body = format!("Edited offline for {id}");
            app.execute(Request::Save {
                draft,
                expected_revision: Some(1),
            })
            .unwrap();
        }
        drop(app);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        for (id, pixel, receipt) in choices.into_iter().rev() {
            let draft = app
                .lock()
                .unwrap()
                .store
                .mailbox(id)
                .unwrap()
                .draft(&d.id)
                .unwrap()
                .unwrap();
            let job = claim(&app, &draft);
            let options = app
                .options_with(id, &job, &Arc::default(), |_, _| {
                    assert!(pixel, "opted-out draft attempted registration");
                    Ok(())
                })
                .unwrap();
            let message = outgoing(&app, &job, &options);
            assert_eq!(message.body.trim_end(), format!("Edited offline for {id}"));
            assert_eq!(message.remote_images, u32::from(pixel));
            assert_eq!(message.receipt_requested, receipt);
        }
        assert_eq!(history(&app), json!([]));
    }
}

#[test]
fn requeue_after_service_change_keeps_receipt_without_reusing_the_old_image() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    app.options_with("work", &job, &Arc::default(), |_, _| Ok(()))
        .unwrap();
    let original = history(&app);
    let draft = {
        let mut state = app.lock().unwrap();
        let m = state.store.mailbox_mut("work").unwrap();
        m.settle(&job, SendOutcome::Failed).unwrap();
        m.cancel(&d.id).unwrap()
    };
    let other = "https://other.example.com";
    run(
        &app,
        json!({"action":"configure","confirmed":true,"origin":other,"pixel":false,"receipt":false}),
    )
    .unwrap();
    run(
        &app,
        json!({"action":"choose","draftId":d.id,"origin":other,"pixel":true,"receipt":true}),
    )
    .unwrap();
    let next = claim(&app, &draft);
    assert_eq!(next.internet_id, job.internet_id);
    let options = app
        .options_with("work", &next, &Arc::default(), |_, _| {
            panic!("the old capability must never reach the replacement service")
        })
        .unwrap();
    let message = outgoing(&app, &next, &options);
    assert_eq!(message.remote_images, 0);
    assert!(message.receipt_requested);
    assert_eq!(history(&app), original);
}

#[test]
fn cancellation_during_a_failed_registration_stops_delivery_preparation() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    let cancel = Arc::default();
    let result = app.options_with("work", &job, &cancel, |_, _| {
        cancel.store(true, Ordering::Release);
        Err(Remote::Offline)
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(history(&app)[0]["state"], "unavailable");
}

#[test]
fn recipient_choice_persists_only_in_its_mailbox_and_does_not_change_in_the_queue() {
    let (dir, app, d) = prepare(false);
    assert_eq!(
        run(&app, json!({"action":"status"})).unwrap()["origin"],
        Value::Null
    );
    let unapproved =
        json!({"action":"configure","origin":ROOT,"pixel":true,"receipt":true,"confirmed":false});
    assert_eq!(run(&app, unapproved), Err(Error::Denied));
    configure(&app);
    let other = run(
        &app,
        json!({"action":"status","accountId":"home","draftId":"one"}),
    )
    .unwrap();
    assert_eq!(other["pixel"], false);
    assert_eq!(other["receipt"], false);
    let choice =
        json!({"action":"choose","draftId":"one","origin":ROOT,"pixel":false,"receipt":true});
    assert_eq!(run(&app, choice.clone()).unwrap()["pixel"], false);
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(
        run(&app, json!({"action":"status","draftId":"one"})).unwrap()["pixel"],
        false
    );
    let job = claim(&app, &d);
    assert!(run(&app, choice).is_err());
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| panic!("disabled"))
        .unwrap();
    assert!(options.request_receipt);
    assert!(options.pixel_url.is_none());
    assert_eq!(run(&app, json!({"action":"events"})).unwrap(), json!([]));
}

#[test]
fn setup_cannot_redirect_queued_mail_or_restart_a_disconnected_registration() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    run(&app,json!({"action":"configure","confirmed":true,"origin":"https://other.example.com","pixel":true,"receipt":false})).unwrap();
    configure(&app);
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| panic!("revoked"))
        .unwrap();
    assert!(options.pixel_url.is_none());
    assert!(options.request_receipt);
    let wrong = app.options_with("home", &job, &Arc::default(), |_, _| {
        panic!("not this account")
    });
    assert!(matches!(
        wrong,
        Err(Error::Store(spoke_store::Error::WrongAccount))
    ));
}
#[test]
fn sample_and_cancel_never_register_a_pixel() {
    for sample in [true, false] {
        let (_dir, app, d) = prepare(sample);
        configure(&app);
        let job = claim(&app, &d);
        let cancel = Arc::new(AtomicBool::new(!sample));
        let options = app.options_with("work", &job, &cancel, |_, _| panic!("network forbidden"));
        if sample {
            assert!(options.unwrap().pixel_url.is_none());
        } else {
            assert!(matches!(options, Err(Error::Cancelled)));
        }
        assert_eq!(run(&app, json!({"action":"events"})).unwrap(), json!([]));
    }
}
#[test]
fn image_outage_leaves_receipt_and_delivery_independent() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| Err(Remote::Offline))
        .unwrap();
    assert!(options.pixel_url.is_none() && options.request_receipt);
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Submitted)
        .unwrap();
    let events = run(&app, json!({"action":"events"})).unwrap();
    assert_eq!(events[0]["state"], "unavailable");
    assert_eq!(events[0]["subject"], "Schedule");
    assert!(
        app.lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .claim(now() + 100)
            .unwrap()
            .is_none()
    );
}
#[test]
fn one_capability_survives_retry_and_never_crosses_the_native_boundary() {
    let (dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    let mut secret = String::new();
    let options = app
        .options_with("work", &job, &Arc::default(), |server, token| {
            assert_eq!(server.origin(), ROOT);
            // Calls to the image service run outside the application state lock.
            assert!(app.local.try_lock().is_ok());
            secret = token.expose().into();
            Ok(())
        })
        .unwrap();
    let url = options.pixel_url.unwrap();
    assert!(url.starts_with(&format!("{ROOT}/v1/p/")));
    assert!(!url.contains(&secret));
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Retry { at: now() })
        .unwrap();
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let job = app
        .lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .claim(now() + 20)
        .unwrap()
        .unwrap();
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| {
            panic!("duplicate PUT")
        })
        .unwrap();
    assert_eq!(options.pixel_url, Some(url));
    let events = run(&app, json!({"action":"events"})).unwrap();
    assert_eq!(events.as_array().unwrap().len(), 1);
    assert!(!events.to_string().contains(&secret));
    let id = events[0]["eventId"].as_str().unwrap();
    let state = app.lock().unwrap();
    let m = state.store.mailbox("work").unwrap();
    assert!(
        state
            .store
            .mailbox("home")
            .unwrap()
            .image_grant(id, ROOT, now())
            .is_err()
    );
    let grant = m.image_grant(id, ROOT, now()).unwrap();
    let first = now();
    assert_eq!(grant.event.state, "reserved");
    assert!(
        m.image_update(
            &grant,
            first,
            Update::Loaded {
                first: Some(first),
                expires: first + 3600
            }
        )
        .is_err()
    );
    assert!(
        m.image_events(first + spoke_store::tracking::LIFETIME, 0)
            .unwrap()
            .is_empty()
    );
}

fn history(app: &Engine) -> Value {
    run(app, json!({"action":"events"})).unwrap()
}

fn update(
    app: &Engine,
    event: &Value,
    revoke: bool,
    result: spoke_sync::Result<Option<Load>>,
) -> Result<Value> {
    let event_id = event["eventId"].as_str().unwrap().to_string();
    let origin = ROOT.to_owned();
    let command = if revoke {
        Command::Revoke { event_id, origin }
    } else {
        Command::Refresh { event_id, origin }
    };
    app.tracking_with("work", command, &Arc::default(), |_, _, deleting| {
        assert_eq!(deleting, revoke);
        // The result of a transport request must never be needed to read local mail.
        assert!(app.local.try_lock().is_ok());
        result
    })
}

#[test]
fn a_missing_status_is_not_a_delete_receipt() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    app.options_with("work", &job, &Arc::default(), |_, _| Ok(()))
        .unwrap();
    assert_eq!(history(&app)[0]["state"], "reserved");
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle_delivery(&job, SendOutcome::Submitted, true)
        .unwrap();
    let registered = &history(&app)[0];
    assert_eq!(registered["state"], "active");
    let first = now();
    for (time, expires) in [(first, first + 3600), (first + 8, first + 5400)] {
        let current = update(
            &app,
            registered,
            false,
            Ok(Some(Load {
                first_load_at: Some(time),
                expires_at: expires,
            })),
        )
        .unwrap();
        assert_eq!(current["firstLoadAt"], first);
        assert_eq!(current["expiresAt"], first + 3600);
    }
    let missing = update(&app, registered, false, Ok(None)).unwrap();
    assert_eq!(missing["state"], "missing");
    assert_eq!(missing["firstLoadAt"], first);
    let removed = update(&app, &missing, true, Ok(None)).unwrap();
    assert_eq!(removed["state"], "revoked");
    assert!(removed["firstLoadAt"].is_null());
    assert!(update(&app, &missing, true, Ok(None)).is_err());
    assert!(update(&app, &missing, false, Ok(None)).is_err());
}

#[test]
fn offline_removal_survives_restart_and_suppresses_image_on_valid_send_retry() {
    let (dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| Ok(()))
        .unwrap();
    assert!(options.pixel_url.is_some());
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Retry { at: now() })
        .unwrap();
    let event = &history(&app)[0];
    assert_eq!(
        update(&app, event, true, Err(Remote::Offline)),
        Err(Error::Offline)
    );
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(history(&app)[0]["state"], "removing");
    let job = app
        .lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .claim(now() + 1)
        .unwrap()
        .unwrap();
    let options = app
        .options_with("work", &job, &Arc::default(), |_, _| {
            panic!("removal pending")
        })
        .unwrap();
    assert!(options.pixel_url.is_none());
    assert!(options.request_receipt);
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle_delivery(&job, SendOutcome::Submitted, false)
        .unwrap();
    assert_eq!(
        update(&app, event, true, Ok(None)).unwrap()["state"],
        "revoked"
    );
}

#[test]
fn queued_status_is_the_captured_selection_and_omission_never_disconnects() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let _job = claim(&app, &d);
    let mut settings = json!({"action":"configure","pixel":false,"receipt":false,"confirmed":true});
    assert!(run(&app, settings.clone()).is_err());
    settings["origin"] = json!(ROOT);
    run(&app, settings.clone()).unwrap();
    let read = || run(&app, json!({"action":"status","draftId":"one"})).unwrap();
    assert_eq!(read()["pixel"], true);
    assert_eq!(read()["receipt"], true);
    settings["origin"] = Value::Null;
    run(&app, settings).unwrap();
    assert_eq!(read()["pixel"], false);
    assert_eq!(read()["receipt"], true);
}

#[test]
fn failed_registration_can_retry_only_with_the_original_capability() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    let job = claim(&app, &d);
    let mut first = String::new();
    let options = app
        .options_with("work", &job, &Arc::default(), |_, key| {
            first = key.expose().into();
            Err(Remote::Offline)
        })
        .unwrap();
    assert!(options.pixel_url.is_none());
    app.lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Retry { at: now() })
        .unwrap();
    let next = app
        .lock()
        .unwrap()
        .store
        .mailbox_mut("work")
        .unwrap()
        .claim(now() + 1)
        .unwrap()
        .unwrap();
    assert!(
        app.options_with("work", &job, &Arc::default(), |_, _| panic!(
            "expired claim"
        ))
        .is_err()
    );
    let options = app
        .options_with("work", &next, &Arc::default(), |_, key| {
            assert!(key.expose() == first);
            Ok(())
        })
        .unwrap();
    assert!(options.pixel_url.is_some());
    assert_eq!(history(&app).as_array().unwrap().len(), 1);
}

#[test]
fn unsubmitted_reservations_are_never_shown_as_active() {
    for result in [
        SendOutcome::Conflict,
        SendOutcome::Missing,
        SendOutcome::Submitted,
        SendOutcome::Failed,
    ] {
        let (_dir, app, d) = prepare(false);
        configure(&app);
        let job = claim(&app, &d);
        let _ = app
            .options_with("work", &job, &Arc::default(), |_, _| Ok(()))
            .unwrap();
        app.lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .settle_delivery(&job, result, false)
            .unwrap();
        assert_ne!(history(&app)[0]["state"], "active");
    }
}

#[test]
fn expiring_history_never_rearms_an_image_on_automatic_retry() {
    for delete in [None, Some(Err(Remote::Offline)), Some(Ok(None))] {
        let (dir, app, draft) = prepare(false);
        configure(&app);
        let job = claim(&app, &draft);
        let options = app
            .options_with("work", &job, &Arc::default(), |_, _| Ok(()))
            .unwrap();
        assert!(options.pixel_url.is_some());
        app.lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .settle(&job, SendOutcome::Retry { at: now() })
            .unwrap();
        let event = &history(&app)[0];
        if let Some(result) = delete {
            let success = result.is_ok();
            let removed = update(&app, event, true, result);
            assert_eq!(removed.is_ok(), success);
        }
        let expiry = event["expiresAt"].as_i64().unwrap();
        app.lock()
            .unwrap()
            .store
            .mailbox("work")
            .unwrap()
            .prune_images(expiry)
            .unwrap();
        drop(app);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        assert_eq!(history(&app), json!([]));
        let selection = run(&app, json!({"action":"status","draftId":"one"})).unwrap();
        assert_eq!(selection["pixel"], false);
        assert_eq!(selection["receipt"], true);
        let retry = app
            .lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .claim(expiry + 1)
            .unwrap()
            .unwrap();
        let options = app
            .options_with("work", &retry, &Arc::default(), |_, _| {
                panic!("an expired capability cannot be replaced silently")
            })
            .unwrap();
        assert!(options.pixel_url.is_none() && options.request_receipt);
    }
}
