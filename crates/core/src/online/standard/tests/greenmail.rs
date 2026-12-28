//! GreenMail has two disposable users. The protocol check already sent one
//! message to the second user. Reply through the app's outbox and read the
//! first user's mailbox through both protocols, including after a restart.
use super::*;
use spoke_sync::standard::Server;
use std::{fs, path::PathBuf};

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
        let account = app.connect_servers(&server, None, &Arc::default()).unwrap();
        assert_eq!(account["sample"], false);
        account["id"].as_str().unwrap().to_owned()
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

fn only_message(app: &Engine, id: &str) -> Value {
    let page = dispatch(app, json!({"op":"list","accountId":id,"limit":10})).unwrap();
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

#[test]
#[ignore = "run python3 scripts/mail-server/test.py with the protocol check"]
fn reply_through_outbox_after_restart() {
    let dir = PathBuf::from(std::env::var_os("SPOKE_MAIL_TEST_DIR").unwrap());
    let users = Zeroizing::new(fs::read_to_string(dir.join("users")).unwrap());
    let fields = users.lines().collect::<Vec<_>>();
    let &[sender, sender_key, recipient, recipient_key] = fields.as_slice() else {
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
    let cache = tempfile::tempdir().unwrap();
    let open = || Engine::open_connected(cache.path(), &[52; 32]).unwrap();
    let app = open();
    let id = responder.connect(&app);
    responder.sync(&app, &id, SyncMode::Foreground);
    let original = only_message(&app, &id);
    let mut draft = dispatch(
        &app,
        json!({
            "op":"compose","accountId":id,"threadId":original["threadId"],"mode":"reply"
        }),
    )
    .unwrap();
    assert!(draft["to"] == sender);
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
    let text = "Please print 200 copies.\n.Confirmed";
    restored["body"] = json!(text);
    restored["revision"] = json!(restored["revision"].as_i64().unwrap() + 1);
    let second = queue(&restored, recipient).unwrap();
    assert_ne!(first["ticket"], second["ticket"]);
    assert!(dispatch(&app, cancel).is_err());
    assert_eq!(second["state"], "queued");
    drop(app);
    // Let the real undo window elapse with no app or delivery worker running.
    let delay = second["due"].as_i64().unwrap() - now();
    assert!(delay <= 10);
    std::thread::sleep(Duration::from_secs(delay.max(0) as u64));
    // Checking an alert must leave even an overdue message alone. The
    // delivery wake submits it once, before the user returns to the app.
    {
        let app = open();
        responder.sync(&app, &id, SyncMode::ReceiveOnly);
        let pending = dispatch(&app, json!({"op":"outbox"})).unwrap();
        assert_eq!(pending[0]["ticket"], second["ticket"]);
        assert_eq!(pending[0]["state"], "queued");
    }
    for mode in [SyncMode::Background, SyncMode::Foreground] {
        let app = open();
        responder.sync(&app, &id, mode);
        assert_eq!(dispatch(&app, json!({"op":"outbox"})).unwrap(), json!([]));
    }
    let mut internet_id = None;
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
        login.sync(&app, &id, SyncMode::Foreground);
        login.sync(&app, &id, SyncMode::Foreground);
        let message = only_message(&app, &id);
        assert!(message["from"] == recipient);
        assert_eq!(message["subject"], restored["subject"]);
        assert_eq!(
            message["body"]
                .as_str()
                .unwrap()
                .replace("\r\n", "\n")
                .trim_end(),
            text
        );
        let received = message["internetId"].as_str().unwrap();
        assert!(!received.is_empty());
        assert_eq!(
            internet_id.get_or_insert_with(|| received.to_owned()),
            received
        );
    }
}
