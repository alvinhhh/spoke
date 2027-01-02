use super::*;
use std::sync::OnceLock;

const ORIGIN: &str = "https://images.example.org";

struct Capture {
    transport: TransportFixture,
    mime: Arc<OnceLock<Vec<u8>>>,
}

impl Transport for Capture {
    fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
        if *request.method() == Method::POST {
            let body: Value = serde_json::from_slice(request.body()).unwrap();
            let raw =
                base64::Engine::decode(&URL_SAFE_NO_PAD, body["raw"].as_str().unwrap()).unwrap();
            assert!(self.mime.set(raw).is_ok(), "duplicate submission");
        }
        self.transport.execute(request)
    }
}

fn send(
    registration: spoke_sync::Result<()>,
    submission: Exchange,
    expected: Result<()>,
) -> (Fixture, String) {
    let f = Fixture::gmail();
    let id = &f.account.id;
    let cancel = Arc::default();
    f.engine
        .tracking(
            id,
            tracking::Command::Configure {
                origin: Some(ORIGIN.into()),
                pixel: true,
                receipt: true,
                spoke_footer: None,
                confirmed: true,
            },
            &cancel,
        )
        .unwrap();
    let draft = f.draft();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut(id)
        .unwrap()
        .queue(&draft, now() - 40)
        .unwrap();

    f.wire.expect([
        get("profile", json!({"emailAddress":f.account.email})),
        submission,
    ]);
    let mime = Arc::new(OnceLock::new());
    let client = Client::with_transport_bound(
        f.account.clone(),
        Capture {
            transport: TransportFixture(f.wire.clone()),
            mime: mime.clone(),
        },
        "google-subject-1",
    )
    .unwrap();

    let mut registered = None;
    let result = f.engine.send_next_with(id, &client, &cancel, |job| {
        f.engine.options_with(id, job, &cancel, |service, token| {
            assert_eq!(service.origin(), ORIGIN);
            registered = Some((
                service.image_url(token),
                Zeroizing::new(token.expose().to_owned()),
            ));
            registration
        })
    });
    assert_eq!(result, expected);
    f.wire.done();

    let (url, secret) = registered.expect("registration attempted");
    let raw = mime.get().expect("message submitted");
    let message = spoke_sync::parse_mime(raw).unwrap();
    assert_eq!(
        message.body.trim_end(),
        spoke_sync::with_spoke_footer(&draft.body)
    );
    assert!(message.receipt_requested);
    let images = u32::from(registration.is_ok());
    assert_eq!(
        (message.remote_images, message.suspected_trackers),
        (images, images)
    );
    // Join quoted-printable soft breaks in this ASCII message.
    let wire = std::str::from_utf8(raw).unwrap().replace("=\r\n", "");
    assert!(!wire.contains(secret.as_str()));
    assert_eq!(wire.contains(&url), registration.is_ok());
    (f, message.internet_id)
}

fn assert_state(f: &Fixture, outbox: &[&str], image: &str) {
    let mut state = f.engine.lock().unwrap();
    let mailbox = state.store.mailbox_mut(&f.account.id).unwrap();
    let pending = mailbox.outbox().unwrap();
    assert_eq!(
        pending
            .iter()
            .map(|row| row.state.as_str())
            .collect::<Vec<_>>(),
        outbox
    );
    let events = mailbox.image_events(now(), 0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].state, image);
    assert!(mailbox.claim(now() + 3600).unwrap().is_none());
}

#[test]
fn lost_response_keeps_the_image_active_and_reconciles_without_resending() {
    let (mut f, internet_id) = send(
        Ok(()),
        Exchange {
            verb: Method::POST,
            suffix: "messages/send",
            reply: Err(Remote::Offline),
        },
        Err(Error::Uncertain),
    );
    assert_state(&f, &["uncertain"], "active");
    f.restart();
    assert_state(&f, &["uncertain"], "active");
    f.wire
        .expect([get("messages", json!({})), get("messages", json!({}))]);
    f.engine
        .push(&f.account.id, &f.client, &Arc::default(), None)
        .unwrap();
    assert_state(&f, &["uncertain"], "active");

    f.wire.expect([
        get("messages", json!({"messages":[{"id":"sent1"}]})),
        get(
            "messages/sent1",
            json!({
                "id":"sent1","labelIds":["SENT"],
                "payload":{"headers":[{"name":"From","value":f.account.email},{"name":"Message-ID","value":format!("<{internet_id}>")}]}
            }),
        ),
    ]);
    f.engine
        .push(&f.account.id, &f.client, &Arc::default(), None)
        .unwrap();
    f.wire.done();
    assert_state(&f, &[], "active");
}

#[test]
fn provider_rejection_does_not_activate_a_registered_image() {
    let (mut f, _) = send(
        Ok(()),
        reply(Method::POST, "messages/send", 400, json!({})),
        Ok(()),
    );
    f.restart();
    assert_state(&f, &["failed"], "reserved");
}

#[test]
fn registration_outage_still_submits_the_receipt_request_once() {
    let (mut f, _) = send(
        Err(Remote::Offline),
        reply(Method::POST, "messages/send", 200, json!({"id":"sent1"})),
        Ok(()),
    );
    f.restart();
    assert_state(&f, &[], "unavailable");
}

#[test]
fn separate_messages_register_independent_images_and_no_group_image() {
    check_separate_messages(false);
}

#[test]
fn separate_messages_keep_the_reviewed_formatting_through_a_restart() {
    check_separate_messages(true);
}

fn check_separate_messages(formatted: bool) {
    use spoke_store::tracking::Update;
    use spoke_sync::opens::{Capability, Opens};
    use std::collections::{BTreeMap, BTreeSet};
    let mut f = Fixture::gmail();
    let id = f.account.id.clone();
    let cancel = Arc::default();
    let mut d = f.draft();
    d.to = "one@example.org, two@example.org".into();
    if formatted {
        d.formatting.push(spoke_model::DraftFormat {
            start: 7,
            length: 5,
            style: spoke_model::DraftFormat::BOLD,
            link: Some("https://example.test/check".into()),
            ..Default::default()
        });
    }
    d.revision += 1;
    let settings = spoke_store::tracking::Settings {
        origin: Some(ORIGIN.into()),
        pixel: true,
        receipt: false,
        spoke_footer: false,
    };
    let group = {
        let mut state = f.engine.lock().unwrap();
        let m = state.store.mailbox_mut(&id).unwrap();
        m.configure_tracking(&settings).unwrap();
        m.queue_separately(
            &d,
            now() - 40,
            spoke_store::QueueOptions::default(),
            2,
            &settings,
        )
        .unwrap()
    };
    f.engine
        .send_next_with(&id, &f.client, &cancel, |_| {
            panic!("registered an image for a group")
        })
        .unwrap();
    f.wire.done();
    f.restart();
    let mut urls = BTreeSet::new();
    let mut by_recipient = BTreeMap::new();
    let mut messages = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    for i in 0..2 {
        f.wire.expect([
            get("profile", json!({"emailAddress":f.account.email})),
            reply(
                Method::POST,
                "messages/send",
                200,
                json!({"id":format!("sent{i}")}),
            ),
        ]);
        let mime = Arc::new(OnceLock::new());
        let client = Client::with_transport_bound(
            f.account.clone(),
            Capture {
                transport: TransportFixture(f.wire.clone()),
                mime: mime.clone(),
            },
            "google-subject-1",
        )
        .unwrap();
        let mut registered = None;
        f.engine
            .send_next_with(&id, &client, &cancel, |job| {
                assert!(!job.is_separate());
                f.engine.options_with(&id, job, &cancel, |service, token| {
                    registered = Some(service.image_url(token));
                    Ok(())
                })
            })
            .unwrap();
        f.wire.done();
        let url = registered.unwrap();
        let raw = mime.get().unwrap();
        let mail = spoke_sync::parse_mime(raw).unwrap();
        assert!(messages.insert(mail.internet_id));
        assert_eq!(mail.to.len(), 1);
        assert!(mail.cc.is_empty());
        assert!(recipients.insert(mail.to[0].clone()));
        assert_eq!(mail.body.trim(), d.plain_body().unwrap());
        let rendered = std::str::from_utf8(raw).unwrap().replace("=\r\n", "");
        if formatted {
            assert!(rendered.contains("font-weight:bold;"));
            assert!(rendered.contains("https://example.test/check"));
        }
        assert!(rendered.contains(&url));
        by_recipient.insert(mail.to[0].clone(), url.clone());
        assert!(urls.insert(url));
        assert!(!rendered.contains("Sent with Spoke"));
        assert_eq!(rendered.matches("@example.org").count(), 2);
    }
    assert_eq!(recipients, d.to.split(", ").map(str::to_string).collect());
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    let events = m.image_events(now(), 0).unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.recipient_count == 1));
    assert_eq!(
        events
            .iter()
            .map(|e| e.recipient.clone().unwrap())
            .collect::<BTreeSet<_>>(),
        recipients
    );
    assert_eq!(m.send_state(&d.id, &group.ticket).unwrap(), "submitted");
    drop(state);

    // Match the links in the actual messages, independent of the order in
    // which the two events appear after a restart.
    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    let service = Opens::new(ORIGIN).unwrap();
    let at = now();
    for event in m.image_events(at, 0).unwrap() {
        let mut grant = m.image_grant(&event.event_id, ORIGIN, at).unwrap();
        let address = event.recipient.as_deref().unwrap();
        let url = service.image_url(&Capability::parse(&grant.secret).unwrap());
        assert!(url == by_recipient[address]);
        if address == "one@example.org" {
            grant.event = m.image_update(&grant, at, Update::Removing).unwrap();
            m.image_update(&grant, at, Update::Removed).unwrap();
        }
    }
    drop(state);

    f.restart();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    let after = m.image_events(at, 0).unwrap();
    assert_eq!(after.len(), 2);
    for event in after {
        let grant = m.image_grant(&event.event_id, ORIGIN, at);
        if event.recipient.as_deref() == Some("one@example.org") {
            assert_eq!(event.state, "revoked");
            assert!(grant.is_err());
        } else {
            assert_eq!(event.recipient.as_deref(), Some("two@example.org"));
            assert_eq!(event.state, "active");
            let grant = grant.unwrap();
            let url = service.image_url(&Capability::parse(&grant.secret).unwrap());
            assert!(url == by_recipient["two@example.org"]);
            m.image_update(
                &grant,
                at,
                Update::Loaded {
                    first: Some(at),
                    last: Some(at),
                    source: Some(spoke_model::LoadSource::Phone),
                    expires: event.expires_at,
                },
            )
            .unwrap();
        }
    }
    let feed = m.image_activity(ORIGIN, at).unwrap();
    assert_eq!(feed.len(), 1);
    assert_eq!(feed[0].recipient.as_deref(), Some("two@example.org"));
    assert_eq!(feed[0].recipient_count, 1);
}
