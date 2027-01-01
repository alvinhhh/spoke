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
#[test]
fn only_new_spoke_links_get_a_year_and_retries_do_not_reset_the_clock() {
    for (origin, days) in [
        (spoke_store::tracking::SPOKE_ORIGIN, 365),
        ("https://spoke-open.alvinhua.ng.example.org", 14),
        (ROOT, 14),
    ] {
        let (_dir, app, d) = prepare(false);
        run(&app, json!({"action":"configure","confirmed":true,"origin":origin,"pixel":true,"receipt":false})).unwrap();
        let job = claim(&app, &d);
        let state = app.lock().unwrap();
        let m = state.store.mailbox("work").unwrap();
        let created = now();
        let (first, fresh) = m
            .reserve_image(&job, origin, &"a".repeat(43), created)
            .unwrap();
        assert!(fresh);
        assert_eq!(first.event.expires_at, created + days * 86_400);
        let (retried, fresh) = m
            .reserve_image(&job, origin, &"b".repeat(43), created + 60)
            .unwrap();
        assert!(!fresh);
        assert_eq!(retried.event.expires_at, first.event.expires_at);
        assert!(
            !m.image_events(first.event.expires_at - 1, 0)
                .unwrap()
                .is_empty()
        );
        assert!(
            m.image_events(first.event.expires_at, 0)
                .unwrap()
                .is_empty()
        );
    }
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
            assert!(options.spoke_footer);
            assert_eq!(
                message.body.trim_end(),
                spoke_sync::with_spoke_footer(&format!("Edited offline for {id}"))
            );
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
                last: Some(first),
                source: None,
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

fn activate(app: &Engine, d: &Draft) -> String {
    let id = &d.account_id;
    let job = claim(app, d);
    let mut key = String::new();
    app.options_with(id, &job, &Arc::default(), |_, secret| {
        key = secret.expose().to_owned();
        Ok(())
    })
    .unwrap();
    assert!(!key.is_empty());
    app.lock()
        .unwrap()
        .store
        .mailbox_mut(id)
        .unwrap()
        .settle_delivery(&job, SendOutcome::Submitted, true)
        .unwrap();
    key
}

fn activity(app: &Engine, id: Option<&str>, status: bool) -> Value {
    app.execute(
        serde_json::from_value(json!({
            "op":"openActivity", "accountId":id, "statusOnly":status,
        }))
        .unwrap(),
    )
    .unwrap()
}

fn observed(at: i64, last: i64) -> spoke_sync::Result<Option<Load>> {
    Ok(Some(Load {
        first_load_at: Some(at),
        last_load_at: Some(last),
        last_load_source: None,
        expires_at: at + 3600,
    }))
}

#[test]
fn footer_preferences_are_independent_of_tracking_and_frozen_before_restart() {
    for (account, draft) in [
        (true, None),
        (false, None),
        (true, Some(false)),
        (false, Some(true)),
    ] {
        let (dir, app, d) = prepare(false);
        let initial = run(&app, json!({"action":"status"})).unwrap();
        assert_eq!(initial["spokeFooter"], true);
        assert!(initial["origin"].is_null());
        assert_eq!(
            (initial["pixel"].as_bool(), initial["receipt"].as_bool()),
            (Some(false), Some(false))
        );
        if option_env!("SPOKE_HOSTED_OPENS") != Some("0") {
            assert_eq!(initial["hostedOrigin"], spoke_store::tracking::SPOKE_ORIGIN);
        }
        let configure = |on| json!({"action":"configure","origin":null,"pixel":false,"receipt":false,"spokeFooter":on,"confirmed":true});
        let status = json!({"action":"status","draftId":d.id});
        run(&app, configure(account)).unwrap();
        // Older clients change receipt options without overwriting the footer.
        run(
            &app,
            json!({"action":"configure","origin":null,"pixel":false,"receipt":false,"confirmed":true}),
        )
        .unwrap();
        assert_eq!(run(&app, status.clone()).unwrap()["spokeFooter"], account);
        let expected = draft.unwrap_or(account);
        if let Some(on) = draft {
            run(&app, json!({"action":"choose","draftId":d.id,"origin":null,"pixel":false,"receipt":false,"spokeFooter":on})).unwrap();
            run(
                &app,
                json!({"action":"choose","draftId":d.id,"origin":null,"pixel":false,"receipt":false}),
            )
            .unwrap();
        }
        assert_eq!(run(&app, status.clone()).unwrap()["spokeFooter"], expected);
        assert_eq!(
            run(
                &app,
                json!({"action":"status","accountId":"home","draftId":d.id})
            )
            .unwrap()["spokeFooter"],
            true
        );
        app.lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .queue(&d, now() - 20)
            .unwrap();
        run(&app, configure(!expected)).unwrap();
        drop(app);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let restored = run(&app, status).unwrap();
        assert_eq!(restored["spokeFooter"], expected);
        assert!(restored.get("hostedOrigin").is_none());
        let job = app
            .lock()
            .unwrap()
            .store
            .mailbox_mut("work")
            .unwrap()
            .claim(now())
            .unwrap()
            .unwrap();
        assert_eq!(job.draft.body, d.body);
        let options = app
            .options_with("work", &job, &Arc::default(), |_, _| {
                panic!("footer attempted image registration")
            })
            .unwrap();
        assert_eq!(options.spoke_footer, expected);
        assert!(!options.request_receipt && options.pixel_url.is_none());
        let parsed = outgoing(&app, &job, &options);
        assert_eq!(
            parsed.body.trim_end(),
            if expected {
                spoke_sync::with_spoke_footer(&d.body)
            } else {
                d.body
            }
        );
        assert_eq!(parsed.remote_images, 0);
        assert_eq!(run(&app, json!({"action":"events"})).unwrap(), json!([]));
    }
}

#[test]
fn offering_a_service_never_configures_tracking_or_changes_a_draft() {
    for sample in [false, true] {
        let (_dir, app, d) = prepare(sample);
        let state = app.lock().unwrap();
        let m = state.store.mailbox("work").unwrap();
        let no_offer = settings_with_service(m, None, false).unwrap();
        assert!(no_offer.get("hostedOrigin").is_none());
        let mut offer = settings_with_service(m, None, true).unwrap();
        if !sample {
            assert_eq!(
                offer.as_object_mut().unwrap().remove("hostedOrigin"),
                Some(json!("https://spoke-open.alvinhua.ng"))
            );
        }
        assert_eq!(offer, no_offer);
        let draft = settings_with_service(m, Some(&d.id), true).unwrap();
        assert!(draft.get("hostedOrigin").is_none());
        assert!(draft["origin"].is_null());
        assert_eq!(draft["pixel"], false);
        assert_eq!(draft["receipt"], false);
    }
}

#[test]
fn the_client_label_follows_only_the_latest_load_even_after_reopening() {
    use spoke_model::LoadSource::*;
    let (dir, app, draft) = prepare(false);
    configure(&app);
    let work = activate(&app, &draft);
    let first = now();
    let load = |app: &Engine, delta, source| {
        let feed = app
            .activity_with(Some("work"), true, false, &Arc::default(), |_, key| {
                assert_eq!(key.expose(), work);
                Ok(Some(Load {
                    first_load_at: Some(first),
                    last_load_at: Some(first + delta),
                    last_load_source: source,
                    expires_at: first + 3600,
                }))
            })
            .unwrap();
        assert_eq!(feed["partial"], false);
        assert_eq!(feed["rows"].as_array().unwrap().len(), 1);
        feed["rows"][0].clone()
    };
    let phone = load(&app, 2, Some(Phone));
    assert_eq!(phone["lastLoadSource"], "phone");
    assert_eq!(phone["lastLoadAt"], first + 2);
    assert_eq!(load(&app, 1, Some(Computer)), phone);
    assert_eq!(load(&app, 2, Some(Scanner)), phone);
    assert_eq!(load(&app, 2, None), phone);
    assert_eq!(activity(&app, Some("home"), false)["rows"], json!([]));
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(activity(&app, Some("work"), false)["rows"][0], phone);
    assert_eq!(load(&app, 4, Some(Proxy))["lastLoadSource"], "proxy");
    // A server that only reports times must not inherit the previous device.
    let old_server = load(&app, 5, None);
    assert!(old_server.get("lastLoadSource").is_none());
    assert_eq!(old_server["firstLoadAt"], first);
    assert_eq!(old_server["lastLoadAt"], first + 5);
    assert_eq!(load(&app, 4, Some(Phone)), old_server);
    assert_eq!(load(&app, 5, Some(Agent))["lastLoadSource"], "agent");
    update(&app, &history(&app)[0], true, Ok(None)).unwrap();
    assert_eq!(activity(&app, None, false)["rows"], json!([]));
}

#[test]
fn group_image_history_shows_a_count_before_any_load_without_disclosing_addresses() {
    let (dir, app, mut d) = prepare(false);
    d.cc = "visible@example.test".into();
    d.bcc = "private@example.test".into();
    configure(&app);
    let key = activate(&app, &d);
    let event = &history(&app)[0];
    assert!(event["firstLoadAt"].is_null());
    let checked = update(&app, event, false, Ok(None)).unwrap();
    let stopped = update(&app, event, true, Ok(None)).unwrap();
    let rows = [event.clone(), checked, stopped.clone()];
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(history(&app)[0], stopped);
    for row in rows {
        assert_eq!(row["recipientCount"], 3);
        assert!(row.get("recipient").is_none());
        assert_eq!(row["subject"], d.subject);
        for private in [&d.to, &d.cc, &d.bcc, &key] {
            assert!(!row.to_string().contains(private.as_str()));
        }
    }
    assert_eq!(stopped["state"], "revoked");
}

#[test]
fn activity_is_local_sorted_by_last_load_and_isolated_across_mailboxes() {
    let (dir, app, d) = prepare(false);
    assert_eq!(activity(&app, None, true)["enabled"], false);
    configure(&app);
    let work = activate(&app, &d);
    let home = Draft {
        account_id: "home".into(),
        subject: "Birthday".into(),
        cc: "friend@example.test".into(),
        bcc: "blind@example.test".into(),
        ..d.clone()
    };
    run(
        &app,
        json!({"action":"configure","accountId":"home","confirmed":true,"origin":ROOT,
        "pixel":true,"receipt":false}),
    )
    .unwrap();
    let other = activate(&app, &home);
    assert_ne!(work, other);
    assert_eq!(activity(&app, None, false)["rows"], json!([]));
    let now = now();
    let feed = app
        .activity_with(None, true, false, &Arc::default(), |client, key| {
            assert!(app.local.try_lock().is_ok());
            assert_eq!(client.origin(), ROOT);
            if key.expose() == work {
                observed(now, now + 14)
            } else {
                assert_eq!(key.expose(), other);
                observed(now + 1, now + 5)
            }
        })
        .unwrap();
    assert_eq!(feed["partial"], false);
    let rows = feed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["accountId"], "work");
    assert_eq!(rows[0]["subject"], "Schedule");
    assert_eq!(rows[0]["recipient"], d.to);
    assert_eq!(rows[0]["recipientCount"], 1);
    assert_eq!(rows[0]["firstLoadAt"], now);
    assert_eq!(rows[0]["lastLoadAt"], now + 14);
    assert_eq!(rows[1]["subject"], "Birthday");
    assert_eq!(rows[1]["recipientCount"], 3);
    assert_eq!(rows[1]["recipient"], Value::Null);
    for forbidden in [
        work.as_str(),
        other.as_str(),
        ROOT,
        &home.bcc,
        &home.cc,
        d.body.as_str(),
    ] {
        assert!(!feed.to_string().contains(forbidden));
    }
    assert_eq!(activity(&app, Some("work"), true)["rows"], json!([]));
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(
        activity(&app, Some("home"), false)["rows"],
        json!([rows[1]])
    );
    assert_eq!(activity(&app, None, false), feed);
    let earlier = app
        .activity_with(Some("work"), true, false, &Arc::default(), |_, key| {
            assert_eq!(key.expose(), work);
            observed(now, now + 2)
        })
        .unwrap();
    assert_eq!(earlier["rows"], json!([rows[0]]));
    let failed = app
        .activity_with(None, true, false, &Arc::default(), |_, _| {
            Err(Remote::Offline)
        })
        .unwrap();
    assert_eq!(failed["partial"], true);
    assert_eq!(failed["rows"], feed["rows"]);
    let work_event = &history(&app)[0];
    update(&app, work_event, true, Ok(None)).unwrap();
    assert_eq!(activity(&app, None, false)["rows"], json!([rows[1]]));
    app.lock()
        .unwrap()
        .store
        .mailbox("home")
        .unwrap()
        .prune_images(now + 7200)
        .unwrap();
    assert_eq!(activity(&app, None, false)["rows"], json!([]));
}

#[test]
fn activity_never_contacts_a_disabled_replaced_busy_or_offline_source() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    activate(&app, &d);
    let refresh = || {
        app.activity_with(Some("work"), true, false, &Arc::default(), |_, _| {
            panic!("image lookup outside active mailbox")
        })
        .unwrap()
    };
    app.busy.lock().unwrap().insert("work".into());
    assert_eq!(refresh()["partial"], true);
    app.busy.lock().unwrap().remove("work");
    app.lock()
        .unwrap()
        .store
        .mailbox("work")
        .unwrap()
        .set("offline", &true)
        .unwrap();
    assert_eq!(refresh()["partial"], true);
    app.lock()
        .unwrap()
        .store
        .mailbox("work")
        .unwrap()
        .clear("offline")
        .unwrap();
    for (origin, pixel) in [(Some("https://new.example.org"), true), (None, false)] {
        run(&app,json!({"action":"configure","confirmed":true,"origin":origin,"pixel":pixel,"receipt":false})).unwrap();
        assert_eq!(refresh()["enabled"], pixel);
        assert_eq!(refresh()["rows"], json!([]));
    }
    assert!(
        app.open_activity(None, true, true, &Arc::default())
            .is_err()
    );
    assert!(
        app.open_activity(Some("unknown"), false, false, &Arc::default())
            .is_err()
    );
}

#[test]
fn activity_supports_one_message_without_enabling_tracking_by_default() {
    let (_dir, app, d) = prepare(false);
    run(
        &app,
        json!({"action":"configure","confirmed":true,"origin":ROOT,
        "pixel":false,"receipt":false}),
    )
    .unwrap();
    assert_eq!(activity(&app, None, true)["enabled"], false);
    run(
        &app,
        json!({"action":"choose","draftId":d.id,"origin":ROOT,
        "pixel":true,"receipt":false}),
    )
    .unwrap();
    activate(&app, &d);
    let now = now();
    let page = app
        .activity_with(None, true, false, &Arc::default(), |_, _| {
            assert!(!app.busy.lock().unwrap().contains("work"));
            observed(now + 360, now + 361)
        })
        .unwrap();
    assert_eq!(page["rows"][0]["lastLoadAt"], now + 361);
    assert_eq!(
        run(&app, json!({"action":"status"})).unwrap()["pixel"],
        false
    );

    // An in-flight read cannot stop a disconnect or publish the old
    // service's result after the settings change.
    let page = app
        .activity_with(None, true, false, &Arc::default(), |_, _| {
            run(
                &app,
                json!({"action":"configure","confirmed":true,"origin":null,
            "pixel":false,"receipt":false}),
            )
            .unwrap();
            observed(now, now + 480)
        })
        .unwrap();
    assert_eq!(page["enabled"], false);
    assert_eq!(page["rows"], json!([]));
}

#[test]
fn activity_disconnected_mailbox_does_not_hide_or_delay_another_mailbox() {
    let (_dir, app, mut d) = prepare(false);
    run(
        &app,
        json!({"action":"configure","accountId":"home","confirmed":true,
               "origin":ROOT,"pixel":true,"receipt":false}),
    )
    .unwrap();
    let home = activate(
        &app,
        &Draft {
            account_id: "home".into(),
            ..d.clone()
        },
    );
    let at = now();
    // Leave the only Home event behind all the unchecked Work events.
    let prior = app
        .activity_with(Some("home"), true, false, &Arc::default(), |_, _| {
            Ok(Some(Load {
                first_load_at: Some(0),
                last_load_at: Some(0),
                last_load_source: None,
                expires_at: at + 3600,
            }))
        })
        .unwrap();
    assert_eq!(prior["rows"][0]["firstLoadAt"], 0);
    configure(&app);
    for i in 0..12 {
        d.id = format!("sent-{i}");
        app.lock()
            .unwrap()
            .store
            .mailbox("work")
            .unwrap()
            .origin(&d, "work@mail.test", None, at)
            .unwrap();
        activate(&app, &d);
    }
    let mut calls = 0;
    let page = app
        .activity_with(None, true, false, &Arc::default(), |_, secret| {
            calls += 1;
            if calls == 1 {
                assert_ne!(secret.expose(), home);
                run(
                    &app,
                    json!({"action":"configure","confirmed":true,"origin":null,
                "pixel":false,"receipt":false}),
                )
                .unwrap();
            } else {
                assert_eq!(secret.expose(), home);
            }
            observed(at, at + 1)
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert_eq!(page["enabled"], true);
    assert_eq!(page["partial"], false);
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(page["rows"][0]["accountId"], "home");
    assert_eq!(page["rows"][0]["firstLoadAt"], 0);
    assert_eq!(page["rows"][0]["lastLoadAt"], at + 1);
}

#[test]
fn activity_skips_invalid_events_and_rotates_through_older_messages() {
    let (_dir, app, mut d) = prepare(false);
    configure(&app);
    let mut keys = Vec::new();
    for i in 0..14 {
        d.id = format!("tracked-{i}");
        d.subject = format!("Issue {i}");
        app.lock()
            .unwrap()
            .store
            .mailbox("work")
            .unwrap()
            .origin(&d, "work@mail.test", None, now())
            .unwrap();
        keys.push(activate(&app, &d));
    }
    let mut seen = Vec::new();
    let at = now();
    let page = app
        .activity_with(None, true, false, &Arc::default(), |_, key| {
            seen.push(key.expose().to_string());
            if seen.len() == 1 {
                return Err(Remote::Protocol);
            }
            observed(at, at)
        })
        .unwrap();
    assert_eq!(page["partial"], true);
    assert_eq!(seen.len(), 12);
    assert_eq!(page["rows"].as_array().unwrap().len(), 11);
    app.activity_with(None, true, false, &Arc::default(), |_, key| {
        seen.push(key.expose().to_string());
        observed(at, at)
    })
    .unwrap();
    assert!(keys.iter().all(|k| seen[..14].contains(k)));
}

#[test]
fn activity_cancellation_drops_the_result_and_releases_the_lease() {
    let (_dir, app, d) = prepare(false);
    configure(&app);
    activate(&app, &d);
    let cancel: Cancel = Arc::default();
    let result = app.activity_with(None, true, false, &cancel, |_, _| {
        cancel.store(true, Ordering::Release);
        observed(now(), now())
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(activity(&app, None, false)["rows"], json!([]));
    assert!(app.busy.lock().unwrap().is_empty());
}

#[test]
fn sample_activity_uses_only_seeded_sent_mail_without_a_service() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    crate::sample::install(&mut app.lock().unwrap().store, now()).unwrap();
    assert_eq!(activity(&app, None, true)["enabled"], false);
    configure(&app);
    let feed = app
        .activity_with(None, true, false, &Arc::default(), |_, _| {
            panic!("sample network")
        })
        .unwrap();
    let rows = feed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["threadId"], "delivery");
    assert_eq!(rows[0]["recipient"], "courier@port.example");
    assert!(
        rows.iter()
            .all(|r| r["accountId"] == "work" && r["sample"] == true)
    );
    assert_eq!(activity(&app, Some("personal"), false)["enabled"], false);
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
                last_load_at: Some(time),
                last_load_source: None,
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
    assert_eq!(removed["recipientCount"], 1);
    assert_eq!(removed["recipient"], d.to);
    assert_eq!(history(&app)[0], removed);
    assert_eq!(activity(&app, None, false)["rows"], json!([]));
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
