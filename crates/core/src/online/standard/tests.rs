use super::*;
use spoke_model::{Draft, Message, Mutation, Page};
use spoke_sync::{Coverage, standard::mail_settings};
use std::sync::atomic::AtomicUsize;

mod greenmail;
mod imap;
mod parent;
mod reauth;

#[derive(Clone)]
struct Fake {
    settings: MailServerSettings,
    refused: bool,
    changed: Arc<AtomicUsize>,
    sent: Arc<AtomicUsize>,
    pages: Arc<AtomicUsize>,
    second_delivery: bool,
    pop_arrival: Option<Coverage>,
    pop_waiting: Option<&'static str>,
    pop_overflow: bool,
    split_delta: bool,
    interrupt: Option<Cancel>,
    limited: bool,
    receive_failure: Option<Remote>,
    write_failure: Option<Remote>,
    send_failure: Option<Remote>,
    checked: Arc<AtomicUsize>,
}

fn fake(provider: Provider) -> Fake {
    let mut settings = mail_settings("worker@fastmail.com")
        .unwrap()
        .settings
        .unwrap();
    settings.provider = provider;
    if provider == Provider::Pop3 {
        settings.incoming_host = "pop.fastmail.com".into();
        settings.incoming_port = 995;
    }
    Fake {
        settings,
        refused: false,
        changed: Arc::default(),
        sent: Arc::default(),
        pages: Arc::default(),
        second_delivery: false,
        pop_arrival: None,
        pop_waiting: None,
        pop_overflow: false,
        split_delta: false,
        interrupt: None,
        limited: false,
        receive_failure: None,
        write_failure: None,
        send_failure: Some(Remote::Ambiguous),
        checked: Arc::default(),
    }
}

impl MailProtocol for Fake {
    fn settings(&self) -> &MailServerSettings {
        &self.settings
    }
    fn probe(&self) -> spoke_sync::Result<()> {
        if self.refused {
            Err(Remote::Unauthorized)
        } else {
            Ok(())
        }
    }
    fn receive(
        &self,
        id: &str,
        cursor: Option<&str>,
        limit: u16,
        skip_failing: bool,
    ) -> spoke_sync::Result<(Page, Coverage)> {
        self.pages.fetch_add(1, Ordering::Relaxed);
        self.probe()?;
        if let Some(failure) = self.receive_failure {
            return Err(failure);
        }
        assert_eq!(limit, if cursor.is_none() { 16 } else { 100 });
        if let Some(stop) = &self.interrupt {
            stop.store(true, Ordering::Release);
        }
        let msg = Message {
            account_id: id.into(),
            id: "item".into(),
            thread_id: "from server".into(),
            internet_id: "renewal@example.test".into(),
            from: "alice@example.test".into(),
            subject: "Annual renewal".into(),
            folder: "inbox".into(),
            at: 11111,
            unread: true,
            ..Default::default()
        };
        if let Some(coverage) = self.pop_arrival
            && !skip_failing
        {
            let arrival = match cursor {
                Some("older") => "arrival",
                Some("arrival") => "another",
                _ => return Err(Remote::Offline),
            };
            return Ok((
                Page {
                    messages: vec![Message {
                        id: arrival.into(),
                        internet_id: format!("{arrival}@example.test"),
                        subject: "New delivery".into(),
                        ..msg
                    }],
                    next: (!coverage.limited).then(|| arrival.into()),
                    cursor: coverage.limited.then(|| arrival.into()),
                    ..Default::default()
                },
                coverage,
            ));
        }
        let mut page = match cursor {
            None if self.second_delivery => Page {
                messages: vec![
                    Message {
                        id: "second".into(),
                        internet_id: "new@example.test".into(),
                        subject: "New arrival".into(),
                        ..msg.clone()
                    },
                    msg,
                ],
                next: Some("older".into()),
                ..Default::default()
            },
            None => Page {
                messages: vec![msg],
                next: Some("older".into()),
                ..Default::default()
            },
            Some("recent") => Page {
                next: Some("older".into()),
                ..Default::default()
            },
            Some("arrival" | "another") if !skip_failing => return Err(Remote::Offline),
            Some("older" | "arrival" | "another") => Page {
                cursor: Some("delta".into()),
                ..Default::default()
            },
            Some("delta") if self.split_delta => Page {
                next: Some("last".into()),
                ..Default::default()
            },
            Some("delta" | "last") if self.second_delivery => Page {
                messages: vec![Message {
                    id: "second".into(),
                    internet_id: "new@example.test".into(),
                    subject: "New arrival".into(),
                    ..msg
                }],
                cursor: Some("delta".into()),
                ..Default::default()
            },
            Some("delta") => Page {
                messages: vec![msg],
                cursor: Some("delta".into()),
                ..Default::default()
            },
            _ => return Err(Remote::Expired),
        };
        if self.limited
            && page.next.is_none()
            && let Some(waiting) = self.pop_waiting
        {
            page.pop_waiting.push(waiting.into());
        }
        page.pop_overflow = self.pop_overflow && self.limited && page.next.is_none();
        Ok((
            page,
            Coverage {
                limited: self.limited,
                ..Coverage::default()
            },
        ))
    }
    fn find(&self, _: &str, id: &str) -> spoke_sync::Result<Message> {
        assert_eq!(id, "gone");
        self.checked.fetch_add(1, Ordering::Relaxed);
        Err(Remote::NotFound)
    }
    fn change(&self, uid: &str, _: &Mutation) -> spoke_sync::Result<Option<String>> {
        assert_eq!(uid, "item");
        self.changed.fetch_add(1, Ordering::Relaxed);
        if let Some(e) = self.write_failure {
            return Err(e);
        }
        Ok(None)
    }
    fn submit(
        &self,
        account: &Account,
        draft: &Draft,
        _: Option<&Message>,
        _: &str,
        _: &spoke_sync::DeliveryOptions,
    ) -> spoke_sync::Result<()> {
        assert_eq!(account.id, draft.account_id);
        assert_eq!(account.email, self.settings.email);
        self.sent.fetch_add(1, Ordering::Relaxed);
        self.send_failure.map_or(Ok(()), Err)
    }
}

impl Fake {
    fn register(&self, engine: &Engine) -> String {
        let profile = engine.connect_servers(self, None, &Arc::default()).unwrap();
        profile["id"].as_str().unwrap().to_owned()
    }
    fn refresh(&self, engine: &Engine, id: &str) -> Result<Value> {
        engine.refresh_servers(
            id,
            SyncMode::Foreground,
            &self.interrupt.clone().unwrap_or_default(),
            |settings, _| {
                assert!(settings == self.settings);
                Ok(self.clone())
            },
        )
    }
}

#[test]
fn separate_passwords_travel_together_only_for_setup_and_sync() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[21; 32]).unwrap();
    let pair = json!({"incoming":"receive", "outgoing":"submit"});
    let settings = fake(Provider::Imap).settings;
    let login: Request = serde_json::from_value(json!({
        "op":"connectStandard", "settings":settings, "appPassword":pair
    }))
    .unwrap();
    assert!(matches!(login, Request::ConnectStandard {
        app_password: ServerPassword::Separate { incoming, outgoing }, ..
    } if *incoming == "receive" && *outgoing == "submit"));
    let prepare: Request = serde_json::from_value(json!({
        "op":"prepareStandard", "settings":settings, "appPassword":pair, "expectedId":"work"
    }))
    .unwrap();
    assert!(matches!(prepare, Request::PrepareStandard {
        app_password: ServerPassword::Separate { incoming, outgoing }, expected_id: Some(id), ..
    } if *incoming == "receive" && *outgoing == "submit" && id == "work"));
    for background in [false, true] {
        let request = serde_json::from_value(json!({
            "op":"syncStandard", "accountId":"work", "background":background, "appPassword":pair
        }))
        .unwrap();
        app.dispatch(request, Arc::default(), |id, access, mode, _| {
            assert_eq!(id, "work");
            assert!(
                mode == if background {
                    SyncMode::Background
                } else {
                    SyncMode::Foreground
                }
            );
            assert!(matches!(access, ReplyAccess::Standard {
                app_password: ServerPassword::Separate { incoming, outgoing }
            } if *incoming == "receive" && *outgoing == "submit"));
            Ok(Value::Null)
        })
        .unwrap();
    }
    for op in ["checkReplies", "loadMessage"] {
        let mut request = json!({"op":op, "accountId":"work", "appPassword":"receive"});
        if op == "loadMessage" {
            request["threadId"] = json!("thread");
            request["messageId"] = json!("message");
            request["messageRevision"] = json!("revision");
        }
        assert!(serde_json::from_value::<Request>(request.clone()).is_ok());
        request["appPassword"] = pair.clone();
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
}

#[test]
fn partial_or_ambiguous_smtp_credentials_never_select_the_shared_login() {
    for bad in [
        json!({"incoming":"receive"}),
        json!({"outgoing":"submit"}),
        json!({"incoming":"receive","outgoing":null}),
        json!({"incoming":"receive","outgoing":"submit","token":"other"}),
        json!(["receive", "submit"]),
    ] {
        let request = json!({"op":"syncStandard", "accountId":"work","appPassword":bad});
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
    let settings = fake(Provider::Imap).settings;
    for invalid in ["", "  ", "one\ntwo"] {
        let credentials: ServerPassword = serde_json::from_value(json!({
            "incoming":"receive", "outgoing":invalid
        }))
        .unwrap();
        assert!(matches!(
            credentials.server(settings.clone(), Instant::now(), Arc::default()),
            Err(Remote::Invalid)
        ));
    }
}

#[test]
fn incoming_encryption_is_bound_to_the_stored_account_before_sign_in() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let key = [84; 32];
        let mut server = fake(provider);
        server.settings.incoming_port = 8110;
        server.settings.incoming_start_tls = true;
        let id = {
            let app = Engine::open(dir.path(), &key).unwrap();
            server.register(&app)
        };
        let app = Engine::open(dir.path(), &key).unwrap();
        assert!(app.server_settings(&id).unwrap() == server.settings);
        let mut changed = server.clone();
        changed.settings.incoming_start_tls = false;
        changed.refused = true;
        // A probe would return Unauthorized. A changed destination or mode must
        // fail earlier, without testing the stored password against the server.
        for expected in [Some(id.as_str()), None] {
            assert_eq!(
                app.connect_servers(&changed, expected, &Arc::default()),
                Err(Error::WrongAccount)
            );
        }
        assert_eq!(
            app.refresh_servers(&id, SyncMode::Foreground, &Arc::default(), |_, _| Ok(
                changed
            )),
            Err(Error::WrongAccount)
        );
        assert_eq!(server.pages.load(Ordering::Relaxed), 0);
        assert_eq!(id, server.register(&app));
        server.refresh(&app, &id).unwrap();
        assert_eq!(server.pages.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn a_new_pop_delivery_does_not_reset_recovery_of_the_last_message_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let key = [82; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let mut server = fake(Provider::Pop3);
    let id = server.register(&app);
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
    server.receive_failure = Some(Remote::Offline);
    assert_eq!(server.refresh(&app, &id), Err(Error::Offline));
    server.receive_failure = None;
    server.pop_arrival = Some(Coverage::default());
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.message("arrival").unwrap().subject, "New delivery");
        let saved = m.get::<Checkpoint>("sync").unwrap().unwrap();
        assert_eq!(saved.failures, 0);
        assert_eq!(saved.pop_interruptions, 1);
        assert_eq!(saved.next.as_deref(), Some("arrival"));
    }
    drop(app);
    let app = Engine::open(dir.path(), &key).unwrap();
    server.pop_arrival = None;
    assert_eq!(server.refresh(&app, &id), Err(Error::Offline));
    server.limited = true;
    let page = server.refresh(&app, &id).unwrap();
    assert_eq!(page["more"], false);
    assert_eq!(page["incomplete"], true);
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        let saved = m.get::<Checkpoint>("sync").unwrap().unwrap();
        assert!(saved.next.is_none());
        assert_eq!(saved.anchor.as_deref(), Some("delta"));
        assert_eq!(saved.pop_interruptions, 0);
    }
    server.limited = false;
    assert_eq!(server.refresh(&app, &id).unwrap()["incomplete"], false);
}

#[test]
fn pop_recovery_also_runs_when_every_interruption_saves_new_mail() {
    let dir = tempfile::tempdir().unwrap();
    let key = [84; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let mut server = fake(Provider::Pop3);
    let id = server.register(&app);
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
    server.pop_arrival = Some(Coverage {
        interrupted: true,
        ..Coverage::default()
    });
    for arrival in ["arrival", "another"] {
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.message(arrival).unwrap().subject, "New delivery");
        let progress = mailbox_progress(m, now(), false).unwrap();
        assert!(progress.messages.is_some() && !progress.stalled);
    }
    drop(app);
    let app = Engine::open(dir.path(), &key).unwrap();
    server.limited = true;
    let page = server.refresh(&app, &id).unwrap();
    assert_eq!(page["more"], false);
    assert_eq!(page["incomplete"], true);
    // One missing body still needs repair. It must no longer keep the
    // older-mail indicator visible for the combined inbox.
    let status = app.execute(Request::Status { account_id: id }).unwrap();
    assert_eq!(status["historyPending"], false);
    assert_eq!(status["historyStalled"], false);
    assert_eq!(status["incomplete"], true);
}

#[test]
fn pop_recovery_counts_rotating_disconnects_but_not_large_message_headers() {
    for interrupted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let key = [85; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut server = fake(Provider::Pop3);
        let id = server.register(&app);
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        server.pop_arrival = Some(Coverage {
            unavailable: usize::from(!interrupted),
            limited: interrupted,
            interrupted,
        });
        for count in 1..=2 {
            let page = server.refresh(&app, &id).unwrap();
            assert_eq!(page["more"], !interrupted);
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            let saved = m.get::<Checkpoint>("sync").unwrap().unwrap();
            assert_eq!(saved.pop_interruptions, if interrupted { count } else { 0 });
            assert_eq!(saved.failures, 0);
        }
        drop(app);
        let app = Engine::open(dir.path(), &key).unwrap();
        if interrupted {
            // The fake only returns the completed page in recovery mode.
            let result = server.refresh(&app, &id).unwrap();
            assert_eq!(result["incomplete"], false);
            assert_eq!(result["more"], false);
        } else {
            assert_eq!(server.refresh(&app, &id), Err(Error::Offline));
        }
    }
}

#[test]
fn a_busy_pop3_maildrop_resumes_its_next_page_after_restart_without_a_new_login() {
    let dir = tempfile::tempdir().unwrap();
    let key = [83; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let mut server = fake(Provider::Pop3);
    let id = server.register(&app);
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
    server.receive_failure = Some(Remote::RateLimited { retry_after: 30 });
    let before = now();
    assert_eq!(server.refresh(&app, &id), Err(Error::RateLimited));
    drop(app);

    let app = Engine::open(dir.path(), &key).unwrap();
    server.receive_failure = None;
    assert_eq!(server.refresh(&app, &id), Err(Error::RateLimited));
    assert_eq!(server.pages.load(Ordering::Relaxed), 2);
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert!(m.get::<bool>("loginRequired").unwrap().is_none());
        assert!(m.get::<i64>("retryAfter").unwrap().unwrap() >= before + 30);
        let saved = m.get::<Checkpoint>("sync").unwrap().unwrap();
        assert_eq!(saved.next.as_deref(), Some("older"));
        m.set("retryAfter", &(now() - 1)).unwrap();
    }
    let finished = server.refresh(&app, &id).unwrap();
    assert_eq!(finished["more"], false);
    assert_eq!(finished["incomplete"], false);
    assert_eq!(server.pages.load(Ordering::Relaxed), 3);
}

#[test]
fn refusal_creates_no_account_and_suspends_refresh_until_explicit_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let key = [48; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let mut server = fake(Provider::Imap);
    server.refused = true;
    assert_eq!(
        app.connect_servers(&server, None, &Arc::default()),
        Err(Error::Unauthorized)
    );
    assert!(app.lock().unwrap().store.accounts().is_empty());
    server.refused = false;
    let id = server.register(&app);
    assert_eq!(id, server.register(&app));
    assert!(app.server_settings(&id).unwrap() == server.settings);
    server.refused = true;
    assert_eq!(server.refresh(&app, &id), Err(Error::Unauthorized));
    drop(app);
    let app = Engine::open(dir.path(), &key).unwrap();
    server.refused = false;
    assert_eq!(server.refresh(&app, &id), Err(Error::Unauthorized));
    assert_eq!(server.pages.load(Ordering::Relaxed), 1);
    app.connect_servers(&server, Some(&id), &Arc::default())
        .unwrap();
    assert!(server.refresh(&app, &id).is_ok());
    let mut changed = server.clone();
    changed.settings.smtp_host = "different.example.test".into();
    assert_eq!(
        app.connect_servers(&changed, Some(&id), &Arc::default()),
        Err(Error::WrongAccount)
    );
    assert_eq!(
        app.refresh_servers(&id, SyncMode::Foreground, &Arc::default(), |_, _| Ok(
            changed
        )),
        Err(Error::WrongAccount)
    );
    assert_eq!(
        app.online(
            &id,
            "fixture".into(),
            None,
            SyncMode::Foreground,
            &Arc::default()
        ),
        Err(Error::WrongAccount)
    );
    assert_eq!(server.pages.load(Ordering::Relaxed), 2);
}

#[test]
fn a_pop_page_needs_time_to_reconnect_before_its_header_request() {
    for (provider, millis) in [(Provider::Pop3, 5000), (Provider::Imap, 500)] {
        assert!(can_start_page(provider, Duration::from_millis(millis)));
        assert!(!can_start_page(provider, Duration::from_millis(millis - 1)));
        assert!(!can_start_page(provider, Duration::ZERO));
    }
}

#[test]
fn a_delayed_pop_body_upgrades_the_saved_header_without_losing_done() {
    let dir = tempfile::tempdir().unwrap();
    let key = [54; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let server = fake(Provider::Pop3);
    let id = server.register(&app);
    let mut mail = Message {
        account_id: id.clone(),
        id: "pop:AAAAAAAAAAAAAAAA".into(),
        internet_id: "invoice@example.test".into(),
        in_reply_to: "order@example.test".into(),
        from: "lee@example.test".into(),
        subject: "Invoice".into(),
        at: 12111,
        folder: "inbox".into(),
        unread: true,
        revision: "0".into(),
        labels: vec!["spoke:body-unavailable".into()],
        ..Default::default()
    };
    let apply = |app: &Engine, mail: &Message, limited| {
        let page = Page {
            messages: vec![mail.clone()],
            cursor: Some("pop1..".into()),
            ..Page::default()
        };
        let mut s = app.lock().unwrap();
        commit_page(&mut s, &id, &page, "{}", limited).unwrap();
    };
    apply(&app, &mail, true);
    let thread = {
        let mut s = app.lock().unwrap();
        let m = s.store.mailbox_mut(&id).unwrap();
        let thread = m.message(&mail.id).unwrap().thread_id;
        assert!(m.status().unwrap().0);
        for (action, receipt) in [
            (Mutation::Read { value: true }, "read"),
            (Mutation::Star { value: true }, "star"),
            (Mutation::Archive, "done"),
        ] {
            assert_eq!(
                m.mutate(std::slice::from_ref(&thread), &action, receipt)
                    .unwrap(),
                1
            );
        }
        thread
    };
    drop(app);
    let app = Engine::open(dir.path(), &key).unwrap();
    // The older parent arrives during backfill. With no References header,
    // recomputing the conversation on body recovery would move the open reply.
    let parent = Message {
        account_id: id.clone(),
        id: "pop:BBBBBBBBBBBBBBBB".into(),
        internet_id: mail.in_reply_to.clone(),
        subject: "Order".into(),
        body: "Please send the invoice.".into(),
        at: mail.at - 60,
        folder: "inbox".into(),
        revision: "1".into(),
        ..Default::default()
    };
    apply(&app, &parent, true);
    let before = app.version.load(Ordering::Acquire);
    mail.labels.clear();
    mail.revision = "1".into();
    mail.body = "Confirmed total USD 650.".into();
    apply(&app, &mail, false);
    let mut state = app.lock().unwrap();
    assert_eq!(
        state.changes(before)["keys"],
        json!([{"accountId":id,"threadId":thread}])
    );
    let m = state.store.mailbox_mut(&id).unwrap();
    let stored = m.message(&mail.id).unwrap();
    assert_eq!(m.count().unwrap(), 2);
    assert_eq!(stored.body, mail.body);
    assert_eq!(stored.thread_id, thread);
    assert_eq!(m.reader_thread(&thread).unwrap()[0].message.body, mail.body);
    let hits = m
        .list(
            spoke_store::View::All,
            "Confirmed",
            now(),
            5,
            Arc::default(),
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread_id, thread);
    assert_eq!(stored.folder, "archive");
    assert!(stored.starred && !stored.unread);
    assert!(!m.status().unwrap().0);
    assert_eq!(m.undo("done").unwrap(), vec![thread]);
    assert_eq!(m.message(&mail.id).unwrap().folder, "inbox");
    assert_eq!(m.message(&mail.id).unwrap().body, mail.body);
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    assert_eq!(server.changed.load(Ordering::Relaxed), 0);
}

#[test]
fn pop_flags_survive_a_replayed_uid_and_undo_never_changes_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[48; 32]).unwrap();
    let server = fake(Provider::Pop3);
    let id = server.register(&app);
    assert_eq!(server.refresh(&app, &id).unwrap()["incomplete"], true);
    let tid = String::from("renewal@example.test");
    app.lock()
        .unwrap()
        .store
        .mailbox_mut(&id)
        .unwrap()
        .mutate(std::slice::from_ref(&tid), &Mutation::Archive, "archive")
        .unwrap();
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
    server.refresh(&app, &id).unwrap();
    let mut s = app.lock().unwrap();
    let m = s.store.mailbox_mut(&id).unwrap();
    assert_eq!(m.message("item").unwrap().folder, "archive");
    assert_eq!(m.undo("archive").unwrap(), vec![tid]);
    assert_eq!(m.message("item").unwrap().folder, "inbox");
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    assert_eq!(server.changed.load(Ordering::Relaxed), 0);
}

#[test]
fn cancellation_during_fetch_and_expired_cursors_do_not_advance_the_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[48; 32]).unwrap();
    let mut server = fake(Provider::Imap);
    let id = server.register(&app);
    server.interrupt = Some(Arc::default());
    assert_eq!(server.refresh(&app, &id), Err(Error::Cancelled));
    {
        let state = app.lock().unwrap();
        let mailbox = state.store.mailbox(&id).unwrap();
        assert!(mailbox.message("item").is_err());
        assert!(mailbox.get::<Checkpoint>("sync").unwrap().is_none());
        mailbox
            .set(
                "sync",
                &Checkpoint {
                    anchor: Some("expired".into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    server.interrupt = None;
    assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
    assert_eq!(server.refresh(&app, &id).unwrap()["changed"], 1);
    app.lock()
        .unwrap()
        .store
        .mailbox_mut(&id)
        .unwrap()
        .mutate(
            &["renewal@example.test".into()],
            &Mutation::Read { value: true },
            "read",
        )
        .unwrap();
    server.refresh(&app, &id).unwrap();
    assert_eq!(server.changed.load(Ordering::Relaxed), 1);
}

#[test]
fn smtp_response_loss_is_durable_and_never_resubmits() {
    let dir = tempfile::tempdir().unwrap();
    let key = [48; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    let server = fake(Provider::Imap);
    let id = server.register(&app);
    {
        let mut state = app.lock().unwrap();
        let m = state.store.mailbox_mut(&id).unwrap();
        let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
        draft.to = "foo@example.org".into();
        draft.subject = "Review".into();
        draft.body = "Please check.".into();
        draft.revision = 1;
        m.save(&draft, now() - 50).unwrap();
        m.queue(&draft, now() - 30).unwrap();
    }
    assert_eq!(server.refresh(&app, &id), Err(Error::Uncertain));
    drop(app);
    let app = Engine::open(dir.path(), &key).unwrap();
    for _ in 0..3 {
        server.refresh(&app, &id).unwrap();
    }
    assert_eq!(server.sent.load(Ordering::Relaxed), 1);
    assert_eq!(
        app.lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .uncertain_sends()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn short_pass_does_not_stick_and_a_gap_never_removes_mail_based_on_a_list() {
    let root = tempfile::tempdir().unwrap();
    let key = [61; 32];
    let app = Engine::open(root.path(), &key).unwrap();
    let mut server = fake(Provider::Imap);
    let id = server.register(&app);
    {
        let mut s = app.lock().unwrap();
        let m = s.store.mailbox_mut(&id).unwrap();
        m.apply(
            &Page {
                messages: vec![Message {
                    id: "gone".into(),
                    account_id: id.clone(),
                    thread_id: "old".into(),
                    from: "jo@studio.test".into(),
                    subject: "old subject".into(),
                    folder: "inbox".into(),
                    body: "keep this until checked".into(),
                    at: 20,
                    ..Message::default()
                }],
                ..Page::default()
            },
            None,
        )
        .unwrap();
        m.set(
            "sync",
            &Checkpoint {
                anchor: Some("expired".into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
    server.limited = true;
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
    drop(app);
    let app = Engine::open(root.path(), &key).unwrap();
    server.limited = false;
    let page = server.refresh(&app, &id).unwrap();
    assert_eq!(page["more"], false);
    assert_eq!(page["incomplete"], true);
    assert_eq!(server.checked.load(Ordering::Relaxed), 0);
    assert!(
        app.lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .message("gone")
            .is_ok()
    );
    let next = server.refresh(&app, &id).unwrap();
    assert_eq!(next["incomplete"], false);
    assert_eq!(server.checked.load(Ordering::Relaxed), 1);
    assert!(
        app.lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .message("gone")
            .is_err()
    );
}

#[test]
fn temporary_write_failure_keeps_pull_available_without_a_retry_loop() {
    let root = tempfile::tempdir().unwrap();
    let key = [62; 32];
    let app = Engine::open(root.path(), &key).unwrap();
    let mut server = fake(Provider::Imap);
    let id = server.register(&app);
    server.refresh(&app, &id).unwrap();
    app.lock()
        .unwrap()
        .store
        .mailbox_mut(&id)
        .unwrap()
        .mutate(
            &["renewal@example.test".into()],
            &Mutation::Read { value: true },
            "read",
        )
        .unwrap();
    server.write_failure = Some(Remote::Server);
    assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
    drop(app);
    let app = Engine::open(root.path(), &key).unwrap();
    let status = server.refresh(&app, &id).unwrap();
    assert_eq!(status["more"], false);
    assert_eq!(server.changed.load(Ordering::Relaxed), 1);
    assert_eq!(server.pages.load(Ordering::Relaxed), 3);
    {
        let s = app.lock().unwrap();
        let m = s.store.mailbox(&id).unwrap();
        assert_eq!(m.pending_counts().unwrap(), (1, 0));
        assert!(!m.message("item").unwrap().unread);
        m.set("writeRetryAfter", &(now() - 1)).unwrap();
    }
    server.write_failure = None;
    server.refresh(&app, &id).unwrap();
    assert_eq!(server.changed.load(Ordering::Relaxed), 2);
    assert_eq!(
        app.lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .pending_counts()
            .unwrap(),
        (0, 0)
    );
}

fn queue_delivery(app: &Engine, id: &str) {
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(id).unwrap();
    let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
    draft.to = "booking@example.test".into();
    draft.subject = "Seating".into();
    draft.body = "How many seats are left?".into();
    draft.revision = 1;
    m.save(&draft, now() - 50).unwrap();
    m.queue(&draft, now() - 30).unwrap();
}

#[test]
fn a_legacy_partial_pop_page_does_not_announce_old_mail_after_reopen() {
    for legacy in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let key = [79; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut server = fake(Provider::Pop3);
        let id = server.register(&app);
        server.refresh(&app, &id).unwrap();
        server.refresh(&app, &id).unwrap();
        server.split_delta = true;
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        if legacy {
            // Older checkpoints could clear incomplete on any middle
            // page, even after a cut listing. No baseline was recorded.
            app.lock()
                .unwrap()
                .store
                .mailbox(&id)
                .unwrap()
                .set(
                    "sync",
                    &json!({"anchor":"delta","next":"last","incomplete":false}),
                )
                .unwrap();
        }
        drop(app);
        let app = Engine::open(dir.path(), &key).unwrap();
        server.split_delta = false;
        server.second_delivery = true;
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
        let request = serde_json::from_value(json!({"op":"list","view":"inbox"})).unwrap();
        let list = app.execute(request).unwrap();
        let delivered = list["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["subject"] == "New arrival")
            .unwrap();
        assert_eq!(delivered.get("inboxArrival").is_some(), !legacy);
    }
}

#[test]
fn a_new_uidl_that_failed_its_first_download_is_still_new_after_a_restart() {
    // A previously complete inventory can owe a body or have no missing
    // messages at all. A truncated inventory supplies no arrival evidence.
    for (limited, pending, expected) in [
        (false, None, true),
        (true, Some("other"), true),
        (true, Some("second"), false),
        (true, None, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let key = [64; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut server = fake(Provider::Pop3);
        let id = server.register(&app);
        server.limited = limited;
        server.pop_waiting = pending;
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
        // A full retry queue can temporarily displace one pending UIDL.
        // This cannot establish a baseline or erase one we already have.
        server.limited = true;
        server.pop_waiting = None;
        server.pop_overflow = true;
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
        server.pop_overflow = false;
        // In an enumerated mailbox, a new message may repeatedly fail
        // before even a header can be saved.
        if !limited || pending.is_some() {
            server.limited = true;
            server.pop_waiting = Some("second");
            for _ in 0..2 {
                assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
            }
        }
        server.limited = false;
        if limited {
            server.split_delta = true;
            assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        }
        drop(app);

        let app = Engine::open(dir.path(), &key).unwrap();
        server.split_delta = false;
        server.second_delivery = true;
        assert_eq!(server.refresh(&app, &id).unwrap()["incomplete"], false);
        let request = serde_json::from_value(json!({"op":"list","view":"inbox"})).unwrap();
        let list = app.execute(request).unwrap();
        let second = list["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["subject"] == "New arrival")
            .unwrap();
        assert_eq!(
            second.get("inboxArrival").is_some(),
            expected,
            "{limited}, {pending:?}"
        );
    }
}

#[test]
fn only_new_pop_deliveries_get_an_arrival_after_a_limited_import_and_restart() {
    // An account with a truncated listing cannot distinguish an old UIDL
    // from a new one. An enumerated account can, even if a download failed.
    for (waiting, expected) in [
        (None, false),
        (Some("second"), false),
        (Some("other"), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let key = [71; 32];
        let mut server = fake(Provider::Pop3);
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut home = fake(Provider::Pop3);
        home.settings.email = "home@example.test".into();
        let home_id = home.register(&app);
        home.refresh(&app, &home_id).unwrap();
        home.refresh(&app, &home_id).unwrap();
        let id = server.register(&app);
        server.limited = true;
        server.pop_waiting = waiting;
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        let end = server.refresh(&app, &id).unwrap();
        assert_eq!(end["more"], false);
        assert_eq!(end["incomplete"], true);
        drop(app);

        let app = Engine::open(dir.path(), &key).unwrap();
        server.second_delivery = true;
        server.limited = waiting == Some("other");
        server.refresh(&app, &id).unwrap();
        let request = serde_json::from_value(json!({"op":"list","view":"inbox"})).unwrap();
        let list = app.execute(request).unwrap();
        let rows = list["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        for row in rows {
            assert_eq!(
                row.get("inboxArrival").is_some(),
                expected && row["subject"] == "New arrival",
                "{waiting:?}: {row}"
            );
        }
    }
}

#[test]
fn tied_inbox_pop3_requires_a_complete_listing_and_a_new_uidl() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &[42; 32]).unwrap();
        let mut server = fake(provider);
        let id = server.register(&app);
        let list = || {
            let request = serde_json::from_value(json!({"op":"list","view":"inbox"})).unwrap();
            app.execute(request).unwrap()["rows"]
                .as_array()
                .unwrap()
                .clone()
        };
        server.refresh(&app, &id).unwrap();
        assert!(list()[0].get("inboxArrival").is_none());
        server.refresh(&app, &id).unwrap();
        server.second_delivery = true;
        server.refresh(&app, &id).unwrap();
        let rows = list();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["at"], rows[1]["at"]);
        for row in &rows {
            assert_eq!(
                row.get("inboxArrival").is_some(),
                provider == Provider::Pop3 && row["subject"] == "New arrival"
            );
        }
        server.refresh(&app, &id).unwrap();
        assert_eq!(list(), rows);
    }
}

#[test]
fn reply_check_reads_imap_and_pop3_without_smtp_or_imap_edits() {
    for provider in [Provider::Imap, Provider::Pop3] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &[42; 32]).unwrap();
        let server = fake(provider);
        let id = server.register(&app);
        server.refresh(&app, &id).unwrap();
        if provider == Provider::Imap {
            app.lock()
                .unwrap()
                .store
                .mailbox_mut(&id)
                .unwrap()
                .mutate(
                    &["renewal@example.test".into()],
                    &Mutation::Read { value: true },
                    "read",
                )
                .unwrap();
        }
        queue_delivery(&app, &id);
        let pages = server.pages.load(Ordering::Relaxed);
        let request = serde_json::from_value(json!({
            "op":"checkReplies", "accountId": id, "appPassword":"fixture"
        }))
        .unwrap();
        let page = app.dispatch(request, Arc::default(), |account, access, mode, cancel| {
            assert_eq!(account, id);
            assert!(matches!(access, ReplyAccess::Standard { app_password: ServerPassword::Shared(password) } if *password == "fixture"));
            assert!(mode == SyncMode::ReceiveOnly);
            app.refresh_servers(account, mode, cancel, |_, _| Ok(server.clone()))
        }).unwrap();
        assert_eq!(page["more"], false);
        assert!(server.pages.load(Ordering::Relaxed) > pages);
        assert_eq!(server.sent.load(Ordering::Relaxed), 0);
        assert_eq!(server.changed.load(Ordering::Relaxed), 0);
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.outbox().unwrap()[0].state, "queued");
        if provider == Provider::Imap {
            assert_eq!(m.pending_counts().unwrap(), (1, 0));
        }
    }
}

#[test]
fn smtp_failures_never_suspend_incoming_mail_or_claim_another_send() {
    for failure in [
        Remote::Unauthorized,
        Remote::Server,
        Remote::Offline,
        Remote::RateLimited { retry_after: 250 },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let key = [9; 32];
        let app = Engine::open(dir.path(), &key).unwrap();
        let mut server = fake(Provider::Imap);
        let id = server.register(&app);
        queue_delivery(&app, &id);
        server.send_failure = Some(failure);
        let pass = server.refresh(&app, &id).unwrap();
        let expected = if failure == Remote::Unauthorized {
            "smtpLogin"
        } else {
            "smtpUnavailable"
        };
        assert_eq!(pass["outgoingError"], expected);
        assert_eq!(pass["more"], true);
        {
            let s = app.lock().unwrap();
            let m = s.store.mailbox(&id).unwrap();
            assert_eq!(m.message("item").unwrap().subject, "Annual renewal");
            assert!(m.get::<bool>("loginRequired").unwrap().is_none());
            assert!(m.get::<i64>("retryAfter").unwrap().is_none());
            assert_eq!(m.outbox().unwrap()[0].state, "queued");
        }
        drop(app);
        let app = Engine::open(dir.path(), &key).unwrap();
        for _ in 0..2 {
            let pass = server.refresh(&app, &id).unwrap();
            assert_eq!(pass["outgoingError"], expected);
            assert_eq!(pass["more"], false);
        }
        assert_eq!(server.pages.load(Ordering::Relaxed), 3);
        assert_eq!(server.sent.load(Ordering::Relaxed), 1);
        app.connect_servers(&server, Some(&id), &Arc::default())
            .unwrap();
        assert!(
            app.lock()
                .unwrap()
                .store
                .mailbox(&id)
                .unwrap()
                .get::<String>("outgoingError")
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn only_a_multi_page_refresh_can_defer_an_alert_on_standard_accounts() {
    for kind in [Provider::Imap, Provider::Pop3] {
        let root = tempfile::tempdir().unwrap();
        let app = Engine::open(root.path(), &[77; 32]).unwrap();
        let server = fake(kind);
        let id = server.register(&app);
        let waiting = || {
            let state = app.lock().unwrap();
            settling(state.store.mailbox(&id).unwrap(), now()).unwrap()
        };
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        assert!(!waiting(), "old mail never delays an alert");
        {
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            m.set(
                "sync",
                &Checkpoint {
                    anchor: Some("recent".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        server.refresh(&app, &id).unwrap();
        assert!(waiting());
        server.refresh(&app, &id).unwrap();
        assert!(!waiting());
    }
}

#[test]
fn recurring_expirations_wait_across_restart_and_reset_only_on_completion() {
    for kind in [Provider::Imap, Provider::Pop3] {
        let root = tempfile::tempdir().unwrap();
        let key = [84; 32];
        let mut app = Engine::open(root.path(), &key).unwrap();
        let mut server = fake(kind);
        let id = server.register(&app);
        let tune = |app: &Engine, change: fn(&mut Checkpoint)| {
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            let mut saved = m.get::<Checkpoint>("sync").unwrap().unwrap_or_default();
            change(&mut saved);
            m.set("sync", &saved).unwrap();
        };
        let expire = |s: &mut Checkpoint| s.next = Some("expired".into());
        tune(&app, expire);
        assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        tune(&app, expire);
        let paused = server.refresh(&app, &id).unwrap();
        assert_eq!(paused["more"], false);
        assert!(paused.get("resumeAt").is_none());
        let attempts = server.pages.load(Ordering::Relaxed);
        drop(app);
        app = Engine::open(root.path(), &key).unwrap();
        server.second_delivery = true;
        for n in 1..=2 {
            let front = server.refresh(&app, &id).unwrap();
            assert_eq!(front["more"], false);
            assert_eq!(front["incomplete"], true);
            assert_eq!(server.pages.load(Ordering::Relaxed), attempts + n);
            tune(&app, |s| {
                assert!(s.retry_after > now());
                assert_eq!(s.expirations, 2);
                assert_eq!(s.rechecked, Some(2));
                assert_eq!(s.next.as_deref(), Some("older"));
            });
        }
        {
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            assert_eq!(m.message("second").unwrap().subject, "New arrival");
            let progress = mailbox_progress(m, now(), false).unwrap();
            assert!(progress.stalled && progress.messages.is_none());
            let retry = progress.retry_after.unwrap();
            assert_eq!(
                retry,
                m.get::<Checkpoint>("sync").unwrap().unwrap().retry_after
            );
            assert_eq!(mailbox_progress(m, retry, false).unwrap().retry_after, None);
            assert!(!settling(m, now()).unwrap());
        }
        tune(&app, |s| s.retry_after = now() - 1);
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
        tune(&app, |s| assert_eq!(s.expirations, 0));
    }
}

#[test]
fn an_expired_position_defers_an_alert_once_and_a_first_sync_never_does() {
    for kind in [Provider::Imap, Provider::Pop3] {
        let root = tempfile::tempdir().unwrap();
        let key = [78; 32];
        let mut app = Engine::open(root.path(), &key).unwrap();
        let mut server = fake(kind);
        let id = server.register(&app);
        let save = |app: &Engine, point: Checkpoint| {
            let state = app.lock().unwrap();
            state.store.mailbox(&id).unwrap().set("sync", &point)
        };
        let started = |app: &Engine| {
            let state = app.lock().unwrap();
            change_started(state.store.mailbox(&id).unwrap()).unwrap()
        };
        let waiting = |app: &Engine, clock: i64| {
            let state = app.lock().unwrap();
            settling(state.store.mailbox(&id).unwrap(), clock).unwrap()
        };
        let lost = || Some("expired".to_owned());

        // The page of a first sync has no newer mail to wait for.
        let first = Checkpoint {
            next: lost(),
            ..Default::default()
        };
        save(&app, first).unwrap();
        assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
        assert!(!waiting(&app, now()));
        server.refresh(&app, &id).unwrap();
        assert!(!waiting(&app, now()));

        let known = || Checkpoint {
            anchor: lost(),
            ..Default::default()
        };
        save(&app, known()).unwrap();
        server.interrupt = Some(Arc::default());
        assert_eq!(server.refresh(&app, &id), Err(Error::Cancelled));
        assert!(!waiting(&app, now()), "a cancelled check found nothing");
        server.interrupt = None;
        assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
        let start = started(&app).unwrap();
        assert!(waiting(&app, start + 44));
        assert!(!waiting(&app, start + 45));

        // Neither a restart nor an expired page of the new listing begins another wait.
        drop(app);
        app = Engine::open(root.path(), &key).unwrap();
        assert!(waiting(&app, start));
        let again = Checkpoint {
            next: lost(),
            change_started: Some(start - 20),
            ..Default::default()
        };
        save(&app, again).unwrap();
        assert_eq!(server.refresh(&app, &id).unwrap()["recovering"], true);
        assert_eq!(started(&app), Some(start - 20));
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], true);
        assert_eq!(started(&app), Some(start - 20));
        assert_eq!(server.refresh(&app, &id).unwrap()["more"], false);
        assert_eq!(started(&app), None);
    }
}
