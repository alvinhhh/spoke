use super::*;

const UID: &str = "notice";
const REVISION: &str = "21";

struct Case {
    _dir: tempfile::TempDir,
    engine: Engine,
    target: ThreadKey,
    full: Message,
    standard: bool,
}

impl Case {
    fn new(provider: Provider) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[57; 32]).unwrap();
        let email = "worker@fastmail.com";
        let mut settings = spoke_sync::standard::mail_settings(email)
            .unwrap()
            .settings
            .unwrap();
        settings.provider = provider;
        if provider == Provider::Pop3 {
            settings.incoming_host = "pop.fastmail.com".into();
            settings.incoming_port = 995;
        }
        let standard = provider.is_standard();
        let subject = if standard {
            settings.subject().unwrap()
        } else {
            "owner".into()
        };
        let id = identity(provider, &subject);
        let account = Account {
            id: id.clone(),
            provider,
            email: email.into(),
            name: "Work".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        };
        let target = ThreadKey {
            account_id: id.clone(),
            thread_id: "filing".into(),
        };
        let mut message = Message {
            id: UID.into(),
            account_id: id.clone(),
            thread_id: target.thread_id.clone(),
            revision: REVISION.into(),
            internet_id: "<notice@example.org>".into(),
            at: 1_712_000_000,
            subject: "Filing reminder".into(),
            from: "notice@example.org".into(),
            folder: "archive".into(),
            labels: vec![spoke_sync::BODY_UNAVAILABLE.into()],
            ..Default::default()
        };
        // A truncated POP3 header may not have supplied a Message-ID.
        let internet_id = message.internet_id.clone();
        if provider == Provider::Pop3 {
            message.internet_id.clear();
            message.starred = true;
            message.labels.push("Travel".into());
        }
        {
            let mut state = engine.lock().unwrap();
            state.store.register(account).unwrap();
            let m = state.store.mailbox_mut(&id).unwrap();
            if standard {
                m.set("serverSettings", &settings).unwrap();
            } else {
                m.set("subject", &subject).unwrap();
            }
            m.set("sync", &json!({"next":"older"})).unwrap();
            m.set("incomplete", &false).unwrap();
            let page = Page {
                messages: vec![message.clone()],
                ..Default::default()
            };
            if standard {
                m.apply(&page, None).unwrap();
            } else {
                m.apply_search(
                    &page,
                    r#"{"query":"renewal","limited":false,"next":null,"hits":1}"#,
                    false,
                )
                .unwrap();
            }
        }
        message.labels.clear();
        message.internet_id = internet_id;
        if provider == Provider::Pop3 {
            message.folder = "inbox".into();
            message.starred = false;
            message.unread = true;
        }
        message.body = "Renewal due Friday. https://example.org/notice".into();
        message.html_version = Some(spoke_model::READER_HTML_VERSION);
        if standard {
            message.thread_id.clear();
        }
        Self {
            _dir: dir,
            engine,
            target,
            full: message,
            standard,
        }
    }

    fn read(
        &self,
        cancel: &Cancel,
        load: impl FnOnce() -> spoke_sync::Result<Message>,
    ) -> Result<Value> {
        self.engine.read_one(
            &self.target,
            UID,
            REVISION,
            self.standard,
            cancel,
            |account, destination| {
                assert_eq!(account.id, self.target.account_id);
                match destination {
                    Destination::Provider(subject) => assert_eq!(subject, "owner"),
                    Destination::Standard(settings) => {
                        assert_eq!(settings.provider, account.provider);
                        assert_eq!(settings.email, account.email);
                    }
                }
                // Network work must never hold the cache lock.
                assert!(self.engine.local.try_lock().is_ok());
                load()
            },
        )
    }

    fn current(&self) -> Message {
        self.engine
            .lock()
            .unwrap()
            .store
            .mailbox(&self.target.account_id)
            .unwrap()
            .message(UID)
            .unwrap()
    }

    fn receipt_needing_repair() -> Self {
        let case = Self::new(Provider::Gmail);
        let mut old = case.full.clone();
        old.html_version = Some(1);
        old.body =
            "Order 41 <https://shop.example.org/>\nView receipt <https://shop.example.org/view>"
                .into();
        old.reader_html = Some(r#"<a data-spoke-link="0">Order 41</a>"#.into());
        old.html_targets = vec!["https://shop.example.org/".into()];
        old.starred = true;
        old.unread = true;
        old.labels = vec!["Orders".into()];
        old.attachments.push(spoke_model::Attachment {
            name: "order.txt".into(),
            mime: "text/plain".into(),
            data: "VGVzdA==".into(),
        });
        case.read(&Cancel::default(), || Ok(old)).unwrap();
        assert!(case.current().needs_html_refresh());
        case
    }

    fn receipt(&self) -> spoke_store::ReaderMessage {
        let state = self.engine.lock().unwrap();
        let m = state.store.mailbox(&self.target.account_id).unwrap();
        assert_eq!(
            m.get::<Value>("sync").unwrap(),
            Some(json!({"next":"older"}))
        );
        m.reader_thread(&self.target.thread_id).unwrap().remove(0)
    }

    fn update_cached(&self, message: &Message) {
        let mut state = self.engine.lock().unwrap();
        let m = state.store.mailbox_mut(&self.target.account_id).unwrap();
        m.apply(
            &Page {
                messages: vec![message.clone()],
                ..Default::default()
            },
            None,
        )
        .unwrap();
    }

    fn search(&self) -> Value {
        self.engine
            .execute(Request::List {
                account_id: Some(self.target.account_id.clone()),
                query: Some("renewal".into()),
                view: None,
                limit: None,
                offset: None,
            })
            .unwrap()
    }
}

#[test]
fn forwarding_waits_for_the_full_message_and_includes_its_attachments() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Imap,
        Provider::Pop3,
    ] {
        let mut case = Case::new(provider);
        let compose = |mode, sender: Option<&str>| {
            case.engine.execute(Request::Compose {
                account_id: case.target.account_id.clone(),
                thread_id: Some(case.target.thread_id.clone()),
                mode,
                sender: sender.map(String::from),
                expected_source: None,
            })
        };
        let sender = Some("worker@fastmail.com");
        for choice in [None, sender] {
            let error = compose(crate::Mode::Forward, choice).unwrap_err();
            assert_eq!(error.to_string(), "loadBeforeForward", "{provider:?}");
        }
        assert!(
            case.engine
                .lock()
                .unwrap()
                .store
                .mailbox(&case.target.account_id)
                .unwrap()
                .drafts()
                .unwrap()
                .is_empty()
        );
        // A reply only needs the envelope. Never quote a missing body.
        let reply = compose(crate::Mode::Reply, sender).unwrap();
        assert_eq!(reply["to"], "notice@example.org");
        assert_eq!(reply["body"], "");

        case.full.attachments.push(spoke_model::Attachment {
            name: "renewal.txt".into(),
            mime: "text/plain".into(),
            data: "VGVzdA==".into(),
        });
        case.read(&Arc::default(), || Ok(case.full.clone()))
            .unwrap();
        let forward = compose(crate::Mode::Forward, sender).unwrap();
        assert!(forward["body"].as_str().unwrap().ends_with(&case.full.body));
        assert_eq!(forward["attachments"], json!(case.full.attachments));
        assert_eq!(forward["to"], "");
    }
}

#[test]
fn forwarding_a_complete_message_with_no_text_is_allowed() {
    let mut case = Case::new(Provider::Pop3);
    case.full.body.clear();
    case.read(&Arc::default(), || Ok(case.full.clone()))
        .unwrap();
    let forward = case
        .engine
        .execute(Request::Compose {
            account_id: case.target.account_id,
            thread_id: Some(case.target.thread_id),
            mode: crate::Mode::Forward,
            sender: None,
            expected_source: None,
        })
        .unwrap();
    assert_eq!(forward["subject"], "Fwd: Filing reminder");
}

#[test]
fn a_manual_download_uses_the_selected_mailbox_without_advancing_sync() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Imap,
        Provider::Pop3,
    ] {
        let case = Case::new(provider);
        assert!(spoke_sync::body_unavailable(&case.current()));
        if !case.standard {
            let before = case.search();
            assert_eq!(before["incomplete"], true);
            assert_eq!(before["rows"][0]["searchMatch"]["field"], "provider");
        }
        let result = case
            .read(&Arc::default(), || Ok(case.full.clone()))
            .unwrap();
        assert_eq!(result, json!({"more":false,"changed":1}));
        let cached = case.current();
        assert_eq!(cached.thread_id, case.target.thread_id);
        assert_eq!(cached.body, case.full.body);
        if provider == Provider::Pop3 {
            assert_eq!(cached.internet_id, case.full.internet_id);
            assert_eq!(cached.folder, "archive");
            assert!(cached.starred && !cached.unread);
            assert_eq!(cached.labels, ["Travel"]);
        }
        assert!(!spoke_sync::body_unavailable(&cached));
        let after = case.search();
        assert_eq!(after["incomplete"], false);
        assert_eq!(after["rows"][0]["searchMatch"]["field"], "body");
        assert_eq!(
            case.read(&Arc::default(), || panic!("already present"))
                .unwrap()["changed"],
            0
        );
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        assert_eq!(
            m.get::<Value>("sync").unwrap(),
            Some(json!({"next":"older"}))
        );
        assert!(!m.pending_search_hits().unwrap());
    }
}

#[test]
fn a_user_can_refresh_image_metadata_once_without_losing_local_triage() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Imap,
        Provider::Pop3,
    ] {
        let case = Case::new(provider);
        let mut old = case.full.clone();
        old.html_version = None;
        old.remote_images = 2;
        old.suspected_trackers = 1;
        case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
        let prior = case.current();
        assert!(needs_download(&prior));
        let mut next = old;
        next.starred = !prior.starred;
        next.unread = !prior.unread;
        next.labels = vec!["Some other label".into()];
        next.folder = "trash".into();
        next.body_images = vec![spoke_model::BodyImage {
            offset: 0,
            alt: "Invoice".into(),
            source: spoke_model::ImageSource::Remote("https://images.example/receipt.png".into()),
        }];
        case.read(&Cancel::default(), || Ok(next)).unwrap();
        let new = case.current();
        assert!(new.images_scanned);
        assert_eq!(new.body_images.len(), 1);
        assert_eq!(new.labels, prior.labels);
        assert_eq!(new.folder, prior.folder);
        assert_eq!(new.starred, prior.starred);
        assert_eq!(new.unread, prior.unread);
        let response = case
            .read(&Cancel::default(), || panic!("unexpected re-download"))
            .unwrap();
        assert_eq!(response["changed"], 0);
    }
}

#[test]
fn plain_legacy_mail_can_be_checked_once_without_automatic_downloads() {
    let case = Case::new(Provider::Graph);
    let mut plain = case.full.clone();
    plain.body = "Order 41, $18.00".into();
    plain.images_scanned = true;
    plain.html_version = None;
    case.read(&Cancel::default(), || Ok(plain.clone())).unwrap();
    let reader = || {
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        m.reader_thread(&case.target.thread_id).unwrap().remove(0)
    };
    assert!(!reader().needs_html_refresh);
    assert!(reader().can_request_html);
    let mut replacement = plain;
    replacement.reader_html =
        Some("<table><tr><td>Order 41</td><td>$18.00</td></tr></table>".into());
    case.read(&Cancel::default(), || Ok(replacement)).unwrap();
    assert!(reader().message.reader_html.is_some());
    assert!(!reader().can_request_html);
    case.read(&Cancel::default(), || panic!("unexpected second download"))
        .unwrap();
}

#[test]
fn earlier_receipt_layouts_refresh_only_when_content_was_lost() {
    let case = Case::new(Provider::Graph);
    let mut previous = case.full.clone();
    previous.html_version = Some(1);
    previous.images_scanned = true;
    for body in [
        "Order 41",
        "Notes <https://example.org/notes>",
        "One\n\n\n\nTwo",
    ] {
        previous.body = body.into();
        assert!(!needs_download(&previous), "Plain mail stays local: {body}");
    }
    previous.body = "Order 41".into();
    previous.remote_images = 2;
    assert!(
        previous.needs_html_refresh(),
        "The old renderer lost the layout"
    );
    previous.reader_html = Some("<h2>Order 41</h2>".into());
    assert!(
        !previous.needs_html_refresh(),
        "A working layout stays local"
    );
    assert!(
        needs_download(&previous),
        "An explicit request is available"
    );
    previous
        .body
        .push_str("\nView order <https://shop.example.org/41>");
    let mut complete = previous.clone();
    complete.html_targets = vec!["https://shop.example.org/41".into()];
    complete.reader_html = Some(r#"<h2>Order 41</h2><a data-spoke-link="0">View order</a>"#.into());
    assert!(
        !complete.needs_html_refresh(),
        "The saved button already has a target"
    );
    case.read(&Cancel::default(), || Ok(previous.clone()))
        .unwrap();
    let reader = || {
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        assert_eq!(
            m.get::<Value>("sync").unwrap(),
            Some(json!({"next":"older"}))
        );
        m.reader_thread(&case.target.thread_id).unwrap().remove(0)
    };
    let before = reader();
    assert_eq!(before.message.reader_html, previous.reader_html);
    assert!(before.needs_html_refresh && before.can_request_html);
    {
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        m.set_reader_formatted(false).unwrap();
        let disabled = m.reader_thread(&case.target.thread_id).unwrap().remove(0);
        assert!(disabled.message.reader_html.is_none() && !disabled.needs_html_refresh);
        m.set_formatted_sender(&previous.from, true).unwrap();
    }
    assert!(reader().needs_html_refresh);
    for deferred in [false, true] {
        let mut partial = if deferred {
            complete.clone()
        } else {
            case.full.clone()
        };
        partial.html_deferred = deferred;
        assert_eq!(
            case.read(&Cancel::default(), || Ok(partial)),
            Err(Error::Unavailable)
        );
        let saved = reader();
        assert_eq!(saved.message.reader_html, previous.reader_html);
        assert_eq!(saved.message.body, previous.body);
        assert_eq!(saved.html_refresh_issue.as_deref(), Some("unavailable"));
        // Both flags keep the explicit retry available. The issue prevents
        // the reader from repeating the request on every visit.
        assert!(saved.can_request_html && saved.needs_html_refresh);
    }
    case.read(&Cancel::default(), || Ok(complete.clone()))
        .unwrap();
    let repaired = reader();
    assert!(repaired.html_refresh_issue.is_none());
    assert_eq!(repaired.message.reader_html, complete.reader_html);
    assert_eq!(repaired.formatted_links.len(), 1);
    assert!(!repaired.needs_html_refresh && !repaired.can_request_html);
    case.read(&Cancel::default(), || panic!("duplicate repair"))
        .unwrap();
}

#[test]
fn cached_layouts_allow_manual_repair_without_redownloading_readable_mail() {
    let case = Case::new(Provider::Gmail);
    for version in [2, 3] {
        let mut old = case.full.clone();
        old.html_version = Some(version);
        assert!(!old.can_request_html());
        old.remote_images = 1;
        old.suspected_trackers = 1;
        assert!(old.can_request_html());
        assert_eq!(old.needs_html_refresh(), version == 2);
        old.body_runs.push(spoke_model::BodyRun {
            start: 0,
            length: 7,
            style: 1,
        });
        assert!(!old.needs_html_refresh());
        old.body_runs.clear();
        old.body_images.push(spoke_model::BodyImage {
            offset: 0,
            alt: "Logo".into(),
            source: spoke_model::ImageSource::Remote("https://shop.example.org/logo.png".into()),
        });
        assert!(!old.needs_html_refresh());
        old.body_images.clear();
        old.reader_html = Some("<p>Order complete</p>".into());
        assert!(old.can_request_html() && !old.needs_html_refresh());
        old.reader_html = None;
        old.body.clear();
        assert!(old.needs_html_refresh());
    }
    let current = Message {
        reader_html: Some("<p>Order complete</p>".into()),
        ..case.full.clone()
    };
    assert!(!current.can_request_html() && !current.needs_html_refresh());
}

#[test]
fn a_saved_receipt_with_a_hidden_table_refreshes_once_when_formatting_is_allowed() {
    for hidden in ["", " hidden"] {
        let case = Case::new(Provider::Gmail);
        let raw = format!(
            concat!(
                "From: notice@example.org\r\nSubject: Order 41\r\n",
                "Content-Type: multipart/alternative; boundary=receipt\r\n\r\n",
                "--receipt\r\nContent-Type: text/plain\r\n\r\nOrder 41, $18.00\r\n",
                "--receipt\r\nContent-Type: text/html\r\n\r\n",
                "<table role='presentation' aria-hidden='true'{}><tr>",
                "<td><img src='https://shop.example.org/logo.png'>Order 41</td>",
                "<td>$18.00</td></tr></table>\r\n--receipt--\r\n"
            ),
            hidden
        );
        let original = Message {
            id: UID.into(),
            account_id: case.target.account_id.clone(),
            thread_id: case.target.thread_id.clone(),
            revision: REVISION.into(),
            internet_id: case.full.internet_id.clone(),
            at: case.full.at,
            folder: "inbox".into(),
            ..spoke_sync::parse_mime(raw.as_bytes()).unwrap()
        };
        assert_eq!(original.body.trim(), "Order 41, $18.00");
        assert_eq!(
            (original.remote_images, original.suspected_trackers),
            (1, 1)
        );
        assert!(original.body_images.is_empty() && original.body_runs.is_empty());
        if hidden.is_empty() {
            let html = original.reader_html.as_deref().unwrap();
            assert!(html.contains("<table") && html.contains("<td"));
            assert!(html.contains("Order 41") && html.contains("$18.00"));
            assert!(!html.contains("<img") && !html.contains("https://"));
        } else {
            assert!(original.reader_html.is_none());
        }

        let old = Message {
            html_version: Some(2),
            reader_html: None,
            starred: true,
            unread: true,
            folder: "archive".into(),
            labels: vec!["Orders".into()],
            ..original.clone()
        };
        case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
        assert!(case.receipt().needs_html_refresh);
        {
            let state = case.engine.lock().unwrap();
            let m = state.store.mailbox(&case.target.account_id).unwrap();
            m.set_reader_formatted(false).unwrap();
            m.set_formatted_sender("other@example.org", true).unwrap();
            let plain = m.reader_thread(&case.target.thread_id).unwrap().remove(0);
            assert!(!plain.needs_html_refresh && !plain.can_request_html);
            m.set_formatted_sender(&old.from, true).unwrap();
        }
        let allowed = case.receipt();
        assert!(allowed.needs_html_refresh && allowed.can_request_html);
        let result = case
            .read(&Cancel::default(), || Ok(original.clone()))
            .unwrap();
        assert_eq!(result["changed"], 1);
        let saved = case.receipt();
        assert_eq!(saved.message.body, old.body);
        assert_eq!(saved.message.reader_html, original.reader_html);
        assert_eq!(saved.message.html_version, original.html_version);
        assert!(saved.pictures.is_none());
        assert!(saved.message.starred && saved.message.unread);
        assert_eq!(saved.message.folder, old.folder);
        assert_eq!(saved.message.labels, old.labels);
        assert!(!saved.needs_html_refresh && !saved.can_request_html);
        case.read(&Cancel::default(), || {
            panic!("already checked the original")
        })
        .unwrap();
    }
}

#[test]
fn blank_inline_mail_refreshes_once_when_formatting_is_allowed() {
    let case = Case::new(Provider::Gmail);
    let mut old = case.full.clone();
    old.html_version = Some(3);
    old.body.clear();
    assert!(old.can_request_html() && old.needs_html_refresh());
    old.attachments.push(spoke_model::Attachment {
        name: "Renewal.txt".into(),
        mime: "text/plain".into(),
        data: "VGVzdA==".into(),
    });
    assert!(!old.needs_html_refresh());
    old.attachments.clear();
    case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
    assert!(case.receipt().needs_html_refresh);
    {
        let state = case.engine.lock().unwrap();
        state
            .store
            .mailbox(&case.target.account_id)
            .unwrap()
            .set_reader_formatted(false)
            .unwrap();
    }
    assert!(!case.receipt().needs_html_refresh);
    {
        let state = case.engine.lock().unwrap();
        state
            .store
            .mailbox(&case.target.account_id)
            .unwrap()
            .set_formatted_sender(&old.from, true)
            .unwrap();
    }
    assert!(case.receipt().needs_html_refresh);
    let parsed = spoke_sync::parse_mime(
        concat!(
            "Content-Type: text/html\r\n\r\n<img src='data:image/gif;base64,",
            "R0lGODdhCAAIAIAAAChu3P///ywAAAAACAAIAAACB4SPqcvtXQAAOw=='>"
        )
        .as_bytes(),
    )
    .unwrap();
    let updated = Message {
        body_images: parsed.body_images,
        embedded_images: parsed.embedded_images,
        reader_html: parsed.reader_html,
        html_version: parsed.html_version,
        ..old
    };
    let result = case.read(&Cancel::default(), || Ok(updated)).unwrap();
    let saved = case.receipt();
    assert!(saved.message.reader_html.is_some());
    assert!(!saved.can_request_html && !saved.needs_html_refresh);
    assert_eq!(
        saved.pictures.unwrap().version,
        result["readerImageVersion"]
    );
    assert!(saved.attachment_info.is_empty());
    case.read(&Cancel::default(), || panic!("image already cached"))
        .unwrap();
}

#[test]
fn embedded_picture_alone_triggers_one_legacy_layout_refresh_for_allowed_senders() {
    let case = Case::new(Provider::Gmail);
    let mut receipt = case.full.clone();
    receipt.body = "Order 41, $18.00".into();
    receipt.html_version = Some(0);
    receipt.images_scanned = true;
    receipt.attachments.push(spoke_model::Attachment {
        name: "logo.png".into(),
        mime: "image/png".into(),
        data: concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk",
            "+A8AAQUBAScY42YAAAAASUVORK5CYII="
        )
        .into(),
    });
    // The MIME decoder has already resolved the CID to its attachment index.
    receipt.body_images.push(spoke_model::BodyImage {
        offset: 0,
        alt: "Logo".into(),
        source: spoke_model::ImageSource::Attachment(0),
    });
    case.read(&Cancel::default(), || Ok(receipt.clone()))
        .unwrap();
    let read = |m: &spoke_store::Mailbox| {
        let view = m.reader_thread(&case.target.thread_id).unwrap().remove(0);
        let wire = serde_json::to_value(&view).unwrap();
        assert_eq!(view.message.remote_images, 0);
        assert!(view.message.body_runs.is_empty());
        assert!(wire.get("bodyImages").is_none());
        assert_eq!(wire["attachments"][0]["data"], "");
        assert_eq!(
            wire["pictures"]["items"],
            json!([{"offset": 0, "alt": "Logo", "remote": false}])
        );
        view
    };
    {
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        assert!(read(m).needs_html_refresh);
        m.set_reader_formatted(false).unwrap();
        let plain = read(m);
        assert!(!plain.needs_html_refresh && !plain.can_request_html);
        assert_eq!(plain.format_sender.as_deref(), Some(receipt.from.as_str()));
        m.set_formatted_sender("other@example.org", true).unwrap();
        assert!(!read(m).needs_html_refresh);
        m.set_formatted_sender(&receipt.from, true).unwrap();
        assert!(read(m).needs_html_refresh);
    }
    receipt.reader_html =
        Some(r#"<img src="spoke-image://local/0" alt="Logo"><p>Order 41, $18.00</p>"#.into());
    let result = case.read(&Cancel::default(), || Ok(receipt)).unwrap();
    assert_eq!(result["changed"], 1);
    {
        let state = case.engine.lock().unwrap();
        let refreshed = read(state.store.mailbox(&case.target.account_id).unwrap());
        assert!(refreshed.message.reader_html.is_some());
        assert!(!refreshed.needs_html_refresh && !refreshed.can_request_html);
    }
    case.read(&Cancel::default(), || panic!("unexpected second download"))
        .unwrap();
}

#[test]
fn flag_changes_do_not_retry_permanent_formatting_failures() {
    let case = Case::new(Provider::Gmail);
    let mut old = case.full.clone();
    old.html_version = None;
    old.remote_images = 1;
    case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
    assert!(
        case.read(&Cancel::default(), || Err(Remote::TooLarge))
            .is_err()
    );
    let mut state = case.engine.lock().unwrap();
    let m = state.store.mailbox_mut(&case.target.account_id).unwrap();
    old.revision = "22".into();
    old.starred = !old.starred;
    old.unread = !old.unread;
    let read = |mailbox: &spoke_store::Mailbox| {
        mailbox
            .reader_thread(&case.target.thread_id)
            .unwrap()
            .remove(0)
    };
    m.apply(
        &Page {
            messages: vec![old.clone()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let changed = read(m);
    assert_eq!(changed.message.revision, "22");
    assert_eq!(changed.html_refresh_issue.as_deref(), Some("tooLarge"));
    old.revision = "23".into();
    old.body.push_str(" New attachment details.");
    m.apply(
        &Page {
            messages: vec![old],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(read(m).html_refresh_issue, None);
}

#[test]
fn saved_receipts_check_each_label_before_offering_to_repair_a_missing_link() {
    for lost in [false, true] {
        let case = Case::new(Provider::Graph);
        let mut old = case.full.clone();
        old.images_scanned = true;
        old.html_version = Some(1);
        old.body = "Order 41 <https://shop.example.org/>\nTotal $18.00".into();
        if lost {
            old.body
                .push_str("\nView receipt <https://shop.example.org/view>");
        }
        old.reader_html = Some(r#"<a data-spoke-link="0">Order 41</a><p>Total $18.00</p>"#.into());
        old.html_targets = vec!["https://SHOP.example.org".into()];
        case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
        let reader = || {
            let state = case.engine.lock().unwrap();
            let m = state.store.mailbox(&case.target.account_id).unwrap();
            assert_eq!(
                m.get::<Value>("sync").unwrap(),
                Some(json!({"next":"older"}))
            );
            m.reader_thread(&case.target.thread_id).unwrap().remove(0)
        };
        let before = reader();
        assert_eq!(before.needs_html_refresh, lost);
        assert!(before.can_request_html);
        assert_eq!(before.message.html_version, Some(1));
        assert_eq!(before.message.reader_html, old.reader_html);
        assert_eq!(before.formatted_links.len(), 1);
        {
            let state = case.engine.lock().unwrap();
            let m = state.store.mailbox(&case.target.account_id).unwrap();
            m.set_reader_formatted(false).unwrap();
            let hidden = m.reader_thread(&case.target.thread_id).unwrap().remove(0);
            assert!(!hidden.can_request_html && !hidden.needs_html_refresh);
            assert!(hidden.message.reader_html.is_none() && hidden.formatted_links.is_empty());
            m.set_formatted_sender(&old.from, true).unwrap();
            m.set("offline", &true).unwrap();
        }
        assert_eq!(reader().needs_html_refresh, lost);
        assert_eq!(
            case.read(&Cancel::default(), || Ok(case.full.clone())),
            Err(Error::Unavailable)
        );
        let failed = reader();
        assert_eq!(failed.html_refresh_issue.as_deref(), Some("unavailable"));
        assert_eq!(failed.message.reader_html, old.reader_html);
        assert_eq!(failed.formatted_links.len(), 1);
        assert!(failed.can_request_html);
        {
            let state = case.engine.lock().unwrap();
            let m = state.store.mailbox(&case.target.account_id).unwrap();
            assert_eq!(m.get::<bool>("offline").unwrap(), Some(false));
        }
        let mut fresh = old.clone();
        fresh
            .reader_html
            .as_mut()
            .unwrap()
            .push_str(r#"<a data-spoke-link="1">View receipt</a>"#);
        fresh
            .html_targets
            .push("https://shop.example.org/view".into());
        case.read(&Cancel::default(), || Ok(fresh)).unwrap();
        let after = reader();
        assert_eq!(after.formatted_links.len(), 2);
        assert!(after.html_refresh_issue.is_none());
        assert!(!after.needs_html_refresh && !after.can_request_html);
        case.read(&Cancel::default(), || panic!("unexpected extra read"))
            .unwrap();
    }
}

#[test]
fn a_deferred_response_does_not_restart_a_formatting_request_on_every_visit() {
    let case = Case::new(Provider::Gmail);
    let mut old = case.full.clone();
    old.html_version = None;
    old.remote_images = 1;
    old.body = "The saved order summary".into();
    case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
    let mut partial = case.full.clone();
    partial.html_deferred = true;
    assert_eq!(
        case.read(&Cancel::default(), || Ok(partial)),
        Err(Error::Unavailable)
    );
    let state = case.engine.lock().unwrap();
    let m = state.store.mailbox(&case.target.account_id).unwrap();
    let saved = m.reader_thread(&case.target.thread_id).unwrap().remove(0);
    assert_eq!(saved.message.body, old.body);
    assert_eq!(saved.html_refresh_issue.as_deref(), Some("unavailable"));
    assert!(saved.can_request_html && saved.needs_html_refresh);
}

#[test]
fn cached_receipts_keep_their_text_until_the_original_is_available() {
    for (error, reason) in [
        (Remote::NotFound, Some("notFound")),
        (Remote::TooLarge, Some("tooLarge")),
        (Remote::Server, None),
        (Remote::Offline, None),
    ] {
        let case = Case::new(Provider::Gmail);
        let mut old = case.full.clone();
        old.html_version = None;
        old.remote_images = 1;
        old.suspected_trackers = 1;
        old.images_scanned = true;
        old.starred = true;
        old.labels = vec!["Orders".into()];
        case.read(&Cancel::default(), || Ok(old.clone())).unwrap();
        let reader = || {
            let state = case.engine.lock().unwrap();
            let m = state.store.mailbox(&case.target.account_id).unwrap();
            assert_eq!(
                m.get::<Value>("sync").unwrap(),
                Some(json!({"next":"older"}))
            );
            m.reader_thread(&case.target.thread_id).unwrap().remove(0)
        };
        assert!(reader().needs_html_refresh);
        assert!(case.read(&Cancel::default(), || Err(error)).is_err());
        let failed = reader();
        assert_eq!(failed.html_refresh_issue.as_deref(), reason);
        assert!(failed.needs_html_refresh);
        assert_eq!(failed.message.body, old.body);
        let mut updated = case.full.clone();
        updated.reader_html = Some("<p>Renewal due Friday.</p>".into());
        updated.body_images = vec![spoke_model::BodyImage {
            offset: 0,
            alt: "Receipt".into(),
            source: spoke_model::ImageSource::Remote("https://images.example/receipt.png".into()),
        }];
        let result = case.read(&Cancel::default(), || Ok(updated)).unwrap();
        assert_eq!(result["changed"], 1);
        let refreshed = reader();
        assert_eq!(
            result["readerImageVersion"],
            refreshed.pictures.unwrap().version
        );
        assert!(refreshed.message.reader_html.is_some());
        assert!(refreshed.message.starred);
        assert_eq!(refreshed.message.labels, old.labels);
        assert_eq!(refreshed.html_refresh_issue, None);
        assert!(!refreshed.needs_html_refresh);
        case.read(&Cancel::default(), || panic!("already hydrated"))
            .unwrap();
    }
}

#[test]
fn mismatched_receipt_repairs_keep_the_cache_and_report_unavailable() {
    for alter in [
        |m: &mut Message| m.internet_id = "<other@example.org>".into(),
        |m: &mut Message| m.thread_id = "other".into(),
        |m: &mut Message| m.revision = "20".into(),
        |m: &mut Message| m.folder = "drafts".into(),
    ] {
        let case = Case::receipt_needing_repair();
        let before = case.current();
        let file = case.receipt().attachment_info.remove(0).unwrap();
        let mut other = case.full.clone();
        other.folder = "trash".into();
        alter(&mut other);
        assert_eq!(
            case.read(&Cancel::default(), || Ok(other)),
            Err(Error::Unavailable)
        );
        assert_eq!(case.current(), before);
        let saved = case.receipt();
        assert_eq!(
            saved.attachment_info[0].as_ref().unwrap().version,
            file.version
        );
        assert_eq!(saved.html_refresh_issue.as_deref(), Some("unavailable"));
        assert!(saved.can_request_html && saved.needs_html_refresh);
        assert_eq!(saved.formatted_links.len(), 1);
    }
}

#[test]
fn an_explicit_receipt_retry_keeps_local_edits_and_clears_the_issue() {
    let case = Case::receipt_needing_repair();
    assert_eq!(
        case.read(&Cancel::default(), || Err(Remote::Offline)),
        Err(Error::Offline)
    );
    assert!(case.receipt().html_refresh_issue.is_none());
    let mut other = case.full.clone();
    other.thread_id = "other".into();
    assert_eq!(
        case.read(&Cancel::default(), || Ok(other)),
        Err(Error::Unavailable)
    );
    assert!(case.receipt().html_refresh_issue.is_some());
    {
        let state = case.engine.lock().unwrap();
        let m = state.store.mailbox(&case.target.account_id).unwrap();
        assert_eq!(m.get::<bool>("offline").unwrap(), Some(false));
    }
    let mut opened = case.current();
    let mut fresh = opened.clone();
    fresh
        .reader_html
        .as_mut()
        .unwrap()
        .push_str(r#"<a data-spoke-link="1">View receipt</a>"#);
    fresh
        .html_targets
        .push("https://shop.example.org/view".into());
    case.read(&Cancel::default(), || {
        opened.unread = !opened.unread;
        opened.starred = !opened.starred;
        assert_ne!(opened.folder, "inbox");
        opened.folder = "inbox".into();
        opened.labels.push("Taxes".into());
        case.update_cached(&opened);
        Ok(fresh)
    })
    .unwrap();
    let repaired = case.receipt();
    assert_eq!(repaired.message.unread, opened.unread);
    assert_eq!(repaired.message.starred, opened.starred);
    assert_eq!(repaired.message.folder, opened.folder);
    assert_eq!(repaired.message.labels, opened.labels);
    assert_eq!(repaired.formatted_links.len(), 2);
    assert!(repaired.html_refresh_issue.is_none());
    assert!(!repaired.needs_html_refresh && !repaired.can_request_html);
}

#[test]
fn a_changed_receipt_during_repair_does_not_inherit_a_failure() {
    for same_revision in [false, true] {
        let case = Case::receipt_needing_repair();
        let mut next = case.current();
        if same_revision {
            next.body.push_str("\nUpdated total");
        } else {
            next.revision = "22".into();
        }
        let result = case.read(&Cancel::default(), || {
            case.update_cached(&next);
            let mut other = case.full.clone();
            other.thread_id = "other".into();
            Ok(other)
        });
        assert_eq!(result, Err(Error::Conflict));
        assert_eq!(case.current(), next);
        assert!(case.receipt().html_refresh_issue.is_none());
    }
}

#[test]
fn selected_content_cannot_be_replaced_by_a_different_message() {
    let case = Case::new(Provider::Gmail);
    let before = case.current();
    for alter in [
        |m: &mut Message| m.account_id = "other".into(),
        |m: &mut Message| m.id = "not-the-selection".into(),
        |m: &mut Message| m.thread_id = "other".into(),
        |m: &mut Message| m.internet_id = "<other@example.org>".into(),
        |m: &mut Message| m.revision = "20".into(),
        |m: &mut Message| m.folder = "drafts".into(),
        |m: &mut Message| m.labels.push(spoke_sync::BODY_UNAVAILABLE.into()),
    ] {
        let mut other = case.full.clone();
        alter(&mut other);
        assert!(case.read(&Arc::default(), || Ok(other)).is_err());
        assert_eq!(case.current(), before);
    }
    for (error, expected) in [
        (Remote::WindowClosed, Error::Offline),
        (Remote::TooLarge, Error::Unavailable),
        (Remote::NotFound, Error::Unavailable),
        (Remote::Unauthorized, Error::Unauthorized),
    ] {
        assert_eq!(case.read(&Arc::default(), || Err(error)), Err(expected));
        assert_eq!(case.current(), before);
    }
}

#[test]
fn cancelled_reads_obey_backoff_and_do_not_commit() {
    let case = Case::new(Provider::Graph);
    let cancel: Cancel = Arc::default();
    let before = case.current();
    assert_eq!(
        case.read(&cancel, || {
            assert_eq!(
                case.read(&Arc::default(), || panic!("busy")),
                Err(Error::SyncBusy)
            );
            cancel.store(true, Ordering::Release);
            Ok(case.full.clone())
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(case.current(), before);
    cancel.store(false, Ordering::Release);
    assert_eq!(
        case.read(&cancel, || {
            cancel.store(true, Ordering::Release);
            Err(Remote::RateLimited { retry_after: 120 })
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(
        case.read(&Arc::default(), || panic!("throttled")),
        Err(Error::RateLimited)
    );
    assert_eq!(case.current(), before);
}

#[test]
fn reads_revalidate_the_registered_mailbox_and_cached_revision_after_io() {
    for replace_store in [true, false] {
        let case = Case::new(Provider::Gmail);
        let id = &case.target.account_id;
        let result = case.read(&Arc::default(), || {
            let mut state = case.engine.local.try_lock().unwrap();
            if replace_store {
                let account = state.store.mailbox(id).unwrap().account.clone();
                state.store.remove(id, true).unwrap();
                state.store.register(account).unwrap();
            } else {
                let m = state.store.mailbox_mut(id).unwrap();
                let mut next = m.message(UID).unwrap();
                next.revision = "22".into();
                m.apply(
                    &Page {
                        messages: vec![next],
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
            }
            Ok(case.full.clone())
        });
        if replace_store {
            assert_eq!(result, Err(Error::WrongAccount));
            assert_eq!(
                case.engine
                    .lock()
                    .unwrap()
                    .store
                    .mailbox(id)
                    .unwrap()
                    .count()
                    .unwrap(),
                0
            );
        } else {
            assert_eq!(result, Err(Error::Conflict));
            assert!(spoke_sync::body_unavailable(&case.current()));
        }
    }
}

#[test]
fn command_rejects_mixed_or_wrong_credentials_and_stale_selection_before_io() {
    for provider in [Provider::Gmail, Provider::Imap] {
        let case = Case::new(provider);
        let mut value = json!({"op":"loadMessage","accountId":case.target.account_id,
            "threadId":"filing","messageId":UID,"messageRevision":"stale"});
        let (right, wrong) = if case.standard {
            ("appPassword", "token")
        } else {
            ("token", "appPassword")
        };
        assert!(serde_json::from_value::<Request>(value.clone()).is_err());
        value[right] = json!("synthetic");
        assert_eq!(
            case.engine
                .execute(serde_json::from_value(value.clone()).unwrap()),
            Err(Error::Conflict)
        );
        value[wrong] = json!("synthetic");
        assert!(serde_json::from_value::<Request>(value.clone()).is_err());
        value.as_object_mut().unwrap().remove(right);
        value["messageRevision"] = json!(REVISION);
        assert_eq!(
            case.engine.execute(serde_json::from_value(value).unwrap()),
            Err(Error::WrongAccount)
        );
    }
}
