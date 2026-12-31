//! Interactive replies can recover one saved draft without changing what was written.
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error,
    model::{Message, Page},
};
use spoke_store::{SendOutcome, Store};
use tempfile::TempDir;

const KEY: [u8; 32] = [61; 32];

fn sample() -> (TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    run(&app, json!({"op":"sample"}));
    (dir, app)
}

fn call(app: &Engine, request: Value) -> Result<Value, Error> {
    app.execute(serde_json::from_value(request)?)
}

fn run(app: &Engine, request: Value) -> Value {
    call(app, request).unwrap()
}

fn begin(thread: &str, mode: &str) -> Value {
    json!({"op":"beginReply","accountId":"work","threadId":thread,"mode":mode})
}

fn source(draft: &Value) -> Value {
    json!({"op":"replySource","accountId":draft["accountId"],
        "threadId":draft["threadId"],"draftId":draft["id"]})
}

#[test]
fn only_the_bound_draft_can_read_its_original() {
    let (_dir, app) = sample();
    let draft = fresh(&app, &begin("quote", "reply"));
    let original = run(&app, source(&draft));
    assert_eq!(original["newer"], 0);
    assert_eq!(original["earlier"], 1);
    let message = &original["message"];
    assert_eq!(message["accountId"], "work");
    assert_eq!(message["threadId"], "quote");
    assert!(message["body"].as_str().unwrap().contains("650"));
    assert_eq!(message["bcc"], json!([]));
    assert!(!message["attachments"].as_array().unwrap().is_empty());
    for file in message["attachments"].as_array().unwrap() {
        assert!(file["data"].as_str().unwrap_or("").is_empty());
    }

    let thread = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let part = &message["attachmentInfo"][0];
    assert_eq!(message["attachmentInfo"], thread[1]["attachmentInfo"]);
    assert!(part["bytes"].as_u64().unwrap() > 0);
    let mut read = json!({"op":"attachment","accountId":"work","messageId":message["id"],
        "index":0,"fileVersion":part["version"]});
    let file = run(&app, read.clone());
    assert_eq!(file["name"], message["attachments"][0]["name"]);
    assert!(!file["data"].as_str().unwrap().is_empty());
    read["fileVersion"] = json!("replaced");
    assert!(matches!(
        call(&app, read),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));

    let mut review = source(&draft);
    review["op"] = json!("replyConversation");
    let page = run(&app, review.clone());
    assert_eq!(page["messages"][0], *message);
    assert_eq!(page["messages"][1]["id"], "q1");
    assert_eq!(page["more"], false);
    let mut next = review.clone();
    next["messageId"] = message["id"].clone();
    assert_eq!(run(&app, next)["messages"], json!([page["messages"][1]]));

    for (field, replacement) in [
        ("threadId", "launch"),
        ("accountId", "personal"),
        ("draftId", "unrelated"),
    ] {
        for mut request in [source(&draft), review.clone()] {
            request[field] = json!(replacement);
            assert!(matches!(
                call(&app, request),
                Err(Error::Store(spoke_store::Error::Unavailable))
            ));
        }
    }
    run(&app, json!({"op":"save","draft":draft}));
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
    );
    assert!(matches!(
        call(&app, source(&draft)),
        Err(Error::Store(spoke_store::Error::Unavailable))
    ));
}

fn fresh(app: &Engine, request: &Value) -> Value {
    let result = run(app, request.clone());
    assert_eq!(result["resumed"], false);
    assert_eq!(result["recipientsChanged"], false);
    assert_eq!(result["draft"]["revision"], 0);
    result["draft"].clone()
}

fn resumes(app: &Engine, request: &Value, draft: &Value, changed: bool) {
    let mut result = run(app, request.clone());
    if request["op"] == "openThreadDraft" {
        let context = result
            .as_object_mut()
            .unwrap()
            .remove("replyContext")
            .unwrap();
        assert!(!context["sender"].as_str().unwrap().is_empty());
        assert!(context["preview"].as_str().unwrap().chars().count() <= 160);
        assert!(context["parentVerified"].is_boolean());
        if !changed {
            assert_eq!(context["parentVerified"], true);
        }
    }
    assert_eq!(
        result,
        json!({"draft":draft,"resumed":true,"recipientsChanged":changed})
    );
}

fn open_from_thread(draft: &Value) -> Value {
    json!({"op":"openThreadDraft","accountId":draft["accountId"],"threadId":draft["threadId"],
        "draftId":draft["id"],"expectedRevision":draft["revision"],"requireSingle":false})
}

fn sole_reply(draft: &Value) -> Value {
    let mut request = open_from_thread(draft);
    request["requireSingle"] = json!(true);
    request
}

#[test]
fn thread_draft_pages_are_scoped_and_reopen_the_selected_revision() {
    let (dir, app) = sample();
    let mut request =
        json!({"op":"threadDraftRows","accountId":"work","threadId":"quote","limit":1});
    let empty = json!({"rows":[],"more":false});
    assert_eq!(run(&app, request.clone()), empty);

    let mut unrelated = fresh(&app, &begin("launch", "reply"));
    unrelated["body"] = json!("Unrelated account announcement");
    run(&app, json!({"op":"save","draft":unrelated}));
    assert_eq!(run(&app, request.clone()), empty);

    let mut first = fresh(&app, &begin("quote", "reply"));
    first["body"] = json!("I can collect these Friday.");
    let mut second = fresh(&app, &begin("quote", "replyAll"));
    second["body"] = json!("Which paper is in stock?");
    second["revision"] = json!(2);
    for draft in [&first, &second] {
        run(&app, json!({"op":"save","draft":draft}));
    }
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let page = run(&app, request.clone());
    assert_eq!(page["more"], true);
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert!(page["rows"][0].get("preview").is_none());
    assert!(page["rows"][0].get("body").is_none());
    let (head, tail) = if page["rows"][0]["id"] == first["id"] {
        (&first, &second)
    } else {
        (&second, &first)
    };
    assert_eq!(page["rows"][0]["id"], head["id"]);
    request["offset"] = json!(1);
    request["includePreview"] = json!(true);
    let next = run(&app, request.clone());
    assert_eq!(next["more"], false);
    assert_eq!(next["rows"][0]["id"], tail["id"]);
    assert_eq!(next["rows"][0]["preview"], tail["body"]);
    for draft in [&first, &second] {
        resumes(&app, &open_from_thread(draft), draft, false);
        assert!(matches!(
            call(&app, sole_reply(draft)),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
    }
    request["offset"] = json!(0);
    request["accountId"] = json!("personal");
    assert_eq!(run(&app, request.clone()), empty);
    request["accountId"] = json!("work");
    for (key, invalid) in [
        ("limit", json!(0)),
        ("limit", json!(201)),
        ("offset", json!(10001)),
        ("threadId", json!("")),
        ("accountId", Value::Null),
    ] {
        let mut invalid_request = request.clone();
        invalid_request[key] = invalid;
        assert!(call(&app, invalid_request).is_err());
    }
    for (key, value) in [
        ("accountId", json!("personal")),
        ("threadId", json!("launch")),
        ("draftId", unrelated["id"].clone()),
        ("requireSingle", Value::Null),
        ("expectedRevision", Value::Null),
        ("expectedRevision", json!(-1)),
    ] {
        let mut wrong = open_from_thread(&first);
        wrong[key] = value;
        assert!(call(&app, wrong).is_err());
    }
    let old = open_from_thread(&first);
    first["revision"] = json!(1);
    first["body"] = json!("Saturday instead.");
    run(
        &app,
        json!({"op":"save","draft":first,"expectedRevision":0}),
    );
    assert!(matches!(
        call(&app, old),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    let mut discard = json!({"op":"discard","accountId":"work","draftId":first["id"]});
    for base in [None, Some(0)] {
        if let Some(base) = base {
            discard["expectedRevision"] = json!(base);
        }
        assert!(matches!(
            call(&app, discard.clone()),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
        resumes(&app, &open_from_thread(&first), &first, false);
    }
    discard["expectedRevision"] = first["revision"].clone();
    run(&app, discard);
    assert!(call(&app, open_from_thread(&first)).is_err());
    resumes(&app, &sole_reply(&second), &second, false);
    assert_eq!(run(&app, request)["more"], false);
}

#[test]
fn only_a_visible_conversation_gets_bounded_copies_and_the_editor_gets_full_details() {
    let (_dir, app) = sample();
    let mut draft = fresh(&app, &begin("launch", "replyAll"));
    let address = "a".repeat(498) + "東京@paper.example";
    draft["cc"] = json!("lena@northwind.example");
    draft["bcc"] = json!(address);
    draft["body"] = json!("Check the credits.\n\n-- \nWork signature\n> old message");
    run(&app, json!({"op":"save","draft":draft}));

    for request in [
        json!({"op":"threadDraftRows","accountId":"work","threadId":"launch"}),
        json!({"op":"draftRows","accountId":"work","includePreview":true}),
    ] {
        let result = run(&app, request);
        let row = &result["rows"][0];
        assert_eq!(row["id"], draft["id"]);
        assert!(row.get("ccPreview").is_none() && row.get("bccPreview").is_none());
        assert!(!result.to_string().contains("lena@") && !result.to_string().contains("東京"));
    }
    let result = run(
        &app,
        json!({"op":"threadDraftRows","accountId":"work",
        "threadId":"launch","includePreview":true}),
    );
    let row = &result["rows"][0];
    assert_eq!(row["ccPreview"], draft["cc"]);
    assert_eq!(row["bccPreview"], "a".repeat(498) + "東京…");
    assert_eq!(row["preview"], "Check the credits.");
    let start = run(&app, sole_reply(&draft));
    assert_eq!(start["draft"], draft);
    assert_eq!(start["recipientsChanged"], true);
    assert_eq!(
        start["replyContext"],
        json!({
            "sender":"alex@northwind.example","parentVerified":true,"preview":"Check the credits."
        })
    );
}

#[test]
fn show_cc_reads_only_the_selected_saved_revision() {
    let (_dir, app) = sample();
    let mut draft = fresh(&app, &begin("quote", "reply"));
    draft["cc"] = json!("lena@northwind.example");
    draft["bcc"] = json!("private@northwind.example");
    draft["body"] = json!("A private reply.");
    draft["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":draft}));
    let request = |account: &str, revision: i64| {
        json!({
            "op":"draftCc", "accountId":account, "draftId":draft["id"], "expectedRevision":revision
        })
    };
    assert_eq!(
        run(&app, request("work", 1)),
        json!({
            "accountId":"work", "draftId":draft["id"], "revision":1, "ccPreview":draft["cc"]
        })
    );
    assert!(call(&app, request("personal", 1)).is_err());
    assert!(call(&app, request("work", -1)).is_err());
    let mut next = draft.clone();
    next["cc"] = json!("a".repeat(498) + "東京駅@example.org");
    next["revision"] = json!(2);
    run(&app, json!({"op":"save","draft":next,"expectedRevision":1}));
    assert!(call(&app, request("work", 1)).is_err());
    assert_eq!(
        run(&app, request("work", 2))["ccPreview"],
        "a".repeat(498) + "東京…"
    );
    next["cc"] = draft["cc"].clone();
    next["revision"] = json!(3);
    run(&app, json!({"op":"save","draft":next,"expectedRevision":2}));
    run(
        &app,
        json!({"op":"queue","draft":next,"expectedRevision":3}),
    );
    assert!(call(&app, request("work", 3)).is_err());
    let mut blind = fresh(&app, &begin("launch", "reply"));
    blind["bcc"] = json!("private@northwind.example");
    blind["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":blind}));
    assert_eq!(
        call(
            &app,
            json!({"op":"draftCc", "accountId":"work",
            "draftId":blind["id"], "expectedRevision":1})
        ),
        Err(Error::Store(spoke_store::Error::Unavailable))
    );
}

#[test]
fn thread_draft_cannot_bypass_delivery_review_for_another_copy() {
    let (_dir, app) = sample();
    let mut queued = fresh(&app, &begin("quote", "replyAll"));
    let mut draft = fresh(&app, &begin("quote", "reply"));
    queued["body"] = json!("Review copy");
    draft["body"] = json!("Working copy");
    run(&app, json!({"op":"save","draft":draft}));
    run(&app, json!({"op":"queue","draft":queued}));
    let list = run(
        &app,
        json!({"op":"threadDraftRows","accountId":"work","threadId":"quote"}),
    );
    assert_eq!(list["rows"].as_array().unwrap().len(), 1);
    assert_eq!(list["rows"][0]["id"], draft["id"]);
    for copy in [&draft, &queued] {
        assert!(matches!(
            call(&app, open_from_thread(copy)),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
    }
    run(
        &app,
        json!({"op":"cancelSend","accountId":"work","draftId":queued["id"]}),
    );
    resumes(&app, &open_from_thread(&draft), &draft, false);
}

#[test]
fn saved_reply_survives_restart_and_signature_change_without_rewriting() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let first = fresh(&app, &request);
    let mut draft = fresh(&app, &request);
    assert_ne!(first["id"], draft["id"]);
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([]));
    draft["revision"] = json!(4);
    draft["subject"] = json!("Friday's print run");
    draft["body"] = json!("Please use the attached counts.\n\nAlex");
    draft["attachments"] = json!([{"name":"counts.txt","mime":"text/plain","data":"NDAwCg=="}]);
    draft["remindAt"] = json!(2_100_000_000);
    run(&app, json!({"op":"save","draft":draft}));
    run(
        &app,
        json!({"op":"signature","accountId":"work","text":"New signature"}),
    );
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    resumes(&app, &request, &draft, false);
    // Reply and Reply All have identical recipients in this thread.
    let all = fresh(&app, &begin("quote", "replyAll"));
    assert_ne!(all["id"], draft["id"]);
    assert!(all["body"].as_str().unwrap().contains("New signature"));
    run(&app, json!({"op":"save","draft":all}));
    resumes(&app, &request, &draft, false);
    resumes(&app, &begin("quote", "replyAll"), &all, false);
}

#[test]
fn edited_recipients_are_preserved_and_compared_to_a_fresh_reply_all() {
    let (_dir, app) = sample();
    let request = begin("launch", "replyAll");
    let original = run(
        &app,
        json!({"op":"compose","accountId":"work","threadId":"launch","mode":"replyAll"}),
    );
    assert_eq!(original["cc"], "lena@northwind.example");
    for (index, (field, value)) in [
        ("to", "editor@paper.example"),
        ("cc", ""),
        ("bcc", "review@paper.example"),
        ("cc", "lena@northwind.example"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut draft = original.clone();
        draft["revision"] = json!(index + 1);
        draft[field] = json!(value);
        run(&app, json!({"op":"save","draft":draft}));
        resumes(&app, &request, &draft, draft[field] != original[field]);
        resumes(
            &app,
            &sole_reply(&draft),
            &draft,
            draft[field] != original[field],
        );
        assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    }
}

#[test]
fn only_one_unqueued_copy_can_resume() {
    let (_dir, app) = sample();
    let request = begin("quote", "reply");
    let mut first = fresh(&app, &request);
    first["body"] = json!("I'll ask our printer.");
    first["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":first}));
    let mut copy = run(
        &app,
        json!({"op":"compose","accountId":"work","threadId":"quote","mode":"reply"}),
    );
    assert_ne!(copy["id"], first["id"]);
    assert_ne!(copy["body"], first["body"]);
    copy["revision"] = json!(2);
    copy["body"] = json!("Can you deliver on Friday?");
    run(&app, json!({"op":"save","draft":copy}));
    assert_eq!(run(&app, request.clone())["otherReply"], "drafts");
    let next = fresh(&app, &request);
    assert_ne!(next["id"], first["id"]);
    assert_ne!(next["id"], copy["id"]);
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":copy["id"]}),
    );
    resumes(&app, &request, &first, false);
    let queued = run(&app, json!({"op":"queue","draft":first}));
    assert_eq!(run(&app, request.clone())["otherReply"], "outbox");
    assert!(
        run(&app, begin("launch", "reply"))
            .get("otherReply")
            .is_none()
    );
    assert_ne!(fresh(&app, &request)["id"], first["id"]);
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([queued]));
    run(
        &app,
        json!({"op":"cancelSend","accountId":"work","draftId":first["id"]}),
    );
    resumes(&app, &request, &first, false);
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":first["id"]}),
    );
    assert_ne!(fresh(&app, &request)["id"], first["id"]);
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([]));
}

fn add_message(dir: &TempDir, message: Message) {
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &Page {
                messages: vec![message],
                ..Page::default()
            },
            None,
        )
        .unwrap();
}

fn displayed_quote(app: &Engine) -> (Message, Value) {
    let thread = run(
        app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let last = thread
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["folder"] != "drafts")
        .unwrap();
    let source = json!({"id":last["id"],"version":last["composeVersion"]});
    (serde_json::from_value(last.clone()).unwrap(), source)
}

fn assert_source_changed(app: &Engine, source: &Value) {
    for (op, mode) in [
        ("beginReply", "reply"),
        ("beginReply", "replyAll"),
        ("compose", "reply"),
        ("compose", "replyAll"),
        ("compose", "forward"),
    ] {
        let mut request = begin("quote", mode);
        request["op"] = json!(op);
        request["expectedSource"] = source.clone();
        let result = call(app, request);
        assert!(
            result.is_err(),
            "{op} {mode} switched to a different message"
        );
        assert_eq!(result.unwrap_err().to_string(), "replyTargetChanged");
    }
}

#[test]
fn reader_source_stays_on_screen_while_another_person_replies() {
    let (dir, app) = sample();
    let (mut next, source) = displayed_quote(&app);
    let mut draft = fresh(&app, &begin("quote", "reply"));
    draft["body"] = json!("Keep this private reply");
    run(&app, json!({"op":"save","draft":draft}));
    drop(app);

    next.id = "new-person".into();
    next.internet_id = "<new@another.example>".into();
    next.from = "other@another.example".into();
    next.reply_to.clear();
    next.body = "Another person's note".into();
    next.at += 1;
    add_message(&dir, next);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_source_changed(&app, &source);
    assert_source_changed(&app, &json!({"id":source["id"]}));
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    let (_, current) = displayed_quote(&app);
    let mut reply = begin("quote", "reply");
    reply["expectedSource"] = current;
    let new = fresh(&app, &reply);
    assert_eq!(new["to"], "other@another.example");
    assert_ne!(new["id"], draft["id"]);
}

#[test]
fn a_saved_reply_all_keeps_its_recipients_when_gmail_changes_authorship() {
    use spoke_core::model::{Account, Provider};
    let dir = tempfile::tempdir().unwrap();
    let primary = "alex@northwind.example";
    let shared = "studio@northwind.example";
    let to = "lee@paper.example";
    let peer = "maya@paper.example";
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store
        .register(Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: primary.into(),
            name: "Alex".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        })
        .unwrap();
    store
        .mailbox("work")
        .unwrap()
        .set_gmail_senders(primary, vec![shared.into()], 100)
        .unwrap();
    drop(store);
    let mut mail = Message {
        account_id: "work".into(),
        id: "paper".into(),
        thread_id: "quote".into(),
        from: shared.into(),
        to: vec![to.into()],
        cc: vec![shared.into(), peer.into()],
        reply_to: to.into(),
        subject: "Pricing".into(),
        body: "Is the quote current?".into(),
        at: 10,
        folder: "inbox".into(),
        labels: vec!["SENT".into()],
        ..Default::default()
    };
    add_message(&dir, mail.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let (_, source) = displayed_quote(&app);
    let mut request = begin("quote", "replyAll");
    request["sender"] = json!(primary);
    request["expectedSource"] = source.clone();
    let mut draft = fresh(&app, &request);
    assert_eq!(draft["cc"], peer);
    draft["body"] = json!("Please see the attached quote.");
    run(&app, json!({"op":"save","draft":draft}));
    drop(app);

    mail.labels.push("STARRED".into());
    add_message(&dir, mail.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(displayed_quote(&app).1, source);
    drop(app);

    // Automatic addressing is unchanged, but using the primary sender
    // would now put the shared address in Cc.
    mail.labels.retain(|label| label != "SENT");
    add_message(&dir, mail);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_source_changed(&app, &source);
    assert!(matches!(
        call(&app, request.clone()),
        Err(Error::ReplyTargetChanged)
    ));
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    request["expectedSource"] = displayed_quote(&app).1;
    resumes(&app, &request, &draft, true);
}

#[test]
fn reader_source_changes_with_the_address_text_or_file_but_not_with_flags() {
    let (dir, app) = sample();
    let (mut mail, initial) = displayed_quote(&app);
    assert!(initial["version"].as_str().is_some_and(|s| !s.is_empty()));
    drop(app);
    // A reader response deliberately omits file bytes. A fresh provider
    // snapshot must include them to represent a flags-only update.
    {
        let store = Store::open(dir.path(), &KEY).unwrap();
        for (index, file) in mail.attachments.iter_mut().enumerate() {
            *file = store
                .mailbox("work")
                .unwrap()
                .attachment(&mail.id, index)
                .unwrap();
        }
    }
    mail.starred = !mail.starred;
    mail.unread = !mail.unread;
    mail.revision = "read-v2".into();
    add_message(&dir, mail.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let (_, flags) = displayed_quote(&app);
    assert_eq!(flags, initial);
    let mut request = begin("quote", "reply");
    request["expectedSource"] = initial;
    fresh(&app, &request);
    drop(app);

    let mut previous = flags;
    for change in ["address", "text", "add file", "replace bytes"] {
        match change {
            "address" => mail.reply_to = "new@paper.example".into(),
            "text" => mail.body = "Different terms".into(),
            "add file" => {
                mail.attachments = vec![spoke_core::model::Attachment {
                    name: "quote.txt".into(),
                    mime: "text/plain".into(),
                    data: "QUFB".into(),
                }]
            }
            _ => mail.attachments[0].data = "QkJC".into(),
        }
        // The provider ID, timestamp, and revision are deliberately unchanged.
        add_message(&dir, mail.clone());
        let app = Engine::open(dir.path(), &KEY).unwrap();
        assert_source_changed(&app, &previous);
        // Without the revision an ID cannot distinguish a change to the
        // recipient list, quoted text or files in the same message.
        if change == "address" {
            assert_source_changed(&app, &json!({"id":previous["id"]}));
            for version in [Value::Null, json!("")] {
                assert_source_changed(&app, &json!({"id":previous["id"], "version":version}));
            }
        }
        let (_, current) = displayed_quote(&app);
        assert_eq!(current["id"], previous["id"]);
        assert_ne!(current["version"], previous["version"], "{change}");
        previous = current;
    }
}

#[test]
fn saved_reply_cannot_choose_an_alias_or_bypass_account_checks() {
    let (dir, app) = sample();
    drop(app);
    add_message(
        &dir,
        Message {
            account_id: "work".into(),
            id: "alias".into(),
            thread_id: "alias".into(),
            folder: "inbox".into(),
            from: "maya@paper.example".into(),
            to: vec![
                "studio@northwind.example".into(),
                "alex@northwind.example".into(),
            ],
            ..Message::default()
        },
    );
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let mut request = begin("alias", "reply");
    request["sender"] = json!("Studio@Northwind.example");
    let alias = fresh(&app, &request);
    run(&app, json!({"op":"save","draft":alias}));
    assert_eq!(
        call(&app, begin("alias", "reply")),
        Err(Error::ChooseSender)
    );
    request["sender"] = json!("alex@harbor.example");
    assert_eq!(call(&app, request.clone()), Err(Error::WrongAccount));
    request["sender"] = json!("alex@northwind.example");
    let primary = fresh(&app, &request);
    assert_ne!(alias["id"], primary["id"]);
    run(&app, json!({"op":"save","draft":primary}));
    request["sender"] = json!("studio@northwind.example");
    resumes(&app, &request, &alias, false);
    request["accountId"] = json!("personal");
    assert!(call(&app, request).is_err());
    for mode in ["new", "forward"] {
        assert_eq!(call(&app, begin("quote", mode)), Err(Error::Invalid));
    }
}

#[test]
fn opening_a_reply_accepts_a_move_but_reviews_a_reused_message_id() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let draft = fresh(&app, &request);
    run(&app, json!({"op":"save","draft":draft}));
    drop(app);
    {
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        let mut parent = m.message("q2").unwrap();
        assert!(!parent.internet_id.is_empty());
        parent.id = "moved".into();
        parent.folder = "archive".into();
        m.apply(
            &Page {
                messages: vec![parent],
                removed: vec!["q2".into()],
                ..Page::default()
            },
            None,
        )
        .unwrap();
    }
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, source(&draft))["message"]["id"], "moved");
    resumes(&app, &sole_reply(&draft), &draft, false);
    drop(app);
    {
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        let mut replacement = m.message("moved").unwrap();
        replacement.reply_to = "another@paper.example".into();
        replacement.revision = "other".into();
        m.apply(
            &Page {
                messages: vec![replacement],
                ..Page::default()
            },
            None,
        )
        .unwrap();
    }
    let app = Engine::open(dir.path(), &KEY).unwrap();
    resumes(&app, &sole_reply(&draft), &draft, true);
    assert_eq!(
        run(&app, sole_reply(&draft))["replyContext"]["parentVerified"],
        false
    );
}

#[test]
fn only_a_newer_non_draft_message_changes_the_reply_parent() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let draft = fresh(&app, &request);
    run(&app, json!({"op":"save","draft":draft}));
    let thread = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let parent = thread.as_array().unwrap().last().unwrap();
    drop(app);
    let mut mail = Message {
        account_id: "work".into(),
        thread_id: "quote".into(),
        id: "remote-draft".into(),
        folder: "drafts".into(),
        at: parent["at"].as_i64().unwrap() + 2,
        from: "alex@northwind.example".into(),
        to: vec!["maya@paper.example".into()],
        ..Message::default()
    };
    add_message(&dir, mail.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    resumes(&app, &request, &draft, false);
    assert_eq!(run(&app, source(&draft))["newer"], 0);
    drop(app);

    mail.id = "q3".into();
    mail.internet_id = "q3@paper.example".into();
    mail.subject = parent["subject"].as_str().unwrap().into();
    mail.folder = "inbox".into();
    mail.at -= 1;
    mail.from = "maya@paper.example".into();
    mail.to = vec!["alex@northwind.example".into()];
    add_message(&dir, mail);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let next = fresh(&app, &request);
    assert_ne!(next["id"], draft["id"]);
    assert_eq!(next["to"], draft["to"]);
    resumes(&app, &sole_reply(&draft), &draft, true);
    let original = run(&app, source(&draft));
    assert_eq!(original["message"]["id"], parent["id"]);
    assert_eq!(original["newer"], 1);
    assert_eq!(original["earlier"], 1);
    assert_eq!(run(&app, source(&next))["earlier"], 2);
    assert_eq!(run(&app, source(&next))["message"]["id"], "q3");
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    let copy = run(
        &app,
        json!({"op":"recoverDraft","draft":draft,"sender":"alex@northwind.example"}),
    );
    assert_eq!(run(&app, source(&copy)), original);
}

#[test]
fn withdrawn_sends_with_a_conflict_or_late_confirmation_stay_in_drafts() {
    for outcome in [SendOutcome::Conflict, SendOutcome::Unknown] {
        let (dir, app) = sample();
        let request = begin("quote", "reply");
        let mut draft = fresh(&app, &request);
        draft["body"] = json!("Please hold the price until Friday.");
        let queued = run(&app, json!({"op":"queue","draft":draft}));
        drop(app);

        // Simulate the delivery result locally and withdraw the failed or uncertain send.
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        let mailbox = store.mailbox_mut("work").unwrap();
        let job = mailbox
            .claim(queued["due"].as_i64().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(
            mailbox.other_reply("quote").unwrap(),
            Some(spoke_store::OtherReply::Uncertain)
        );
        mailbox.settle(&job, outcome).unwrap();
        if outcome == SendOutcome::Conflict {
            mailbox.cancel(&job.draft.id).unwrap();
            assert_eq!(mailbox.conflicts().unwrap(), vec![job.draft.id]);
        } else {
            assert_eq!(
                mailbox.other_reply("quote").unwrap(),
                Some(spoke_store::OtherReply::Uncertain)
            );
            mailbox
                .abandon(&job.draft.id, &job.internet_id, true)
                .unwrap();
        }
        drop(store);

        let check_withdrawn = || {
            let app = Engine::open(dir.path(), &KEY).unwrap();
            assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
            let warning = if outcome == SendOutcome::Conflict {
                "drafts"
            } else {
                "withdrawn"
            };
            assert_eq!(run(&app, request.clone())["otherReply"], warning);
            assert!(matches!(
                call(&app, open_from_thread(&draft)),
                Err(Error::Store(spoke_store::Error::Conflict))
            ));
            assert_ne!(fresh(&app, &request)["id"], draft["id"]);
            assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
        };
        check_withdrawn();
        if outcome == SendOutcome::Unknown {
            let mut store = Store::open(dir.path(), &KEY).unwrap();
            let mailbox = store.mailbox_mut("work").unwrap();
            assert!(mailbox.confirm_sent(&job.internet_id).unwrap());
            drop(store);
            check_withdrawn();
        }
    }
}

#[test]
fn only_saved_replies_appear_in_lists_and_typing_does_not_refresh_the_inbox() {
    let (_dir, app) = sample();
    let mut d = fresh(&app, &begin("quote", "reply"));
    let check_mark = |marked: bool| {
        let list = run(&app, json!({"op":"list","query":"from:maya"}));
        let rows = list["rows"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["accountId"] == "personal"));
        assert!(rows.iter().any(|r| r["threadId"] == "quote"));
        for row in rows {
            assert_eq!(row["hasDraft"], marked && row["threadId"] == "quote");
        }
        list["version"].as_u64().unwrap()
    };
    let initial = check_mark(false);
    let changed = |since: u64, markers_only: bool| {
        let diff = run(&app, json!({"op":"changes","since":since}));
        assert_eq!(diff["reset"], false);
        assert_eq!(diff["draftMarkersOnly"], markers_only);
        assert_eq!(
            diff["keys"],
            json!([{"accountId":"work","threadId":"quote"}])
        );
        diff["version"].as_u64().unwrap()
    };
    d["body"] = json!("Please confirm the delivery date.");
    d["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":d}));
    let first = changed(initial, true);
    for since in [first, u64::MAX] {
        let diff = run(&app, json!({"op":"changes","since":since}));
        assert_eq!(diff["draftMarkersOnly"], false);
    }
    assert_eq!(check_mark(true), first);
    d["body"] = json!("Please confirm the delivery date and time.");
    d["revision"] = json!(2);
    run(&app, json!({"op":"save","draft":d}));
    assert_eq!(check_mark(true), first);
    run(&app, json!({"op":"queue","draft":d}));
    let queued = changed(first, false);
    assert_eq!(changed(initial, false), queued);
    assert_eq!(check_mark(false), queued);
    run(
        &app,
        json!({"op":"cancelSend","accountId":"work","draftId":d["id"]}),
    );
    let cancelled = changed(queued, false);
    assert_eq!(check_mark(true), cancelled);
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":d["id"]}),
    );
    assert_eq!(check_mark(false), changed(cancelled, false));
}

#[test]
fn mailbox_flags_do_not_hide_a_saved_reply_but_replacement_content_invalidates_it() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let d = fresh(&app, &request);
    run(&app, json!({"op":"save","draft":d}));
    let thread = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let mut parent: Message =
        serde_json::from_value(thread.as_array().unwrap().last().unwrap().clone()).unwrap();
    drop(app);
    parent.starred = !parent.starred;
    parent.unread = !parent.unread;
    parent.revision = "newer-flags".into();
    add_message(&dir, parent.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    resumes(&app, &request, &d, false);
    resumes(&app, &sole_reply(&d), &d, false);
    drop(app);
    parent.reply_to = "alternate@paper.example".into();
    parent.revision = "changed-reply-to".into();
    add_message(&dir, parent.clone());
    let app = Engine::open(dir.path(), &KEY).unwrap();
    resumes(&app, &sole_reply(&d), &d, true);
    assert_ne!(fresh(&app, &request)["to"], d["to"]);
    drop(app);

    parent.reply_to.clear();
    parent.body = "Please disregard my previous amount.".into();
    parent.revision = "corrected-body".into();
    add_message(&dir, parent);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_ne!(fresh(&app, &request)["id"], d["id"]);
    assert!(matches!(
        call(&app, source(&d)),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([d]));
}

#[test]
fn legacy_draft_without_a_content_stamp_can_only_be_opened_explicitly() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let mut draft: spoke_core::model::Draft =
        serde_json::from_value(fresh(&app, &request)).unwrap();
    draft.id = "old-reply".into();
    draft.body = "Please check the old schedule".into();
    drop(app);

    // Earlier builds recorded the parent UID but no reply mode or exact message content.
    {
        let store = Store::open(dir.path(), &KEY).unwrap();
        let work = store.mailbox("work").unwrap();
        work.origin(&draft, "alex@northwind.example", Some("q2"), 100)
            .unwrap();
        work.save(&draft, 101).unwrap();
    }
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, request.clone())["otherReply"], "drafts");
    let replacement = fresh(&app, &request);
    assert_ne!(replacement["id"], draft.id);
    let kept = run(
        &app,
        json!({"op":"openDraft","accountId":"work","draftId":draft.id}),
    );
    assert_eq!(kept, json!(draft));
    resumes(&app, &sole_reply(&kept), &kept, true);
    assert!(matches!(
        call(&app, source(&kept)),
        Err(Error::Store(spoke_store::Error::Unavailable))
    ));
}

#[test]
fn recipient_formatting_is_not_a_change_but_moving_to_bcc_is() {
    let (_dir, app) = sample();
    let request = begin("launch", "replyAll");
    let mut draft = fresh(&app, &request);
    draft["cc"] = json!("Lena <LENA@northwind.example>; lena@northwind.example");
    draft["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":draft}));
    resumes(&app, &request, &draft, false);
    for (index, replacement) in [
        "",
        "lena@northwind.example; unfinished",
        "lena@northwind.example",
    ]
    .iter()
    .enumerate()
    {
        draft["cc"] = json!(replacement);
        draft["bcc"] = if index == 0 {
            json!("lena@northwind.example")
        } else {
            json!("")
        };
        draft["revision"] = json!(index + 2);
        run(&app, json!({"op":"save","draft":draft}));
        resumes(&app, &request, &draft, index < 2);
    }
}

#[test]
fn returning_a_refused_send_resumes_unless_it_was_later_found_in_sent() {
    for outcome in [SendOutcome::Failed, SendOutcome::Retry { at: 50 }] {
        let (dir, app) = sample();
        let request = begin("quote", "reply");
        let mut draft = fresh(&app, &request);
        draft["body"] = json!("Please hold the price until Friday.");
        let queued = run(&app, json!({"op":"queue","draft":draft}));
        drop(app);
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        let job = m.claim(queued["due"].as_i64().unwrap()).unwrap().unwrap();
        m.settle(&job, outcome).unwrap();
        assert_eq!(
            m.other_reply("quote").unwrap(),
            Some(spoke_store::OtherReply::Outbox)
        );
        m.cancel(&job.draft.id).unwrap();
        drop(store);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        resumes(&app, &request, &draft, false);
        drop(app);
        let mut store = Store::open(dir.path(), &KEY).unwrap();
        assert!(
            store
                .mailbox_mut("work")
                .unwrap()
                .confirm_sent(&job.internet_id)
                .unwrap()
        );
        drop(store);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let answer = run(&app, request.clone());
        assert_eq!(answer["otherReply"], "withdrawn");
        assert_eq!(answer["resumed"], false);
        assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    }
}

#[test]
fn a_refusal_cannot_clear_an_earlier_ambiguous_delivery() {
    let (dir, app) = sample();
    let request = begin("quote", "reply");
    let mut draft = fresh(&app, &request);
    draft["body"] = json!("Please hold the price until Friday.");
    let queued = run(&app, json!({"op":"queue","draft":draft}));
    drop(app);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let now = queued["due"].as_i64().unwrap();
    let job = m.claim(now).unwrap().unwrap();
    m.settle(&job, SendOutcome::Unknown).unwrap();
    let kept = m.abandon(&job.draft.id, &job.internet_id, true).unwrap();
    let again = m.queue(&kept, now + 1).unwrap();
    let next = m.claim(again.due).unwrap().unwrap();
    assert_eq!(next.internet_id, job.internet_id);
    m.settle(&next, SendOutcome::Failed).unwrap();
    m.cancel(&next.draft.id).unwrap();
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let answer = run(&app, request);
    assert_eq!(answer["otherReply"], "withdrawn");
    assert_eq!(answer["resumed"], false);
}

#[test]
fn edits_are_based_on_the_version_seen_even_when_keystrokes_skip_numbers() {
    let (dir, app) = sample();
    let mut stored = fresh(&app, &begin("quote", "reply"));
    let id = stored["id"].clone();
    let save = |draft: &Value, previous: i64| json!({"op":"save", "draft":draft, "expectedRevision":previous});
    let open = json!({"op":"openDraft","accountId":"work","draftId":id});
    let discard = |revision: i64| json!({"op":"discard","accountId":"work","draftId":id,"expectedRevision":revision});
    let queue = |draft: &Value, revision: i64| json!({"op":"queue","draft":draft,"expectedRevision":revision});
    let conflict = |app: &Engine, input: Value| {
        assert!(matches!(
            call(app, input),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
    };

    stored["body"] = json!("First version");
    stored["revision"] = json!(4);
    assert!(call(&app, save(&stored, -2)).is_err());
    conflict(&app, save(&stored, 0));
    run(&app, save(&stored, -1));
    // The first attempt committed but its response was lost.
    run(&app, save(&stored, -1));
    let mut old = stored.clone();
    old["body"] = json!("Different text at the same number");
    conflict(&app, save(&old, -1));

    stored["body"] = json!("Keep these changes and the proof");
    stored["revision"] = json!(6);
    stored["attachments"] = json!([{"name":"proof.txt","mime":"text/plain","data":"a2VlcA=="}]);
    run(&app, save(&stored, 4));
    old["revision"] = json!(21);
    conflict(&app, save(&old, 4));
    conflict(&app, discard(4));
    conflict(&app, discard(-1));
    conflict(&app, queue(&old, 4));
    conflict(&app, queue(&stored, 4));
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
    assert_eq!(run(&app, open.clone()), stored);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, open.clone()), stored);
    run(&app, queue(&stored, 6));
    conflict(&app, discard(6));
    conflict(&app, save(&stored, 4));
    run(
        &app,
        json!({"op":"cancelSend","accountId":"work","draftId":id}),
    );
    assert_eq!(run(&app, open.clone()), stored);
    run(&app, discard(6));
    assert!(call(&app, open).is_err());
    conflict(&app, save(&old, 6));
}

#[test]
fn an_unsaved_origin_and_an_explicitly_saved_revision_zero_are_distinct() {
    let (_dir, app) = sample();
    let draft = fresh(&app, &begin("quote", "reply"));
    run(
        &app,
        json!({"op":"save","draft":draft,"expectedRevision":-1}),
    );
    let resumed = run(&app, begin("quote", "reply"));
    assert_eq!(resumed["resumed"], true);
    assert_eq!(resumed["draft"], draft);
    let discard =
        |r| json!({"op":"discard","accountId":"work","draftId":draft["id"],"expectedRevision":r});
    assert!(matches!(
        call(&app, discard(-1)),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    run(&app, discard(0));
}

#[test]
fn recovery_keeps_both_versions_with_the_same_sender_and_no_active_delivery() {
    let (dir, app) = sample();
    let mut winner = fresh(&app, &begin("quote", "reply"));
    winner["revision"] = json!(2);
    winner["body"] = json!("Another device");
    run(&app, json!({"op":"save","draft":winner}));
    let mut mine = winner.clone();
    mine["revision"] = json!(11);
    mine["body"] = json!("Draft in this window");
    mine["bcc"] = json!("private@print.example");
    mine["attachments"] = json!([{"name":"proof.txt","mime":"text/plain","data":"a2VlcA=="}]);
    mine["sendAt"] = json!(1900000000);
    mine["remindAt"] = json!(1901000000);
    let copy = |d: &Value, sender: &str| json!({"op":"recoverDraft","draft":d,"sender":sender});
    for sender in ["studio@northwind.example", "unknown@print.example"] {
        assert!(call(&app, copy(&mine, sender)).is_err());
    }
    let mut wrong = mine.clone();
    wrong["threadId"] = json!("launch");
    assert!(call(&app, copy(&wrong, "alex@northwind.example")).is_err());
    wrong["accountId"] = json!("personal");
    assert!(call(&app, copy(&wrong, "alex@northwind.example")).is_err());
    let recovered = run(&app, copy(&mine, "alex@northwind.example"));
    assert_ne!(recovered["id"], winner["id"]);
    assert_eq!(recovered["revision"], 1);
    for key in [
        "accountId",
        "threadId",
        "to",
        "cc",
        "bcc",
        "subject",
        "body",
        "attachments",
    ] {
        assert_eq!(recovered[key], mine[key]);
    }
    assert!(recovered["sendAt"].is_null() && recovered["remindAt"].is_null());
    assert_eq!(run(&app, source(&recovered)), run(&app, source(&winner)));
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    for d in [&winner, &recovered] {
        assert_eq!(
            &run(
                &app,
                json!({"op":"openDraft","accountId":"work","draftId":d["id"]})
            ),
            d
        );
    }
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":winner["id"],"expectedRevision":2}),
    );
    let standalone = run(&app, copy(&mine, "alex@northwind.example"));
    assert!(standalone["threadId"].is_null());
    assert_eq!(standalone["body"], mine["body"]);
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn recovery_keeps_delivery_privacy_even_before_the_editor_reopens() {
    let (dir, app) = sample();
    let draft = fresh(&app, &begin("quote", "reply"));
    let host = "https://images.example.com";
    let sender = "alex@northwind.example";
    let copy = json!({"op":"recoverDraft","draft":draft,"sender":sender});
    let status =
        |d: &Value| json!({"op":"tracking","accountId":"work","action":"status","draftId":d["id"]});
    run(
        &app,
        json!({"op":"tracking","accountId":"work","action":"configure",
        "origin":host,"pixel":true,"receipt":true,"confirmed":true}),
    );
    run(
        &app,
        json!({"op":"tracking","accountId":"work","action":"choose",
        "draftId":draft["id"],"origin":host,"pixel":false,"receipt":true}),
    );
    let saved = run(&app, copy.clone());
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
    );
    let detached = run(&app, copy);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    let linked = run(&app, status(&saved));
    assert_eq!(linked["pixel"], false);
    assert_eq!(linked["receipt"], true);
    let unknown = run(&app, status(&detached));
    assert_eq!(unknown["pixel"], false);
    assert_eq!(unknown["receipt"], false);
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn recovering_an_edit_after_submission_never_revives_the_sent_reply() {
    let (dir, app) = sample();
    let mut draft = fresh(&app, &begin("quote", "reply"));
    draft["body"] = json!("Original");
    draft["revision"] = json!(1);
    let outgoing = run(&app, json!({"op":"queue","draft":draft}));
    drop(app);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let sent = m.claim(outgoing["due"].as_i64().unwrap()).unwrap().unwrap();
    m.settle(&sent, SendOutcome::Submitted).unwrap();
    draft["body"] = json!("Still editing in a different window");
    draft["revision"] = json!(7);
    let edit = serde_json::from_value(draft.clone()).unwrap();
    let copy = m.recover_draft(edit, "alex@northwind.example", 99).unwrap();
    assert!(copy.thread_id.is_none());
    assert_eq!(copy.body, draft["body"]);
    assert_ne!(copy.id, sent.draft.id);
    assert!(m.outbox().unwrap().is_empty());
    assert_eq!(m.drafts().unwrap(), vec![copy]);
    drop(store);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    let next = run(
        &app,
        json!({"op":"recoverDraft","draft":draft,"sender":"alex@northwind.example"}),
    );
    assert!(next["threadId"].is_null());
    assert_eq!(next["body"], draft["body"]);
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn recovery_retry_across_a_restart_returns_one_exact_editable_copy() {
    const KEY1: &str = "a01b23cd456e78f910abcdef23456789";
    let (dir, app) = sample();
    let mut draft = fresh(&app, &begin("quote", "reply"));
    draft["revision"] = json!(7);
    draft["body"] = json!("Keep this exact reply.");
    draft["sendAt"] = json!(1900000000);
    draft["attachments"] = json!([{"name":"proof.txt","mime":"text/plain","data":"a2VlcA=="}]);
    let request = json!({"op":"recoverDraft","recoveryId":KEY1,"draft":draft,"sender":"alex@northwind.example"});
    // The process ends before the first result reaches the editor.
    let first = run(&app, request.clone());
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, request.clone()), first);
    assert!(first["sendAt"].is_null());
    for (field, value) in [
        ("body", json!("A different version")),
        ("to", json!("pat@sample.example")),
        ("bcc", json!("secret@sample.example")),
        ("sendAt", json!(2000000000)),
        ("attachments", json!([])),
        ("revision", json!(8)),
    ] {
        let mut changed = request.clone();
        changed["draft"][field] = value;
        assert!(
            matches!(
                call(&app, changed),
                Err(Error::Store(spoke_store::Error::Conflict))
            ),
            "{field}"
        );
    }
    for (field, value) in [
        ("sender", json!("studio@northwind.example")),
        ("recoveryId", json!("invalid")),
    ] {
        let mut changed = request.clone();
        changed[field] = value;
        assert!(call(&app, changed).is_err());
    }
    let mut later = first.clone();
    later["body"] = json!("My next edit");
    later["revision"] = json!(2);
    run(
        &app,
        json!({"op":"save","draft":later,"expectedRevision":1}),
    );
    assert!(matches!(
        call(&app, request),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    drop(app);
    let store = Store::open(dir.path(), &KEY).unwrap();
    let saved = store.mailbox("work").unwrap().drafts().unwrap();
    assert_eq!(
        saved
            .iter()
            .filter(|d| d.subject == later["subject"])
            .count(),
        1
    );
    assert!(
        saved
            .iter()
            .any(|d| d.id == later["id"] && d.body == "My next edit")
    );
}

#[test]
fn replay_never_revives_a_queued_or_discarded_recovery() {
    for queued in [true, false] {
        let (dir, app) = sample();
        let mut draft = fresh(&app, &begin("quote", "reply"));
        draft["body"] = json!("The original is already gone");
        draft["revision"] = json!(1);
        run(&app, json!({"op":"save","draft":draft}));
        let discard = |d: &Value| json!({"op":"discard","accountId":"work","draftId":d["id"]});
        run(&app, discard(&draft));
        let request = json!({"op":"recoverDraft","recoveryId":"bb402ef7fc6d4514810345e59d5f9712",
            "draft":draft,"sender":"alex@northwind.example"});
        let copy = run(&app, request.clone());
        assert!(copy["threadId"].is_null());
        assert_eq!(run(&app, request.clone()), copy);
        if queued {
            run(
                &app,
                json!({"op":"queue","draft":copy,"expectedRevision":1}),
            );
        } else {
            run(&app, discard(&copy));
        }
        drop(app);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        assert!(matches!(
            call(&app, request),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
        let outbox = run(&app, json!({"op":"outbox"}));
        assert_eq!(outbox.as_array().unwrap().len(), usize::from(queued));
        drop(app);
        let store = Store::open(dir.path(), &KEY).unwrap();
        let drafts = store.mailbox("work").unwrap().drafts().unwrap();
        assert!(
            !drafts
                .iter()
                .any(|d| d.body == draft["body"] && d.id != copy["id"])
        );
    }
}

#[test]
fn an_unchanged_recovery_keeps_its_own_parent_after_the_source_retires() {
    for submitted in [false, true] {
        let (dir, app) = sample();
        let mut draft = fresh(&app, &begin("quote", "reply"));
        draft["revision"] = json!(1);
        draft["body"] = json!("Send this reply");
        run(&app, json!({"op":"save","draft":draft}));
        let mut request = json!({"op":"recoverDraft","recoveryId":"0001234567890123456789abcdef1234",
            "draft":draft,"sender":"alex@northwind.example"});
        request["draft"]["body"] = json!("Separate edit in another window");
        request["draft"]["revision"] = json!(2);
        let saved = run(&app, request.clone());
        assert_eq!(saved["threadId"], "quote");
        if submitted {
            let outgoing = run(
                &app,
                json!({"op":"queue","draft":draft,"expectedRevision":1}),
            );
            drop(app);
            let mut store = Store::open(dir.path(), &KEY).unwrap();
            let m = store.mailbox_mut("work").unwrap();
            let sent = m.claim(outgoing["due"].as_i64().unwrap()).unwrap().unwrap();
            m.settle(&sent, SendOutcome::Submitted).unwrap();
        } else {
            run(
                &app,
                json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
            );
            drop(app);
        }
        let app = Engine::open(dir.path(), &KEY).unwrap();
        assert_eq!(run(&app, request.clone()), saved);
        request["draft"]["threadId"] = Value::Null;
        assert!(call(&app, request).is_err());
        drop(app);
        let store = Store::open(dir.path(), &KEY).unwrap();
        let drafts = store.mailbox("work").unwrap().drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].id, saved["id"]);
    }
}

const UNDO_ORIGIN: &str = "https://images.example.com";

fn configure_delivery(app: &Engine, origin: Option<&str>) {
    run(
        app,
        json!({"op":"tracking","accountId":"work","action":"configure",
            "origin":origin,"pixel":false,"receipt":false,"confirmed":true}),
    );
}

fn choose_delivery(app: &Engine, draft: &Value, pixel: bool, receipt: bool) -> Value {
    run(
        app,
        json!({"op":"tracking","accountId":"work","action":"choose","draftId":draft["id"],
            "origin":UNDO_ORIGIN,"pixel":pixel,"receipt":receipt}),
    )
}

fn assert_delivery(app: &Engine, draft: &Value, pixel: bool, receipt: bool) {
    let status = run(
        app,
        json!({"op":"tracking","accountId":"work","action":"status","draftId":draft["id"]}),
    );
    assert_eq!(status["pixel"], pixel);
    assert_eq!(status["receipt"], receipt);
}

fn discard_with_delivery(app: &Engine, pixel: bool, receipt: bool) -> Value {
    configure_delivery(app, Some(UNDO_ORIGIN));
    let mut draft = fresh(app, &begin("quote", "reply"));
    draft["revision"] = json!(1);
    run(app, json!({"op":"save","draft":draft}));
    let delivery = choose_delivery(app, &draft, true, true);
    if !pixel || !receipt {
        // The editor's snapshot predates a change in another window.
        choose_delivery(app, &draft, pixel, receipt);
    }
    run(
        app,
        json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
    );
    json!({"op":"recoverDraft","draft":draft,"sender":"alex@northwind.example",
        "recoveryId":"bb402ef7fc6d4514810345e59d5f9712","restoreDelivery":delivery})
}

#[test]
fn undo_discard_resumes_the_original_reply_mode_and_sender_once() {
    for (thread, mode, other) in [
        ("quote", "reply", "replyAll"),
        ("launch", "replyAll", "reply"),
    ] {
        let (dir, app) = sample();
        let sender = "alex@northwind.example";
        let mut request = begin(thread, mode);
        request["sender"] = json!(sender);
        let mut draft = fresh(&app, &request);
        draft["body"] = json!("Please confirm the date.");
        draft["revision"] = json!(3);
        draft["sendAt"] = json!(2_000_000_000);
        draft["remindAt"] = json!(2_100_000_000);
        run(&app, json!({"op":"save","draft":draft}));
        let original = run(&app, source(&draft));
        let identity = |d: &Value| json!({"op":"identity","accountId":"work","draft":d});
        let from = run(&app, identity(&draft));
        run(
            &app,
            json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
        );
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        let mut undo = json!({"op":"recoverDraft","draft":draft,"sender":sender,
            "undoDiscard":true,"recoveryId":"11111111111111111111111111111111"});
        let copy = run(&app, undo.clone());
        assert_ne!(copy["id"], draft["id"]);
        assert_eq!(copy["threadId"], thread);
        assert_eq!(copy["body"], draft["body"]);
        assert!(copy["sendAt"].is_null() && copy["remindAt"].is_null());
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        assert_eq!(run(&app, source(&copy)), original);
        assert_eq!(run(&app, identity(&copy)), from);
        resumes(&app, &request, &copy, false);
        fresh(&app, &begin(thread, other));
        undo["recoveryId"] = json!("22222222222222222222222222222222");
        let second = run(&app, undo);
        assert!(second["threadId"].is_null());
        assert!(second["sendAt"].is_null() && second["remindAt"].is_null());
        resumes(&app, &request, &copy, false);
        assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
    }
}

#[test]
fn undo_discard_keeps_the_exact_parent_and_retries_preserve_delivery_changes() {
    let (dir, app) = sample();
    let mut undo = discard_with_delivery(&app, true, true);
    undo["undoDiscard"] = json!(true);
    undo["recoveryId"] = json!("33333333333333333333333333333333");
    let thread = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let parent = thread.as_array().unwrap().last().unwrap();
    drop(app);
    add_message(
        &dir,
        Message {
            account_id: "work".into(),
            thread_id: "quote".into(),
            id: "q3".into(),
            internet_id: "q3@paper.example".into(),
            subject: parent["subject"].as_str().unwrap().into(),
            folder: "inbox".into(),
            at: parent["at"].as_i64().unwrap() + 1,
            from: "maya@paper.example".into(),
            to: vec!["alex@northwind.example".into()],
            ..Message::default()
        },
    );
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let copy = run(&app, undo.clone());
    let original = run(&app, source(&copy));
    assert_eq!(original["message"]["id"], parent["id"]);
    assert_eq!(original["newer"], 1);
    fresh(&app, &begin("quote", "reply"));
    assert_delivery(&app, &copy, true, true);
    choose_delivery(&app, &copy, false, false);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, undo.clone()), copy);
    assert_delivery(&app, &copy, false, false);
    undo["undoDiscard"] = json!(false);
    assert!(matches!(
        call(&app, undo),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([copy]));
}

#[test]
fn undo_discard_requires_a_discarded_origin_and_a_recovery_id() {
    let (_dir, app) = sample();
    let draft = fresh(&app, &begin("quote", "reply"));
    run(&app, json!({"op":"save","draft":draft}));
    let mut request = json!({"op":"recoverDraft","draft":draft,"sender":"alex@northwind.example",
        "undoDiscard":true,"recoveryId":"44444444444444444444444444444444"});
    assert!(call(&app, request.clone()).is_err());
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
    );
    let mut unkeyed = request.clone();
    unkeyed.as_object_mut().unwrap().remove("recoveryId");
    assert!(call(&app, unkeyed).is_err());
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([]));

    request.as_object_mut().unwrap().remove("undoDiscard");
    let ordinary = run(&app, request.clone());
    assert!(ordinary["threadId"].is_null());
    request["undoDiscard"] = json!(false);
    assert_eq!(run(&app, request.clone()), ordinary);
    request["undoDiscard"] = json!(true);
    assert!(matches!(
        call(&app, request),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
}

#[test]
fn undo_restores_delivery_once_and_retries_preserve_later_choices() {
    let (dir, app) = sample();
    let undo = discard_with_delivery(&app, true, true);
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let copy = run(&app, undo.clone());
    assert_ne!(copy["id"], undo["draft"]["id"]);
    assert_delivery(&app, &copy, true, true);
    choose_delivery(&app, &copy, false, false);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, undo.clone()), copy);
    for field in ["pixel", "receipt"] {
        let mut changed = undo.clone();
        changed["restoreDelivery"][field] = json!(false);
        assert!(matches!(
            call(&app, changed),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
    }
    assert_delivery(&app, &copy, false, false);
    assert_eq!(
        run(&app, json!({"op":"drafts"})).as_array().unwrap().len(),
        1
    );
}

#[test]
fn undo_requires_a_recovery_id_and_matching_delivery_account_before_copying() {
    let (_dir, app) = sample();
    let undo = discard_with_delivery(&app, true, true);
    let mut unkeyed = undo.clone();
    unkeyed.as_object_mut().unwrap().remove("recoveryId");
    assert!(call(&app, unkeyed).is_err());
    for (field, value) in [("accountId", json!("personal")), ("sample", json!(false))] {
        let mut changed = undo.clone();
        changed["restoreDelivery"][field] = value;
        assert!(call(&app, changed).is_err(), "{field}");
    }
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([]));
    let copy = run(&app, undo);
    assert_delivery(&app, &copy, true, true);
}

#[test]
fn undo_only_restores_options_both_requested_and_active_at_discard() {
    for (pixel, receipt) in [(true, false), (false, true)] {
        let (_dir, app) = sample();
        let stale = discard_with_delivery(&app, pixel, receipt);
        assert_delivery(&app, &run(&app, stale), pixel, receipt);

        let (_dir, app) = sample();
        let mut subset = discard_with_delivery(&app, true, true);
        subset["restoreDelivery"]["pixel"] = json!(pixel);
        subset["restoreDelivery"]["receipt"] = json!(receipt);
        assert_delivery(&app, &run(&app, subset), pixel, receipt);
    }
}

#[test]
fn ordinary_recovery_after_discard_never_opts_in_to_delivery() {
    let (_dir, app) = sample();
    let undo = discard_with_delivery(&app, true, true);
    let mut ordinary = undo.clone();
    ordinary.as_object_mut().unwrap().remove("restoreDelivery");
    let copy = run(&app, ordinary);
    assert!(matches!(
        call(&app, undo),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    assert_delivery(&app, &copy, false, false);
}

#[test]
fn disconnect_invalidates_only_the_undo_pixel_even_after_reconnecting() {
    for reconnect in [false, true] {
        let (_dir, app) = sample();
        let undo = discard_with_delivery(&app, true, true);
        configure_delivery(&app, None);
        if reconnect {
            configure_delivery(&app, Some(UNDO_ORIGIN));
        }
        let copy = run(&app, undo);
        assert_delivery(&app, &copy, false, true);
    }
}
