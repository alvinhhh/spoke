//! Connected-mailbox command regressions using fictional mail in temporary encrypted stores.
//! Model replies are supplied by these tests; no provider, model, or send transport is called.
use serde_json::{Value, json};
use spoke_core::{
    Engine, Error,
    model::{Account, Message, Page, Provider},
};
use spoke_store::Store;

const KEY: [u8; 32] = [0x73; 32];
const CONTACT: &str = "maya@paper.example";
const INSTRUCTION: &str = "Reply asking whether they can hold the corrected quote through Friday.";
const REPLY: &str = "Can you hold the USD 650 quote through Friday?";

struct Mailboxes {
    app: Engine,
    dir: tempfile::TempDir,
}

impl Mailboxes {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut store = Store::open(dir.path(), &KEY).unwrap();
            for (id, provider, old, corrected, greeting) in [
                ("studio", Provider::Gmail, 800, 650, "Hey Maya"),
                ("home", Provider::Graph, 1900, 1350, "Hello Maya"),
            ] {
                let email = format!("robin-{id}@post.example");
                store
                    .register(Account {
                        id: id.into(),
                        provider,
                        email: email.clone(),
                        name: "Robin".into(),
                        aliases: vec![],
                        signature: format!("Robin ({id})"),
                        sample: false,
                    })
                    .unwrap();
                let incoming = |message_id: &str, body: String, at| Message {
                    account_id: id.into(),
                    id: message_id.into(),
                    thread_id: "quote".into(),
                    internet_id: format!("{message_id}-{id}@paper.example"),
                    from: CONTACT.into(),
                    sender_name: "Maya Patel".into(),
                    to: vec![email.clone()],
                    subject: "Revised quote for the print run".into(),
                    body,
                    at,
                    folder: "inbox".into(),
                    revision: "1".into(),
                    ..Default::default()
                };
                let messages = vec![
                    incoming(
                        "estimate",
                        format!("The first estimate for 400 copies is USD {old}."),
                        1_800_000_000,
                    ),
                    incoming(
                        "correction",
                        format!(
                            "A correction to my earlier note. The new quote is USD {corrected} for 400 copies. Can you confirm?"
                        ),
                        1_800_000_060,
                    ),
                    Message {
                        account_id: id.into(),
                        id: "greeting".into(),
                        thread_id: "previous".into(),
                        from: email,
                        to: vec![CONTACT.into()],
                        subject: "Previous print run".into(),
                        body: format!("{greeting},\n\nThanks for the proofs."),
                        folder: "sent".into(),
                        at: 1_799_999_000,
                        revision: "1".into(),
                        ..Default::default()
                    },
                ];
                store
                    .mailbox_mut(id)
                    .unwrap()
                    .apply(
                        &Page {
                            messages,
                            ..Default::default()
                        },
                        None,
                    )
                    .unwrap();
            }
        }
        let app = Engine::open_connected(dir.path(), &KEY).unwrap();
        Self { app, dir }
    }

    fn restart(self, between: impl FnOnce(&mut Store)) -> Self {
        let Self { app, dir } = self;
        drop(app);
        {
            let mut store = Store::open(dir.path(), &KEY).unwrap();
            between(&mut store);
        }
        let app = Engine::open_connected(dir.path(), &KEY).unwrap();
        Self { app, dir }
    }

    fn call(&self, input: Value) -> Result<Value, Error> {
        self.app.execute(serde_json::from_value(input).unwrap())
    }

    #[track_caller]
    fn ok(&self, input: Value) -> Value {
        self.call(input).unwrap()
    }

    fn reply(&self, account: &str) -> Value {
        self.ok(json!({"op":"compose","mode":"reply","accountId":account,"threadId":"quote"}))
    }

    fn templates(&self, account: &str, enabled: bool) {
        self.ok(json!({"op":"setLocalAI","accountId":account,"enabled":enabled}));
    }

    fn model(&self, account: &str, enabled: bool) {
        self.ok(
            json!({"op":"deviceModel","action":"consent","accountId":account,"enabled":enabled}),
        );
    }

    fn suggest(&self, draft: &Value) -> Value {
        self.ok(
            json!({"op":"suggest","accountId":draft["accountId"],"threadId":"quote",
            "draft":draft,"instruction":INSTRUCTION}),
        )
    }

    #[track_caller]
    fn unchanged(&self, drafts: Value) {
        assert_eq!(self.ok(json!({"op":"drafts"})), drafts);
        assert_eq!(self.ok(json!({"op":"outbox"})), json!([]));
        for account in ["studio", "home"] {
            let sent = self.ok(json!({"op":"list","accountId":account,"view":"sent","limit":20}));
            assert_eq!(sent["rows"].as_array().unwrap().len(), 1);
        }
    }
}

fn begin(draft: &Value) -> Value {
    json!({"op":"deviceModel","action":"begin","accountId":draft["accountId"],
        "draft":draft,"task":"write","instruction":INSTRUCTION})
}

fn finish(request: &Value, draft: &Value, text: &str) -> Value {
    json!({"op":"deviceModel","action":"finish","accountId":draft["accountId"],
        "requestId":request["requestId"],"draft":draft,"text":text})
}

fn check(proposal: &Value, draft: &Value) -> Value {
    json!({"op":"deviceModel","action":"check","accountId":draft["accountId"],
        "proposalId":proposal["proposalId"],"draft":draft})
}

#[test]
fn corrections_and_citations_stay_in_their_connected_mailbox_with_colliding_ids() {
    let mail = Mailboxes::new();
    let accounts = mail.ok(json!({"op":"accounts"}));
    assert_eq!(accounts.as_array().unwrap().len(), 2);
    assert!(
        accounts
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["sample"] == false)
    );

    for (account, price, excluded) in [
        ("studio", "USD 650", ["USD 800", "USD 1350"]),
        ("home", "USD 1350", ["USD 1900", "USD 650"]),
    ] {
        mail.templates(account, true);
        let summary = mail.ok(json!({"op":"summary","accountId":account,"threadId":"quote"}));
        assert!(summary["text"].as_str().unwrap().contains(price));
        assert_eq!(summary["sourceIds"], json!(["correction"]));
        for fact in summary["facts"].as_array().unwrap() {
            assert_eq!(fact["source"]["accountId"], account);
            assert_eq!(fact["source"]["threadId"], "quote");
            assert_eq!(fact["source"]["messageId"], "correction");
            assert!(fact["sender"].as_str().unwrap().contains(CONTACT));
        }
        let draft = mail.reply(account);
        let proposal = mail.suggest(&draft);
        assert!(proposal["message"].as_str().unwrap().contains(price));
        assert_eq!(proposal["sourceIds"], json!(["correction"]));
        for text in [&summary["text"], &proposal["message"]] {
            assert!(
                excluded
                    .iter()
                    .all(|old| !text.as_str().unwrap().contains(old))
            );
        }
        mail.ok(json!({"op":"checkSuggestion","accountId":account,
            "proposalId":proposal["proposalId"],"draft":draft}));
    }
    mail.unchanged(json!([]));
}

#[test]
fn accepting_a_connected_template_saves_only_its_draft_and_never_queues_mail() {
    let mail = Mailboxes::new();
    mail.templates("studio", true);
    mail.templates("home", true);
    let mut home = mail.reply("home");
    home["body"] = json!("Leave this separate conversation alone.");
    home["revision"] = json!(1);
    mail.ok(json!({"op":"save","draft":home}));
    let studio = mail.reply("studio");
    let proposal = mail.suggest(&studio);
    mail.unchanged(json!([home]));

    assert_eq!(
        mail.call(
            json!({"op":"applySuggestion","accountId":"home","draft":home,
            "proposalId":proposal["proposalId"]})
        ),
        Err(Error::Unavailable)
    );
    let accepted = mail.ok(
        json!({"op":"applySuggestion","accountId":"studio","draft":studio,
        "proposalId":proposal["proposalId"]}),
    );
    assert_eq!(accepted["id"], studio["id"]);
    assert_eq!(accepted["accountId"], "studio");
    assert_eq!(accepted["to"], studio["to"]);
    assert_eq!(accepted["body"], proposal["text"]);
    assert_eq!(accepted["revision"], 1);
    for (account, expected) in [("studio", &accepted), ("home", &home)] {
        assert_eq!(
            mail.ok(json!({"op":"drafts","accountId":account})),
            json!([expected])
        );
    }
    assert_eq!(
        mail.call(
            json!({"op":"applySuggestion","accountId":"studio","draft":accepted,
            "proposalId":proposal["proposalId"]})
        ),
        Err(Error::Unavailable)
    );
    assert_eq!(mail.ok(json!({"op":"outbox"})), json!([]));
    let mail = mail.restart(|_| {});
    assert_eq!(
        mail.ok(json!({"op":"drafts","accountId":"studio"})),
        json!([accepted])
    );
    assert_eq!(
        mail.ok(json!({"op":"drafts","accountId":"home"})),
        json!([home])
    );
    assert_eq!(mail.ok(json!({"op":"outbox"})), json!([]));
}

#[test]
fn model_text_cannot_follow_a_shared_contact_to_the_other_connected_account() {
    let mail = Mailboxes::new();
    for account in ["studio", "home"] {
        mail.model(account, true);
    }
    let studio = mail.reply("studio");
    let home = mail.reply("home");
    assert_eq!(studio["to"], home["to"]);
    let request = mail.ok(begin(&studio));
    let other = mail.ok(begin(&home));
    assert_eq!(request["sourceIds"], json!(["estimate", "correction"]));
    assert_eq!(request["sources"][1]["id"], "correction");
    assert!(
        request["sources"][1]["text"]
            .as_str()
            .unwrap()
            .contains("USD 650")
    );
    assert!(!request["prompt"].as_str().unwrap().contains("1350"));
    assert!(!other["prompt"].as_str().unwrap().contains("USD 650"));
    assert_eq!(
        mail.call(finish(&request, &home, REPLY)),
        Err(Error::Unavailable)
    );
    mail.ok(
        json!({"op":"deviceModel","action":"cancel","accountId":"home","id":request["requestId"]}),
    );

    let proposal = mail.ok(finish(&request, &studio, REPLY));
    assert_eq!(proposal["warnings"], json!([]));
    assert_eq!(mail.call(check(&proposal, &home)), Err(Error::Unavailable));
    let accepted = mail.ok(check(&proposal, &studio));
    assert_eq!(accepted["accountId"], "studio");
    assert_eq!(accepted["id"], studio["id"]);
    assert_eq!(accepted["body"], proposal["text"]);
    assert!(
        accepted["body"]
            .as_str()
            .unwrap()
            .ends_with("Robin (studio)")
    );
    assert_eq!(
        mail.call(check(&proposal, &studio)),
        Err(Error::Unavailable)
    );
    mail.unchanged(json!([]));

    let proposal = mail.ok(finish(&other, &home, "Can you hold USD 1350?"));
    mail.ok(check(&proposal, &home));
    mail.unchanged(json!([]));
    mail.ok(json!({"op":"save","draft":accepted}));
    mail.unchanged(json!([accepted]));
}

#[test]
fn late_model_text_cannot_replace_a_connected_draft_saved_in_another_window() {
    let mail = Mailboxes::new();
    mail.model("studio", true);
    mail.model("home", true);
    let original = mail.reply("studio");
    let home = mail.reply("home");
    let waiting = mail.ok(begin(&original));
    let independent = mail.ok(begin(&home));
    let mut edited = original.clone();
    edited["body"] = json!("Please wait for the revised artwork.");
    edited["revision"] = json!(1);
    mail.ok(json!({"op":"save","draft":edited}));

    assert_eq!(
        mail.call(finish(&waiting, &original, REPLY)),
        Err(Error::Conflict)
    );
    assert_eq!(
        mail.call(finish(&waiting, &original, REPLY)),
        Err(Error::Unavailable)
    );
    let proposal = mail.ok(finish(&independent, &home, "Let me review the quote."));
    mail.ok(check(&proposal, &home));
    mail.unchanged(json!([edited]));
}

#[test]
fn disabled_failed_cancelled_and_revoked_model_work_preserves_manual_connected_drafts() {
    let mail = Mailboxes::new();
    let mut draft = mail.reply("studio");
    draft["body"] = json!("I need to review the proof first.");
    draft["revision"] = json!(1);
    mail.ok(json!({"op":"save","draft":draft}));
    assert_eq!(mail.call(begin(&draft)), Err(Error::Denied));
    mail.templates("studio", true);
    assert_eq!(mail.call(begin(&draft)), Err(Error::Denied));
    mail.model("studio", true);

    let failed = mail.ok(begin(&draft));
    assert_eq!(mail.call(finish(&failed, &draft, "")), Err(Error::Invalid));
    assert_eq!(
        mail.call(finish(&failed, &draft, REPLY)),
        Err(Error::Unavailable)
    );
    let cancelled = mail.ok(begin(&draft));
    mail.ok(json!({"op":"deviceModel","action":"cancel","accountId":"studio","id":cancelled["requestId"]}));
    assert_eq!(
        mail.call(finish(&cancelled, &draft, REPLY)),
        Err(Error::Unavailable)
    );

    let revoked = mail.ok(begin(&draft));
    mail.model("studio", false);
    assert_eq!(
        mail.call(finish(&revoked, &draft, REPLY)),
        Err(Error::Denied)
    );
    mail.model("studio", true);
    assert_eq!(
        mail.call(finish(&revoked, &draft, REPLY)),
        Err(Error::Unavailable)
    );
    mail.templates("studio", false);
    assert_eq!(
        mail.call(json!({"op":"summary","accountId":"studio","threadId":"quote"})),
        Err(Error::Denied)
    );
    let mut edited = draft.clone();
    edited["revision"] = json!(2);
    edited["body"] = json!("Please send the revised proof before we discuss price.");
    mail.ok(json!({"op":"save","draft":edited}));
    mail.unchanged(json!([edited]));
}

#[test]
fn a_same_revision_provider_body_refresh_invalidates_only_its_own_pending_suggestion() {
    let mail = Mailboxes::new();
    for account in ["studio", "home"] {
        mail.templates(account, true);
    }
    let mut studio = mail.reply("studio");
    studio["revision"] = json!(1);
    studio["body"] = json!("Let me check with the studio.");
    mail.ok(json!({"op":"save","draft":studio}));
    let home = mail.reply("home");
    let stale = mail.suggest(&studio);
    let independent = mail.suggest(&home);
    let mail = mail.restart(|store| {
        let mailbox = store.mailbox_mut("studio").unwrap();
        let mut correction = mailbox.message("correction").unwrap();
        assert_eq!(correction.revision, "1");
        correction.body = correction.body.replace("USD 650", "USD 725");
        mailbox
            .apply(
                &Page {
                    messages: vec![correction],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    });

    for op in ["checkSuggestion", "applySuggestion"] {
        assert_eq!(
            mail.call(json!({"op":op,"accountId":"studio","draft":studio,
            "proposalId":stale["proposalId"]})),
            Err(Error::Conflict)
        );
    }
    mail.ok(
        json!({"op":"checkSuggestion","accountId":"home","draft":home,
        "proposalId":independent["proposalId"]}),
    );
    let fresh = mail.suggest(&studio);
    assert!(fresh["message"].as_str().unwrap().contains("USD 725"));
    assert!(!fresh["message"].as_str().unwrap().contains("USD 650"));
    assert_eq!(fresh["sourceIds"], json!(["correction"]));
    mail.unchanged(json!([studio]));
}

#[test]
fn connected_style_needs_explicit_examples_and_stays_with_its_account_after_restart() {
    let mail = Mailboxes::new();
    let learn = |account: &str, ids: Value, consent: bool| {
        json!({"op":"style","accountId":account,
        "messageIds":ids,"recipient":CONTACT,"consent":consent})
    };
    let style = |account: &str| json!({"op":"getStyle","accountId":account});
    assert_eq!(mail.ok(style("studio")), Value::Null);
    assert_eq!(
        mail.call(learn("studio", json!(["greeting"]), true)),
        Err(Error::Denied)
    );
    for account in ["studio", "home"] {
        mail.templates(account, true);
    }
    assert_eq!(
        mail.call(learn("studio", json!(["greeting"]), false)),
        Err(Error::Denied)
    );
    assert_eq!(
        mail.call(learn("studio", json!(["correction"]), true)),
        Err(Error::WrongAccount)
    );
    assert_eq!(mail.ok(style("studio")), Value::Null);
    let learned = mail.ok(learn("studio", json!(["greeting"]), true));
    assert_eq!(learned["greeting"], "hey");
    assert_eq!(mail.ok(style("home")), Value::Null);
    assert_eq!(
        mail.call(json!({"op":"editStyle","accountId":"home","profile":learned})),
        Err(Error::WrongAccount)
    );
    let home_style = mail.ok(learn("home", json!(["greeting"]), true));
    assert_eq!(home_style["greeting"], "hello");

    let mail = mail.restart(|_| {});
    for (account, greeting) in [("studio", "Hey,\n\n"), ("home", "Hello,\n\n")] {
        let proposal = mail.suggest(&mail.reply(account));
        assert!(proposal["message"].as_str().unwrap().starts_with(greeting));
    }
    mail.templates("studio", false);
    assert_eq!(mail.ok(style("studio")), Value::Null);
    assert_eq!(mail.ok(style("home"))["greeting"], "hello");
    mail.templates("studio", true);
    let proposal = mail.suggest(&mail.reply("studio"));
    assert!(!proposal["message"].as_str().unwrap().starts_with("Hey,"));
    mail.unchanged(json!([]));
}
