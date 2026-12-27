use serde_json::json;
use spoke_core::{
    Engine, Request,
    model::{Account, Message, Page},
};
use spoke_store::Store;

const QUERY: &str = "from:maya renewal";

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
