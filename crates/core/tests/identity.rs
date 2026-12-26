//! Provider headers cannot choose the wrong account or silently change the sender.
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error, Request,
    model::{Message, Page},
};
use spoke_store::Store;
const KEY: [u8; 32] = [0x9d; 32];

fn call(app: &Engine, input: Value) -> Result<Value, Error> {
    app.execute(serde_json::from_value(input).unwrap())
}
fn fixture(to: &[&str], bcc: &[&str]) -> (tempfile::TempDir, Engine) {
    let tmp = tempfile::tempdir().unwrap();
    Engine::open(tmp.path(), &KEY)
        .unwrap()
        .execute(Request::Sample)
        .unwrap();
    let mut db = Store::open(tmp.path(), &KEY).unwrap();
    let msg = Message {
        account_id: "work".into(),
        id: "alias".into(),
        thread_id: "alias".into(),
        subject: "Demo".into(),
        body: "Attached".into(),
        folder: "inbox".into(),
        from: "maya@paper.example".into(),
        to: to.iter().copied().map(String::from).collect(),
        bcc: bcc.iter().copied().map(String::from).collect(),
        ..Default::default()
    };
    db.mailbox_mut("work")
        .unwrap()
        .apply(
            &Page {
                messages: vec![msg],
                ..Page::default()
            },
            None,
        )
        .unwrap();
    drop(db);
    let app = Engine::open(tmp.path(), &KEY).unwrap();
    (tmp, app)
}
#[test]
fn mixed_case_headers_and_forward_resolve_to_the_registered_address() {
    for (to, bcc, expected) in [
        (
            vec!["aLeX@Northwind.example"],
            vec![],
            "alex@northwind.example",
        ),
        (
            vec!["STUDIO@northwind.EXAMPLE"],
            vec![],
            "studio@northwind.example",
        ),
        (
            vec!["list@paper.example"],
            vec!["Studio@northwind.example"],
            "studio@northwind.example",
        ),
    ] {
        let (_tmp, app) = fixture(&to, &bcc);
        for mode in ["reply", "replyAll", "forward"] {
            let mut args =
                json!({"op":"compose","mode":mode,"accountId":"work","threadId":"alias"});
            let d = call(&app, args.clone()).unwrap();
            assert_eq!(
                call(&app, json!({"op":"identity","accountId":"work","draft":d})).unwrap(),
                expected
            );
            args["sender"] = json!("alex@harbor.example");
            assert_eq!(call(&app, args), Err(Error::WrongAccount));
            assert!(d["bcc"].as_str().unwrap().is_empty());
        }
    }
}
#[test]
fn ambiguous_address_requires_explicit_selection_even_when_forwarding() {
    let (_tmp, app) = fixture(&["alex@northwind.example", "studio@northwind.example"], &[]);
    for mode in ["reply", "replyAll", "forward"] {
        let mut args = json!({"op":"compose","mode":mode,"accountId":"work","threadId":"alias"});
        assert_eq!(call(&app, args.clone()), Err(Error::ChooseSender));
        args["sender"] = json!("Studio@Northwind.example");
        let d = call(&app, args).unwrap();
        assert_eq!(
            call(&app, json!({"op":"identity","accountId":"work","draft":d})).unwrap(),
            "studio@northwind.example"
        );
    }
}
#[test]
fn signature_changes_are_persistent_and_preserve_existing_drafts() {
    let (tmp, app) = fixture(&["alex@northwind.example"], &[]);
    let input = json!({"op":"compose","mode":"reply","accountId":"work","threadId":"alias"});
    let draft = call(&app, input.clone()).unwrap();
    call(&app, json!({"op":"save","draft":draft})).unwrap();
    call(
        &app,
        json!({"op":"signature","accountId":"work","text":"Regards,\r\nNorthwind"}),
    )
    .unwrap();
    drop(app);
    let app = Engine::open(tmp.path(), &KEY).unwrap();
    assert_eq!(call(&app, json!({"op":"drafts"})).unwrap(), json!([draft]));
    let next = call(&app, input).unwrap();
    assert!(
        next["body"]
            .as_str()
            .unwrap()
            .contains("Regards,\nNorthwind")
    );
    let personal = call(
        &app,
        json!({"op":"compose","accountId":"personal","mode":"new"}),
    )
    .unwrap();
    assert!(!personal["body"].as_str().unwrap().contains("Northwind"));
}

#[test]
fn draft_pages_omit_body_and_files_and_refuse_queued_edits() {
    let dir = tempfile::tempdir().unwrap();
    let app = spoke_core::Engine::open(dir.path(), &[18; 32]).unwrap();
    let call = |input| app.execute(serde_json::from_value(input).unwrap());
    call(json!({"op":"sample"})).unwrap();
    let mut draft =
        call(json!({"op":"compose","mode":"reply","accountId":"work","threadId":"quote"})).unwrap();
    draft["body"] = json!("private draft contents\n-- \nNever the signature");
    draft["cc"] = json!("review@proof.example");
    draft["bcc"] = json!("billing@proof.example");
    draft["attachments"] = json!([{"name":"test.txt","mime":"text/plain","data":"YWJjMTIz"}]);
    draft["revision"] = json!(1);
    call(json!({"op":"save","draft":draft})).unwrap();
    let rows = call(json!({"op":"draftRows","limit":1})).unwrap();
    assert_eq!(rows["rows"][0]["hasAttachments"], true);
    assert!(!rows.to_string().contains("YWJjMTIz"));
    assert!(!rows.to_string().contains("private draft contents"));
    assert!(rows["rows"][0].get("preview").is_none());
    for show in [false, true] {
        let page =
            call(json!({"op":"draftRows","accountId":"work","includePreview":show})).unwrap();
        assert_eq!(page["rows"][0]["hasCc"], true);
        assert_eq!(page["rows"][0]["hasBcc"], true);
        assert!(page["rows"][0].get("body").is_none());
        assert_eq!(
            page["rows"][0]["preview"].as_str(),
            show.then_some("private draft contents")
        );
        for hidden in [
            "Never the signature",
            "proof.example",
            "YWJjMTIz",
            "test.txt",
        ] {
            assert!(!page.to_string().contains(hidden));
        }
    }
    let personal =
        call(json!({"op":"draftRows","accountId":"personal","includePreview":true})).unwrap();
    assert_eq!(personal["rows"], json!([]));
    let open = json!({"op":"openDraft","accountId":"work","draftId":draft["id"]});
    assert_eq!(call(open.clone()).unwrap(), draft);
    assert!(call(json!({"op":"openDraft","accountId":"personal","draftId":draft["id"]})).is_err());
    call(json!({"op":"queue","draft":draft})).unwrap();
    assert!(call(open).is_err());
    assert_eq!(call(json!({"op":"draftRows"})).unwrap()["rows"], json!([]));
}

#[test]
fn mailbox_overview_keeps_pages_and_delivery_state_in_their_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let run = |input| call(&app, input).unwrap();
    run(json!({"op":"sample"}));
    for account in ["work", "personal"] {
        run(json!({"op":"saveSearch","accountId":account,"name":"Saved","query":account}));
        let mut draft = run(json!({"op":"compose","mode":"new","accountId":account}));
        draft["body"] = json!(format!("{account} unsent text"));
        draft["to"] = json!("test@example.org");
        draft["subject"] = json!(format!("{account} subject"));
        draft["revision"] = json!(1);
        run(json!({"op":"save","draft":draft}));
    }
    let both = run(json!({"op":"mailboxOverview","limit":1}));
    let next = run(json!({"op":"mailboxOverview","limit":1,"offset":1}));
    assert_eq!(both["drafts"]["more"], true);
    assert_eq!(next["drafts"]["more"], false);
    assert_ne!(
        both["drafts"]["rows"][0]["accountId"],
        next["drafts"]["rows"][0]["accountId"]
    );
    assert_eq!(both["searches"], json!({}));
    assert!(!both.to_string().contains("unsent text"));
    assert!(!next.to_string().contains("unsent text"));
    for account in ["work", "personal"] {
        assert_eq!(
            both["delivery"][account],
            run(json!({"op":"deliveryIssues","accountId":account}))
        );
        let only = run(json!({"op":"mailboxOverview","accountId":account,"includePreview":true}));
        assert_eq!(only["delivery"].as_object().unwrap().len(), 1);
        assert_eq!(only["searches"], json!({"Saved":account}));
        assert_eq!(
            only["drafts"],
            run(json!({"op":"draftRows","accountId":account,"includePreview":true}))
        );
        assert_eq!(
            only["drafts"]["rows"][0]["preview"],
            format!("{account} unsent text")
        );
        let narrowed =
            run(json!({"op":"mailboxOverview","draftAccountId":account,"includePreview":true}));
        assert_eq!(narrowed["delivery"], both["delivery"]);
        assert_eq!(narrowed["drafts"], only["drafts"]);
    }
    let rows = run(json!({"op":"draftRows","accountId":"personal"}));
    let draft =
        run(json!({"op":"openDraft","accountId":"personal","draftId":rows["rows"][0]["id"]}));
    run(json!({"op":"queue","draft":draft}));
    let batch = run(json!({"op":"mailboxOverview","draftAccountId":"work"}));
    assert_eq!(batch["outbox"], run(json!({"op":"outbox"})));
    assert_eq!(batch["outbox"][0]["accountId"], "personal");
    let work = run(json!({"op":"mailboxOverview","accountId":"work"}));
    assert_eq!(work["outbox"], json!([]));
    assert!(!work.to_string().contains("personal subject"));
    assert_eq!(
        call(
            &app,
            json!({"op":"mailboxOverview","accountId":"work","draftAccountId":"personal"})
        ),
        Err(Error::WrongAccount)
    );
    for q in [
        json!({"op":"mailboxOverview","limit":0}),
        json!({"op":"mailboxOverview","offset":10_001}),
    ] {
        assert_eq!(call(&app, q), Err(Error::Invalid));
    }
}
