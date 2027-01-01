//! Disposable GreenMail accounts exchange an original, a reply all,
//! a private reply, a forward and an interrupted send. Read copies through both
//! protocols after restarting the local outbox.
use super::*;
use spoke_sync::standard::Server;
use std::{fs, path::PathBuf};

mod shared;

struct Login<'a> {
    email: &'a str,
    password: &'a str,
    incoming: u16,
    smtp: u16,
    provider: Provider,
    certificate: &'a [u8],
}

impl Login<'_> {
    fn server(
        &self,
        settings: MailServerSettings,
        deadline: Instant,
    ) -> spoke_sync::Result<Server> {
        Server::new(
            settings,
            Zeroizing::new(self.password.into()),
            deadline,
            Arc::default(),
        )?
        .on_loopback(self.certificate.to_vec())
    }

    fn connect(&self, app: &Engine) -> String {
        let settings = MailServerSettings {
            provider: self.provider,
            email: self.email.into(),
            username: self.email.into(),
            smtp_username: self.email.into(),
            incoming_host: "mail.example.test".into(),
            smtp_host: "mail.example.test".into(),
            incoming_port: self.incoming,
            smtp_port: self.smtp,
            incoming_start_tls: false,
            start_tls: false,
        };
        let server = self
            .server(settings, Instant::now() + Duration::from_secs(30))
            .unwrap();
        let enrollment = app.prepare_servers(&server, None, &Arc::default()).unwrap();
        assert!(enrollment["receipt"].is_null());
        let account = &enrollment["account"];
        assert_eq!(account["sample"], false);
        account["id"].as_str().unwrap().to_owned()
    }

    fn refuse_login(&self, app: &Engine, id: &str, mode: SyncMode) {
        let rejected = Login {
            password: "wrong-test-password",
            ..*self
        };
        assert_eq!(
            app.refresh_servers(id, mode, &Arc::default(), |settings, deadline| {
                rejected.server(settings, deadline)
            }),
            Err(Error::Unauthorized)
        );
    }

    fn reconnect(&self, app: &Engine, id: &str) {
        self.refuse_login(app, id, SyncMode::Foreground);
        let server = self
            .server(
                app.server_settings(id).unwrap(),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap();
        let verified = app
            .prepare_servers(&server, Some(id), &Arc::default())
            .unwrap();
        // Until the vault commits, an automatic refresh must not try the old password.
        assert_eq!(
            app.refresh_servers::<Server>(id, SyncMode::Foreground, &Arc::default(), |_, _| {
                panic!("sign-in is still paused")
            }),
            Err(Error::Unauthorized)
        );
        dispatch(
            app,
            json!({"op":"resumeStandard", "accountId":id, "receipt":verified["receipt"]}),
        )
        .unwrap();
    }

    fn sync(&self, app: &Engine, id: &str, mode: SyncMode) {
        app.refresh_servers(id, mode, &Arc::default(), |settings, deadline| {
            assert!(settings.email == self.email);
            self.server(settings, deadline)
        })
        .unwrap();
    }
}

fn dispatch(app: &Engine, input: Value) -> Result<Value> {
    app.execute(serde_json::from_value(input).unwrap())
}

fn assert_body(mail: &Value, body: &str, footer: bool) {
    let mut expected = body.to_owned();
    if footer {
        expected.push_str("\n\nSent with Spoke <https://spoke.alvinhua.ng/>");
    }
    let received = mail["body"].as_str().unwrap().replace("\r\n", "\n");
    assert_eq!(received.trim_end(), expected);
}

fn only_message(app: &Engine, id: &str) -> Value {
    let page = dispatch(
        app,
        json!({"op":"list","accountId":id,"view":"all","limit":10}),
    )
    .unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let messages = dispatch(
        app,
        json!({
            "op":"thread","accountId":id,"threadId":rows[0]["threadId"]
        }),
    )
    .unwrap();
    assert_eq!(messages.as_array().unwrap().len(), 1);
    messages[0].clone()
}

// A fresh cache sees only the server's folders and flags.
fn server_message(login: &Login<'_>) -> Value {
    let other = tempfile::tempdir().unwrap();
    let app = Engine::open_connected(other.path(), &[54; 32]).unwrap();
    let id = login.connect(&app);
    login.sync(&app, &id, SyncMode::Background);
    only_message(&app, &id)
}

fn triage(login: &Login<'_>, cache: &std::path::Path, app: Engine, id: &str, message: &Value) {
    let key = json!({"accountId":id,"threadId":message["threadId"]});
    let inbox = json!({"op":"list","accountId":id});
    let done = dispatch(
        &app,
        json!({"op":"mutate","keys":[key],"action":{"kind":"archive"}}),
    )
    .unwrap();
    assert_eq!(done["changed"], 1);
    assert_eq!(dispatch(&app, inbox.clone()).unwrap()["rows"], json!([]));
    drop(app);

    let open = || Engine::open_connected(cache, &[53; 32]).unwrap();
    let app = open();
    login.sync(&app, id, SyncMode::Background);
    let remote = server_message(login);
    assert_eq!(remote["internetId"], message["internetId"]);
    // IMAP Done moves the message. POP3 Done must leave it on the server.
    let folder = if login.provider == Provider::Imap {
        "archive"
    } else {
        "inbox"
    };
    assert_eq!(remote["folder"], folder);
    assert_eq!(dispatch(&app, inbox).unwrap()["rows"], json!([]));
    let archived = dispatch(&app, json!({"op":"list","accountId":id,"view":"archive"})).unwrap();
    assert_eq!(archived["rows"][0]["threadId"], key["threadId"]);
    let search = dispatch(
        &app,
        json!({"op":"list","accountId":id,"view":"all","query":"print 200 copies"}),
    )
    .unwrap();
    assert_eq!(search["rows"][0]["threadId"], key["threadId"]);
    let undo = json!({"op":"undo","receipt":done["receipt"]});
    dispatch(&app, undo.clone()).unwrap();
    assert!(dispatch(&app, undo).is_err());
    login.sync(&app, id, SyncMode::Background);
    let restored = only_message(&app, id);
    assert_eq!(restored["internetId"], message["internetId"]);
    assert_eq!(restored["folder"], "inbox");
    assert_eq!(server_message(login)["folder"], "inbox");

    // A MOVE gives the message a new UID. Subsequent edits must use it.
    if login.provider == Provider::Imap {
        assert_eq!(message["starred"], false);
        let star = dispatch(
            &app,
            json!({"op":"mutate","keys":[key],"action":{"kind":"star","value":true}}),
        )
        .unwrap();
        login.sync(&app, id, SyncMode::Foreground);
        assert_eq!(server_message(login)["starred"], true);
        drop(app);
        let app = open();
        dispatch(&app, json!({"op":"undo","receipt":star["receipt"]})).unwrap();
        login.sync(&app, id, SyncMode::Foreground);
        assert_eq!(server_message(login)["starred"], false);
    }
}

fn wait_for_delivery(ticket: &Value) {
    let delay = ticket["due"].as_i64().unwrap() - now();
    assert!(delay <= 10);
    std::thread::sleep(Duration::from_secs(delay.max(0) as u64));
}

fn reschedule_reply(app: &Engine, draft: &Value, queued: &Value) -> Value {
    let id = draft["accountId"].as_str().unwrap();
    let draft_id = draft["id"].as_str().unwrap();
    let change = |until: i64| {
        dispatch(
            app,
            json!({
                "op":"rescheduleSend","accountId":id,"draftId":draft_id,
                "ticket":queued["ticket"],"until":until
            }),
        )
    };
    assert!(change(now() + 9).is_err());
    if let Some(reminder) = draft["remindAt"].as_i64() {
        assert!(change(reminder).is_err());
    }
    let original_due = queued["due"].as_i64().unwrap();
    let later = original_due + 3600;
    let postponed = change(later).unwrap();
    assert_eq!(postponed["due"], later);
    assert_eq!(postponed["doneAfterSend"], queued["doneAfterSend"]);
    assert_ne!(postponed["ticket"], queued["ticket"]);
    assert!(change(later + 60).is_err());
    let stale_cancel = |item: &Value| {
        let cancel = json!({
            "op":"cancelSend","accountId":id,"draftId":draft_id,"ticket":item["ticket"]
        });
        assert!(dispatch(app, cancel).is_err());
    };
    stale_cancel(queued);
    let outbox = json!({"op":"outbox"});
    assert_eq!(dispatch(app, outbox.clone()).unwrap(), json!([postponed]));

    // Probe the abandoned deadline without sleeping, then use the real
    // ten-second delivery window for the replacement across restart.
    let replacement = {
        let mut state = app.lock().unwrap();
        let mailbox = state.store.mailbox_mut(id).unwrap();
        assert!(mailbox.claim(original_due).unwrap().is_none());
        assert!(mailbox.claim(later - 1).unwrap().is_none());
        let clock = now();
        let ticket = postponed["ticket"].as_str().unwrap();
        let item = mailbox
            .reschedule_send(draft_id, ticket, clock + 10, clock)
            .unwrap();
        assert_eq!(item.due, clock + 10);
        assert!(mailbox.claim(item.due - 1).unwrap().is_none());
        json!(item)
    };
    assert_ne!(replacement["ticket"], postponed["ticket"]);
    assert_ne!(replacement["ticket"], queued["ticket"]);
    assert_eq!(replacement["doneAfterSend"], queued["doneAfterSend"]);
    stale_cancel(&postponed);
    stale_cancel(queued);
    assert_eq!(dispatch(app, outbox).unwrap(), json!([replacement]));
    replacement
}

const FILE_DATA: &str = "AAEC/3g=";
const ANSWER: &str = "Confirmed. See proof.";

fn send_and_done(login: &Login<'_>, cache: &std::path::Path, id: &str, message: &Value) {
    let open = || Engine::open_connected(cache, &[53; 32]).unwrap();
    let app = open();
    let mut reply = dispatch(
        &app,
        json!({"op":"compose","accountId":id,"threadId":message["threadId"],"mode":"reply"}),
    )
    .unwrap();
    assert_eq!(reply["to"], message["from"]);
    assert_eq!(reply["cc"], "");
    assert_eq!(reply["bcc"], "");
    reply["body"] = json!(ANSWER);
    reply["sendAt"] = json!(now() + 1800);
    reply["revision"] = json!(1);
    reply["attachments"] =
        json!([{"name":"proof.bin","mime":"application/octet-stream","data":FILE_DATA}]);
    let submit = |draft: &Value| {
        dispatch(
            &app,
            json!({"op":"queueAndDone","draft":draft,"sender":login.email}),
        )
        .unwrap()
    };
    // This one reply omits the default footer, even through Undo and a restart.
    dispatch(
        &app,
        json!({"op":"tracking","action":"choose","accountId":id,
        "draftId":reply["id"],"origin":null,"pixel":false,"receipt":false,"spokeFooter":false}),
    )
    .unwrap();
    let first = submit(&reply);
    let cancel = json!({
        "op":"cancelSend","accountId":id,"draftId":reply["id"],"ticket":first["ticket"]
    });
    let restored = dispatch(&app, cancel.clone()).unwrap();
    assert_eq!(restored["attachments"], reply["attachments"]);
    assert_eq!(only_message(&app, id)["folder"], "inbox");
    let queued = submit(&restored);
    assert_eq!(queued["state"], "queued");
    assert_ne!(queued["ticket"], first["ticket"]);
    assert!(dispatch(&app, cancel).is_err());
    assert_eq!(queued["doneAfterSend"], true);
    let replacement = reschedule_reply(&app, &restored, &queued);
    assert!(replacement["due"].as_i64().unwrap() < queued["due"].as_i64().unwrap());
    assert_eq!(only_message(&app, id)["folder"], "inbox");
    drop(app);
    wait_for_delivery(&replacement);
    let app = open();
    login.sync(&app, id, SyncMode::Background);
    assert_eq!(dispatch(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    drop(app);
    let app = open();
    login.sync(&app, id, SyncMode::Foreground);
    assert_eq!(dispatch(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    assert_eq!(
        dispatch(&app, json!({"op":"list","accountId":id})).unwrap()["rows"],
        json!([])
    );
    let thread = dispatch(
        &app,
        json!({"op":"thread","accountId":id,"threadId":message["threadId"]}),
    )
    .unwrap();
    let filed = thread
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["internetId"] == message["internetId"])
        .expect("the original POP3 message must remain available locally");
    assert_eq!(filed["folder"], "archive");
    assert_eq!(server_message(login)["folder"], "inbox");
}

const EXIT_AFTER_SMTP: &str = "SPOKE_TEST_EXIT_AFTER_SMTP";

// Exercise the real TLS session, then exit before the outbox can record
// success. Dropping the Engine would let cleanup run in the sending process.
struct ExitAfterAcceptance(Server);

impl MailProtocol for ExitAfterAcceptance {
    fn settings(&self) -> &MailServerSettings {
        self.0.settings()
    }

    fn probe(&self) -> spoke_sync::Result<()> {
        self.0.probe()
    }

    fn receive(
        &self,
        id: &str,
        cursor: Option<&str>,
        limit: u16,
        skip_failing: bool,
    ) -> spoke_sync::Result<(Page, Coverage)> {
        self.0.receive(id, cursor, limit, skip_failing)
    }

    fn change(&self, id: &str, op: &Mutation) -> spoke_sync::Result<Option<String>> {
        self.0.change(id, op)
    }

    fn submit(
        &self,
        account: &Account,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &spoke_sync::DeliveryOptions,
    ) -> spoke_sync::Result<()> {
        self.0
            .submit(account, draft, parent, internet_id, options)?;
        std::process::exit(73)
    }
}

fn restart_after_acceptance(login: &Login<'_>, cache: &std::path::Path, id: &str, to: &str) {
    let open = || Engine::open_connected(cache, &[52; 32]).unwrap();
    let mut expected = {
        let app = open();
        let mut state = app.lock().unwrap();
        let m = state.store.mailbox_mut(id).unwrap();
        let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
        draft.to = to.into();
        draft.subject = "Final print approval".into();
        draft.body = "Ready to print.".into();
        draft.revision = 1;
        m.save(&draft, now() - 50).unwrap();
        m.queue(&draft, now() - 30).unwrap()
    };
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--ignored",
        ])
        .env(EXIT_AFTER_SMTP, cache)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));

    expected.state = "uncertain".into();
    for mode in [SyncMode::Background, SyncMode::Foreground] {
        let app = open();
        let outbox = || dispatch(&app, json!({"op":"outbox"})).unwrap();
        assert!(outbox() == json!([expected]));
        login.sync(&app, id, mode);
        assert!(outbox() == json!([expected]));
    }
}

#[test]
#[ignore = "run python3 scripts/mail-server/test.py with the protocol check"]
fn reply_through_outbox_after_restart() {
    let dir = PathBuf::from(std::env::var_os("SPOKE_MAIL_TEST_DIR").unwrap());
    let users = Zeroizing::new(fs::read_to_string(dir.join("users")).unwrap());
    let fields = users.lines().collect::<Vec<_>>();
    let &[
        sender,
        sender_key,
        recipient,
        recipient_key,
        cc,
        _,
        blind,
        blind_key,
        forward,
        forward_key,
    ] = fields.as_slice()
    else {
        panic!("missing test mailboxes");
    };
    let ports = fs::read_to_string(dir.join("ports")).unwrap();
    let ports: Vec<u16> = ports.lines().map(|s| s.parse().unwrap()).collect();
    let &[smtp, imap, pop] = ports.as_slice() else {
        panic!("invalid test ports")
    };
    let certificate = &fs::read(dir.join("server.der")).unwrap();
    let responder = Login {
        email: recipient,
        password: recipient_key,
        incoming: imap,
        smtp,
        provider: Provider::Imap,
        certificate,
    };
    if let Some(cache) = std::env::var_os(EXIT_AFTER_SMTP) {
        let app = Engine::open_connected(&PathBuf::from(cache), &[52; 32]).unwrap();
        let pending = dispatch(&app, json!({"op":"outbox"})).unwrap();
        let id = pending[0]["accountId"].as_str().unwrap();
        app.refresh_servers(
            id,
            SyncMode::Background,
            &Arc::default(),
            |settings, deadline| {
                assert!(settings.email == responder.email);
                responder
                    .server(settings, deadline)
                    .map(ExitAfterAcceptance)
            },
        )
        .unwrap();
        panic!("SMTP did not accept the queued message");
    }
    let cache = tempfile::tempdir().unwrap();
    let open = || Engine::open_connected(cache.path(), &[52; 32]).unwrap();
    let app = open();
    let id = responder.connect(&app);
    responder.sync(&app, &id, SyncMode::Foreground);
    let original = only_message(&app, &id);
    assert!(original["cc"] == json!([cc]));
    assert_eq!(original["canReplyAll"], true);
    assert_eq!(original["bcc"], json!([]));
    let hidden = server_message(&Login {
        email: blind,
        password: blind_key,
        ..responder
    });
    assert!(hidden["to"] == json!([recipient]));
    assert!(hidden["cc"] == json!([cc]));
    assert_eq!(hidden["bcc"], json!([]));
    assert_eq!(hidden["internetId"], original["internetId"]);
    let mut draft = dispatch(
        &app,
        json!({
            "op":"compose","accountId":id,"threadId":original["threadId"],"mode":"replyAll"
        }),
    )
    .unwrap();
    assert!(draft["to"] == sender);
    assert!(draft["cc"] == cc);
    assert_eq!(draft["bcc"], "");
    draft["body"] = json!("This reply will be cancelled.");
    draft["revision"] = json!(1);
    let queue =
        |d: &Value, from: &str| dispatch(&app, json!({"op":"queue","draft":d,"sender":from}));
    assert_eq!(queue(&draft, sender), Err(Error::WrongAccount));
    let first = queue(&draft, recipient).unwrap();
    let cancel = json!({
        "op":"cancelSend","accountId":id,"draftId":draft["id"],"ticket":first["ticket"]
    });
    let mut restored = dispatch(&app, cancel.clone()).unwrap();
    assert_eq!(restored["body"], draft["body"]);
    assert!(restored["cc"] == cc);
    assert_eq!(restored["bcc"], "");
    let text = "Please print 200 copies.\n.Confirmed";
    restored["body"] = json!(text);
    restored["remindAt"] = json!(now() + 86_400);
    restored["revision"] = json!(restored["revision"].as_i64().unwrap() + 1);
    let second = queue(&restored, recipient).unwrap();
    assert_ne!(first["ticket"], second["ticket"]);
    assert!(dispatch(&app, cancel).is_err());
    assert_eq!(second["state"], "queued");
    let replacement = reschedule_reply(&app, &restored, &second);
    drop(app);
    // Let the real undo window elapse with no app or delivery worker running.
    wait_for_delivery(&replacement);
    // Checking an alert must leave even an overdue message alone. The
    // delivery wake submits it once, before the user returns to the app.
    {
        let app = open();
        responder.sync(&app, &id, SyncMode::ReceiveOnly);
        let pending = dispatch(&app, json!({"op":"outbox"})).unwrap();
        assert_eq!(pending, json!([replacement]));
        assert_eq!(pending[0]["state"], "queued");
    }
    for mode in [SyncMode::Background, SyncMode::Foreground] {
        let app = open();
        responder.sync(&app, &id, mode);
        assert_eq!(dispatch(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    }
    let reminders =
        json!({"op":"followUp","action":"list","accountId":id,"threadId":original["threadId"]});
    let scheduled = dispatch(&open(), reminders.clone()).unwrap();
    assert_eq!(scheduled.as_array().unwrap().len(), 1);
    assert_eq!(scheduled[0]["recipient"], sender);
    assert_eq!(scheduled[0]["due"], restored["remindAt"]);
    // Mark the IMAP conversation Done before the answer arrives. Its follow-up
    // must survive the move and a restart, then clear on the incoming reply.
    let app = open();
    let conversation = json!({"accountId":id,"threadId":original["threadId"]});
    let done = dispatch(
        &app,
        json!({"op":"mutate","keys":[conversation],"action":{"kind":"archive"}}),
    )
    .unwrap();
    assert_eq!(done["changed"], 1);
    responder.sync(&app, &id, SyncMode::Foreground);
    let inbox = json!({"op":"list","accountId":id});
    assert_eq!(dispatch(&app, inbox.clone()).unwrap()["rows"], json!([]));
    drop(app);

    let mut internet_id = None;
    let mut pop_reader = None;
    for (provider, incoming) in [(Provider::Imap, imap), (Provider::Pop3, pop)] {
        let login = Login {
            email: sender,
            password: sender_key,
            incoming,
            smtp,
            provider,
            certificate,
        };
        let cache = tempfile::tempdir().unwrap();
        let app = Engine::open_connected(cache.path(), &[53; 32]).unwrap();
        let id = login.connect(&app);
        login.reconnect(&app, &id);
        login.sync(&app, &id, SyncMode::Foreground);
        login.sync(&app, &id, SyncMode::Foreground);
        let message = only_message(&app, &id);
        assert!(message["from"] == recipient);
        assert!(message["to"] == json!([sender]));
        assert!(message["cc"] == json!([cc]));
        assert_eq!(message["bcc"], json!([]));
        assert_eq!(message["subject"], restored["subject"]);
        assert_body(&message, text, true);
        let received = message["internetId"].as_str().unwrap();
        assert!(!received.is_empty());
        assert_eq!(
            internet_id.get_or_insert_with(|| received.to_owned()),
            received
        );
        triage(&login, cache.path(), app, &id, &message);
        if provider == Provider::Pop3 {
            send_and_done(&login, cache.path(), &id, &message);
            pop_reader = Some((login, cache, id, message["threadId"].clone()));
        }
    }

    let app = open();
    assert_eq!(dispatch(&app, reminders.clone()).unwrap(), scheduled);
    responder.sync(&app, &id, SyncMode::ReceiveOnly);
    assert_eq!(dispatch(&app, reminders).unwrap(), json!([]));
    responder.sync(&app, &id, SyncMode::Foreground);
    let rows = dispatch(&app, inbox).unwrap();
    assert_eq!(rows["rows"].as_array().unwrap().len(), 1);
    assert_eq!(rows["rows"][0]["threadId"], original["threadId"]);
    assert_eq!(rows["rows"][0]["unread"], true);
    let thread = dispatch(
        &app,
        json!({"op":"thread","accountId":id,"threadId":original["threadId"]}),
    )
    .unwrap();
    let messages = thread.as_array().unwrap();
    assert_eq!(messages.len(), 3);
    let first = messages
        .iter()
        .find(|m| m["internetId"] == original["internetId"])
        .unwrap();
    assert_eq!(first["folder"], "archive");
    let parent = internet_id.unwrap();
    let mut answers = thread
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["inReplyTo"] == parent);
    let answer = answers
        .next()
        .expect("the answer must be threaded with the original");
    assert!(
        answers.next().is_none(),
        "duplicate reply after rescheduling"
    );
    assert!(answer["from"] == sender);
    assert!(answer["to"] == json!([recipient]));
    assert_eq!(answer["cc"], json!([]));
    assert_eq!(answer["bcc"], json!([]));
    assert_body(answer, ANSWER, false);
    verify_attachment(&app, &id, answer);
    assert_eq!(answer["folder"], "inbox");
    assert_eq!(answer["unread"], true);

    let mut draft = dispatch(
        &app,
        json!({"op":"compose","accountId":id,"threadId":original["threadId"],"mode":"forward"}),
    )
    .unwrap();
    for field in ["to", "cc", "bcc"] {
        assert_eq!(draft[field], "");
    }
    assert!(draft["threadId"].is_null());
    assert_eq!(draft["attachments"].as_array().unwrap().len(), 1);
    assert!(draft["body"].as_str().unwrap().contains(ANSWER));
    draft["to"] = json!(forward);
    draft["revision"] = json!(1);
    let ticket = dispatch(&app, json!({"op":"queue","draft":draft,"sender":recipient})).unwrap();
    // Deliver a separate answer to the POP3 sender. Only the forward gets the file.
    let mut reply = dispatch(
        &app,
        json!({"op":"compose","accountId":id,"threadId":original["threadId"],"mode":"reply"}),
    )
    .unwrap();
    assert_eq!(reply["to"], sender);
    assert_eq!(reply["cc"], "");
    assert_eq!(reply["bcc"], "");
    reply["body"] = json!("The corrected proof is approved.");
    reply["revision"] = json!(1);
    let confirmed = dispatch(
        &app,
        json!({"op":"queueAndDone","draft":reply,"sender":recipient}),
    )
    .unwrap();
    drop(app);
    wait_for_delivery(&ticket);
    wait_for_delivery(&confirmed);
    // Each wake submits one due message. A restart between wakes must
    // preserve the other ticket without submitting the first one twice.
    responder.sync(&open(), &id, SyncMode::Background);
    let pending = dispatch(&open(), json!({"op":"outbox"})).unwrap();
    assert!(pending == json!([ticket]) || pending == json!([confirmed]));
    responder.sync(&open(), &id, SyncMode::Background);
    responder.sync(&open(), &id, SyncMode::Foreground);
    assert_eq!(
        dispatch(&open(), json!({"op":"list","accountId":id})).unwrap()["rows"],
        json!([])
    );
    assert_eq!(
        dispatch(&open(), json!({"op":"outbox"})).unwrap(),
        json!([])
    );

    for (provider, incoming) in [(Provider::Imap, imap), (Provider::Pop3, pop)] {
        let login = Login {
            email: forward,
            password: forward_key,
            incoming,
            provider,
            ..responder
        };
        let cache = tempfile::tempdir().unwrap();
        let receiver = Engine::open_connected(cache.path(), &[55; 32]).unwrap();
        let receiver_id = login.connect(&receiver);
        login.sync(&receiver, &receiver_id, SyncMode::Foreground);
        let delivered = only_message(&receiver, &receiver_id);
        assert!(delivered["from"] == recipient);
        assert!(delivered["to"] == json!([forward]));
        assert_eq!(delivered["cc"], json!([]));
        assert_eq!(delivered["bcc"], json!([]));
        assert_eq!(delivered["subject"], draft["subject"]);
        assert!(delivered["body"].as_str().unwrap().contains(ANSWER));
        assert_ne!(delivered["internetId"], answer["internetId"]);
        verify_attachment(&receiver, &receiver_id, &delivered);
    }

    restart_after_acceptance(&responder, cache.path(), &id, forward);

    // The POP3 server still has the first message. Reopening the inbox must
    // add only the new reply and keep the older local filing decision.
    let (login, cache, id, old_thread) = pop_reader.unwrap();
    let open_pop = || Engine::open_connected(cache.path(), &[53; 32]).unwrap();
    login.sync(&open_pop(), &id, SyncMode::ReceiveOnly);
    let app = open_pop();
    login.sync(&app, &id, SyncMode::Foreground);
    let page = dispatch(&app, json!({"op":"list","accountId":id})).unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(page["rows"][0]["threadId"], old_thread);
    assert_eq!(page["rows"][0]["unread"], true);
    let thread = dispatch(
        &app,
        json!({"op":"thread","accountId":id,"threadId":old_thread}),
    )
    .unwrap();
    let messages = thread.as_array().unwrap();
    assert_eq!(messages.len(), 3);
    let first = messages.iter().find(|m| m["internetId"] == parent).unwrap();
    assert_eq!(first["folder"], "archive");
    let arrived = messages
        .iter()
        .find(|m| m["inReplyTo"] == answer["internetId"])
        .unwrap();
    assert_eq!(arrived["folder"], "inbox");
    assert_eq!(arrived["unread"], true);
    assert_eq!(arrived["to"], json!([sender]));
    assert_eq!(arrived["cc"], json!([]));
    assert_eq!(arrived["attachments"], json!([]));
    assert!(arrived.get("attachmentInfo").is_none());
    assert_body(arrived, reply["body"].as_str().unwrap(), true);
}

fn verify_attachment(app: &Engine, id: &str, answer: &Value) {
    assert_eq!(answer["attachmentInfo"].as_array().unwrap().len(), 1);
    let file = dispatch(
        app,
        json!({
            "op":"attachment","accountId":id,"messageId":answer["id"],"index":0,
            "fileVersion":answer["attachmentInfo"][0]["version"]
        }),
    )
    .unwrap();
    assert_eq!(file["name"], "proof.bin");
    assert_eq!(file["data"], FILE_DATA);
}
