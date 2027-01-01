//! Commands over an older profile that holds sample and real mail. Synthetic mail only.
use serde_json::{Value, json};
use spoke_core::{Engine, Error, Request, now};
use spoke_store::Store;
use std::path::Path;

const KEY: [u8; 32] = [63; 32];
const REAL: &str = "real";
const HIDDEN: [&str; 2] = ["work", "personal"];

fn call(app: &Engine, input: Value) -> Result<Value, Error> {
    let request: Request =
        serde_json::from_value(input.clone()).unwrap_or_else(|e| panic!("{e}: {input}"));
    app.execute(request)
}

fn run(app: &Engine, input: Value) -> Value {
    call(app, input.clone()).unwrap_or_else(|e| panic!("{e}: {input}"))
}

/// Sample mail with a draft and an overdue send, beside one real conversation about the same
/// quote. Returns the sample's saved draft and its queued one.
fn mixed(dir: &Path) -> (Value, Value) {
    let app = Engine::open(dir, &KEY).unwrap();
    run(&app, json!({"op":"sample"}));
    let write = |thread: &str| {
        let mut draft = run(
            &app,
            json!({"op":"compose","mode":"reply","accountId":"work","threadId":thread}),
        );
        draft["body"] = json!("The revised quote is fine.");
        draft["revision"] = json!(1);
        draft
    };
    let saved = write("visit");
    run(&app, json!({"op":"save","draft":saved}));
    let mut queued = write("quote");
    queued["sendAt"] = json!(now() + 1);
    run(&app, json!({"op":"queue","draft":queued}));
    drop(app);

    let mut store = Store::open(dir, &KEY).unwrap();
    let account = json!({"id":REAL,"provider":"gmail","email":"robin@studio.example",
        "name":"Robin","aliases":[],"signature":"","sample":false});
    store
        .register(serde_json::from_value(account).unwrap())
        .unwrap();
    let message = json!({"accountId":REAL,"id":"r1","threadId":"real-quote",
        "internetId":"r1@mail.example","from":"maya@paper.example","senderName":"Maya Patel",
        "to":["robin@studio.example"],"subject":"Revised quote","body":"Is the quote fine?",
        "at":now() - 60,"unread":true,"folder":"inbox","revision":"1"});
    let page = spoke_core::model::Page {
        messages: vec![serde_json::from_value(message).unwrap()],
        ..Default::default()
    };
    store.mailbox_mut(REAL).unwrap().apply(&page, None).unwrap();
    (saved, queued)
}

fn sample_files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let store = Store::open(dir, &KEY).unwrap();
    let paths: Vec<_> = HIDDEN
        .iter()
        .map(|id| dir.join(format!("{}.db", store.mailbox(id).unwrap().generation)))
        .collect();
    drop(store);
    paths
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect()
}

/// No value anywhere in a response may name a sample mailbox.
fn only_real(response: &Value) {
    match response {
        Value::Array(items) => items.iter().for_each(only_real),
        Value::Object(fields) => {
            for (name, value) in fields {
                assert!(!HIDDEN.contains(&name.as_str()), "{response}");
                if name == "accountId" || name == "id" {
                    assert!(!HIDDEN.iter().any(|id| value == id), "{response}");
                }
                only_real(value);
            }
        }
        _ => {}
    }
}

#[test]
fn unscoped_commands_answer_from_real_mail_only() {
    let dir = tempfile::tempdir().unwrap();
    mixed(dir.path());
    let before = sample_files(dir.path());
    // Let the sample's scheduled send fall due.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let app = Engine::open_connected(dir.path(), &KEY).unwrap();

    let accounts = run(&app, json!({"op":"accounts"}));
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    assert_eq!(accounts[0]["id"], REAL);

    assert_eq!(
        run(&app, json!({"op":"inboxCounts"})),
        run(&app, json!({"op":"inboxCounts","accountId":REAL}))
    );
    assert_eq!(run(&app, json!({"op":"inboxCounts"}))["inbox"], 1);
    for query in ["", "quote", "from:maya@paper.example"] {
        let page = run(&app, json!({"op":"list","query":query,"limit":200}));
        let rows = page["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{query}");
        assert_eq!(rows[0]["accountId"], REAL);
    }
    for view in [
        "all",
        "sent",
        "starred",
        "archive",
        "important",
        "followUps",
        "reminders",
    ] {
        only_real(&run(&app, json!({"op":"list","view":view,"limit":200})));
    }
    for op in ["drafts", "outbox"] {
        assert_eq!(run(&app, json!({"op":op})), json!([]));
    }
    assert_eq!(run(&app, json!({"op":"draftRows"}))["rows"], json!([]));
    let overview = run(&app, json!({"op":"mailboxOverview","includePreview":true}));
    assert_eq!(overview["drafts"]["rows"], json!([]));
    assert_eq!(overview["outbox"], json!([]));
    assert_eq!(
        run(&app, json!({"op":"folderBadges"})),
        json!({"drafts":0,"outbox":0,"blocked":false})
    );
    only_real(&overview);
    let alerts = run(&app, json!({"op":"reminderAlerts","action":"list"}));
    assert_eq!(alerts["mailboxes"].as_array().unwrap().len(), 1);
    only_real(&alerts);
    only_real(&run(&app, json!({"op":"openActivity"})));

    let version = run(&app, json!({"op":"changes","since":0}))["version"].clone();
    run(&app, json!({"op":"tick"}));
    let changes = run(&app, json!({"op":"changes","since":version}));
    assert_eq!(changes["keys"], json!([]));

    drop(app);
    for (path, bytes) in before {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    // The overdue sample send neither went out nor changed state.
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let outbox = run(&app, json!({"op":"outbox"}));
    assert_eq!(outbox.as_array().unwrap().len(), 1);
    assert_eq!(outbox[0]["state"], "queued");
    assert_eq!(
        run(&app, json!({"op":"accounts"}))
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn a_sample_id_reaches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (saved, queued) = mixed(dir.path());
    let app = Engine::open_connected(dir.path(), &KEY).unwrap();
    let keys = json!([{"accountId":"work","threadId":"quote"}]);
    let (saved_id, queued_id) = (&saved["id"], &queued["id"]);
    let sender = "alex@northwind.example";
    let mut requests = vec![
        json!({"op":"mutate","keys":keys,"action":{"kind":"archive"}}),
        json!({"op":"snooze","keys":keys,"until":now() + 3600}),
        json!({"op":"save","draft":saved}),
        json!({"op":"recoverDraft","draft":saved,"sender":sender}),
        json!({"op":"queue","draft":saved}),
        json!({"op":"queue","draft":saved,"sender":sender}),
        json!({"op":"queueAndDone","draft":saved,"sender":sender}),
        json!({"op":"endpoint","action":"status","accountId":"work"}),
        json!({"op":"deviceModel","action":"status","accountId":"work"}),
        json!({"op":"deviceModel","action":"consent","accountId":"work","enabled":true}),
        json!({"op":"reminderAlerts","action":"set","accountId":"work","enabled":true}),
        json!({"op":"followUp","action":"list","accountId":"work","threadId":"delivery"}),
        json!({"op":"snippets","action":"list","accountId":"work"}),
        json!({"op":"tracking","action":"status","accountId":"work"}),
        json!({"op":"sync","accountId":"work","token":"synthetic"}),
        json!({"op":"backgroundSync","accountId":"work","token":"synthetic"}),
        json!({"op":"checkReplies","accountId":"work","token":"synthetic"}),
        json!({"op":"remoteSearch","accountId":"work","token":"synthetic","query":"quote"}),
        json!({"op":"syncStandard","accountId":"work","appPassword":"synthetic"}),
        json!({"op":"editSavedSearch","accountIds":[REAL,"work"],"name":"Orders","query":"quote","remove":false}),
    ];
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    requests.push(json!({"op":"handoff","action":"consent","accountId":"work","enabled":true}));
    for (op, extra) in [
        ("list", json!({})),
        ("inboxCounts", json!({})),
        ("folderBadges", json!({})),
        ("savedSearches", json!({})),
        ("thread", json!({"threadId":"quote"})),
        ("contactContext", json!({"threadId":"quote"})),
        (
            "attachment",
            json!({"messageId":"q2","index":0,"fileVersion":"1"}),
        ),
        ("compose", json!({"mode":"new"})),
        ("beginReply", json!({"mode":"reply","threadId":"quote"})),
        ("senderOptions", json!({})),
        ("mailboxOverview", json!({})),
        ("draftRows", json!({})),
        ("threadDraftRows", json!({"threadId":"visit"})),
        ("drafts", json!({})),
        ("openDraft", json!({"draftId":saved_id})),
        ("discard", json!({"draftId":saved_id})),
        ("outbox", json!({})),
        ("cancelSend", json!({"draftId":queued_id})),
        ("deliveryIssues", json!({})),
        ("status", json!({})),
        ("retry", json!({})),
        ("reminders", json!({})),
        ("searches", json!({})),
        ("saveSearch", json!({"name":"Quotes","query":"quote"})),
        ("signature", json!({"text":"Hello"})),
        ("setLocalAI", json!({"enabled":true})),
        ("getAI", json!({})),
        ("summary", json!({"threadId":"quote"})),
        ("serverSettings", json!({})),
        ("remove", json!({"discardUnsent":true})),
    ] {
        let mut request = extra;
        request["op"] = json!(op);
        request["accountId"] = json!("work");
        requests.push(request);
    }
    // Desktops refuse this phone command before they look at the account.
    let pairing = json!({"op":"pairing","action":"permission","accountId":"work","enabled":true});
    assert!(call(&app, pairing).is_err());
    for request in requests {
        let result = call(&app, request.clone());
        assert!(
            matches!(
                result,
                Err(Error::WrongAccount | Error::Store(spoke_store::Error::WrongAccount))
            ),
            "{request}: {result:?}"
        );
    }
}

#[test]
fn samples_cannot_be_installed_beside_real_mail_or_in_an_empty_profile() {
    let old = tempfile::tempdir().unwrap();
    mixed(old.path());
    let new = tempfile::tempdir().unwrap();
    for (dir, accounts) in [(old.path(), 1), (new.path(), 0)] {
        for _ in 0..2 {
            let app = Engine::open_connected(dir, &KEY).unwrap();
            assert_eq!(
                call(&app, json!({"op":"sample"})),
                Err(Error::Store(spoke_store::Error::Unavailable))
            );
            let found = run(&app, json!({"op":"accounts"}));
            assert_eq!(found.as_array().unwrap().len(), accounts);
        }
    }
    // Nothing was registered behind the scenes either.
    assert!(Store::open(new.path(), &KEY).unwrap().accounts().is_empty());
}

#[test]
fn real_mail_keeps_its_usual_commands() {
    let dir = tempfile::tempdir().unwrap();
    mixed(dir.path());
    let app = Engine::open_connected(dir.path(), &KEY).unwrap();
    let inbox = || run(&app, json!({"op":"inboxCounts"}))["inbox"].clone();
    let archived = run(
        &app,
        json!({"op":"mutate","keys":[{"accountId":REAL,"threadId":"real-quote"}],
            "action":{"kind":"archive"}}),
    );
    assert_eq!(inbox(), 0);
    run(&app, json!({"op":"undo","receipt":archived["receipt"]}));
    assert_eq!(inbox(), 1);

    let mut draft = run(
        &app,
        json!({"op":"compose","mode":"reply","accountId":REAL,"threadId":"real-quote"}),
    );
    draft["body"] = json!("Yes, thank you.");
    draft["revision"] = json!(1);
    // A real send still needs the address the user saw.
    assert_eq!(
        call(&app, json!({"op":"queue","draft":draft})),
        Err(Error::WrongAccount)
    );
    let queued = run(
        &app,
        json!({"op":"queue","draft":draft,"sender":"robin@studio.example"}),
    );
    assert_eq!(queued["state"], "queued");
    assert_eq!(
        run(&app, json!({"op":"outbox"})).as_array().unwrap().len(),
        1
    );
}
