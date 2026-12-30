use super::*;
use crate::{Account, View, apply_schema};
use spoke_model::{Mutation, Page, Provider};
use std::sync::{Arc, atomic::AtomicBool};

const NOW: i64 = 2_000_000;

fn mailbox() -> Mailbox {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
        .unwrap();
    apply_schema(&db).unwrap();
    Mailbox {
        checkpoints: None,
        account: Account {
            id: "work".into(),
            provider: Provider::Graph,
            email: "me@example.test".into(),
            name: "Alex".into(),
            aliases: vec![],
            signature: String::new(),
            sample: true,
        },
        generation: random_id(),
        db,
    }
}

fn mail(id: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: id.into(),
        thread_id: format!("t-{id}"),
        subject: "Receipt from Alice".into(),
        from: "alice@example.test".into(),
        sender_name: "Alice".into(),
        cc: vec!["me@example.test".into()],
        folder: "inbox".into(),
        at: 1000,
        ..Message::default()
    }
}

fn ingest(m: &mut Mailbox, messages: Vec<Message>) -> Result<()> {
    m.apply(
        &Page {
            messages,
            ..Page::default()
        },
        None,
    )?;
    Ok(())
}

fn run(m: &Mailbox, v: Value) -> Value {
    m.rules(serde_json::from_value(v).unwrap(), NOW).unwrap()
}

fn search(m: &Mailbox, query: &str) -> usize {
    m.list(View::All, query, NOW, 200, Arc::new(AtomicBool::new(false)))
        .unwrap()
        .len()
}

#[test]
fn future_only_with_explicit_enable_edit_delete_and_atomic_ingest() {
    let mut m = mailbox();
    let initial = run(&m, json!({"action":"list"}));
    assert_eq!(initial["rules"], json!([]));
    assert_eq!(initial["suggestions"].as_array().unwrap().len(), 3);
    let saved = run(
        &m,
        json!({"action":"save","rule":initial["suggestions"][1]}),
    );
    let mut rule = saved["rule"].clone();
    assert_eq!(rule["enabled"], false);
    ingest(&mut m, vec![mail("old")]).unwrap();
    rule["enabled"] = json!(true);
    run(&m, json!({"action":"save","rule":rule}));
    let mut bad = mail("bad");
    bad.account_id = "other".into();
    assert_eq!(
        ingest(&mut m, vec![mail("rollback"), bad]),
        Err(Error::WrongAccount)
    );
    assert_eq!(m.count().unwrap(), 1);
    assert_eq!(
        m.db.query_row("SELECT count(*) FROM local_labels", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    ingest(&mut m, vec![mail("old"), mail("new")]).unwrap();
    assert_eq!(search(&m, "label:receipts"), 1);
    assert_eq!(
        run(&m, json!({"action":"labels","threadId":"t-old"}))["messages"][0]["labels"],
        json!([])
    );
    assert_eq!(m.message("new").unwrap().labels, Vec::<String>::new());
    assert_eq!(m.message("new").unwrap().folder, "inbox");
    assert_eq!(run(&m, json!({"action":"list"}))["rules"], json!([rule]));
    run(&m, json!({"action":"delete","id":rule["id"]}));
    ingest(&mut m, vec![mail("after")]).unwrap();
    assert_eq!(search(&m, "label:receipts"), 1);
    assert_eq!(
        m.db.query_row("SELECT count(*) FROM changes", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn literal_conditions_must_all_match_and_invalid_conditions_fail_closed() {
    let rule = Rule {
        label: "Travel".into(),
        domain: Some("Example.Test".into()),
        recipient: Some("ME@example.test".into()),
        subject: Some("TRIP [1]%".into()),
        has_attachment: Some(true),
        ..Rule::default()
    }
    .checked()
    .unwrap();
    let to = vec!["me@example.test".to_owned()];
    let subject = "Next trip [1]% of fare";
    let from = "a@EXAMPLE.test";
    assert!(rule.matches(from, &to, &[], subject, true));
    assert!(rule.matches(from, &[], &to, subject, true));
    assert!(!rule.matches("a@sub.example.test", &to, &[], subject, true));
    assert!(!rule.matches("a@badexample.test", &to, &[], subject, true));
    assert!(!rule.matches(from, &[], &[], subject, true));
    assert!(!rule.matches(from, &to, &[], "Trip 1% of fare", true));
    assert!(!rule.matches(from, &to, &[], subject, false));
    for invalid in [
        json!({"label":"All"}),
        json!({"label":"Bad","domain":"*.example.test"}),
        json!({"label":"A","sender":"x@y.com","domain":"y.com"}),
        json!({"label":"A","sender":"bad@x@y.com"}),
        json!({"label":"A","recipient":"me"}),
        json!({"label":"\n","subject":"test"}),
    ] {
        assert!(
            serde_json::from_value::<Rule>(invalid)
                .unwrap()
                .checked()
                .is_err()
        );
    }
    assert!(
        serde_json::from_value::<RulesCommand>(json!({
            "action":"save","rule":{"label":"A","domain":"example.test","regex":".*"}
        }))
        .is_err()
    );
}

#[test]
fn reviewed_page_is_bounded_all_or_nothing_and_does_not_include_future_matches() {
    let mut m = mailbox();
    let messages = (0..102).map(|n| mail(&format!("{n:03}"))).collect();
    ingest(&mut m, messages).unwrap();
    let rule = json!({"label":"My receipts","sender":"ALICE@example.test",
        "recipient":"me@example.test","hasAttachment":false,"subject":"receipt"});
    let preview = json!({"action":"preview","rule":rule});
    let page = run(&m, preview.clone());
    assert_eq!(page["hasMore"], true);
    assert_eq!(page["matches"].as_array().unwrap().len(), 100);
    assert_eq!(page["matches"][0]["messageId"], "101");
    assert_eq!(page["matches"][0]["sender"], "alice@example.test");
    assert_eq!(search(&m, "label:\"My receipts\""), 0);
    let apply = |ids: Value| {
        serde_json::from_value::<RulesCommand>(json!({
            "action":"apply","rule":rule,"messageIds":ids
        }))
        .unwrap()
    };
    assert_eq!(
        m.rules(apply(json!(["101", "000"])), NOW),
        Err(Error::Conflict)
    );
    assert_eq!(
        m.rules(apply(json!(["101", "101"])), NOW),
        Err(Error::Invalid)
    );
    assert_eq!(search(&m, "label:\"My receipts\""), 0);
    let mut changed = mail("100");
    changed.cc.clear();
    ingest(&mut m, vec![changed]).unwrap();
    assert_eq!(
        m.rules(apply(json!(["101", "100"])), NOW),
        Err(Error::Conflict)
    );
    let result = m.rules(apply(json!(["101", "099"])), NOW).unwrap();
    assert_eq!(result["count"], 2);
    assert_eq!(search(&m, "label:\"MY RECEIPTS\""), 2);
    assert_eq!(run(&m, preview)["hasMore"], false);
    ingest(&mut m, vec![mail("later")]).unwrap();
    assert_eq!(search(&m, "label:\"My receipts\""), 2);
    assert_eq!(run(&m, json!({"action":"list"}))["rules"], json!([]));
}

#[test]
fn exceptions_survive_refresh_and_uid_change_and_undo_preserves_later_choices() {
    let mut m = mailbox();
    let mut one = mail("one");
    one.labels = vec!["Provider".into()];
    ingest(&mut m, vec![one.clone(), mail("two"), mail("three")]).unwrap();
    let rule = json!({"label":"Receipts","domain":"example.test","enabled":true});
    let result = run(
        &m,
        json!({"action":"apply","rule":rule,"messageIds":["one","two","three"]}),
    );
    run(&m, json!({"action":"save","rule":rule}));
    for id in ["one", "two"] {
        let remove = json!({"action":"remove","messageId":id,"label":"receipts"});
        assert_eq!(run(&m, remove.clone())["changed"], true);
        assert_eq!(run(&m, remove)["changed"], false);
    }
    run(
        &m,
        json!({"action":"restore","messageId":"two","label":"Receipts"}),
    );
    observe(&m.db, &one).unwrap();
    ingest(&mut m, vec![one.clone(), mail("four")]).unwrap();
    assert_eq!(search(&m, "label:Receipts"), 3);
    assert_eq!(search(&m, "label:Provider"), 1);
    assert_eq!(m.message("one").unwrap().labels, one.labels);
    assert_eq!(
        run(&m, json!({"action":"preview","rule":rule}))["matches"],
        json!([])
    );
    m.db.execute("UPDATE messages SET uid='moved' WHERE uid='one'", [])
        .unwrap();
    apply_schema(&m.db).unwrap();
    let listed = run(&m, json!({"action":"list"}));
    assert_eq!(
        listed["undo"],
        json!([{"label":"Receipts","count":1,"receipt":result["receipt"],"at":NOW}])
    );
    let undo = json!({"action":"undo","receipt":result["receipt"]});
    assert_eq!(run(&m, undo.clone())["count"], 1);
    assert_eq!(run(&m, undo)["count"], 0);
    assert_eq!(search(&m, "label:Receipts"), 2);
    let state = run(&m, json!({"action":"labels","threadId":"t-one"}));
    assert_eq!(
        state["messages"],
        json!([{"messageId":"moved","labels":[],"exceptions":["Receipts"]}])
    );
    m.db.execute("DELETE FROM messages WHERE uid='moved'", [])
        .unwrap();
    assert_eq!(
        m.db.query_row(
            "SELECT count(*) FROM local_labels WHERE excluded=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn cleanup_checks_whole_threads_and_revalidates_before_archive() {
    let mut m = mailbox();
    let mut messages: Vec<_> = [
        "good", "mixed", "local", "remote", "star", "recent", "due", "open", "snooze", "unknown",
        "gap", "outbox", "origin",
    ]
    .into_iter()
    .map(mail)
    .collect();
    for msg in &mut messages {
        match msg.id.as_str() {
            "star" => msg.starred = true,
            "recent" => msg.at = NOW - 10,
            "unknown" => msg.at = 0,
            _ => {}
        }
    }
    let mut mixed = mail("other");
    mixed.thread_id = "t-mixed".into();
    mixed.from = "other@example.test".into();
    mixed.at -= 1;
    let mut draft = mail("draft");
    draft.thread_id = "t-remote".into();
    draft.folder = "drafts".into();
    messages.extend([mixed, draft]);
    ingest(&mut m, messages).unwrap();
    m.db.execute_batch(
        r#"INSERT INTO drafts(id,revision,payload,updated) VALUES('d',1,'{"threadId":"t-local"}',1);
           INSERT INTO drafts(id,revision,payload,updated) VALUES('reply',1,'{"threadId":null}',1);
           INSERT INTO origins VALUES('reply','t-origin','me@example.test',null,1);
           INSERT INTO reminders VALUES('r1','t-open','p',100,200,'[]','active'),
                                       ('r2','t-due','p',100,1999999,'[]','done');
           INSERT INTO recheck(uid) VALUES('gap');
           INSERT INTO outbox VALUES('o','t-outbox','s',0,'queued','i','{}',10,'me');
           UPDATE threads SET snooze=3000000 WHERE tid='t-snooze';"#,
    )
    .unwrap();
    let sender = "ALICE@example.test";
    let result = run(&m, json!({"action":"cleanup","sender":sender}));
    assert_eq!(result["matches"].as_array().unwrap().len(), 1);
    assert_eq!(result["matches"][0]["threadId"], "t-good");
    assert_eq!(result["hasMore"], false);
    assert_eq!(m.cleanup_candidates(sender, NOW).unwrap(), ["t-good"]);
    assert_eq!(m.message("good").unwrap().folder, "inbox");
    let mut new = mail("later");
    new.thread_id = "t-good".into();
    new.at = NOW;
    ingest(&mut m, vec![new]).unwrap();
    assert!(m.cleanup_candidates(sender, NOW).unwrap().is_empty());
    assert_eq!(
        m.cleanup_candidates("example.test", NOW),
        Err(Error::Invalid)
    );
}

#[test]
fn provider_and_local_labels_are_independent_and_search_binds_one_message() {
    let mut m = mailbox();
    let mut provider = mail("provider");
    provider.labels = vec!["Receipts".into()];
    let mut other = mail("other");
    other.thread_id = provider.thread_id.clone();
    other.subject = "Trip".into();
    ingest(&mut m, vec![provider, other]).unwrap();
    assert_eq!(search(&m, "label:receipts subject:trip"), 0);
    run(
        &m,
        json!({"action":"apply","rule":{"label":"Receipts","subject":"Trip"},"messageIds":["other"]}),
    );
    assert_eq!(search(&m, "label:receipts subject:trip"), 1);
    run(
        &m,
        json!({"action":"remove","messageId":"other","label":"Receipts"}),
    );
    assert_eq!(search(&m, "label:receipts subject:trip"), 0);
    assert_eq!(search(&m, "label:receipts"), 1);
}

#[test]
fn first_complete_copy_receives_rules_and_incomplete_mail_stays_out_of_preview() {
    let mut m = mailbox();
    let rule = json!({"label":"Receipts","domain":"example.test","enabled":true});
    run(&m, json!({"action":"save","rule":rule}));
    let mut pending = mail("pending");
    pending.labels.push("spoke:body-unavailable".into());
    let mut draft = mail("draft");
    draft.folder = "drafts".into();
    ingest(&mut m, vec![pending, draft]).unwrap();
    assert_eq!(search(&m, "label:Receipts"), 0);
    assert_eq!(
        run(&m, json!({"action":"preview","rule":rule}))["matches"],
        json!([])
    );
    ingest(&mut m, vec![mail("pending")]).unwrap();
    assert_eq!(search(&m, "label:Receipts"), 1);
    run(
        &m,
        json!({"action":"remove","messageId":"pending","label":"Receipts"}),
    );
    ingest(&mut m, vec![mail("pending")]).unwrap();
    assert_eq!(search(&m, "label:Receipts"), 0);
}

#[test]
fn body_recovery_preserves_bulk_undo_and_manual_exceptions() {
    let mut m = mailbox();
    let mut messages = vec![mail("undone"), mail("removed")];
    ingest(&mut m, messages.clone()).unwrap();
    let rule = json!({"label":"Receipts","domain":"example.test","enabled":true});
    let applied = run(
        &m,
        json!({"action":"apply","rule":rule,"messageIds":["undone","removed"]}),
    );
    run(
        &m,
        json!({"action":"remove","messageId":"removed","label":"Receipts"}),
    );
    let undo = json!({"action":"undo","receipt":applied["receipt"]});
    assert_eq!(run(&m, undo)["count"], 1);
    run(&m, json!({"action":"save","rule":rule}));

    // Only the third placeholder has never had a complete copy.
    messages.push(mail("new"));
    let mut placeholders = messages.clone();
    for message in &mut placeholders {
        message.labels.push("spoke:body-unavailable".into());
    }
    ingest(&mut m, placeholders.clone()).unwrap();
    apply_schema(&m.db).unwrap();
    ingest(&mut m, placeholders).unwrap();
    ingest(&mut m, messages).unwrap();
    assert_eq!(search(&m, "label:receipts"), 1);
    let page = run(&m, json!({"action":"preview","rule":rule}));
    assert_eq!(page["matches"].as_array().unwrap().len(), 1);
    assert_eq!(page["matches"][0]["messageId"], "undone");
    let removed = run(&m, json!({"action":"labels","threadId":"t-removed"}));
    assert_eq!(removed["messages"][0]["exceptions"], json!(["Receipts"]));
}

#[test]
fn cleanup_waits_for_an_older_imap_move_to_resolve() {
    let mut m = mailbox();
    m.account.provider = Provider::Imap;
    m.account.sample = false;
    let mut older = mail("imap:QXJjaGl2ZQ:1:2");
    older.internet_id = "older@example.test".into();
    older.thread_id = "t-current".into();
    older.at -= 1;
    older.folder = "archive".into();
    ingest(&mut m, vec![older.clone(), mail("current")]).unwrap();
    let sender = "alice@example.test";
    assert_eq!(m.cleanup_candidates(sender, NOW).unwrap(), ["t-current"]);

    let restore = Mutation::Move {
        folder: "inbox".into(),
    };
    m.mutate(&["t-current".into()], &restore, "restore")
        .unwrap();
    let job = m.take_pending().unwrap().unwrap();
    // Inbox UIDNEXT is known, but MOVE succeeded without a destination UID.
    m.record_move_bound(job.seq, &job.uid, "imap:SU5CT1g:1:9")
        .unwrap();
    m.complete_pending(job.seq, true, false).unwrap();
    assert!(m.cleanup_candidates(sender, NOW).unwrap().is_empty());
    let preview = run(&m, json!({"action":"cleanup","sender":sender}));
    assert_eq!(preview["matches"], json!([]));

    older.id = "imap:SU5CT1g:1:9".into();
    older.folder = "inbox".into();
    let page = Page {
        messages: vec![older],
        ..Page::default()
    };
    m.apply_sync(&page, "{}", true).unwrap();
    assert_eq!(m.cleanup_candidates(sender, NOW).unwrap(), ["t-current"]);
}

#[test]
fn cleanup_returns_only_first_hundred_threads_from_one_mailbox() {
    let mut m = mailbox();
    ingest(&mut m, (0..101).map(|n| mail(&format!("{n:03}"))).collect()).unwrap();
    let req = json!({"action":"cleanup","sender":"alice@example.test"});
    let page = run(&m, req.clone());
    assert_eq!(page["hasMore"], true);
    assert_eq!(page["matches"].as_array().unwrap().len(), 100);
    assert_eq!(page["matches"][0]["threadId"], "t-000");
    assert_eq!(
        m.cleanup_candidates("alice@example.test", NOW)
            .unwrap()
            .len(),
        100
    );
    assert_eq!(run(&mailbox(), req)["matches"], json!([]));
}
