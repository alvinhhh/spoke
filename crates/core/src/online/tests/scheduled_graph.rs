//! Device-scheduled sends across launches, with a scripted Graph mailbox.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use spoke_store::Outbox;

const SUBJECT: &str = "graph-schedule-test";
const ME: &str = "dana@northwind.example";
const BODY: &str = "Please reserve the Tuesday slot.";
const KEY: [u8; 32] = [53; 32];

struct Graph<'a> {
    wire: &'a Wire,
}

impl Transport for Graph<'_> {
    fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
        assert_eq!(request.url().host_str(), Some("graph.microsoft.com"));
        let path = request.url().path();
        if path == "/v1.0/me" && request.method() == Method::GET {
            return get("", json!({"id":SUBJECT,"mail":ME})).reply;
        }
        let mut script = self.wire.0.lock().unwrap();
        let call = script.pop_front().expect("unexpected Graph request");
        assert_eq!(request.method(), &call.verb);
        assert_eq!(path, format!("/v1.0/me/{}", call.suffix));
        if call.verb == Method::POST {
            let mime = STANDARD.decode(request.body()).unwrap();
            let message = spoke_sync::parse_mime(&mime).unwrap();
            assert_eq!(message.body.trim_end(), spoke_sync::with_spoke_footer(BODY));
        }
        call.reply
    }
}

struct Device {
    dir: TempDir,
    account: Account,
    queued: Outbox,
    wire: Arc<Wire>,
}

impl Device {
    fn schedule(due: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let profile = spoke_sync::Profile {
            id: SUBJECT.into(),
            email: ME.into(),
            name: "Dana".into(),
        };
        engine
            .accept_profile(Provider::Graph, profile, None, &Cancel::default())
            .unwrap();
        let mut state = engine.lock().unwrap();
        let m = state
            .store
            .mailbox_mut(&identity(Provider::Graph, SUBJECT))
            .unwrap();
        let clock = due - 3600;
        let mut draft = compose::compose(m, None, Mode::New, None, clock).unwrap();
        draft.to = "desk@filings.example".into();
        draft.subject = "Reservation".into();
        draft.body = BODY.into();
        draft.revision = 1;
        draft.send_at = Some(due);
        let queued = m.queue(&draft, clock).unwrap();
        assert_eq!(queued.due, due);
        Self {
            dir,
            account: m.account.clone(),
            queued,
            wire: Wire::new(),
        }
    }

    fn open(&self) -> Engine {
        Engine::open(self.dir.path(), &KEY).unwrap()
    }

    fn push(&self, engine: &Engine) -> Result<()> {
        let client = Client::with_transport_bound(
            self.account.clone(),
            Graph { wire: &self.wire },
            SUBJECT,
        )?;
        engine.push(&self.account.id, &client, &Cancel::default(), None)
    }

    fn state(&self, engine: &Engine) -> Value {
        engine
            .execute(Request::SendState {
                account_id: self.account.id.clone(),
                draft_id: self.queued.draft_id.clone(),
                ticket: self.queued.ticket.clone(),
            })
            .unwrap()
    }
}

#[test]
fn a_device_schedule_survives_restart_and_submits_once_when_overdue() {
    // Queue in the past so the real worker can run after the second reopen.
    let due = now() - 60;
    let device = Device::schedule(due);
    {
        let engine = device.open();
        let schedule = engine.execute(Request::DeliverySchedule).unwrap();
        assert_eq!(schedule, json!({&device.account.id: due}));
        let mut state = engine.lock().unwrap();
        let m = state.store.mailbox_mut(&device.account.id).unwrap();
        assert!(m.claim(due - 1).unwrap().is_none());
        assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&device.queued));
    }
    device
        .wire
        .expect([reply(Method::POST, "sendMail", 202, Value::Null)]);
    device.push(&device.open()).unwrap();
    device.wire.done();
    let engine = device.open();
    assert_eq!(device.state(&engine), "submitted");
    assert_eq!(
        engine.execute(Request::DeliverySchedule).unwrap(),
        json!({})
    );
    device.push(&engine).unwrap();
}

#[test]
fn cancelling_before_due_survives_restart_and_restores_the_draft() {
    let due = now() + 1800;
    let device = Device::schedule(due);
    {
        let engine = device.open();
        device.push(&engine).unwrap();
        assert_eq!(device.state(&engine), "queued");
        let restored = engine
            .execute(Request::CancelSend {
                account_id: device.account.id.clone(),
                draft_id: device.queued.draft_id.clone(),
                ticket: Some(device.queued.ticket.clone()),
                expected_revision: None,
            })
            .unwrap();
        assert_eq!(restored["body"], BODY);
    }
    let engine = device.open();
    assert_eq!(device.state(&engine), "withdrawn");
    assert_eq!(
        engine.execute(Request::DeliverySchedule).unwrap(),
        json!({})
    );
    let mut state = engine.lock().unwrap();
    let m = state.store.mailbox_mut(&device.account.id).unwrap();
    assert!(m.claim(due + 1).unwrap().is_none());
    assert_eq!(
        m.draft(&device.queued.draft_id).unwrap().unwrap().body,
        BODY
    );
}

#[test]
fn a_scheduled_post_that_times_out_is_only_looked_up_after_restart() {
    let device = Device::schedule(now() - 60);
    // The transport reads the complete POST before losing the response.
    device.wire.expect([Exchange {
        verb: Method::POST,
        suffix: "sendMail",
        reply: Err(Remote::Offline),
    }]);
    assert_eq!(device.push(&device.open()), Err(Error::Uncertain));
    device.wire.done();
    let engine = device.open();
    assert_eq!(device.state(&engine), "uncertain");
    assert_eq!(
        engine.execute(Request::DeliverySchedule).unwrap(),
        json!({})
    );
    device.wire.expect([
        get("mailFolders/sentitems/messages", json!({"value":[]})),
        get("messages", json!({"value":[]})),
    ]);
    device.push(&engine).unwrap();
    device.wire.done();
    assert_eq!(device.state(&engine), "uncertain");
}
