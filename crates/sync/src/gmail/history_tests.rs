use super::*;
use std::collections::VecDeque;

const HISTORY: &str = "history?startHistoryId=90";

struct Script(Mutex<VecDeque<(&'static str, Value)>>);

impl Transport for Script {
    fn execute(&self, request: Request) -> Result<Response> {
        assert_eq!(request.method(), Method::GET);
        let (step, body) = self.0.lock().unwrap().pop_front().expect("unexpected read");
        let (path, query) = step.split_once('?').unwrap_or((step, ""));
        let url = request.url();
        assert_eq!(url.path(), format!("/gmail/v1/users/me/{path}"));
        for pair in query.split_terminator('&') {
            let (key, expected) = pair.split_once('=').unwrap();
            let actual = url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v);
            assert_eq!(actual.as_deref(), Some(expected), "{key}");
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
        gmail_total: None,
        folder_ids: Mutex::default(),
        retry: crate::ContentRetry::Strict,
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
fn large_changes_are_bounded_across_restarts_and_keep_the_remote_page_token() {
    let first = client(vec![
        (
            HISTORY,
            json!({
                "historyId":"140","nextPageToken":"remote",
                "history":[
                    {"id":"100","messages":[{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"},{"id":"a"}],
                     "messagesAdded":[{"message":{"id":"c"}}]},
                    {"id":"120","labelsAdded":[{"message":{"id":"c"},"labelIds":["STARRED"]}]}
                ]
            }),
        ),
        ("messages/a", message("a", "100", &[])),
        ("messages/b", message("b", "100", &[])),
    ])
    .changes("all", Some("90"), None, 2)
    .unwrap();
    assert_eq!(first.messages.len(), 2);
    assert_eq!(first.cursor, None);
    let local = first.next.as_deref();
    assert!(local.unwrap().starts_with(char::is_control));
    assert_eq!(
        client(vec![]).changes("all", Some("91"), local, 2),
        Err(Error::Expired)
    );
    // Even on a later page the change at 120 requires the star.
    for stale in [message("c", "100", &["STARRED"]), message("c", "120", &[])] {
        let stale = client(vec![("messages/c", stale)]);
        assert_eq!(
            stale.changes("all", Some("90"), local, 1),
            Err(Error::Protocol)
        );
    }
    let rest = client(vec![
        ("messages/c", message("c", "120", &["STARRED"])),
        ("messages/d", Value::Null),
        (
            "history?startHistoryId=90&pageToken=remote",
            json!({"historyId":"150"}),
        ),
    ]);
    let (c, added) = rest.gmail_history("90", local, 1).unwrap();
    assert_eq!(added.len(), 1);
    assert!(added.contains("c"));
    assert!(c.messages[0].starred);
    assert_eq!(c.cursor, None);
    let d = rest
        .changes("all", Some("90"), c.next.as_deref(), 2)
        .unwrap();
    assert_eq!(d.removed, ["d"]);
    assert_eq!(d.next.as_deref(), Some("remote"));
    assert_eq!(d.cursor, None);
    let last = rest
        .changes("all", Some("90"), d.next.as_deref(), 2)
        .unwrap();
    assert_eq!(last.cursor.as_deref(), Some("150"));
    assert_eq!(last.next, None);
    assert!(rest.transport.0.lock().unwrap().is_empty());
}

#[test]
fn invalid_history_continuations_never_go_on_the_wire() {
    for token in ["", "\u{1}gmail:{}", "\u{1}x", "foo\nbar"] {
        assert_eq!(
            client(vec![]).changes("all", Some("90"), Some(token), 2),
            Err(Error::Expired)
        );
        let remote = client(vec![(
            HISTORY,
            json!({"historyId":"110", "nextPageToken":token}),
        )]);
        assert_eq!(
            remote.changes("all", Some("90"), None, 2),
            Err(Error::Protocol)
        );
    }
}

#[test]
fn a_checkpoint_only_advances_after_the_last_part_of_the_last_change() {
    let sync = client(vec![
        (
            HISTORY,
            json!({"historyId":"95","history":[
                {"id":"95","messages":[{"id":"first"},{"id":"second"}]}
            ]}),
        ),
        ("messages/first", message("first", "95", &[])),
        ("messages/second", message("second", "96", &[])),
    ]);
    let page = sync.changes("all", Some("90"), None, 1).unwrap();
    assert_eq!(page.cursor, None);
    let last = sync
        .changes("all", Some("90"), page.next.as_deref(), 1)
        .unwrap();
    assert_eq!(last.cursor.as_deref(), Some("95"));
    assert_eq!(last.next, None);
}

#[test]
fn expired_history_recovers_an_arrival_on_the_second_replay_page() {
    let expired = client(vec![
        ("history?startHistoryId=70&pageToken=stale", Value::Null),
        ("profile", json!({"historyId":"80"})),
        ("messages", json!({"nextPageToken":"old"})),
        ("messages?pageToken=old", Value::Null),
    ]);
    assert_eq!(
        expired.changes("all", Some("70"), Some("stale"), 1),
        Err(Error::Expired)
    );
    let interrupted = expired.backfill("all", None, 1).unwrap();
    assert_eq!(
        expired.backfill("all", interrupted.next.as_deref(), 1),
        Err(Error::Expired)
    );
    assert!(expired.transport.0.lock().unwrap().is_empty());

    let first = client(vec![
        ("profile", json!({"historyId":"90"})),
        (
            "messages",
            json!({"messages":[{"id":"m"}],"nextPageToken":"older"}),
        ),
        ("messages/m", message("m", "87", &[])),
    ])
    .backfill("all", None, 1)
    .unwrap();
    // New mail arrives while the older list page is being fetched.
    let resumed = client(vec![
        (
            "messages?pageToken=older",
            json!({"messages":[{"id":"old"}]}),
        ),
        ("messages/old", message("old", "61", &[])),
        (
            HISTORY,
            json!({"historyId":"110","nextPageToken":"more","history":[
                {"id":"95","labelsAdded":[{"message":{"id":"m"}}]}
            ]}),
        ),
        ("messages/m", message("m", "95", &["STARRED"])),
    ]);
    let last = resumed.backfill("all", first.next.as_deref(), 1).unwrap();
    assert_eq!(last.cursor.as_deref(), Some("90"));
    assert_eq!(last.messages[0].id, "old");
    assert!(last.next.is_none());
    let anchor = last.cursor.as_deref();
    let page = resumed.changes("all", anchor, None, 1).unwrap();
    assert_eq!(page.messages[0].id, "m");
    assert!(page.cursor.is_none());
    assert_eq!(page.next.as_deref(), Some("more"));

    let replay = client(vec![
        (
            "history?startHistoryId=90&pageToken=more",
            json!({"historyId":"110","history":[
                {"id":"109","messages":[{"id":"new"}],"messagesAdded":[{"message":{"id":"new"}}]}
            ]}),
        ),
        ("messages/new", message("new", "109", &["INBOX", "UNREAD"])),
    ]);
    let final_page = replay
        .changes("all", anchor, page.next.as_deref(), 1)
        .unwrap();
    assert_eq!(final_page.messages.len(), 1);
    assert_eq!(final_page.messages[0].id, "new");
    assert!(final_page.messages[0].unread);
    assert!(final_page.next.is_none());
    assert_eq!(final_page.cursor.as_deref(), Some("110"));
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
        (HISTORY, history.clone()),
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
        (HISTORY, history),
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
            (HISTORY, history.clone()),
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
        let sync = client(vec![(HISTORY, history)]);
        assert_eq!(
            sync.changes("all", Some("90"), None, 10),
            Err(Error::Protocol)
        );
    }
    let sync = client(vec![
        (
            HISTORY,
            json!({"historyId":"100","history":[{"id":"99","messagesDeleted":[{"message":{"id":"m"}}]}]}),
        ),
        ("messages/m", Value::Null),
    ]);
    let page = sync.changes("all", Some("90"), None, 10).unwrap();
    assert_eq!(page.removed, ["m"]);
    assert_eq!(page.cursor.as_deref(), Some("100"));
}

#[test]
fn history_requires_inbox_changes_at_the_reported_revision() {
    let first = json!({"historyId":"110","nextPageToken":"more","history":[
        {"id":"95","labelsRemoved":[{"message":{"id":"done"},"labelIds":["INBOX"]}]}
    ]});
    let last = json!({"historyId":"110","history":[
        {"id":"109","labelsAdded":[{"message":{"id":"new"},"labelIds":["INBOX","UNREAD"]}]}
    ]});
    let more = "history?startHistoryId=90&pageToken=more";
    let sync = client(vec![
        (HISTORY, first.clone()),
        ("messages/done", message("done", "95", &["INBOX"])),
        (HISTORY, first),
        ("messages/done", message("done", "95", &[])),
        (more, last.clone()),
        ("messages/new", message("new", "109", &["UNREAD"])),
        (more, last.clone()),
        ("messages/new", message("new", "109", &["INBOX", "UNREAD"])),
    ]);
    let read = |next| sync.changes("all", Some("90"), next, 1);
    assert_eq!(read(None), Err(Error::Protocol));
    let partial = read(None).unwrap();
    assert_eq!(partial.messages[0].folder, "archive");
    assert!(partial.cursor.is_none());
    let next = partial.next.as_deref();
    assert_eq!(next, Some("more"));
    assert_eq!(read(next), Err(Error::Protocol));
    let complete = read(next).unwrap();
    assert_eq!(complete.messages[0].folder, "inbox");
    assert!(complete.messages[0].unread);
    assert_eq!(complete.cursor.as_deref(), Some("110"));
    assert!(sync.transport.0.lock().unwrap().is_empty());

    // The user archived the arrival after the history response.
    let newer = client(vec![
        (more, last),
        ("messages/new", message("new", "111", &[])),
    ]);
    let page = newer.changes("all", Some("90"), next, 1).unwrap();
    assert_eq!(page.messages[0].folder, "archive");
    assert_eq!(page.cursor.as_deref(), Some("110"));
}

#[test]
fn gmail_relist_requires_matching_metadata_before_skipping_raw() {
    let cached = |_: &[&str]| {
        let revision = CachedRevision {
            account_id: "work".into(),
            id: "m".into(),
            thread_id: "t".into(),
            revision: "87".into(),
            at: 1234,
            folder: "inbox".into(),
            unread: false,
            starred: false,
            labels: vec!["INBOX".into()],
        };
        HashMap::from([("m".into(), revision)])
    };
    let summary = json!({"id":"m","threadId":"t","historyId":"87","internalDate":"1234000","labelIds":["INBOX"]});
    for (key, value) in [
        ("id", json!("other")),
        ("threadId", json!("other")),
        ("historyId", json!("86")),
        ("historyId", Value::Null),
        ("internalDate", json!("1235000")),
        ("internalDate", Value::Null),
        ("labelIds", json!(["INBOX", "UNREAD"])),
        ("labelIds", json!(["INBOX", "STARRED"])),
        ("labelIds", json!(["INBOX", "custom"])),
        ("labelIds", json!(["DRAFT"])),
    ] {
        let mut probe = summary.clone();
        if value.is_null() {
            probe.as_object_mut().unwrap().remove(key);
        } else {
            probe[key] = value;
        }
        let sync = client(vec![
            ("profile", json!({"historyId":"90"})),
            ("messages", json!({"messages":[{"id":"m"}]})),
            ("messages/m?format=metadata", probe),
            ("messages/m?format=raw", message("m", "88", &["INBOX"])),
        ]);
        let page = sync.gmail_backfill_cached(None, 1, &cached).unwrap();
        assert!(page.revalidated.is_empty(), "{key}");
        assert_eq!(page.gmail_extra_metadata, 1);
        assert_eq!(page.messages[0].revision, "88");
        assert!(sync.transport.0.lock().unwrap().is_empty());
    }
}

#[test]
fn gmail_relist_rejects_a_raw_reply_older_than_the_probe_and_retries_raw_first() {
    let stale = client(vec![
        ("profile", json!({"historyId":"90"})),
        ("messages", json!({"messages":[{"id":"m"}]})),
        (
            "messages/m?format=metadata",
            json!({
                "id":"m","threadId":"t","historyId":"89","internalDate":"1234000"
            }),
        ),
        ("messages/m?format=raw", message("m", "87", &[])),
    ]);
    let previous = stale
        .gmail_revision(&json!({
            "id":"m","threadId":"t","historyId":"87","internalDate":"1234000"
        }))
        .unwrap();
    assert_eq!(
        stale.gmail_backfill_cached(None, 1, &|_| HashMap::from([(
            "m".into(),
            previous.clone()
        )])),
        Err(Error::Protocol)
    );
    assert!(stale.transport.0.lock().unwrap().is_empty());

    let retry = client(vec![
        ("profile", json!({"historyId":"90"})),
        ("messages", json!({"messages":[{"id":"m"}]})),
        ("messages/m?format=raw", message("m", "89", &[])),
    ])
    .skip_failing_content();
    let page = retry
        .gmail_backfill_cached(None, 1, &|_| panic!("no probe on a repeated failure"))
        .unwrap();
    assert_eq!(page.messages[0].revision, "89");
    assert_eq!(page.gmail_extra_metadata, 0);
    assert!(retry.transport.0.lock().unwrap().is_empty());
}
