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

#[test]
fn sample_history_is_incremental_and_keeps_prior_actions() {
    let dir = tempfile::tempdir().unwrap();
    let secret = [9; 32];
    let app = Engine::open(dir.path(), &secret).unwrap();
    run(&app, json!({"op":"sample"}));
    let first = run(&app, json!({"op":"list"}));
    assert!(first["rows"].as_array().unwrap().len() >= 20);
    for thread in ["quote", "warehouse"] {
        run(
            &app,
            json!({"op":"mutate","keys":[{"accountId":"work","threadId":thread}],"action":{"kind":"archive"}}),
        );
    }
    drop(app);
    let app = Engine::open(dir.path(), &secret).unwrap();
    run(&app, json!({"op":"sample"}));
    let rows = run(&app, json!({"op":"list"}));
    assert_eq!(
        first["rows"].as_array().unwrap().len(),
        rows["rows"].as_array().unwrap().len() + 2
    );
    assert!(
        rows["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["threadId"] != "warehouse" && r["threadId"] != "quote")
    );
    let sent = run(
        &app,
        json!({"op":"list","view":"sent","accountId":"personal"}),
    );
    assert!(sent["rows"].as_array().unwrap().len() >= 2);
    assert!(
        sent["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["accountId"] == "personal")
    );
}

#[test]
fn only_complete_reader_messages_offer_literal_web_destinations() {
    use spoke_core::model::Page;
    let dir = tempfile::tempdir().unwrap();
    let key = [73; 32];
    let open = || Engine::open(dir.path(), &key).unwrap();
    let thread = |app: &Engine, account: &str, id: &str| {
        run(
            app,
            json!({"op":"thread","accountId":account,"threadId":id}),
        )
    };
    let app = open();
    run(&app, json!({"op":"sample"}));
    let layouts = thread(&app, "work", "layouts");
    let links = layouts[0]["webLinks"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(
        links[1]["url"],
        "https://press.example.com/layouts/wide?proof=2#captions"
    );
    let tide = thread(&app, "personal", "tide");
    assert_eq!(tide[0]["webLinks"][0]["host"], "tides.example.com");
    assert!(
        !run(&app, json!({"op":"list","query":"layouts"}))
            .to_string()
            .contains("webLinks")
    );
    assert!(
        !run(
            &app,
            json!({"op":"compose","accountId":"work","mode":"reply","threadId":"layouts"})
        )
        .to_string()
        .contains("webLinks")
    );
    drop(app);

    let raw = concat!(
        "From: Maya <maya@paper.example>\r\nTo: alex@northwind.example\r\n",
        "Message-ID: <review@paper.example>\r\nSubject: Spring proof\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<p>Proof &#128206; <a href=\"https://press.example.com/sample?a=4&amp;b=2\">Review</a></p>",
        "<img width=\"1\" height=\"1\" src=\"https://image.example.com/open?view=5\">",
        "<script> https://hidden.example.com/script </script>",
        "<p>Updated 📎 <a href=\"https://press.example.com/sample?a=4&amp;b=2\">Review again</a></p>",
        "<p>http://other.example.com/ https://me@work.example.com/</p>"
    );
    let mut mail = spoke_sync::parse_mime(raw.as_bytes()).unwrap();
    mail.id = "review".into();
    mail.thread_id = "proof".into();
    mail.revision = "1".into();
    mail.folder = "inbox".into();
    mail.account_id = "work".into();
    let replace = |message| {
        let mut store = spoke_store::Store::open(dir.path(), &key).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        m.apply(
            &Page {
                messages: vec![message],
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let stored = serde_json::to_value(m.thread("proof").unwrap()).unwrap();
        assert!(stored[0].get("webLinks").is_none());
    };
    replace(mail.clone());
    let result = thread(&open(), "work", "proof");
    assert_eq!(result[0]["remoteImages"], 1);
    let links = result[0]["webLinks"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    let expected = "https://press.example.com/sample?a=4&b=2";
    assert_eq!(links[0]["url"], expected);
    let start = links[0]["start"].as_u64().unwrap() as usize;
    let utf16: Vec<_> = result[0]["body"].as_str().unwrap().encode_utf16().collect();
    assert_eq!(
        String::from_utf16(&utf16[start..start + expected.len()]).unwrap(),
        expected
    );
    let repeats = links[0]["repeats"].as_array().unwrap();
    assert_eq!(repeats.len(), 1);
    let later = repeats[0].as_u64().unwrap() as usize;
    assert!(later > start + expected.len());
    assert_eq!(
        String::from_utf16(&utf16[later..later + expected.len()]).unwrap(),
        expected
    );
    mail.body.clear();
    mail.revision = "2".into();
    mail.labels.push("spoke:body-unavailable".into());
    replace(mail);
    let partial = thread(&open(), "work", "proof");
    assert!(partial[0].get("webLinks").is_none());
}
