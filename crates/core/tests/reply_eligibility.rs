use serde_json::{Value, json};
use spoke_core::{
    Engine, Error,
    model::{Account, Message, Page, Provider},
};
use spoke_store::Store;

const KEY: [u8; 32] = [87; 32];
const ME: &str = "alex@northwind.example";
const ALIAS: &str = "studio@northwind.example";
const PEER: &str = "lee@paper.example";

fn message(id: &str, from: &str, to: &[&str], cc: &[&str], reply_to: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: id.into(),
        thread_id: id.into(),
        from: from.into(),
        to: to.iter().copied().map(String::from).collect(),
        cc: cc.iter().copied().map(String::from).collect(),
        reply_to: reply_to.into(),
        subject: "Paper".into(),
        body: "Which paper?".into(),
        folder: "inbox".into(),
        at: 10,
        ..Message::default()
    }
}

fn account(provider: Provider, sample: bool) -> Account {
    Account {
        id: "work".into(),
        provider,
        email: ME.into(),
        name: "Alex".into(),
        aliases: vec![ALIAS.into()],
        signature: String::new(),
        sample,
    }
}

fn apply(store: &mut Store, messages: Vec<Message>) {
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &Page {
                messages,
                ..Page::default()
            },
            None,
        )
        .unwrap();
}

fn run(app: &Engine, request: Value) -> Value {
    app.execute(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn thread(app: &Engine, id: &str) -> Value {
    run(
        app,
        json!({"op":"thread", "accountId":"work", "threadId":id}),
    )
}

fn draft(app: &Engine, id: &str, mode: &str) -> Value {
    let mut request = json!({"op":"compose", "accountId":"work", "threadId":id, "mode":mode});
    match app.execute(serde_json::from_value(request.clone()).unwrap()) {
        Ok(draft) => draft,
        Err(Error::ChooseSender) => {
            request["sender"] = json!(ME);
            run(app, request)
        }
        Err(error) => panic!("{id}: {error}"),
    }
}

#[test]
fn thread_eligibility_matches_composer_visible_recipients() {
    let sender = "maya@paper.example";
    let cases = [
        (message("direct", sender, &[ME], &[], ""), false),
        (message("to-peer", sender, &[ME, PEER], &[], ""), true),
        (
            message("cc-peer", sender, &[ME], &[PEER, "LEE@PAPER.EXAMPLE"], ""),
            true,
        ),
        (
            message(
                "duplicates",
                sender,
                &[ME],
                &[sender, "MAYA@PAPER.EXAMPLE"],
                "",
            ),
            false,
        ),
        (
            message(
                "own-addresses",
                sender,
                &[ME, ALIAS],
                &["ALEX@NORTHWIND.EXAMPLE", ALIAS],
                "",
            ),
            false,
        ),
        (message("reply-to", sender, &[ME], &[], PEER), false),
        (
            message("reply-to-adds-from", sender, &[ME], &[sender], PEER),
            true,
        ),
        (
            message(
                "reply-to-list",
                sender,
                &[ME],
                &[sender, PEER],
                "maya@paper.example, LEE@paper.example",
            ),
            false,
        ),
        (message("self-to", ME, &[PEER], &[], ""), false),
        (message("self-many-to", ME, &[PEER, sender], &[], ""), false),
        (message("self-cc", ME, &[PEER], &[sender], ""), true),
        (
            message("self-duplicate", ME, &[PEER], &["LEE@PAPER.EXAMPLE"], ""),
            false,
        ),
        (
            message("alias-authored", ALIAS, &[PEER], &[sender], ""),
            true,
        ),
        (
            message("alias-reply-to", ALIAS, &[PEER], &[], sender),
            false,
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Imap, true)).unwrap();
    let mut messages: Vec<_> = cases.iter().map(|(message, _)| message.clone()).collect();
    let mut hidden = message("hidden", sender, &[ME], &[], "");
    hidden.bcc = vec!["hidden@paper.example".into()];
    messages.push(hidden);
    let mut blind_copy = message("blind-copy", sender, &[PEER], &[], "");
    blind_copy.bcc = vec![ALIAS.into(), "hidden@paper.example".into()];
    messages.push(blind_copy);
    apply(&mut store, messages);
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();

    for (message, expected) in cases {
        let reader = thread(&app, &message.id);
        assert_eq!(reader[0]["canReplyAll"], expected, "{}", message.id);
        let reply = draft(&app, &message.id, "reply");
        let all = draft(&app, &message.id, "replyAll");
        assert_eq!(reply["to"], all["to"]);
        assert_eq!(!all["cc"].as_str().unwrap().is_empty(), expected);
        assert_eq!(reply["bcc"], "");
        assert_eq!(all["bcc"], "");
        assert!(reply.get("canReplyAll").is_none());
        assert!(all.get("canReplyAll").is_none());
    }
    for (id, expected) in [("hidden", false), ("blind-copy", true)] {
        assert_eq!(thread(&app, id)[0]["canReplyAll"], expected);
        let all = draft(&app, id, "replyAll");
        assert_eq!(all["bcc"], "");
        assert!(!all["to"].as_str().unwrap().contains("hidden@"));
        assert!(!all["cc"].as_str().unwrap().contains("hidden@"));
    }
    drop(app);
    let store = Store::open(dir.path(), &KEY).unwrap();
    let saved = store.mailbox("work").unwrap().message("to-peer").unwrap();
    assert!(
        serde_json::to_value(saved)
            .unwrap()
            .get("canReplyAll")
            .is_none()
    );
}

#[test]
fn only_latest_non_draft_is_actionable_in_thread_response() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Imap, true)).unwrap();
    let mut older = message("older", "maya@paper.example", &[ME, PEER], &[], "");
    older.thread_id = "conversation".into();
    let mut latest = older.clone();
    latest.id = "latest".into();
    latest.at = 20;
    let mut unsent = latest.clone();
    unsent.id = "unsent".into();
    unsent.at = 30;
    unsent.folder = "drafts".into();
    let mut draft_only = unsent.clone();
    draft_only.id = "draft-only".into();
    draft_only.thread_id = "draft-only".into();
    apply(&mut store, vec![older, latest, unsent, draft_only]);
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let response = thread(&app, "conversation");
    assert_eq!(response[0]["canReplyAll"], false);
    assert_eq!(response[1]["canReplyAll"], true);
    assert_eq!(response[2]["canReplyAll"], false);
    assert_eq!(thread(&app, "draft-only")[0]["canReplyAll"], false);
}

#[test]
fn primary_history_and_sent_copy_evidence_match_composer() {
    let new = "alex@studio.example";
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Graph, false)).unwrap();
    let old_recipient = message("old-recipient", "maya@paper.example", &[ME], &[], "");
    let old_with_peer = message("old-with-peer", "maya@paper.example", &[ME], &[PEER], "");
    let ambiguous = message("ambiguous", ME, &[ME, PEER], &[], "");
    let mut sent = message("sent", ME, &[PEER], &[], "");
    sent.folder = "sent".into();
    sent.internet_id = "sent@northwind.example".into();
    let mut copy = sent.clone();
    copy.id = "filed-copy".into();
    copy.folder = "archive".into();
    copy.at = 20;
    let recycled = message("recycled", new, &[new, PEER], &[], "");
    let mut new_owner = message("new-owner", "maya@paper.example", &[new], &[ME], "");
    new_owner.at = i64::MAX / 2;
    let mut authored = message("current-authored", new, &[PEER], &[], "");
    authored.at = i64::MAX / 2;
    apply(
        &mut store,
        vec![
            old_recipient,
            old_with_peer,
            ambiguous,
            sent,
            copy,
            recycled,
            new_owner,
            authored,
        ],
    );
    store.change_primary("work", ME, new).unwrap();
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    for (id, expected) in [
        ("old-recipient", false),
        ("old-with-peer", true),
        ("ambiguous", false),
        ("sent", false),
        ("recycled", true),
        ("new-owner", true),
        ("current-authored", false),
    ] {
        let response = thread(&app, id);
        assert_eq!(
            response.as_array().unwrap().last().unwrap()["canReplyAll"],
            expected,
            "{id}"
        );
        let all = run(
            &app,
            json!({"op":"compose", "accountId":"work", "threadId":id,
            "mode":"replyAll", "sender":new}),
        );
        assert_eq!(!all["cc"].as_str().unwrap().is_empty(), expected, "{id}");
        if id != "new-owner" {
            assert!(!all["cc"].as_str().unwrap().contains(ME));
        }
    }
}

#[test]
fn gmail_uses_selected_send_as_and_sent_labels_without_copying_hidden_recipients() {
    let shared = "support@northwind.example";
    let sender = "maya@paper.example";
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Gmail, false)).unwrap();
    store
        .mailbox("work")
        .unwrap()
        .set_gmail_senders(ME, vec![shared.into()], 100)
        .unwrap();
    let direct = message("shared-direct", sender, &[shared], &[], "");
    let group = message("shared-group", sender, &[shared], &[PEER], "");
    let ambiguous = message("shared-ambiguous", sender, &[shared, ME], &[], "");
    let mut sent = message("shared-sent", shared, &[PEER], &[], "");
    sent.labels = vec!["SENT".into()];
    sent.bcc = vec!["hidden@paper.example".into()];
    apply(&mut store, vec![direct, group, ambiguous, sent]);
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    for (id, expected) in [
        ("shared-direct", false),
        ("shared-group", true),
        ("shared-ambiguous", true),
        ("shared-sent", false),
    ] {
        assert_eq!(thread(&app, id)[0]["canReplyAll"], expected, "{id}");
        let all = draft(&app, id, "replyAll");
        assert_eq!(!all["cc"].as_str().unwrap().is_empty(), expected, "{id}");
        assert_eq!(all["bcc"], "");
        assert!(!all["cc"].as_str().unwrap().contains("hidden@"));
    }
}

#[test]
fn reply_to_excludes_older_identities_without_redirecting_to_from() {
    let new = "alex@studio.example";
    let from = "maya@paper.example";
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Graph, false)).unwrap();
    let old = message("old", from, &[ME], &[], ME);
    let mut mixed = message(
        "mixed",
        from,
        &[ME, PEER],
        &["LEE@PAPER.EXAMPLE", from, "MAYA@PAPER.EXAMPLE"],
        r#""Alex, Work" <ALEX@NORTHWIND.EXAMPLE>; lee@paper.example"#,
    );
    mixed.bcc = vec!["hidden@paper.example".into()];
    let mut recent = message("recent", from, &[new], &[], ME);
    recent.at = i64::MAX / 2;
    apply(&mut store, vec![old, mixed, recent]);
    store.change_primary("work", ME, new).unwrap();
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();

    for (id, to, cc) in [("old", "", ""), ("mixed", PEER, from), ("recent", ME, "")] {
        assert_eq!(thread(&app, id)[0]["canReplyAll"], !cc.is_empty());
        for mode in ["reply", "replyAll"] {
            let reply = run(
                &app,
                json!({"op":"compose", "accountId":"work", "threadId":id,
                    "mode":mode, "sender":new}),
            );
            assert_eq!(reply["to"], to, "{id} {mode}");
            assert_eq!(reply["cc"], if mode == "replyAll" { cc } else { "" });
            assert_eq!(reply["bcc"], "");
        }
    }
}

#[test]
fn sent_reply_excludes_the_selected_gmail_sender_but_keeps_another_accounts_alias() {
    let shared = "support@northwind.example";
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store.register(account(Provider::Gmail, false)).unwrap();
    store
        .register(Account {
            id: "other".into(),
            email: "other@paper.example".into(),
            aliases: vec![PEER.into()],
            ..account(Provider::Imap, true)
        })
        .unwrap();
    store
        .mailbox("work")
        .unwrap()
        .set_gmail_senders(ME, vec![shared.into()], 100)
        .unwrap();
    let mut sent = message(
        "sent",
        ME,
        &["SUPPORT@northwind.example", PEER, "LEE@PAPER.EXAMPLE"],
        &[
            shared,
            ME,
            ALIAS,
            PEER,
            "maya@paper.example",
            "MAYA@paper.example",
        ],
        "",
    );
    sent.labels = vec!["SENT".into()];
    sent.bcc = vec!["hidden@paper.example".into()];
    apply(&mut store, vec![sent]);
    drop(store);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    for mode in ["reply", "replyAll"] {
        let reply = run(
            &app,
            json!({"op":"compose", "accountId":"work", "threadId":"sent",
                "mode":mode, "sender":shared}),
        );
        assert_eq!(reply["to"], PEER);
        let cc = if mode == "replyAll" {
            "maya@paper.example"
        } else {
            ""
        };
        assert_eq!(reply["cc"], cc);
        assert_eq!(reply["bcc"], "");
    }
}
