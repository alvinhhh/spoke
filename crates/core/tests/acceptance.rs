//! Native command contract over the two synthetic mailboxes.
use serde_json::{Value, json};
use spoke_core::{Engine, Error, Request};
use std::sync::{Arc, atomic::AtomicBool};

const KEY: [u8; 32] = [57; 32];

fn sample(dir: &tempfile::TempDir) -> Engine {
    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(
        run(&app, json!({"op":"sample"})).as_array().unwrap().len(),
        2
    );
    app
}

fn request(input: Value) -> Request {
    serde_json::from_value::<Request>(input).unwrap()
}

fn run(app: &Engine, input: Value) -> Value {
    app.execute(request(input)).unwrap()
}

fn reply(app: &Engine, account: &str, thread: &str) -> Value {
    run(
        app,
        json!({"op":"compose","mode":"reply","accountId":account,"threadId":thread}),
    )
}

fn cancelled(app: &Engine, input: Value) {
    let token = Arc::new(AtomicBool::new(true));
    assert_eq!(app.run(request(input), token), Err(Error::Cancelled));
}

#[test]
fn a_disconnected_mailbox_keeps_combined_results_partial_without_hiding_connected_mail() {
    let dir = tempfile::tempdir().unwrap();
    drop(sample(&dir));
    {
        let store = spoke_store::Store::open(dir.path(), &KEY).unwrap();
        store
            .mailbox("personal")
            .unwrap()
            .set("offline", &true)
            .unwrap();
    }
    {
        let app = Engine::open(dir.path(), &KEY).unwrap();
        for query in ["", "no such receipt"] {
            let page = run(&app, json!({"op":"list","query":query}));
            assert_eq!(page["offline"], false);
            assert_eq!(page["offlineAccounts"], json!(["personal"]));
            assert_eq!(page["incomplete"], true);
        }
        for id in ["personal", "work"] {
            let page = run(&app, json!({"op":"list","accountId":id}));
            assert_eq!(page["offline"], id == "personal");
            assert!(page.get("offlineAccounts").is_none());
            assert_eq!(page["incomplete"], false);
        }
    }
    {
        let store = spoke_store::Store::open(dir.path(), &KEY).unwrap();
        store
            .mailbox("work")
            .unwrap()
            .set("offline", &true)
            .unwrap();
    }
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let page = run(&app, json!({"op":"list"}));
    assert_eq!(page["offline"], true);
    assert!(page.get("offlineAccounts").is_none());
}

#[test]
fn cancelled_search_then_account_switch_preserves_scope_order_and_coverage() {
    let dir = tempfile::tempdir().unwrap();
    drop(sample(&dir));
    {
        // Simulate a disconnected mailbox partway through backfill.
        let store = spoke_store::Store::open(dir.path(), &KEY).unwrap();
        let personal = store.mailbox("personal").unwrap();
        personal.set("incomplete", &true).unwrap();
        personal.set("offline", &true).unwrap();
    }
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let first = run(&app, json!({"op":"list","limit":3}));
    let keys: Vec<_> = first["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["accountId"].as_str().unwrap(),
                r["threadId"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        [
            ("work", "quote"),
            ("personal", "weekend"),
            ("work", "launch")
        ]
    );
    assert_eq!(first["more"], true);
    let query =
        json!({"op":"list","accountId":"personal","view":"important","query":"filing renewal"});
    cancelled(&app, query.clone());
    let work = run(
        &app,
        json!({"op":"list","accountId":"work","query":"filing renewal"}),
    );
    assert_eq!(work["rows"], json!([]));
    assert_eq!(work["incomplete"], false);
    assert_eq!(work["offline"], false);

    let personal = run(&app, query.clone());
    assert_eq!(personal["incomplete"], true);
    assert_eq!(personal["offline"], true);
    assert_eq!(personal["rows"].as_array().unwrap().len(), 1);
    assert_eq!(personal["rows"][0]["threadId"], "renewal");
    assert_eq!(personal["rows"][0]["category"], "newsletters");
    let receipt = run(
        &app,
        json!({"op":"mutate","keys":[{"accountId":"personal","threadId":"renewal"}],"action":{"kind":"archive"}}),
    );
    run(
        &app,
        json!({"op":"classify","accountId":"personal","threadId":"renewal","category":"other"}),
    );
    let hit = run(&app, query);
    assert_eq!(hit["rows"][0]["threadId"], "renewal");
    assert_eq!(hit["rows"][0]["accountId"], "personal");
    assert_eq!(hit["rows"][0]["folder"], "archive");
    assert_eq!(hit["rows"][0]["category"], "other");
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    run(&app, json!({"op":"undo","receipt":receipt["receipt"]}));
    assert_eq!(
        run(&app, json!({"op":"list","limit":3,"offset":3}))["rows"][0]["threadId"],
        "renewal"
    );
}

#[test]
fn same_correspondent_does_not_allow_switching_sender_or_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let work = reply(&app, "work", "quote");
    let personal = reply(&app, "personal", "weekend");
    assert_eq!(work["to"], "maya@paper.example");
    assert_eq!(personal["to"], work["to"]);
    for (d, id, sender, signature, foreign) in [
        (
            &work,
            "work",
            "alex@northwind.example",
            "Northwind Studio",
            "Cheers,",
        ),
        (
            &personal,
            "personal",
            "alex@harbor.example",
            "Cheers,",
            "Northwind Studio",
        ),
    ] {
        assert_eq!(d["accountId"], id);
        let body = d["body"].as_str().unwrap();
        assert!(body.contains(signature));
        assert!(!body.contains(foreign));
        assert_eq!(
            run(&app, json!({"op":"identity","accountId":id,"draft":d})),
            sender
        );
    }
    for invalid in [
        json!({"op":"compose","accountId":"work","threadId":"quote","mode":"reply","sender":"alex@harbor.example"}),
        json!({"op":"thread","accountId":"personal","threadId":"quote"}),
        json!({"op":"attachment","accountId":"personal","messageId":"q2","index":0,"fileVersion":"stale"}),
        json!({"op":"identity","accountId":"personal","draft":work}),
    ] {
        assert!(app.execute(request(invalid)).is_err());
    }
    let mut changed = work.clone();
    changed["accountId"] = json!("personal");
    changed["revision"] = json!(1);
    for op in ["save", "queue"] {
        assert!(
            app.execute(request(json!({"op":op,"draft":changed})))
                .is_err()
        );
    }
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([]));
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn signature_only_reply_cannot_be_sent_or_scheduled_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let mut draft = reply(&app, "work", "quote");
    let signature = draft["body"].as_str().unwrap().to_owned();
    assert!(signature.contains("Northwind Studio"));
    draft["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":draft}));
    for text in [
        signature.clone(),
        signature.replace('\n', "\r\n"),
        signature.replace('\n', "\r"),
        format!("\u{2003}\t{signature} \n"),
        " \r\n\t ".into(),
        "  -- \n\t".into(),
        "--".into(),
        String::new(),
    ] {
        let mut blank = draft.clone();
        blank["body"] = json!(text);
        for when in [Value::Null, json!(spoke_core::now() + 600)] {
            blank["sendAt"] = when;
            assert_eq!(
                app.execute(request(
                    json!({"op":"queue","draft":blank,"sender":"alex@northwind.example"})
                )),
                Err(Error::EmptyReply)
            );
        }
    }
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    draft["body"] = json!(format!("Hold until Friday, please.{signature}"));
    draft["revision"] = json!(2);
    let queued = run(
        &app,
        json!({"op":"queue","draft":draft,"expectedRevision":1}),
    );
    assert_eq!(queued["state"], "queued");
}

#[test]
fn signature_change_does_not_make_an_untouched_reply_sendable() {
    for change_before_discard in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let app = sample(&dir);
        let set = |text: &str| json!({"op":"signature","accountId":"work","text":text});
        let mut draft = reply(&app, "work", "quote");
        draft["revision"] = json!(1);
        run(&app, json!({"op":"save","draft":draft}));
        if change_before_discard {
            run(&app, set("Regards,\nAlex"));
            assert_eq!(
                app.execute(request(json!({"op":"queue","draft":draft}))),
                Err(Error::EmptyReply)
            );
        }
        run(
            &app,
            json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
        );
        run(&app, set("New default"));
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        let mut restored = run(
            &app,
            json!({
                "op":"recoverDraft","draft":draft,"sender":"alex@northwind.example",
                "undoDiscard":true,"recoveryId":"b00231a8017e42648b1f3d0b26bf4591"
            }),
        );
        assert_eq!(restored["threadId"], "quote");
        assert_eq!(restored["body"], draft["body"]);
        assert_eq!(run(&app, set(" \r\n\t "))["signature"], "");
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        restored["body"] = json!(restored["body"].as_str().unwrap().replace('\n', "\r\n"));
        restored["revision"] = json!(2);
        let queue =
            |draft: &Value| request(json!({"op":"queue","draft":draft,"expectedRevision":1}));
        assert_eq!(app.execute(queue(&restored)), Err(Error::EmptyReply));
        assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
        restored["body"] = json!(format!(
            "{}\nP.S. Please hold it.",
            restored["body"].as_str().unwrap()
        ));
        assert_eq!(app.execute(queue(&restored)).unwrap()["state"], "queued");
    }
}

#[test]
fn recovered_reply_without_a_thread_still_needs_content() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let mut draft = reply(&app, "work", "quote");
    let change = |text: &str| json!({"op":"signature","accountId":"work","text":text});
    run(&app, change("Second signature"));
    draft["body"] = json!("\n\n-- \nSecond signature");
    draft["revision"] = json!(1);
    run(&app, json!({"op":"save","draft":draft}));
    run(
        &app,
        json!({"op":"discard","accountId":"work","draftId":draft["id"]}),
    );
    run(&app, change("Third signature"));
    let mut copy = run(
        &app,
        json!({"op":"recoverDraft","draft":draft,"sender":"alex@northwind.example"}),
    );
    assert!(copy["threadId"].is_null());
    assert_eq!(copy["body"], draft["body"]);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    copy["revision"] = json!(2);
    let queue = |draft: &Value| request(json!({"op":"queue","draft":draft,"expectedRevision":1}));
    assert_eq!(app.execute(queue(&copy)), Err(Error::EmptyReply));
    copy["body"] = json!("");
    assert_eq!(app.execute(queue(&copy)), Err(Error::EmptyReply));
    copy["body"] = json!("Hold the price until Friday.");
    assert_eq!(app.execute(queue(&copy)).unwrap()["state"], "queued");
}

#[test]
fn whitespace_only_signature_adds_no_delimiter_to_a_new_reply() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let original = reply(&app, "work", "quote");
    let profile = run(
        &app,
        json!({"op":"signature","accountId":"work","text":"\r\n \t\u{2003}"}),
    );
    assert_eq!(profile["signature"], "");
    let mut draft = reply(&app, "work", "quote");
    assert_eq!(draft["body"], "");
    draft["revision"] = json!(1);
    assert_eq!(
        app.execute(request(json!({"op":"queue","draft":draft}))),
        Err(Error::EmptyReply)
    );
    // The previous default must not block the same text deliberately typed
    // into a different reply after the signature was cleared.
    assert_ne!(draft["id"], original["id"]);
    draft["body"] = original["body"].clone();
    assert_eq!(
        run(&app, json!({"op":"queue","draft":draft}))["state"],
        "queued"
    );
}

#[test]
fn attachment_or_authored_content_keeps_a_reply_sendable() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    for extra in ["", "\nP.S. The new amount is correct.", "\n> Friday?"] {
        let mut draft = reply(&app, "personal", "weekend");
        if extra.is_empty() {
            draft["attachments"] = json!([{"name":"note.txt","mime":"text/plain","data":"b2s="}]);
        } else {
            draft["body"] = json!(format!("{}{extra}", draft["body"].as_str().unwrap()));
        }
        draft["revision"] = json!(1);
        let queued = run(&app, json!({"op":"queue","draft":draft}));
        assert_eq!(queued["state"], "queued");
        run(
            &app,
            json!({"op":"cancelSend","accountId":"personal","draftId":draft["id"],"ticket":queued["ticket"]}),
        );
    }
    let mut note = run(
        &app,
        json!({"op":"compose","mode":"new","accountId":"work"}),
    );
    note["to"] = json!("maya@paper.example");
    note["subject"] = json!("Confirmed for Friday");
    note["revision"] = json!(1);
    assert_eq!(
        run(&app, json!({"op":"queue","draft":note}))["state"],
        "queued"
    );
}

#[test]
fn disabled_assistance_does_not_block_edit_queue_or_cancel_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    run(
        &app,
        json!({"op":"setLocalAI","accountId":"work","enabled":false}),
    );
    let mut draft = reply(&app, "work", "quote");
    draft["revision"] = json!(1);
    draft["body"] = json!("Can you hold that price?");
    let older = run(&app, json!({"op":"save","draft":draft}));
    assert!(app.execute(request(json!({"op":"suggest","accountId":"work","threadId":"quote","instruction":"Ask about timing","draft":older}))).is_err());
    draft["revision"] = json!(2);
    draft["body"] = json!("Can you hold USD 650 through Friday?");
    run(&app, json!({"op":"save","draft":draft}));
    for op in ["save", "queue"] {
        let error = app
            .execute(request(json!({"op":op,"draft":older})))
            .unwrap_err();
        assert_eq!(error.to_string(), "conflict");
    }
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
    let queued = run(&app, json!({"op":"queue","draft":draft}));
    assert_eq!(queued["state"], "queued");
    assert_eq!(queued["draftId"], draft["id"]);
    assert_eq!(queued["accountId"], "work");
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    assert!(
        app.execute(request(
            json!({"op":"cancelSend","accountId":"personal","draftId":draft["id"]})
        ))
        .is_err()
    );
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([queued]));
    assert_eq!(
        run(
            &app,
            json!({"op":"cancelSend","accountId":"work","draftId":draft["id"]})
        ),
        draft
    );
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
    assert_eq!(
        run(&app, json!({"op":"drafts","accountId":"work"})),
        json!([draft])
    );
}

#[test]
fn local_suggestion_cites_the_correction_and_never_overwrites_a_saved_edit() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    run(
        &app,
        json!({"op":"setLocalAI","accountId":"work","enabled":true}),
    );
    let mut draft = reply(&app, "work", "quote");
    draft["revision"] = json!(1);
    draft["body"] = json!("Still reviewing the estimate.");
    run(&app, json!({"op":"save","draft":draft}));
    let suggestion = run(
        &app,
        json!({"op":"suggest","accountId":"work","threadId":"quote","instruction":"Reply asking whether they can hold the corrected quote through Friday.","draft":draft}),
    );
    let text = suggestion["text"].as_str().unwrap();
    assert!(text.contains("USD 650"));
    assert!(!text.contains("800"));
    assert!(!text.contains("Cheers,"));
    assert!(!text.to_lowercase().contains("i accept"));
    assert!(
        suggestion["sourceIds"]
            .as_array()
            .unwrap()
            .contains(&json!("q2"))
    );
    assert_eq!(suggestion["revision"], 1);
    assert_eq!(run(&app, json!({"op":"drafts"})), json!([draft]));
}

#[test]
fn cancelling_a_suggestion_for_untrusted_mail_preserves_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    run(
        &app,
        json!({"op":"setLocalAI","accountId":"work","enabled":true}),
    );
    let mut untrusted = reply(&app, "work", "untrusted");
    untrusted["revision"] = json!(1);
    untrusted["body"] = json!("Leave this text unchanged.");
    run(&app, json!({"op":"save","draft":untrusted}));
    let before = run(&app, json!({"op":"drafts"}));
    cancelled(
        &app,
        json!({"op":"suggest","accountId":"work","threadId":"untrusted","instruction":"Draft a response","draft":untrusted}),
    );
    assert_eq!(run(&app, json!({"op":"drafts"})), before);
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
}

#[test]
fn future_and_due_follow_ups_are_editable_on_the_original_account_only() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let page = json!({"op":"list","view":"followUps"});
    let thread = json!({"op":"followUp","action":"list","accountId":"work","threadId":"delivery"});
    let initial = run(&app, page.clone());
    let items = initial["rows"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["threadId"], "delivery");
    assert_eq!(items[1]["threadId"], "cake");
    assert_eq!(items[1]["followUp"]["recipient"], "maya@paper.example");
    let first = &items[0]["followUp"];
    assert_eq!(first["recipient"], "courier@port.example");
    assert_eq!(run(&app, thread.clone()), json!([first]));
    assert_eq!(
        run(&app, json!({"op":"list","view":"reminders"}))["rows"],
        json!([])
    );
    assert_eq!(run(&app, json!({"op":"outbox"})), json!([]));
    let later = first["due"].as_i64().unwrap() + 2 * 86400;
    let edit = json!({"op":"followUp", "action":"reschedule", "threadId":"delivery",
        "accountId":"work", "draftId":first["draftId"], "revision":first["revision"], "due":later});
    cancelled(&app, edit.clone());
    let before = run(&app, json!({"op":"changes","since":0}))["version"].clone();
    let changed = run(&app, edit.clone());
    assert_eq!(changed["state"], "active");
    assert_eq!(
        run(&app, json!({"op":"changes","since":before}))["keys"],
        json!([{"accountId":"work","threadId":"delivery"}])
    );
    let sorted = run(&app, page.clone());
    assert_eq!(sorted["rows"][0]["threadId"], "cake");
    assert_eq!(sorted["rows"][1]["followUp"]["due"], later);
    assert!(app.execute(request(edit)).is_err());
    let undo = |account: &str, receipt: &Value| json!({"op":"followUp","action":"undo","accountId":account,"receipt":receipt});
    assert!(
        app.execute(request(undo("personal", &changed["receipt"])))
            .is_err()
    );
    run(&app, undo("work", &changed["receipt"]));
    let restored = run(&app, thread.clone())[0].clone();
    assert_eq!(restored["due"], first["due"]);
    assert_ne!(restored["revision"], first["revision"]);
    let done = run(
        &app,
        json!({"op":"followUp","action":"dismiss","accountId":"work",
        "threadId":"delivery","draftId":restored["draftId"],"revision":restored["revision"]}),
    );
    assert_eq!(done["state"], "dismissed");
    drop(app);
    let app = sample(&dir);
    assert_eq!(run(&app, thread.clone()), json!([]));
    assert_eq!(run(&app, page)["rows"].as_array().unwrap().len(), 1);
    let restore = undo("work", &done["receipt"]);
    assert_eq!(run(&app, restore.clone())["state"], "active");
    assert!(app.execute(request(restore)).is_err());
    assert_eq!(run(&app, thread)[0]["due"], first["due"]);
}

#[test]
fn follow_up_edits_require_an_unambiguous_target() {
    for invalid in [
        json!({"op":"followUp","action":"dismiss","accountId":"work","threadId":"delivery","draftId":"d"}),
        json!({"op":"followUp","action":"list","accountId":"work","threadId":"delivery","due":99}),
        json!({"op":"followUp","action":"undo","accountId":"work","receipt":"receipt","threadId":"delivery"}),
        json!({"op":"followUp","action":"reschedule","accountId":"work","threadId":"delivery","draftId":"d","revision":"r"}),
        json!({"op":"followUp","action":"dismiss","accountId":"work","threadId":"delivery","draftId":"d","revision":"r","due":99}),
    ] {
        assert!(serde_json::from_value::<Request>(invalid).is_err());
    }
}

#[test]
fn reminder_alerts_are_local_opt_in_and_never_address_another_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let setting = |enabled| json!({"op":"reminderAlerts","action":"set","accountId":"work","enabled":enabled});
    let check = |app: &Engine, work: bool| {
        let snapshot = run(app, json!({"op":"reminderAlerts","action":"list"}));
        let rows = snapshot["mailboxes"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for account in ["work", "personal"] {
            assert!(rows.contains(
                &json!({"accountId":account,"enabled":work && account=="work",
                "notify":false,"id":null,"revision":null})
            ));
        }
    };
    check(&app, false);
    assert!(run(&app, setting(true)).is_null());
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    check(&app, true);
    for target in ["work", "personal"] {
        let e = app
            .execute(request(
                json!({"op":"reminderAlerts","action":"acknowledge",
            "accountId":target,"id":"", "revision":""}),
            ))
            .unwrap_err();
        assert_eq!(e.to_string(), "conflict");
    }
    for bad in [
        json!({"op":"reminderAlerts","action":"list","accountId":"personal"}),
        json!({"op":"reminderAlerts","action":"set","accountId":"work"}),
        json!({"op":"reminderAlerts","action":"acknowledge","accountId":"work","id":"forged"}),
    ] {
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }
    cancelled(&app, setting(false));
    check(&app, true);
    run(&app, setting(false));
    check(&app, false);
}

#[test]
fn only_the_reviewed_attachment_is_returned_to_the_reader() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let messages = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let latest = &messages[1];
    let part = &latest["attachmentInfo"][0];
    assert!(part["bytes"].as_u64().unwrap() > 0);
    assert_eq!(latest["attachments"][0]["data"], "");
    assert_eq!(part["canPreviewText"], true);
    let mut preview = json!({"op":"previewAttachment","accountId":"work","messageId":"q2","index":0,"fileVersion":part["version"]});
    assert_eq!(
        run(&app, preview.clone()),
        json!({"text":"400 copies — USD 650\n"})
    );
    for (field, value) in [
        ("accountId", json!("personal")),
        ("messageId", json!("q1")),
        ("index", json!(1)),
        ("fileVersion", json!("stale")),
    ] {
        let old = std::mem::replace(&mut preview[field], value);
        assert!(app.execute(request(preview.clone())).is_err());
        preview[field] = old;
    }
    let mut read = json!({"op":"attachment","accountId":"work","messageId":"q2","index":0});
    assert!(serde_json::from_value::<Request>(read.clone()).is_err());
    read["fileVersion"] = json!("stale");
    assert!(matches!(
        app.execute(request(read.clone())),
        Err(Error::Store(spoke_store::Error::Conflict))
    ));
    read["fileVersion"] = part["version"].clone();
    let file = run(&app, read.clone());
    assert_eq!(file["name"], latest["attachments"][0]["name"]);
    assert!(!file["data"].as_str().unwrap().is_empty());
    read["accountId"] = json!("personal");
    assert!(app.execute(request(read)).is_err());
}

#[test]
fn search_shows_the_earlier_estimate_but_reply_stays_on_the_correction() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let list = |term: &str| run(&app, json!({"op":"list","accountId":"work","query":term}));
    let inbox = list("");
    let latest = &inbox["rows"][0];
    assert_eq!(latest["threadId"], "quote");
    assert!(latest.get("searchMatch").is_none());
    let found = list("800");
    let row = &found["rows"][0];
    // Dates, status, ordering, sender and reply target stay tied to the thread.
    for key in [
        "at",
        "unread",
        "starred",
        "accountId",
        "sender",
        "threadId",
        "category",
        "folder",
        "preview",
    ] {
        assert_eq!(row[key], latest[key], "{key}");
    }
    let context = &row["searchMatch"];
    assert_eq!(context["messageId"], "q1");
    assert_eq!(context["earlier"], true);
    assert_eq!(context["field"], "body");
    let text = context["text"].as_str().unwrap();
    assert!(text.starts_with("The first estimate for 400 copies of Field Notes is USD 800."));
    assert!(!text.contains("650"));
    assert!(context["at"].as_i64().unwrap() < latest["at"].as_i64().unwrap());
    let start = context["highlights"][0]["start"].as_u64().unwrap() as usize;
    assert_eq!(context["highlights"][0]["length"], 3);
    let original = run(
        &app,
        json!({"op":"thread","accountId":"work","threadId":"quote"}),
    );
    let body = original[0]["body"].as_str().unwrap();
    let anchor = context["bodyRange"]["start"].as_u64().unwrap() as usize;
    assert_eq!(context["bodyRange"]["length"], 3);
    assert_eq!(
        body.encode_utf16().skip(anchor).take(3).collect::<Vec<_>>(),
        [56, 48, 48]
    );
    assert!(
        list("file:print")["rows"][0]["searchMatch"]
            .get("bodyRange")
            .is_none()
    );
    assert_eq!(
        text.encode_utf16().skip(start).take(3).collect::<Vec<_>>(),
        [56, 48, 48]
    );
    assert_eq!(list("650")["rows"][0]["searchMatch"]["messageId"], "q2");
    assert_eq!(
        list("from:maya subject:quote")["rows"][0]["searchMatch"]["earlier"],
        false
    );
    assert_eq!(
        list("file:print")["rows"][0]["searchMatch"]["field"],
        "filename"
    );
    let editor = run(
        &app,
        json!({"op":"beginReply","accountId":"work","threadId":"quote","mode":"reply"}),
    );
    let envelope = &editor["draft"];
    let original = run(
        &app,
        json!({"op":"replySource","accountId":"work","threadId":"quote","draftId":envelope["id"]}),
    );
    assert_eq!(original["message"]["id"], "q2");
    assert_eq!(envelope["accountId"], "work");
    assert_eq!(envelope["to"], "maya@paper.example");
}

#[test]
fn viewing_mail_marks_only_the_loaded_revisions_and_keeps_other_undo_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let key = json!({"accountId":"work","threadId":"quote"});
    let thread = || {
        run(
            &app,
            json!({"op":"thread","accountId":"work","threadId":"quote"}),
        )
    };
    let archive = run(
        &app,
        json!({"op":"mutate","keys":[{"accountId":"personal","threadId":"weekend"}],"action":{"kind":"archive"}}),
    );
    run(
        &app,
        json!({"op":"mutate","keys":[key],"action":{"kind":"read","value":false}}),
    );
    let messages = thread();
    let messages = messages.as_array().unwrap();
    assert!(messages.len() >= 2 && messages.iter().all(|m| m["unread"] == true));
    let seen = |i: usize| json!({"id": messages[i]["id"], "revision": messages[i]["revision"]});
    let mark = |items: Value| json!({"op":"markViewedRead","accountId":"work","threadId":"quote","messages":items});
    for bad in [
        json!([]),
        json!([seen(0), seen(0)]),
        json!([{"id":"","revision":"x"}]),
    ] {
        assert!(matches!(
            app.execute(request(mark(bad))),
            Err(Error::Invalid)
        ));
    }
    let stale = json!({"id": messages[1]["id"],"revision":"different"});
    assert_eq!(run(&app, mark(json!([stale])))["changed"], 0);
    let mut wrong = mark(json!([seen(0)]));
    wrong["accountId"] = json!("personal");
    wrong["threadId"] = json!("weekend");
    assert_eq!(run(&app, wrong)["changed"], 0);
    assert_eq!(thread().as_array().unwrap(), messages);

    let star = run(
        &app,
        json!({"op":"mutate","keys":[key],"action":{"kind":"star","value":true}}),
    );
    assert_eq!(star["changed"], 1);
    // The second message arrived after the first reader snapshot.
    let first = run(&app, mark(json!([seen(0)])));
    run(&app, json!({"op":"undo","receipt":star["receipt"]}));
    assert_eq!(thread()[0]["starred"], messages[0]["starred"]);
    assert_eq!(first["changed"], 1);
    let snapshot = thread();
    assert_eq!(snapshot[0]["unread"], false);
    assert_eq!(snapshot[1]["unread"], true);
    assert_eq!(run(&app, mark(json!([seen(0)])))["changed"], 0);
    run(&app, json!({"op":"undo","receipt":archive["receipt"]}));
    assert_eq!(thread(), snapshot);
    run(&app, json!({"op":"undo","receipt":first["receipt"]}));
    assert_eq!(thread().as_array().unwrap(), messages);
}

#[test]
fn partial_archive_receipt_excludes_unchanged_threads_across_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let first = json!({"accountId":"work","threadId":"quote"});
    let unchanged = json!({"accountId":"personal","threadId":"weekend"});
    let last = json!({"accountId":"personal","threadId":"renewal"});
    let archive = |keys: Value| {
        run(
            &app,
            json!({"op":"mutate","keys":keys,"action":{"kind":"archive"}}),
        )
    };
    let prior = archive(json!([unchanged]));
    assert_eq!(prior["changed"], 1);
    assert!(prior.get("changedKeys").is_none());
    let keys = json!([first, unchanged, last]);
    let partial = archive(keys.clone());
    assert_eq!(partial["changed"], 2);
    let affected = partial["changedKeys"].as_array().unwrap();
    assert_eq!(affected.len(), 2);
    assert!(affected.contains(&first) && affected.contains(&last));
    let noop = archive(keys);
    assert_eq!(noop["changed"], 0);
    assert!(noop.get("changedKeys").is_none());
    // The untouched middle entry still has a valid, independent receipt.
    run(&app, json!({"op":"undo","receipt":prior["receipt"]}));
    run(&app, json!({"op":"undo","receipt":partial["receipt"]}));
    for key in [first, unchanged, last] {
        let mail = run(
            &app,
            json!({"op":"thread","accountId":key["accountId"],"threadId":key["threadId"]}),
        );
        assert_eq!(mail[0]["folder"], "inbox");
    }
}
