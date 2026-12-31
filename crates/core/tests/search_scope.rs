use serde_json::json;
use spoke_core::{
    Engine, Request,
    model::{Account, Message, Page},
};
use spoke_store::Store;

const QUERY: &str = "from:maya renewal";

#[test]
fn related_search_finds_mail_from_a_remembered_task() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[27; 32]).unwrap();
    app.execute(Request::Sample).unwrap();
    let page = |query: &str| {
        app.execute(Request::List {
            account_id: None,
            query: Some(query.to_owned()),
            view: None,
            limit: None,
            offset: None,
        })
        .unwrap()
    };
    for (words, account, thread) in [
        ("printer quote", "work", "quote"),
        ("revised price", "work", "quote"),
        ("pottery class", "personal", "weekend"),
        ("business registration", "personal", "renewal"),
        ("renew registration", "personal", "renewal"),
        ("rail booking", "personal", "trains"),
        ("library book", "personal", "library"),
        ("weekend dinner invite", "personal", "supper"),
        ("pressroom visitor instructions", "work", "visitor-pass"),
    ] {
        let literal = page(words);
        assert_eq!(literal["rows"], json!([]), "{words}");
        assert_eq!(literal["canTryRelated"], true, "{words}");
        let broadened = page(&format!("is:related {words}"));
        assert_eq!(broadened["rows"].as_array().unwrap().len(), 1, "{words}");
        let row = &broadened["rows"][0];
        assert_eq!(row["threadId"], thread, "{words}");
        assert_eq!(row["accountId"], account, "{words}");
        assert_eq!(row["related"], true, "{words}");
        assert!(
            !row["searchMatch"]["highlights"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{words}"
        );
    }
}

#[test]
fn related_search_identifies_the_word_in_the_original_message() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &[65; 32]).unwrap();
    app.execute(Request::Sample).unwrap();
    let page = |account: Option<&str>, query: &str| {
        app.execute(Request::List {
            account_id: account.map(str::to_owned),
            query: Some(query.into()),
            view: None,
            limit: None,
            offset: None,
        })
        .unwrap()
    };
    let search = |account, query| page(account, query)["rows"].clone();
    let original = "photo credit corrections";
    assert_eq!(page(None, original)["canTryRelated"], true);
    assert!(page(None, original).get("shorterQuery").is_none());
    let expanded = format!("is:related {original}");
    let miss = page(Some("work"), &expanded);
    assert_eq!(miss["rows"], json!([]));
    assert_eq!(miss["shorterQuery"], "photo credit");
    assert!(miss.get("canTryRelated").is_none());
    assert!(
        page(Some("personal"), &expanded)
            .get("shorterQuery")
            .is_none()
    );
    assert!(
        search(Some("work"), "photo credit")
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["threadId"] == "credits" && r["related"] != true)
    );
    assert_eq!(page(None, "pictures")["canTryRelated"], true);
    for query in [
        "is:related pictures",
        "photos",
        "from:pictures",
        r#""pictures""#,
        "810050",
    ] {
        assert!(page(None, query).get("canTryRelated").is_none(), "{query}");
    }
    assert_eq!(search(None, "pictures"), json!([]));
    assert_eq!(search(None, r#"is:related "pictures""#), json!([]));
    assert_eq!(search(Some("personal"), "is:related pictures"), json!([]));
    let all = search(None, "is:related pictures");
    assert!(all.as_array().unwrap().iter().all(|r| r["related"] == true));
    assert!(
        all.as_array()
            .unwrap()
            .iter()
            .any(|r| r["threadId"] == "credits")
    );
    let mut rows = search(None, "from:theo is:related pictures");
    assert_eq!(rows.as_array().unwrap().len(), 1);
    let row = &mut rows[0];
    assert_eq!(row["accountId"], "work");
    assert_eq!(row["threadId"], "launch");
    assert_eq!(
        row.as_object_mut().unwrap().remove("related"),
        Some(json!(true))
    );
    let hit = &row["searchMatch"];
    assert_eq!(hit["messageId"], "w1");
    assert_eq!(hit["field"], "body");
    let text = hit["text"].as_str().unwrap();
    let offset = text.find("photos").unwrap();
    assert_eq!(hit["highlights"], json!([{"start": offset, "length": 6}]));
    assert_eq!(rows, search(None, "from:theo photos"));
    assert_eq!(rows, search(Some("work"), "from:theo photos is:related"));
}

#[test]
fn switching_scope_keeps_provider_and_body_matches_separate_during_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let key = [82; 32];
    let mut store = Store::open(dir.path(), &key).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
    for mut account in accounts {
        account.sample = false;
        store.register(account).unwrap();
    }

    // The same sender and provider-local IDs occur in both mailboxes.
    let message = Message {
        id: "notice".into(),
        thread_id: "filing".into(),
        from: "maya@paper.example".into(),
        subject: "Reminder".into(),
        revision: "1".into(),
        folder: "inbox".into(),
        ..Default::default()
    };
    let personal = Page {
        messages: vec![Message {
            account_id: "personal".into(),
            body: "Personal renewal due Friday.".into(),
            at: 10,
            ..message.clone()
        }],
        ..Default::default()
    };
    store
        .mailbox_mut("personal")
        .unwrap()
        .apply_sync(&personal, "{}", true)
        .unwrap();

    let work = store.mailbox_mut("work").unwrap();
    work.apply_sync(&Page::default(), "{}", false).unwrap();
    let headers = Page {
        messages: vec![Message {
            account_id: "work".into(),
            labels: vec!["spoke:body-unavailable".into()],
            at: 20,
            ..message
        }],
        ..Default::default()
    };
    let cursor = json!({"query":QUERY,"hits":1,"limited":false,"next":null});
    work.apply_search(&headers, &cursor.to_string(), false)
        .unwrap();
    drop(store);

    let app = Engine::open(dir.path(), &key).unwrap();
    let search = |account: Option<&str>| {
        app.execute(Request::List {
            account_id: account.map(str::to_owned),
            query: Some(QUERY.into()),
            view: None,
            limit: None,
            offset: None,
        })
        .unwrap()
    };
    let work = search(Some("work"));
    assert_eq!(work["incomplete"], true);
    assert_eq!(work["rows"].as_array().unwrap().len(), 1);
    let provider = &work["rows"][0];
    assert_eq!(provider["accountId"], "work");
    assert_eq!(provider["searchMatch"]["field"], "provider");
    assert_eq!(
        provider["searchMatch"]["text"],
        "Outlook match · Message text unavailable"
    );

    let personal = search(Some("personal"));
    assert_eq!(personal["incomplete"], false);
    assert_eq!(personal["rows"].as_array().unwrap().len(), 1);
    let local = &personal["rows"][0];
    assert_eq!(local["accountId"], "personal");
    assert_eq!(local["searchMatch"]["field"], "body");
    assert_eq!(local["searchMatch"]["text"], "Personal renewal due Friday.");

    let both = search(None);
    assert_eq!(both["incomplete"], true);
    assert_eq!(both["rows"], json!([provider, local]));
    assert_eq!(search(Some("personal"))["rows"], personal["rows"]);
}
