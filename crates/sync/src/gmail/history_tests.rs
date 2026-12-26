use super::*;
use std::collections::VecDeque;

struct Script(Mutex<VecDeque<(&'static str, Value)>>);

impl Transport for Script {
    fn execute(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method(), Method::GET);
        let (path, body) = self.0.lock().unwrap().pop_front().expect("unexpected read");
        let url = request.url();
        assert_eq!(url.path(), format!("/gmail/v1/users/me/{path}"));
        if path == "history" {
            assert!(
                url.query_pairs()
                    .any(|(k, v)| k == "startHistoryId" && v == "90")
            );
        }
        Ok(Response {
            status: if body.is_null() { 404 } else { 200 },
            body: body.to_string().into_bytes(),
            retry_after: None,
        })
    }
}

fn client(steps: Vec<(&'static str, Value)>) -> Client<Script> {
    Client {
        account: Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: "me@example.test".into(),
            name: "Test".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
        transport: Script(Mutex::new(steps.into())),
        folder_ids: Mutex::default(),
        skip_failing: false,
        window: None,
    }
}

fn message(id: &str, revision: &str, labels: &[&str]) -> Value {
    json!({
        "id":id, "threadId":"t", "historyId":revision, "labelIds":labels,
        "raw":URL_SAFE_NO_PAD.encode(b"Subject: Test\r\n\r\nBody")
    })
}

#[test]
fn backfill_replay_requires_the_newest_change_for_each_message() {
    let first = client(vec![
        ("profile", json!({"historyId":"90"})),
        (
            "messages",
            json!({"messages":[{"id":"m"}],"nextPageToken":"older"}),
        ),
        ("messages/m", message("m", "99", &[])),
    ])
    .backfill("all", None, 10)
    .unwrap();
    assert!(!first.messages[0].starred);
    let history = json!({"historyId":"110","history":[
        {"id":"104","labelsAdded":[{"message":{"id":"m"},"labelIds":["STARRED"]}]},
        {"id":"99","messages":[{"id":"m"}],"messagesAdded":[{"message":{"id":"m"}}]},
        {"id":"93","messages":[{"id":"other"}]}
    ]});
    // Resume the list in a fresh client. A read at 99 predates the label
    // change even though 99 was listed last and compares higher as text.
    let resumed = client(vec![
        ("messages", json!({})),
        ("history", history.clone()),
        ("messages/m", message("m", "99", &[])),
        ("messages/other", message("other", "93", &[])),
    ]);
    let last = resumed.backfill("all", first.next.as_deref(), 10).unwrap();
    let anchor = last.cursor.as_deref();
    assert_eq!(anchor, Some("90"));
    assert_eq!(
        resumed.changes("all", anchor, None, 10),
        Err(Error::Protocol)
    );

    let retry = client(vec![
        ("history", history),
        ("messages/m", message("m", "112", &["STARRED"])),
        ("messages/other", message("other", "93", &[])),
    ]);
    let page = retry.changes("all", anchor, None, 10).unwrap();
    assert_eq!(page.cursor.as_deref(), Some("110"));
    assert_eq!(page.messages.len(), 2);
    assert!(page.messages[0].starred);
    assert_eq!(page.messages[0].revision, "112");
    assert_eq!(page.messages[1].revision, "93");
    assert!(retry.transport.0.lock().unwrap().is_empty());
}

#[test]
fn stale_metadata_cannot_advance_a_history_page() {
    let history = json!({"historyId":"110","nextPageToken":"next","history":[
        {"id":"98","labelsRemoved":[{"message":{"id":"m"}}]}
    ]});
    for revision in ["97", "invalid", "98"] {
        let sync = client(vec![
            ("history", history.clone()),
            ("messages/m", json!({"id":"m","raw":"%"})),
            (
                "messages/m",
                json!({"id":"m","threadId":"t","historyId":revision,"payload":{}}),
            ),
        ]);
        let result = sync.changes("all", Some("90"), None, 10);
        if revision == "98" {
            let page = result.unwrap();
            assert_eq!(page.next.as_deref(), Some("next"));
            assert!(page.cursor.is_none());
            assert!(body_unavailable(&page.messages[0]));
        } else {
            assert_eq!(result, Err(Error::Protocol));
        }
        assert!(sync.transport.0.lock().unwrap().is_empty());
    }
}

#[test]
fn incomplete_history_cannot_advance_the_checkpoint() {
    for history in [
        json!({"historyId":"89"}),
        json!({"historyId":"invalid"}),
        json!({"historyId":"100","history":[{"id":"95"}]}),
        json!({"historyId":"130","history":[{"messages":[{"id":"m","historyId":"125"}]}]}),
        json!({"historyId":"100","history":[{"id":"90","messages":[{"id":"m"}]}]}),
        json!({"historyId":"100","history":[{"id":"101","messages":[{"id":"m"}]}]}),
        json!({"historyId":"100","history":[{"id":"bad","messages":[{"id":"m"}]}]}),
    ] {
        let sync = client(vec![("history", history)]);
        assert_eq!(
            sync.changes("all", Some("90"), None, 10),
            Err(Error::Protocol)
        );
    }
    let sync = client(vec![
        (
            "history",
            json!({"historyId":"100","history":[{"id":"99","messagesDeleted":[{"message":{"id":"m"}}]}]}),
        ),
        ("messages/m", Value::Null),
    ]);
    let page = sync.changes("all", Some("90"), None, 10).unwrap();
    assert_eq!(page.removed, ["m"]);
    assert_eq!(page.cursor.as_deref(), Some("100"));
}
