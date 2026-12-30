use super::*;
use std::{sync::mpsc, thread, time::Duration};

fn sample(dir: &tempfile::TempDir) -> Engine {
    let app = Engine::open(dir.path(), &[57; 32]).unwrap();
    app.execute(Request::Sample).unwrap();
    app
}

fn quote() -> Request {
    Request::Thread {
        account_id: "work".into(),
        thread_id: "quote".into(),
    }
}

fn inbox() -> Request {
    Request::List {
        account_id: None,
        view: None,
        query: None,
        limit: None,
        offset: None,
    }
}

fn archive_quote(app: &Engine) {
    let result = app
        .execute(Request::Mutate {
            keys: vec![ThreadKey {
                account_id: "work".into(),
                thread_id: "quote".into(),
            }],
            action: Mutation::Archive,
        })
        .unwrap();
    assert_eq!(result["changed"], 1);
}

#[test]
fn thread_inbox_and_search_read_committed_mail_while_writer_holds_state() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let reply = app
        .execute(Request::BeginReply {
            account_id: "work".into(),
            thread_id: "quote".into(),
            mode: Mode::Reply,
            sender: None,
            expected_source: None,
        })
        .unwrap();
    let draft = reply["draft"]["id"].as_str().unwrap();
    let since = thread::scope(|scope| {
        let (locked, ready) = mpsc::sync_channel(0);
        let (release, done) = mpsc::sync_channel(0);
        let engine = &app;
        scope.spawn(move || {
            let _state = engine.lock().unwrap();
            locked.send(()).unwrap();
            // Release the lock even if a read regresses to waiting for it.
            let _ = done.recv_timeout(Duration::from_secs(5));
        });
        ready.recv().unwrap();
        let messages = app.execute(quote()).unwrap();
        let contact = app
            .execute(Request::ContactContext {
                account_id: "work".into(),
                thread_id: "quote".into(),
            })
            .unwrap();
        let history = |account: &str, email: &str| {
            let request = serde_json::from_value(json!({
                "op": "contactMessages",
                "accountId": account,
                "sourceThreadId": "quote",
                "threadId": "proof-times",
                "email": email,
            }))
            .unwrap();
            app.execute(request).unwrap()
        };
        let proof = history("work", "maya@paper.example");
        assert!(!proof.as_array().unwrap().is_empty());
        assert!(proof.as_array().unwrap().iter().all(|message| {
            message["accountId"] == "work" && message["threadId"] == "proof-times"
        }));
        assert_eq!(history("personal", "maya@paper.example"), json!([]));
        assert_eq!(history("work", "other@paper.example"), json!([]));
        let reminders = app
            .execute(Request::FollowUp {
                account_id: "personal".into(),
                command: request::FollowUpCommand::List {
                    thread_id: "cake".into(),
                },
            })
            .unwrap();
        let original = app
            .execute(Request::ReplySource {
                account_id: "work".into(),
                thread_id: "quote".into(),
                draft_id: draft.into(),
            })
            .unwrap();
        let conversation = app
            .execute(Request::ReplyConversation {
                account_id: "work".into(),
                thread_id: "quote".into(),
                draft_id: draft.into(),
                message_id: None,
            })
            .unwrap();
        let page = app.execute(inbox()).unwrap();
        let hits = app
            .execute(Request::List {
                account_id: Some("personal".into()),
                view: None,
                query: Some("filing renewal".into()),
                limit: None,
                offset: None,
            })
            .unwrap();
        release.send(()).expect("reads stalled behind the writer");

        assert_eq!(messages[1]["id"], "q2");
        assert_eq!(contact["email"], "maya@paper.example");
        assert_eq!(contact["recent"].as_array().unwrap().len(), 2);
        assert!(
            contact["recent"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| matches!(entry["threadId"].as_str(), Some("proof-times" | "red-ink")))
        );
        assert_eq!(reminders.as_array().unwrap().len(), 1);
        assert_eq!(original["message"], conversation["messages"][0]);
        assert_eq!(conversation["messages"][1]["id"], "q1");
        assert_eq!(conversation["more"], false);
        assert_eq!(page["rows"][0]["threadId"], "quote");
        assert_eq!(page["rows"][1]["accountId"], "personal");
        assert_eq!(hits["rows"].as_array().unwrap().len(), 1);
        assert_eq!(hits["rows"][0]["threadId"], "renewal");
        assert_eq!(hits["version"], page["version"]);
        page["version"].as_u64().unwrap()
    });

    archive_quote(&app);
    let page = app.execute(inbox()).unwrap();
    assert!(
        page["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["threadId"] != "quote")
    );
    assert!(page["version"].as_u64().unwrap() > since);
    let changes = app.execute(Request::Changes { since }).unwrap();
    assert_eq!(changes["version"], page["version"]);
    assert_eq!(changes["reset"], false);
    assert_eq!(
        changes["keys"],
        json!([{"accountId":"work","threadId":"quote"}])
    );
}

#[test]
fn reinstalling_a_mailbox_with_the_same_id_replaces_its_readers() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    archive_quote(&app);
    assert_eq!(app.execute(quote()).unwrap()[1]["folder"], "archive");
    app.execute(Request::Remove {
        account_id: "work".into(),
        discard_unsent: Some(true),
    })
    .unwrap();
    assert!(app.execute(quote()).is_err());
    let page = app.execute(inbox()).unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row["accountId"] == "personal"));

    app.execute(Request::Sample).unwrap();
    assert_eq!(app.execute(quote()).unwrap()[1]["folder"], "inbox");
    assert_eq!(
        app.execute(inbox()).unwrap()["rows"][0]["threadId"],
        "quote"
    );
}

#[test]
fn search_coverage_comes_from_the_same_commit_as_the_results() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let search = |query: &str| {
        app.execute(Request::List {
            account_id: Some("work".into()),
            view: None,
            query: Some(query.into()),
            limit: None,
            offset: None,
        })
        .unwrap()["incomplete"]
            .as_bool()
            .unwrap()
    };

    for limited in [true, false] {
        let mut state = app.lock().unwrap();
        let m = state.store.mailbox_mut("work").unwrap();
        m.set("searchLimited", &!limited).unwrap();
        let cursor = json!({"query":"quote","next":null,"hits":0,"limited":limited});
        m.apply(
            &model::Page::default(),
            Some(("remoteSearch", &cursor.to_string())),
        )
        .unwrap();
        // This is safe even with the writer locked.
        assert_eq!(search("quote"), limited);
        assert!(!search("renewal"));
    }

    let state = app.lock().unwrap();
    let m = state.store.mailbox("work").unwrap();
    m.set("remoteSearch", &json!({"query":"quote","next":null}))
        .unwrap();
    assert!(search("quote"));
    m.set("searchLimited", &false).unwrap();
    assert!(!search("quote"));
    m.set(
        "remoteSearch",
        &json!({"query":"quote","next":"more","limited":false}),
    )
    .unwrap();
    assert!(search("quote"));
}

#[test]
fn failing_second_mailbox_still_invalidates_the_first_undo() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    let keys: Vec<ThreadKey> = app.execute(inbox()).unwrap()["rows"]
        .as_array()
        .unwrap()
        .iter()
        .take(2)
        .map(|row| ThreadKey {
            account_id: row["accountId"].as_str().unwrap().into(),
            thread_id: row["threadId"].as_str().unwrap().into(),
        })
        .collect();
    assert_eq!(keys[0].account_id, "work");
    assert_eq!(keys[1].account_id, "personal");
    let result = app
        .execute(Request::Mutate {
            keys: keys.clone(),
            action: Mutation::Archive,
        })
        .unwrap();
    let receipt = result["receipt"].as_str().unwrap();
    let since = app.execute(inbox()).unwrap()["version"].as_u64().unwrap();
    let outcome = app.lock().unwrap().update_mailboxes(|m| {
        if m.account.id == "work" {
            return Err(Error::Offline);
        }
        Ok(m.undo(receipt)?.iter().map(|tid| key(m, tid)).collect())
    });
    assert!(matches!(outcome, Err(Error::Offline)));
    let changes = app.execute(Request::Changes { since }).unwrap();
    assert_eq!(changes["reset"], true);
    let page = app.execute(inbox()).unwrap();
    assert_eq!(page["version"], changes["version"]);
    assert_eq!(page["rows"][0]["threadId"], keys[1].thread_id);
    assert_eq!(app.execute(quote()).unwrap()[1]["folder"], "archive");
}

#[test]
fn clean_shutdown_checkpoints_mail_after_readers_close() {
    let dir = tempfile::tempdir().unwrap();
    let app = sample(&dir);
    archive_quote(&app);
    assert_eq!(app.execute(quote()).unwrap()[1]["folder"], "archive");
    drop(app);

    let mut databases = 0;
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let file = entry.unwrap().file_name();
        let name = file.to_str().unwrap();
        assert!(!name.ends_with("-wal") && !name.ends_with("-shm"));
        if name.ends_with(".db") {
            databases += 1;
        }
    }
    assert!(databases >= 2);
    let reopened = Engine::open(dir.path(), &[57; 32]).unwrap();
    assert_eq!(reopened.execute(quote()).unwrap()[1]["folder"], "archive");
}
