//! The first-run workflow uses the same typed commands as native clients.
use serde_json::{Value, json};
use spoke_core::{Engine, Request};

fn run(app: &Engine, request: Value) -> Value {
    app.execute(serde_json::from_value::<Request>(request).unwrap())
        .unwrap()
}

#[test]
fn two_mailboxes_search_archive_undo_and_draft_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let key = [17; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    assert_eq!(run(&app, json!({"op":"accounts"})), json!([]));
    assert_eq!(
        run(&app, json!({"op":"sample"})).as_array().unwrap().len(),
        2
    );
    let first = run(&app, json!({"op":"list","limit":2}));
    assert_eq!(first["rows"][0]["threadId"], "quote");
    assert_eq!(first["rows"][1]["accountId"], "personal");
    assert_eq!(first["more"], true);
    let key_row = json!({"accountId":"work","threadId":"quote"});
    let thread = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    assert!(thread[1]["body"].as_str().unwrap().contains("USD 650"));
    assert_eq!(thread[1]["attachments"][0]["data"], "");
    assert_eq!(
        run(&app, json!({"op":"list","query":"filing renewal"}))["rows"][0]["threadId"],
        "renewal"
    );
    let receipt = run(
        &app,
        json!({"op":"mutate","keys":[key_row],"action":{"kind":"archive"}}),
    );
    assert_ne!(
        run(&app, json!({"op":"list"}))["rows"][0]["threadId"],
        "quote"
    );
    run(&app, json!({"op":"undo","receipt":receipt["receipt"]}));
    assert_eq!(
        run(&app, json!({"op":"list"}))["rows"],
        run(&app, json!({"op":"list","view":"inbox"}))["rows"]
    );
    assert_eq!(
        run(&app, json!({"op":"list"}))["rows"][0]["threadId"],
        "quote"
    );
    let mut draft = run(
        &app,
        json!({"op":"compose","mode":"reply","accountId":"work","threadId":"quote"}),
    );
    assert_eq!(draft["to"], "maya@paper.example");
    assert_eq!(draft["accountId"], "work");
    assert!(draft["body"].as_str().unwrap().contains("Northwind Studio"));
    draft["body"] = json!("Can you hold that price through Friday?");
    draft["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":draft}));
    drop(app);
    assert!(Engine::open(dir.path(), &[18; 32]).is_err());
    let again = Engine::open(dir.path(), &key).unwrap();
    assert_eq!(run(&again, json!({"op":"drafts"})), json!([draft]));
    assert_eq!(
        run(&again, json!({"op":"drafts","accountId":"personal"})),
        json!([])
    );
}
