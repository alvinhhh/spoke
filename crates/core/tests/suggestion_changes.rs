//! Pending replies to the same correspondent in two sample mailboxes.
use serde_json::{Value, json};
use spoke_core::{Engine, Error, model::Page};
use spoke_store::Store;
use tempfile::TempDir;

const KEY: [u8; 32] = [43; 32];

fn call(app: &Engine, request: Value) -> Result<Value, Error> {
    app.execute(serde_json::from_value(request)?)
}

#[track_caller]
fn run(app: &Engine, request: Value) -> Value {
    call(app, request).unwrap()
}

fn sample() -> (TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    run(&app, json!({"op":"sample"}));
    (dir, app)
}

fn reply(app: &Engine, account: &str, thread: &str) -> Value {
    run(
        app,
        json!({"op":"compose","mode":"reply","accountId":account,"threadId":thread}),
    )
}

#[test]
fn a_late_answer_cannot_replace_an_edit_or_follow_the_contact_to_another_account() {
    let (_dir, app) = sample();
    let work = reply(&app, "work", "quote");
    let personal = reply(&app, "personal", "weekend");
    assert_eq!(work["to"], "maya@paper.example");
    assert_eq!(work["to"], personal["to"]);

    let begin = |draft: &Value| {
        run(
            &app,
            json!({"op":"deviceModel","action":"consent",
            "accountId":draft["accountId"],"enabled":true}),
        );
        run(
            &app,
            json!({"op":"deviceModel","action":"begin","task":"write",
            "accountId":draft["accountId"],"draft":draft}),
        )
    };
    let quote = begin(&work);
    let weekend = begin(&personal);
    assert!(quote["prompt"].as_str().unwrap().contains("USD 650"));
    assert!(!weekend["prompt"].as_str().unwrap().contains("USD 650"));

    let finish = |request: &Value, draft: &Value, text: &str| {
        call(
            &app,
            json!({"op":"deviceModel","action":"finish","accountId":draft["accountId"],
            "requestId":request["requestId"],"draft":draft,"text":text}),
        )
    };
    let answer = "Can you hold the USD 650 quote?";
    assert_eq!(finish(&quote, &personal, answer), Err(Error::Unavailable));

    // Another window saves an edit. The model returns the original draft unchanged.
    let mut edited = work.clone();
    edited["body"] = json!("Please wait for the new artwork.");
    edited["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":edited}));
    assert_eq!(finish(&quote, &work, answer), Err(Error::Conflict));
    assert_eq!(finish(&quote, &work, answer), Err(Error::Unavailable));

    // The independent personal request still works, only in its own mailbox.
    let proposal = finish(&weekend, &personal, "Coffee sounds good.").unwrap();
    let check = |draft: &Value| {
        call(
            &app,
            json!({"op":"deviceModel","action":"check","accountId":draft["accountId"],
            "proposalId":proposal["proposalId"],"draft":draft}),
        )
    };
    assert_eq!(check(&edited), Err(Error::Unavailable));
    let accepted = check(&personal).unwrap();
    assert_eq!(accepted["id"], personal["id"]);
    assert_eq!(accepted["body"], proposal["text"]);
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([edited]));
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn a_pending_quote_is_rechecked_after_delivery_even_if_the_message_id_is_unchanged() {
    for new_reply in [false, true] {
        let (dir, app) = sample();
        run(
            &app,
            json!({"op":"setLocalAI","accountId":"work","enabled":true}),
        );
        let mut draft = reply(&app, "work", "quote");
        draft["revision"] = json!(1);
        draft["body"] = json!("Let me check with the studio.");
        run(&app, json!({"op":"save","draft":draft}));
        let suggest = json!({"op":"suggest","accountId":"work","threadId":"quote","draft":draft,
            "instruction":"Reply asking whether they can hold the corrected quote through Friday."});
        let proposal = run(&app, suggest.clone());
        assert_eq!(proposal["sourceIds"], json!(["q2"]));
        assert!(proposal["message"].as_str().unwrap().contains("USD 650"));
        drop(app);

        // Deliver a reply or refresh just the body, preserving even the provider revision.
        {
            let mut store = Store::open(dir.path(), &KEY).unwrap();
            let mailbox = store.mailbox_mut("work").unwrap();
            let mut quote = mailbox.message("q2").unwrap();
            if new_reply {
                quote.id = "q3".into();
                quote.internet_id = "q3@paper.example".into();
                quote.at += 1;
            }
            quote.body = quote.body.replace("USD 650", "USD 725");
            mailbox
                .apply(
                    &Page {
                        messages: vec![quote],
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
        }

        let app = Engine::open(dir.path(), &KEY).unwrap();
        for op in ["checkSuggestion", "applySuggestion"] {
            let stale = json!({"op":op,"accountId":"work","draft":draft,"proposalId":proposal["proposalId"]});
            assert_eq!(
                call(&app, stale),
                Err(Error::Conflict),
                "{op}, new reply: {new_reply}"
            );
        }
        assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
        assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
        let fresh = run(&app, suggest);
        assert!(fresh["message"].as_str().unwrap().contains("USD 725"));
    }
}
