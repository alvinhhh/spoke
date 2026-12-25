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
    let message = &original["message"];
    assert_eq!(message["accountId"], "work");
    assert_eq!(message["threadId"], "quote");
    assert!(message["body"].as_str().unwrap().contains("650"));
    assert_eq!(message["bcc"], json!([]));
    assert!(!message["attachments"].as_array().unwrap().is_empty());
    for file in message["attachments"].as_array().unwrap() {
        assert!(file["data"].as_str().unwrap_or("").is_empty());
    }

    for (field, replacement) in [
        ("threadId", "launch"),
        ("accountId", "personal"),
        ("draftId", "unrelated"),
    ] {
        let mut request = source(&draft);
        request[field] = json!(replacement);
        assert!(matches!(
            call(&app, request),
            Err(Error::Store(spoke_store::Error::Unavailable))
        ));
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
    assert_eq!(
        run(app, request.clone()),
        json!({"draft":draft,"resumed":true,"recipientsChanged":changed})
    );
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
    let original = run(&app, source(&draft));
    assert_eq!(original["message"]["id"], parent["id"]);
    assert_eq!(original["newer"], 1);
    assert_eq!(run(&app, source(&next))["message"]["id"], "q3");
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
}

#[test]
fn withdrawn_sends_with_a_conflict_or_late_confirmation_stay_in_drafts() {
    for outcome in [SendOutcome::Conflict, SendOutcome::Unknown] {
        let (dir, app) = sample();
        let request = begin("quote", "reply");
        let draft = fresh(&app, &request);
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
    let changed = |since: u64| {
        let diff = run(&app, json!({"op":"changes","since":since}));
        assert_eq!(diff["reset"], false);
        assert_eq!(
            diff["keys"],
            json!([{"accountId":"work","threadId":"quote"}])
        );
        diff["version"].as_u64().unwrap()
    };
    d["body"] = json!("Please confirm the delivery date.");
    d["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":d}));
    let first = changed(initial);
    assert_eq!(check_mark(true), first);
    d["body"] = json!("Please confirm the delivery date and time.");
    d["revision"] = json!(2);
    run(&app, json!({"op":"save","draft":d}));
    assert_eq!(check_mark(true), first);
    run(&app, json!({"op":"queue","draft":d}));
    let queued = changed(first);
    assert_eq!(check_mark(false), queued);
    run(
        &app,
        json!({"op":"cancelSend","accountId":"work","draftId":d["id"]}),
    );
    let cancelled = changed(queued);
    assert_eq!(check_mark(true), cancelled);
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":d["id"]}),
    );
    assert_eq!(check_mark(false), changed(cancelled));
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
    drop(app);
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
        let draft = fresh(&app, &request);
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
    let draft = fresh(&app, &request);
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
