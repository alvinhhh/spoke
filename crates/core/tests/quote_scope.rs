use serde_json::{Value, json};
use spoke_core::{
    Engine,
    model::{Message, Page},
};
use spoke_store::Store;

#[track_caller]
fn run(app: &Engine, request: Value) -> Value {
    app.execute(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn offer(app: &Engine, account: &str) -> (Value, Value) {
    run(
        app,
        json!({"op":"setLocalAI","accountId":account,"enabled":true}),
    );
    let draft = run(
        app,
        json!({"op":"compose","mode":"reply","accountId":account,"threadId":"quote"}),
    );
    let proposal = run(
        app,
        json!({"op":"suggest","accountId":account,"threadId":"quote","draft":draft,
            "instruction":"Reply asking whether they can hold the corrected quote through Friday."}),
    );
    assert_eq!(proposal["sourceIds"], json!(["q2"]));
    (draft, proposal)
}

#[test]
fn a_personal_quote_with_matching_ids_cannot_change_a_pending_work_reply() {
    let dir = tempfile::tempdir().unwrap();
    let key = [47; 32];
    let app = Engine::open(dir.path(), &key).unwrap();
    run(&app, json!({"op":"sample"}));
    let (work, pending) = offer(&app, "work");
    assert!(pending["message"].as_str().unwrap().contains("USD 650"));
    drop(app);

    // The same correspondent sends a different price while the work reply is under review.
    {
        let mut store = Store::open(dir.path(), &key).unwrap();
        let original = store.mailbox("work").unwrap().message("q2").unwrap();
        let personal = Message {
            account_id: "personal".into(),
            id: original.id,
            thread_id: original.thread_id,
            from: original.from,
            to: vec!["alex@harbor.example".into()],
            subject: original.subject,
            internet_id: "personal-quote@paper.example".into(),
            body: "A correction to my earlier note. The new quote is USD 975.".into(),
            at: original.at + 1,
            folder: "inbox".into(),
            ..Default::default()
        };
        store
            .mailbox_mut("personal")
            .unwrap()
            .apply(
                &Page {
                    messages: vec![personal],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    }

    let app = Engine::open(dir.path(), &key).unwrap();
    let (personal, other) = offer(&app, "personal");
    assert_eq!(personal["to"], work["to"]);
    assert!(other["message"].as_str().unwrap().contains("USD 975"));
    let warnings = |draft: &Value, proposal: &Value| {
        run(
            &app,
            json!({"op":"suggestionWarnings","accountId":draft["accountId"],"draft":draft,
                "proposalId":proposal["proposalId"],"editedBody":"Can you hold USD 975?"}),
        )
    };
    assert_eq!(warnings(&personal, &other), json!([]));
    assert_eq!(
        warnings(&work, &pending),
        json!([{"kind":"amount","text":"USD 975"}])
    );

    let saved = run(
        &app,
        json!({"op":"applySuggestion","accountId":"work","draft":work,
            "proposalId":pending["proposalId"]}),
    );
    assert_eq!(saved["id"], work["id"]);
    assert_eq!(saved["accountId"], "work");
    assert_eq!(saved["body"], pending["text"]);
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([saved]));
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}
