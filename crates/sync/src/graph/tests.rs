use super::*;

const OLD: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=old";
const NEXT: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$skiptoken=continue";
const NEW: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=new";

struct Mailbox {
    entries: Value,
    more: bool,
    lookup: Mutex<Option<Result<Value>>>,
}

impl Transport for Mailbox {
    fn execute(&self, req: Request) -> Result<Response> {
        assert_eq!(req.method(), Method::GET);
        assert!(req.prefer().unwrap().contains("IdType=\"ImmutableId\""));
        let body = match req.url().path() {
            "/v1.0/me/mailFolders/In/messages/delta" => {
                assert!(matches!(req.url().as_str(), OLD | NEXT));
                if self.more {
                    json!({"value":self.entries, "@odata.nextLink":NEXT})
                } else {
                    json!({"value":self.entries, "@odata.deltaLink":NEW})
                }
                .to_string()
                .into_bytes()
            }
            "/v1.0/me/messages/m" => self
                .lookup
                .lock()
                .unwrap()
                .take()
                .expect("unexpected metadata request")?
                .to_string()
                .into_bytes(),
            "/v1.0/me/messages/m/$value" => b"Subject: Receipt\r\n\r\nPaid".to_vec(),
            other => panic!("unexpected path {other}"),
        };
        Ok(Response {
            status: 200,
            retry_after: None,
            body,
        })
    }
}

fn resume(entries: Value, lookup: Option<Result<Value>>) -> Result<Page> {
    read_page(entries, lookup, None, false)
}

fn read_page(
    entries: Value,
    lookup: Option<Result<Value>>,
    next: Option<&str>,
    more: bool,
) -> Result<Page> {
    let client = Client {
        account: Account {
            id: "work".into(),
            provider: Provider::Graph,
            email: "me@example.test".into(),
            name: "Test".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
        transport: Mailbox {
            entries,
            more,
            lookup: Mutex::new(lookup),
        },
        folder_ids: Mutex::new(HashMap::from([
            ("inbox".into(), "In".into()),
            ("archive".into(), "Out".into()),
        ])),
        skip_failing: false,
    };
    let result = client.changes("inbox", Some(OLD), next, 50);
    assert!(client.transport.lookup.lock().unwrap().is_none());
    result
}

fn item(folder: &str, revision: &str) -> Value {
    json!({
        "id":"m", "conversationId":"thread", "parentFolderId":folder,
        "isRead":true, "flag":null, "categories":[], "changeKey":revision, "bccRecipients":[]
    })
}

#[test]
fn conflicting_delta_entries_keep_the_current_folder_in_either_order() {
    let old = item("In", "old");
    let removed = json!({"id":"m", "@removed":{"reason":"deleted"}});
    for entries in [
        json!([removed, old]),
        json!([old, removed]),
        json!([old, item("In", "older"), old]),
    ] {
        let page = resume(entries, Some(Ok(item("Out", "current")))).unwrap();
        assert_eq!(page.cursor.as_deref(), Some(NEW));
        assert!(page.removed.is_empty());
        assert_eq!(page.messages.len(), 1);
        let message = &page.messages[0];
        assert_eq!(message.id, "m");
        assert_eq!(message.folder, "archive");
        assert_eq!(message.revision, "current");
    }
}

#[test]
fn conflicting_delta_entries_require_a_definitive_lookup() {
    let entries = json!([{"id":"m", "@removed":{}}, item("In", "old")]);
    assert_eq!(
        resume(entries.clone(), Some(Err(Error::Offline))),
        Err(Error::Offline)
    );
    let page = resume(entries, Some(Err(Error::NotFound))).unwrap();
    assert_eq!(page.cursor.as_deref(), Some(NEW));
    assert_eq!(page.removed, ["m"]);
    assert!(page.messages.is_empty());
}

#[test]
fn identical_delta_entries_need_no_metadata_lookup() {
    let copy = item("In", "same");
    let page = resume(json!([copy, copy]), None).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].folder, "inbox");
}

#[test]
fn resumed_delta_cannot_restore_a_stale_folder_or_deleted_message() {
    let removed = json!([{"id":"m","@removed":{"reason":"deleted"}}]);
    let stale = json!([item("In", "old")]);
    let moved = item("Out", "current");
    let first = read_page(removed, Some(Ok(moved.clone())), None, true).unwrap();
    assert_eq!(first.next.as_deref(), Some(NEXT));
    assert!(first.cursor.is_none());
    assert_eq!(first.messages[0].folder, "archive");
    // The new process cannot rely on the previous page's in-memory state.
    let replay = read_page(stale.clone(), Some(Ok(moved)), first.next.as_deref(), false).unwrap();
    assert_eq!(replay.messages, first.messages);
    assert_eq!(replay.cursor.as_deref(), Some(NEW));
    assert!(replay.next.is_none());
    let gone = read_page(
        stale.clone(),
        Some(Err(Error::NotFound)),
        first.next.as_deref(),
        false,
    )
    .unwrap();
    assert_eq!(gone.removed, ["m"]);
    assert!(gone.messages.is_empty());
    assert_eq!(
        read_page(
            stale,
            Some(Err(Error::Offline)),
            first.next.as_deref(),
            false
        ),
        Err(Error::Offline)
    );
}
