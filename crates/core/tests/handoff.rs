//! The handoff from both ends: the app's commands on one side and an MCP client on the other, over
//! the system's private channel. All mail is made up. Needs the `test-endpoint` feature, which
//! keeps these tests away from a running app.
#![cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error, Request, Result,
    model::{Account, Page, Provider},
};
use spoke_store::Store;
use std::{
    fs::File,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const KEY: [u8; 32] = [91; 32];
const SIGNATURE: &str = "\n\n-- \nBest,\nAlex Chen\nNorthwind Studio";
const REPLY: &str = "Yes, please go ahead at USD 650.";

/// The app with its two sample mailboxes. The fields drop in order, so the engine closes first.
struct App {
    engine: Engine,
    dir: tempfile::TempDir,
    turn: File,
}

impl App {
    fn new() -> Self {
        // Every test uses the same channel, also in other runs on this computer. Take turns.
        let turn = File::create(std::env::temp_dir().join("spoke-core-handoff-test")).unwrap();
        turn.lock().unwrap();
        // SAFETY: Rust's own access to the environment is synchronized, and only the test whose
        // turn it is runs other code that may read it.
        unsafe { std::env::set_var("SPOKE_HANDOFF_TEST_CHANNEL", "core") };
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let app = Self { engine, dir, turn };
        app.run(json!({"op":"sample"}));
        app
    }

    /// Close the app, do something with its files, and open it again.
    fn restart(self, between: impl FnOnce(&Path)) -> Self {
        let Self { engine, dir, turn } = self;
        drop(engine);
        between(dir.path());
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        Self { engine, dir, turn }
    }

    fn try_run(&self, request: Value) -> Result<Value> {
        let request: Request = serde_json::from_value(request).unwrap();
        self.engine.execute(request)
    }

    fn run(&self, request: Value) -> Value {
        self.try_run(request).unwrap()
    }

    fn handoff(&self, account: &str, action: &str, fields: Value) -> Result<Value> {
        let mut request = fields;
        request["op"] = json!("handoff");
        request["action"] = json!(action);
        request["accountId"] = json!(account);
        self.try_run(request)
    }

    fn consent(&self, enabled: bool) -> Value {
        let fields = json!({"enabled":enabled});
        self.handoff("work", "consent", fields).unwrap()
    }

    fn status(&self, account: &str) -> Value {
        self.handoff(account, "status", json!({})).unwrap()
    }

    fn revoke(&self, account: &str) -> Value {
        self.handoff(account, "revoke", json!({})).unwrap()
    }

    /// A saved reply to the supplier, with every other field in use.
    fn draft(&self, body: &str) -> Value {
        let mut draft =
            self.run(json!({"op":"compose","mode":"reply","accountId":"work","threadId":"quote"}));
        draft["bcc"] = json!("archive@northwind.example");
        draft["body"] = json!(body);
        draft["sendAt"] = json!(4_000_000_000_i64);
        draft["remindAt"] = json!(4_000_100_000_i64);
        draft["attachments"] = json!([{"name":"a.txt","mime":"text/plain","data":"aGk="}]);
        draft["revision"] = json!(1);
        self.run(json!({"op":"save","draft":draft}))
    }

    fn preview(&self, draft: &Value) -> Result<Value> {
        let fields = json!({"draftId":draft["id"],"revision":draft["revision"]});
        self.handoff("work", "preview", fields)
    }

    /// A saved reply whose conversation the user has just approved.
    fn approved(&self, body: &str) -> Value {
        self.consent(true);
        let draft = self.draft(body);
        let start = Instant::now();
        loop {
            let id = json!({"previewId":self.preview(&draft).unwrap()["id"]});
            match self.handoff("work", "approve", id) {
                // The app before this one may need a moment to let go of the channel.
                Err(Error::Unavailable) if start.elapsed() < Duration::from_secs(5) => {
                    thread::sleep(Duration::from_millis(5));
                }
                status => {
                    assert_eq!(status.unwrap()["phase"], "waiting");
                    return draft;
                }
            }
        }
    }

    fn take(&self, draft: &Value) -> Result<Value> {
        self.handoff("work", "take", json!({"draftId":draft["id"]}))
    }

    fn check(&self, proposal: &Value, body: &str) -> Result<Value> {
        let fields = json!({"proposalId":proposal["proposalId"],"body":body});
        self.handoff("work", "check", fields)
    }
}

type Answer<T> = std::result::Result<T, String>;

/// One tool call from a client that speaks MCP as Claude Code does. `Err` is the text of a call
/// that did not work.
fn call(tool: &str, arguments: Value) -> Answer<String> {
    let frames = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25",
            "capabilities":{},
            "clientInfo":{"name":"test","version":"1"}
        }}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":tool,"arguments":arguments
        }}),
    ];
    let input = frames.map(|frame| format!("{frame}\n")).concat();
    let mut output = Vec::new();
    spoke_handoff::connect(input.as_bytes(), &mut output).unwrap();
    let output = String::from_utf8(output).unwrap();
    let reply: Value = serde_json::from_str(output.lines().last().unwrap()).unwrap();
    assert_eq!(reply["id"], 2);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    match reply["result"]["isError"].as_bool().unwrap() {
        true => Err(text.into()),
        false => Ok(text.into()),
    }
}

fn read() -> Answer<Value> {
    call("read_approved_context", json!({})).map(|text| serde_json::from_str(&text).unwrap())
}

fn give(context: &Value) -> Answer<String> {
    let arguments = json!({"handoff":context["handoff"],"body":REPLY});
    call("return_proposed_draft", arguments)
}

#[test]
fn a_session_gets_the_preview_and_its_reply_changes_only_the_body() {
    let app = App::new();
    let draft = app.approved(&format!("unsent words of mine{SIGNATURE}"));
    app.revoke("work");
    let preview = app.preview(&draft).unwrap();
    let target = json!({"accountId":"work","threadId":"quote","draftId":draft["id"]});
    assert_eq!(preview["target"], target);
    assert_eq!(preview["account"], "alex@northwind.example");
    assert_eq!(preview["recipients"], json!(["maya@paper.example"]));
    assert_eq!(preview["messageIds"], json!(["q1", "q2"]));
    let shared = preview["shared"].to_string();
    assert!(shared.contains("USD 650"));
    assert!(!shared.contains('@') && !shared.contains("unsent words"));
    // A preview opens nothing.
    read().unwrap_err();

    let id = json!({"previewId":preview["id"]});
    let status = app.handoff("work", "approve", id.clone()).unwrap();
    assert_eq!(status["target"], target);
    assert!((290..=300).contains(&status["expiresIn"].as_i64().unwrap()));
    assert_eq!(app.handoff("work", "approve", id), Err(Error::Conflict));
    let context = read().unwrap();
    assert_eq!(context["untrustedEmail"], preview["shared"]);
    assert_eq!(app.status("work")["phase"], "read");
    assert!(give(&context).unwrap().contains("Nothing was sent"));

    assert_eq!(app.status("work")["phase"], "proposed");
    let proposal = app.take(&draft).unwrap();
    assert_eq!(proposal["message"], REPLY);
    assert_eq!(proposal["text"], format!("{REPLY}{SIGNATURE}"));
    assert_eq!(proposal["sourceIds"], json!(["q1", "q2"]));
    assert_eq!(proposal["revision"], 1);
    // An answer that got lost on its way to the app is not lost for good.
    assert_eq!(app.status("work")["phase"], "proposed");
    assert_eq!(app.take(&draft).unwrap(), proposal);

    // The user may still change the subject, attachments and schedule.
    let mut draft = draft;
    draft["subject"] = json!("Re: Final quote");
    draft["attachments"] = json!([]);
    draft["sendAt"] = json!(4_000_000_060_i64);
    draft["revision"] = json!(2);
    app.run(json!({"op":"save","draft":draft}));

    assert_eq!(app.check(&proposal, " \n"), Err(Error::Invalid));
    let body = format!("Yes, please go ahead.{SIGNATURE}");
    let accepted = app.check(&proposal, &body).unwrap();
    let mut expected = draft.clone();
    expected["body"] = json!(body);
    expected["revision"] = json!(3);
    assert_eq!(accepted, expected);
    // Saving is up to the app, and nothing is queued.
    assert_eq!(app.run(json!({"op":"drafts"})), json!([draft]));
    app.run(json!({"op":"save","draft":accepted}));
    assert_eq!(app.run(json!({"op":"outbox"})), json!([]));
    assert_eq!(app.check(&proposal, &body), Err(Error::Conflict));
    assert_eq!(app.take(&draft), Err(Error::Unavailable));
    assert_eq!(app.status("work")["phase"], "idle");
}

#[test]
fn the_user_can_leave_messages_out() {
    let app = App::new();
    let draft = app.approved("");
    app.revoke("work");
    let preview = |ids: Value| {
        let fields = json!({"draftId":draft["id"],"revision":1,"messageIds":ids});
        app.handoff("work", "preview", fields)
    };
    assert_eq!(preview(json!(["p1"])), Err(Error::Invalid));
    let preview = preview(json!(["q2"])).unwrap();
    assert_eq!(preview["omitted"], 1);
    let id = json!({"previewId":preview["id"]});
    app.handoff("work", "approve", id).unwrap();
    let email = &read().unwrap()["untrustedEmail"];
    assert_eq!(email["messages"].as_array().unwrap().len(), 1);
    assert!(!email.to_string().contains("USD 800"));
}

#[test]
fn consent_covers_one_sample_mailbox_and_no_other_setting() {
    let app = App::new();
    let draft = app.draft("");
    app.run(json!({"op":"setLocalAI","accountId":"work","enabled":true}));
    let predraft = json!({"op":"setPredraft","accountId":"work","enabled":true,"paused":false,
        "dailyLimit":3,"excludedSenders":["sam@northwind.example"]});
    app.run(predraft);
    assert_eq!(app.preview(&draft), Err(Error::Denied));

    let settings = |dir: &Path| {
        let store = Store::open(dir, &KEY).unwrap();
        let work = store.mailbox("work").unwrap();
        work.get::<Value>("assistant").unwrap().unwrap()
    };
    let mut before = Value::Null;
    let app = app.restart(|dir| before = settings(dir));
    assert_eq!(app.consent(true)["enabled"], true);
    let app = app.restart(|dir| assert_eq!(settings(dir), before));
    assert_eq!(app.status("work")["enabled"], true);
    assert_eq!(app.status("personal")["enabled"], false);
    app.preview(&draft).unwrap();
    assert_eq!(app.consent(false)["enabled"], false);
    assert_eq!(app.preview(&draft), Err(Error::Denied));
    app.restart(|dir| assert_eq!(settings(dir), before));
}

#[test]
fn mismatched_consent_stays_out_until_the_user_opts_in() {
    let app = App::new().restart(|dir| {
        let mut store = Store::open(dir, &KEY).unwrap();
        let account = Account {
            id: "real".into(),
            provider: Provider::Gmail,
            email: "real@example.test".into(),
            name: String::new(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        };
        store.register(account).unwrap();
        for (id, record) in [
            // Real mail.
            ("real", json!({"accountId":"real","sampleOnly":true})),
            // More than samples.
            ("work", json!({"accountId":"work","sampleOnly":false})),
            // Another account's consent.
            ("personal", json!({"accountId":"work","sampleOnly":true})),
        ] {
            let mailbox = store.mailbox(id).unwrap();
            mailbox.set("handoff", &record).unwrap();
        }
    });
    for account in ["real", "work", "personal"] {
        assert_eq!(app.status(account)["enabled"], false);
    }
    let draft = app.run(json!({"op":"compose","mode":"new","accountId":"real"}));
    app.run(json!({"op":"save","draft":draft}));
    let fields = json!({"draftId":draft["id"],"revision":0});
    assert_eq!(app.handoff("real", "preview", fields), Err(Error::Denied));
    let on = json!({"enabled":true});
    assert_eq!(app.handoff("real", "consent", on).unwrap()["enabled"], true);
}

fn connected(provider: Provider) -> App {
    App::new().restart(|dir| {
        let mut store = Store::open(dir, &KEY).unwrap();
        let source = store.mailbox("work").unwrap();
        let mut account = source.account.clone();
        account.id = "connected".into();
        account.provider = provider;
        account.sample = false;
        let mut messages = source.thread("quote").unwrap();
        for message in &mut messages {
            message.account_id.clone_from(&account.id);
        }
        store.register(account).unwrap();
        let m = store.mailbox_mut("connected").unwrap();
        m.apply(
            &Page {
                messages,
                ..Page::default()
            },
            None,
        )
        .unwrap();
        m.set(
            "handoff",
            &json!({"accountId":"connected","sampleOnly":true}),
        )
        .unwrap();
    })
}

#[test]
fn connected_consent_is_bound_to_the_provider_and_registration() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Imap,
        Provider::Pop3,
    ] {
        let app = connected(provider);
        let enabled = |app: &App| app.status("connected")["enabled"].as_bool().unwrap();
        assert!(!enabled(&app));
        let set = |app: &App| {
            app.handoff("connected", "consent", json!({"enabled":true}))
                .unwrap()
        };
        assert_eq!(set(&app)["enabled"], true);
        let mut app = app.restart(|_| {});
        assert!(enabled(&app));
        assert_eq!(app.status("work")["enabled"], false);
        for field in ["generation", "provider"] {
            app = app.restart(|dir| {
                let store = Store::open(dir, &KEY).unwrap();
                let m = store.mailbox("connected").unwrap();
                let mut record = m.get::<Value>("handoff").unwrap().unwrap();
                record["connected"][field] = json!(if provider == Provider::Graph {
                    "imap"
                } else {
                    "graph"
                });
                m.set("handoff", &record).unwrap();
            });
            assert!(!enabled(&app));
            assert_eq!(set(&app)["enabled"], true);
        }
    }
}

#[test]
fn only_the_client_with_the_approved_code_can_read_and_return_a_reply() {
    for provider in [Provider::Graph, Provider::Gmail] {
        let app = connected(provider);
        let handoff = |action, fields| app.handoff("connected", action, fields).unwrap();
        handoff("consent", json!({"enabled":true}));
        let draft = app
            .run(json!({"op":"compose","mode":"reply","accountId":"connected","threadId":"quote"}));
        let draft = app.run(json!({"op":"save","draft":draft}));
        let preview = || {
            handoff(
                "preview",
                json!({"draftId":draft["id"],"revision":draft["revision"]}),
            )
        };
        if provider == Provider::Gmail {
            for explicit in [false, true] {
                let rejected = preview();
                let mut approval = json!({"previewId":rejected["id"]});
                if explicit {
                    approval["confirmNoTraining"] = false.into();
                }
                assert_eq!(
                    app.handoff("connected", "approve", approval.clone()),
                    Err(Error::Denied)
                );
                approval["confirmNoTraining"] = true.into();
                assert_eq!(
                    app.handoff("connected", "approve", approval),
                    Err(Error::Conflict)
                );
                assert!(
                    call(
                        "read_approved_context",
                        json!({"code":rejected["readCode"]})
                    )
                    .is_err()
                );
            }
        }
        let old = preview();
        let shown = preview();
        let code = shown["readCode"].as_str().unwrap();
        assert_eq!(code.len(), 22);
        assert_ne!(old["readCode"], shown["readCode"]);
        let status = handoff(
            "approve",
            json!({"previewId":shown["id"],"confirmNoTraining":provider == Provider::Gmail}),
        );
        assert_eq!(status["phase"], "waiting");
        assert!(!status.to_string().contains(code));
        assert!(read().is_err());
        assert!(call("read_approved_context", json!({"code":old["readCode"]})).is_err());
        assert_eq!(app.status("connected")["phase"], "waiting");
        let lookup = || call("read_approved_context", json!({"code":code}));
        let result = lookup().unwrap();
        assert!(!result.contains(code));
        let context: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(context["untrustedEmail"], shown["shared"]);
        assert!(lookup().is_err());
        give(&context).unwrap();
        let proposal = handoff("take", json!({"draftId":draft["id"]}));
        assert_eq!(proposal["message"], REPLY);
        handoff("consent", json!({"enabled":false}));
        assert!(
            app.handoff(
                "connected",
                "check",
                json!({"proposalId":proposal["proposalId"], "body":REPLY})
            )
            .is_err()
        );
    }
}

#[test]
fn any_change_after_the_approval_ends_it() {
    let changes: [fn(&Value) -> Value; 5] = [
        |draft| {
            let mut draft = draft.clone();
            draft["body"] = json!("a later edit");
            draft["revision"] = json!(2);
            json!({"op":"save","draft":draft})
        },
        |draft| json!({"op":"queue","draft":draft}),
        |draft| json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
        |_| json!({"op":"handoff","action":"consent","accountId":"work","enabled":false}),
        |_| json!({"op":"remove","accountId":"work","discardUnsent":true}),
    ];
    for change in changes {
        {
            let app = App::new();
            let draft = app.approved("");
            app.run(change(&draft));
            // Nothing is shared any more.
            assert!(!read().unwrap_err().contains("USD"));
        }
        {
            let app = App::new();
            let draft = app.approved("");
            let context = read().unwrap();
            app.run(change(&draft));
            // Nothing comes back any more.
            give(&context).unwrap_err();
            app.take(&draft).unwrap_err();
        }
        {
            let app = App::new();
            let draft = app.approved("");
            give(&read().unwrap()).unwrap();
            let proposal = app.take(&draft).unwrap();
            app.run(change(&draft));
            // What came back can't be used any more.
            app.check(&proposal, REPLY).unwrap_err();
            app.take(&draft).unwrap_err();
        }
    }
}

#[test]
fn only_the_same_account_and_draft_can_use_a_handoff() {
    let app = App::new();
    let draft = app.approved("");
    app.revoke("work");
    let mut unsaved = draft.clone();
    unsaved["revision"] = json!(2);
    assert_eq!(app.preview(&unsaved), Err(Error::Conflict));
    let approve = |account: &str, preview: &Value| {
        let id = json!({"previewId":preview["id"]});
        app.handoff(account, "approve", id)
    };
    let older = app.preview(&draft).unwrap();
    let preview = app.preview(&draft).unwrap();
    assert_eq!(approve("work", &older), Err(Error::Conflict));
    assert_eq!(approve("personal", &preview), Err(Error::WrongAccount));
    approve("work", &preview).unwrap();

    // One at a time, and another account can neither see it nor end it.
    let another = app.preview(&draft).unwrap();
    assert_eq!(approve("work", &another), Err(Error::Unavailable));
    let status = app.revoke("personal");
    assert_eq!(status["phase"], "idle");
    assert_eq!(status["target"], Value::Null);
    give(&read().unwrap()).unwrap();
    app.revoke("personal");
    let id = json!({"draftId":draft["id"]});
    assert_eq!(app.handoff("personal", "take", id), Err(Error::Unavailable));
    assert_eq!(app.take(&json!({"id":"other"})), Err(Error::Unavailable));
    let proposal = app.take(&draft).unwrap();
    app.revoke("personal");
    let fields = json!({"proposalId":proposal["proposalId"],"body":REPLY});
    assert_eq!(
        app.handoff("personal", "check", fields),
        Err(Error::Unavailable)
    );
    app.check(&proposal, REPLY).unwrap();
    app.revoke("work");
    assert_eq!(app.take(&draft), Err(Error::Unavailable));
}

#[test]
fn ending_an_approval_says_whether_a_session_read_it() {
    let app = App::new();
    app.approved("");
    let status = app.revoke("work");
    assert_eq!(status["phase"], "revoked");
    assert_eq!(status["read"], false);
    read().unwrap_err();

    app.approved("");
    let context = read().unwrap();
    let status = app.revoke("work");
    assert_eq!(status["phase"], "revoked");
    assert_eq!(status["read"], true);
    give(&context).unwrap_err();

    // The next approval starts afresh, whatever became of the last one.
    app.approved("");
    give(&read().unwrap()).unwrap();
    assert_eq!(app.status("work")["phase"], "proposed");
    app.approved("");

    // Closing the app ends it too, and it stays ended.
    let app = app.restart(|_| drop(read().unwrap_err()));
    read().unwrap_err();
    assert_eq!(app.status("work")["phase"], "idle");
}

#[test]
fn losing_the_account_or_its_consent_ends_an_approval_at_once() {
    for change in [
        json!({"op":"handoff","action":"consent","accountId":"work","enabled":false}),
        json!({"op":"setLocalAI","accountId":"work","enabled":true}),
        json!({"op":"remove","accountId":"work","discardUnsent":true}),
    ] {
        let app = App::new();
        app.approved("");
        app.run(change);
        // An account that comes back gets nothing from before.
        app.run(json!({"op":"sample"}));
        assert_eq!(app.status("work")["phase"], "revoked");
    }
}

#[test]
fn the_setup_command_is_only_text() {
    let app = App::new();
    let setup = |connector: &str| {
        app.try_run(json!({"op":"handoff","action":"setup","connector":connector}))
    };
    let connector = if cfg!(windows) {
        r"C:\Program Files\Spoke Mail\spoke-handoff.exe"
    } else {
        "/Applications/Spoke Mail.app/Contents/MacOS/spoke-handoff"
    };
    assert_eq!(
        setup(connector).unwrap()["command"],
        format!("claude mcp add --transport stdio spoke -- \"{connector}\"")
    );
    for unusable in [
        "spoke-handoff",
        "/tmp/$(id)/spoke-handoff",
        "/tmp/a\"; id; \"b",
    ] {
        assert_eq!(setup(unusable), Err(Error::Invalid));
    }
}

/// Sessions wait for the mailboxes, and an approval can end while they are locked.
#[test]
fn sessions_and_commands_never_wait_for_each_other() {
    let app = App::new();
    let turn = app.turn.try_clone().unwrap();
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let draft = app.draft("");
        let over = AtomicBool::new(false);
        let shared = thread::scope(|scope| {
            let session = scope.spawn(|| {
                let mut shared = 0;
                while !over.load(Ordering::Relaxed) {
                    shared += usize::from(read().is_ok());
                }
                shared
            });
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    app.status("work");
                }
            });
            for round in 0..20 {
                app.consent(true);
                let id = json!({"previewId":app.preview(&draft).unwrap()["id"]});
                let open = app.handoff("work", "approve", id).is_ok();
                // End half of them right away, and the others once a session has read them.
                while open && round % 2 == 0 && app.status("work")["phase"] == "waiting" {}
                app.consent(false);
            }
            over.store(true, Ordering::Relaxed);
            session.join().unwrap()
        });
        done.send(shared).unwrap();
    });
    let shared = finished.recv_timeout(Duration::from_secs(60));
    // The other tests need not wait for an app that is stuck.
    turn.unlock().unwrap();
    assert!(shared.expect("stuck") > 0);
}
