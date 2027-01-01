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
