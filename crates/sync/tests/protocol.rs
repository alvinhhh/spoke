use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use spoke_model::{
    Account, Draft, Mutation, Provider,
    Provider::{Gmail, Graph},
};
use spoke_sync::{
    Client, Error, Method, RemoteDraft, Request, Response, Result, Submission, Transport,
    parse_mime,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const MIME:&[u8]=b"From: Alice <alice@example.test>\r\nTo: me@example.test\r\nMessage-ID: <client@example.test>\r\nSubject: Renewal\r\nContent-Type: text/plain\r\n\r\nUSD 650";
const MID: &str = "client@example.test";
const NEXT: &str = "https://graph.microsoft.com/v1.0/me/mailfolders('InboxID=')/messages/delta?$skiptoken=token%2B1";
const DELTA: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/InboxID=/messages/delta?$deltatoken=opaque";
const TAG: &str = "W/\"version1\"";

fn account(provider: Provider) -> Account {
    Account {
        id: "work".into(),
        provider,
        email: "me@example.test".into(),
        name: "Test User".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    }
}
fn draft() -> Draft {
    Draft {
        account_id: "work".into(),
        id: "draft1".into(),
        to: "alice@example.test".into(),
        subject: "Renewal".into(),
        body: "USD 650".into(),
        ..Default::default()
    }
}
fn raw(status: u16, body: &[u8]) -> Result<Response> {
    Ok(Response {
        status,
        body: body.to_vec(),
        retry_after: None,
    })
}
fn ok(v: Value) -> Result<Response> {
    raw(200, v.to_string().as_bytes())
}
fn gmail_msg(id: &str, labels: &[&str]) -> Result<Response> {
    ok(
        json!({"id":id,"labelIds":labels,"threadId":"thread","historyId":"301","internalDate":"1001000","raw":URL_SAFE_NO_PAD.encode(MIME)}),
    )
}
fn graph_msg(id: &str, folder: &str) -> Value {
    json!({"id":id,"conversationId":"conversation","parentFolderId":folder,"isRead":false,"categories":["Financing"],"changeKey":"r2","bccRecipients":[],"receivedDateTime":"2025-01-01T00:00:00.500Z","flag":{"flagStatus":"flagged"}})
}
fn get_query(r: &Request, key: &str) -> String {
    r.url()
        .query_pairs()
        .find(|(k, _)| k == key)
        .unwrap()
        .1
        .to_string()
}
fn body(r: &Request) -> Value {
    serde_json::from_slice(r.body()).unwrap()
}

#[derive(Clone, Default)]
struct Fixture {
    replies: Arc<Mutex<VecDeque<Result<Response>>>>,
    requests: Arc<Mutex<Vec<Request>>>,
}
impl Transport for Fixture {
    fn execute(&self, r: Request) -> Result<Response> {
        assert_eq!(r.url().scheme(), "https");
        match r.url().host_str().unwrap() {
            "graph.microsoft.com" => {
                assert!(r.prefer().unwrap().contains("IdType=\"ImmutableId\""))
            }
            "gmail.googleapis.com" => assert_eq!(r.prefer(), None),
            _ => panic!("unexpected host"),
        }
        self.requests.lock().unwrap().push(r);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected provider call")
    }
}
impl Fixture {
    fn done(&self) -> Vec<Request> {
        assert!(self.replies.lock().unwrap().is_empty());
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}
fn client(provider: Provider, steps: Vec<Result<Response>>) -> (Client<Fixture>, Fixture) {
    let f = Fixture::default();
    f.replies.lock().unwrap().push_back(ok(match provider {
        Provider::Imap | Provider::Pop3 => unreachable!("HTTP provider fixture"),
        Gmail => json!({"emailAddress":"me@example.test","historyId":"100"}),
        Graph => json!({"id":"subject","mail":"ME@example.test","displayName":"User"}),
    }));
    f.replies.lock().unwrap().extend(steps);
    let c = Client::with_transport(account(provider), f.clone()).unwrap();
    (c, f)
}

#[test]
fn profile_must_match_before_any_mail_request() {
    for provider in [Gmail, Graph] {
        let f = Fixture::default();
        f.replies.lock().unwrap().push_back(ok(
            json!({"id":"other","mail":"wrong@example.test","emailAddress":"wrong@example.test"}),
        ));
        assert!(matches!(
            Client::with_transport(account(provider), f.clone()),
            Err(Error::AccountMismatch)
        ));
        assert_eq!(f.done().len(), 1);
        let mut sample = account(provider);
        sample.sample = true;
        assert!(matches!(
            Client::with_transport(sample, f.clone()),
            Err(Error::AccountMismatch)
        ));
        assert!(f.done().is_empty());
    }
}

#[test]
fn gmail_preserves_history_anchor_across_backfill_and_deduplicates_events() {
    let (c, f) = client(
        Gmail,
        vec![
            ok(json!({"historyId":"120"})),
            ok(json!({"messages":[{"id":"m1"}],"nextPageToken":"token+1"})),
            gmail_msg("m1", &["INBOX", "UNREAD", "STARRED", "Label_1"]),
            ok(json!({"messages":[{"id":"m2"}]})),
            gmail_msg("m2", &[]),
            ok(json!({"historyId":"500","nextPageToken":"more","history":[
            {"id":"301","messages":[{"id":"m1"}],"labelsRemoved":[{"message":{"id":"m1"}}]},
            {"id":"302","messagesDeleted":[{"message":{"id":"gone"}}]}]})),
            gmail_msg("m1", &["TRASH"]),
            raw(404, b""),
            ok(json!({"historyId":"501"})),
            raw(404, b"old cursor"),
        ],
    );
    let page = c.backfill("all", None, 25).unwrap();
    assert_eq!(page.cursor.as_deref(), Some("120"));
    let m = &page.messages[0];
    assert_eq!(
        (&m.account_id, &m.id, &m.thread_id),
        (&"work".into(), &"m1".into(), &"thread".into())
    );
    assert!(m.unread && m.starred);
    assert_eq!(m.folder, "inbox");
    assert_eq!(m.at, 1001);
    assert_eq!(m.body, "USD 650");
    let second = c.backfill("all", page.next.as_deref(), 25).unwrap();
    assert_eq!(second.cursor, page.cursor);
    assert!(second.next.is_none());
    assert_eq!(second.messages[0].folder, "archive");
    let changes = c
        .changes("all", second.cursor.as_deref(), None, 25)
        .unwrap();
    assert_eq!(changes.messages.len(), 1);
    assert_eq!(changes.messages[0].folder, "trash");
    assert_eq!(changes.removed, ["gone"]);
    assert_eq!(changes.cursor, None);
    let final_page = c
        .changes("all", second.cursor.as_deref(), changes.next.as_deref(), 25)
        .unwrap();
    assert_eq!(final_page.cursor.as_deref(), Some("501"));
    assert_eq!(c.changes("all", Some("2"), None, 10), Err(Error::Expired));
    let r = f.done();
    assert_eq!(get_query(&r[2], "includeSpamTrash"), "true");
    assert_eq!(get_query(&r[3], "format"), "raw");
    assert_eq!(get_query(&r[4], "pageToken"), "token+1");
    assert_eq!(get_query(&r[9], "startHistoryId"), "120");
    assert_eq!(get_query(&r[9], "pageToken"), "more");
}

#[test]
fn graph_delta_handles_multiple_link_formats_moves_and_deletions() {
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"id":"InboxID="})),
            ok(json!({"value":[graph_msg("stable","InboxID=")],"@odata.nextLink":NEXT})),
            raw(200, MIME),
            ok(
                json!({"value":[{"id":"stable","@removed":{"reason":"deleted"}},{"id":"gone","@removed":{}}],"@odata.deltaLink":DELTA}),
            ),
            raw(404, b""),
            ok(graph_msg("stable", "ArchiveID")),
            ok(json!({"id":"ArchiveID"})),
            raw(200, MIME),
            raw(410, b""),
        ],
    );
    let first = c.backfill("inbox", None, 30).unwrap();
    assert_eq!(first.cursor, None);
    let m = &first.messages[0];
    assert_eq!(m.internet_id, MID);
    assert_eq!(m.thread_id, "conversation");
    assert_eq!(m.folder, "inbox");
    assert!(m.unread && m.starred);
    assert_eq!(m.at, 1735689600);
    let next = c.changes("inbox", None, first.next.as_deref(), 30).unwrap();
    assert_eq!(next.removed, ["gone"]);
    assert_eq!(next.messages[0].id, m.id);
    assert_eq!(next.messages[0].folder, "archive");
    assert_eq!(next.cursor.as_deref(), Some(DELTA));
    assert_eq!(
        c.changes("inbox", next.cursor.as_deref(), None, 30),
        Err(Error::Expired)
    );
    let r = f.done();
    assert_eq!(get_query(&r[2], "$orderby"), "receivedDateTime desc");
    assert!(r[2].prefer().unwrap().contains("odata.maxpagesize=30"));
    assert!(r[3].url().path().ends_with("/stable/$value"));
    assert_eq!(r[4].url().as_str(), NEXT);
    assert_eq!(r[9].url().as_str(), DELTA);
}

#[test]
fn graph_refuses_untrusted_and_cross_collection_links() {
    let (c, f) = client(Graph, vec![]);
    for link in [
        "https://graph.microsoft.com.evil.test/v1.0/me/messages?$skip=1",
        "http://graph.microsoft.com/v1.0/me/messages?$skip=1",
        "https://graph.microsoft.com@evil.test/v1.0/me/messages?$skip=1",
        "https://graph.microsoft.com/v1.0/me/sendMail?$skip=1",
        "https://graph.microsoft.com/v1.0/me/messages?$skip=1#secret",
        "https://graph.microsoft.com/v1.0/me/mailfolders(')/messages/delta?$skiptoken=1",
        "https://127.0.0.1/v1.0/me/messages?$skip=1",
        NEXT,
    ] {
        assert_eq!(c.search("renewal", Some(link), 25), Err(Error::Protocol));
    }
    // A changed folder ID invalidates a stored checkpoint. No request
    // follows it, nor may another collection serve as its replacement.
    assert_eq!(
        c.changes("inboxid=", Some(DELTA), None, 10),
        Err(Error::Expired)
    );
    for invalid in [
        "https://graph.microsoft.com/v1.0/me/sendMail?$skip=1",
        "https://graph.microsoft.com.evil.test/v1.0/me/mailFolders/else/messages/delta?$skiptoken=1",
        "https://graph.microsoft.com/v1.0/me/mailFolders/%2F/messages/delta?$skiptoken=1",
    ] {
        assert_eq!(
            c.changes("inboxid=", Some(invalid), None, 10),
            Err(Error::Protocol)
        );
    }
    for id in [".", "..", "../sendMail", "a/b", "?x", "%2e%2e"] {
        assert_eq!(c.message(id), Err(Error::Invalid));
    }
    assert_eq!(f.done().len(), 1);
    let (c, f) = client(
        Graph,
        vec![ok(
            json!({"value":[],"@odata.nextLink":"https://evil.test"}),
        )],
    );
    assert_eq!(c.search("renewal", None, 1), Err(Error::Protocol));
    assert_eq!(f.done().len(), 2);
}

#[test]
fn provider_search_preserves_pagination_and_encodes_input() {
    let q = "subject:renewal & $filter=bad";
    let link = "https://graph.microsoft.com/v1.0/me/messages?$skip=20&$search=%22renewal%22";
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"value":[],"@odata.nextLink":link})),
            ok(json!({"value":[]})),
        ],
    );
    let page = c.search(q, None, 20).unwrap();
    assert!(
        c.search(q, page.next.as_deref(), 20)
            .unwrap()
            .next
            .is_none()
    );
    let r = f.done();
    assert_eq!(get_query(&r[1], "$search"), format!("\"{q}\""));
    assert_eq!(r[2].url().as_str(), link);
    let (c, f) = client(
        Gmail,
        vec![
            ok(json!({"nextPageToken":"2"})),
            ok(json!({"messages":[{"id":"hit"}]})),
            gmail_msg("hit", &["SPAM"]),
        ],
    );
    let page = c.search(q, None, 10).unwrap();
    assert_eq!(
        c.search(q, page.next.as_deref(), 10).unwrap().messages[0].folder,
        "spam"
    );
    let r = f.done();
    assert_eq!(get_query(&r[1], "q"), q);
    assert_eq!(get_query(&r[2], "pageToken"), "2");
}

#[test]
fn errors_and_debug_output_never_include_provider_data() {
    let cases = [
        (401, Error::Unauthorized),
        (403, Error::Forbidden),
        (404, Error::NotFound),
        (409, Error::Conflict),
        (412, Error::Conflict),
        (413, Error::TooLarge),
        (429, Error::RateLimited { retry_after: 37 }),
        (500, Error::Server),
        (302, Error::Protocol),
        (200, Error::Protocol),
    ];
    for (status, expected) in cases {
        let (c, f) = client(
            Gmail,
            vec![Ok(Response {
                status,
                retry_after: Some(37),
                body: b"https://evil.test?private-content".to_vec(),
            })],
        );
        let e = c.search("private-content", None, 15).unwrap_err();
        assert_eq!(e, expected);
        let logs = format!("{:?} {e:?} {e}", f.done());
        assert!(!logs.contains("private-content") && !logs.contains("https://"));
    }
    let (c, f) = client(
        Gmail,
        vec![
            raw(
                403,
                br#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#,
            ),
            Err(Error::Offline),
        ],
    );
    assert_eq!(c.message("x"), Err(Error::RateLimited { retry_after: 60 }));
    assert_eq!(c.message("x"), Err(Error::Offline));
    f.done();
}

#[test]
fn gmail_mutations_assign_states_and_preserve_other_labels() {
    let mut replies: Vec<_> = (0..6).map(|_| raw(200, b"{}")).collect();
    replies.push(ok(json!({"id":"m","labelIds":["INBOX"]})));
    let (c, f) = client(Gmail, replies);
    for op in [
        Mutation::Read { value: true },
        Mutation::Star { value: true },
        Mutation::Archive,
        Mutation::Trash,
        Mutation::Move {
            folder: "inbox".into(),
        },
        Mutation::Label {
            label: "Label_9".into(),
            value: true,
        },
    ] {
        c.mutate("m", &op).unwrap();
    }
    assert_eq!(
        c.mutate(
            "m",
            &Mutation::Move {
                folder: "sent".into()
            }
        ),
        Err(Error::Unsupported)
    );
    let r = f.done();
    assert!(r[1..7].iter().all(
        |req| req.method() == Method::POST && req.url().path().ends_with("/messages/m/modify")
    ));
    assert_eq!(r[7].method(), Method::GET);
    assert_eq!(body(&r[1])["removeLabelIds"], json!(["UNREAD"]));
    assert_eq!(body(&r[2])["addLabelIds"], json!(["STARRED"]));
    assert_eq!(body(&r[3])["removeLabelIds"], json!(["INBOX"]));
    assert_eq!(body(&r[4])["addLabelIds"], json!(["TRASH"]));
    assert_eq!(
        body(&r[5]),
        json!({"addLabelIds":["INBOX"],"removeLabelIds":["TRASH","SPAM"]})
    );
    assert_eq!(body(&r[6])["addLabelIds"], json!(["Label_9"]));
}

#[test]
fn graph_move_replay_skips_duplicate_and_category_merge_is_conditional() {
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"id":"Dest"})),
            ok(json!({"id":"mid","parentFolderId":"Other","@odata.etag":TAG})),
            raw(201, b"{}"),
            ok(json!({"id":"mid","parentFolderId":"Dest"})),
            ok(json!({"id":"mid","categories":["Keep"],"@odata.etag":TAG})),
            raw(412, b""),
            raw(200, b"{}"),
            raw(200, b"{}"),
        ],
    );
    c.mutate("mid", &Mutation::Archive).unwrap();
    c.mutate("mid", &Mutation::Archive).unwrap();
    assert_eq!(
        c.mutate(
            "mid",
            &Mutation::Label {
                label: "New".into(),
                value: true
            }
        ),
        Err(Error::Conflict)
    );
    c.mutate("mid", &Mutation::Star { value: false }).unwrap();
    c.mutate("mid", &Mutation::Read { value: false }).unwrap();
    let r = f.done();
    assert_eq!(
        r.iter().filter(|req| req.method() == Method::POST).count(),
        1
    );
    assert_eq!(body(&r[3]), json!({"destinationId":"Dest"}));
    assert_eq!(body(&r[6]), json!({"categories":["Keep","New"]}));
    assert_eq!(r[6].if_match(), Some(TAG));
    assert_eq!(body(&r[7]), json!({"flag":{"flagStatus":"notFlagged"}}));
    assert_eq!(body(&r[8]), json!({"isRead":false}));
}

#[test]
fn gmail_draft_uses_replaced_message_id_to_detect_conflict() {
    let v1 = json!({"id":"stable","message":{"id":"v1"}});
    let v2 = json!({"id":"stable","message":{"id":"v2"}});
    let (c, f) = client(
        Gmail,
        vec![
            ok(v1.clone()),
            ok(v1),
            ok(v2.clone()),
            ok(v2.clone()),
            ok(v2),
            raw(204, b""),
        ],
    );
    let old = c.save_draft(&draft(), None, MID, None).unwrap();
    assert_eq!(old.revision, "v1");
    let new = c.save_draft(&draft(), None, MID, Some(&old)).unwrap();
    assert_eq!(new.revision, "v2");
    assert!(matches!(
        c.save_draft(&draft(), None, MID, Some(&old)),
        Err(Error::Conflict)
    ));
    c.delete_draft(&new).unwrap();
    let r = f.done();
    assert_eq!(r[1].method(), Method::POST);
    assert_eq!(r[3].method(), Method::PUT);
    assert_eq!(r[6].method(), Method::DELETE);
    let mime = URL_SAFE_NO_PAD
        .decode(body(&r[1])["message"]["raw"].as_str().unwrap())
        .unwrap();
    assert_eq!(parse_mime(&mime).unwrap().internet_id, MID);
}

#[test]
fn graph_draft_uses_mime_create_and_conditional_patch_and_delete() {
    let v1 = json!({"id":"d1","isDraft":true,"@odata.etag":TAG});
    let v2 = json!({"id":"d1","isDraft":true,"@odata.etag":"W/\"new\""});
    let (c, f) = client(
        Graph,
        vec![
            ok(v1.clone()),
            ok(v1.clone()),
            raw(200, MIME),
            raw(412, b""),
            ok(v1),
            raw(200, MIME),
            ok(v2.clone()),
            ok(v2.clone()),
            ok(v2),
            raw(204, b""),
        ],
    );
    let old = c.save_draft(&draft(), None, MID, None).unwrap();
    let mut edited = draft();
    edited.body = "Updated".into();
    edited.bcc = "audit@example.test".into();
    assert!(matches!(
        c.save_draft(&edited, None, MID, Some(&old)),
        Err(Error::Conflict)
    ));
    let new = c.save_draft(&edited, None, MID, Some(&old)).unwrap();
    assert_eq!(c.delete_draft(&old), Err(Error::Conflict));
    c.delete_draft(&new).unwrap();
    let r = f.done();
    assert_eq!(r[1].content_type(), Some("text/plain"));
    assert_eq!(
        parse_mime(&STANDARD.decode(r[1].body()).unwrap())
            .unwrap()
            .internet_id,
        MID
    );
    assert_eq!(r[4].method(), Method::PATCH);
    assert_eq!(r[4].if_match(), Some(TAG));
    assert_eq!(body(&r[4])["body"]["content"], "Updated");
    assert_eq!(
        body(&r[4])["bccRecipients"][0]["emailAddress"]["address"],
        "audit@example.test"
    );
    assert_eq!(r[10].if_match(), Some(new.revision.as_str()));
    assert_eq!(r[10].method(), Method::DELETE);
}

#[test]
fn changed_graph_draft_attachments_and_non_drafts_cannot_be_overwritten() {
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"id":"d1","isDraft":true,"@odata.etag":TAG})),
            raw(200, MIME),
            ok(json!({"id":"d1","isDraft":false,"@odata.etag":TAG})),
        ],
    );
    let prev = RemoteDraft {
        id: "d1".into(),
        revision: TAG.into(),
    };
    let mut d = draft();
    d.attachments.push(spoke_model::Attachment {
        name: "a.txt".into(),
        mime: "text/plain".into(),
        data: "YQ==".into(),
    });
    assert!(matches!(
        c.save_draft(&d, None, MID, Some(&prev)),
        Err(Error::Unsupported)
    ));
    assert_eq!(c.delete_draft(&prev), Err(Error::Conflict));
    assert!(f.done().iter().all(|r| r.method() == Method::GET));
}

#[test]
fn gmail_timeout_reconciles_by_exact_message_id_and_sent_label_without_retry() {
    let (c, f) = client(
        Gmail,
        vec![
            Err(Error::Offline),
            ok(json!({"messages":[{"id":"incoming"}]})),
            ok(json!({"id":"incoming","labelIds":["INBOX"]})),
            ok(json!({})),
            ok(json!({"messages":[{"id":"sent"}]})),
            ok(
                json!({"id":"sent","labelIds":["SENT"],"payload":{"headers":[{"name":"From","value":"Me <me@example.test>"},{"name":"Message-Id","value":"<client@example.test>"}]}}),
            ),
        ],
    );
    let parent = spoke_model::Message {
        account_id: "work".into(),
        internet_id: "previous@example.test".into(),
        thread_id: "tid".into(),
        ..Default::default()
    };
    assert_eq!(c.send(&draft(), Some(&parent), MID), Err(Error::Ambiguous));
    assert_eq!(c.reconcile(MID), Ok(None));
    assert_eq!(c.reconcile(MID), Ok(Some("sent".into())));
    let r = f.done();
    assert_eq!(r.iter().filter(|r| r.method() == Method::POST).count(), 1);
    assert!(r[1].url().path().ends_with("/messages/send"));
    assert_eq!(get_query(&r[3], "format"), "metadata");
    assert_eq!(body(&r[1])["threadId"], "tid");
    let msg = parse_mime(
        &URL_SAFE_NO_PAD
            .decode(body(&r[1])["raw"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(msg.internet_id, MID);
    assert_eq!(msg.in_reply_to, "previous@example.test");
    assert_eq!(
        get_query(&r[2], "q"),
        "in:sent rfc822msgid:<client@example.test>"
    );
}

#[test]
fn graph_send_ambiguous_5xx_reconciles_without_resubmitting() {
    let (c, f) = client(
        Graph,
        vec![
            raw(503, b"private body"),
            ok(
                json!({"value":[{"id":"wrong","isDraft":false,"internetMessageId":"<wrong@example.test>"}]}),
            ),
            ok(json!({"value":[]})),
            ok(json!({"value":[{
                "id":"incoming","isDraft":false,"internetMessageId":"<client@example.test>",
                "from":{"emailAddress":{"address":"alice@example.test"}}
            }]})),
            ok(json!({"value":[{
                "id":"found","isDraft":false,"internetMessageId":"<client@example.test>",
                "from":{"emailAddress":{"address":"ME@example.test"}},
                "sender":{"emailAddress":{"address":"me@example.test"}}
            }]})),
        ],
    );
    assert_eq!(c.send(&draft(), None, MID), Err(Error::Ambiguous));
    assert_eq!(c.reconcile(MID), Ok(None));
    assert_eq!(c.reconcile(MID), Err(Error::Ambiguous));
    assert_eq!(c.reconcile(MID), Ok(Some("found".into())));
    let r = f.done();
    assert_eq!(r.iter().filter(|r| r.method() == Method::POST).count(), 1);
    assert!(r[1].url().path().ends_with("/me/sendMail"));
    assert_eq!(r[1].content_type(), Some("text/plain"));
    assert_eq!(
        parse_mime(&STANDARD.decode(r[1].body()).unwrap())
            .unwrap()
            .internet_id,
        MID
    );
    assert!(r[2].url().path().ends_with("/sentitems/messages"));
    assert_eq!(
        get_query(&r[2], "$filter"),
        "internetMessageId eq '<client@example.test>'"
    );
}

#[test]
fn submission_only_retains_a_usable_gmail_message_id_without_another_request() {
    let identity = json!({"id":"sent-123","threadId":"thread","historyId":"301"});
    for (provider, response, expected) in [
        (Gmail, ok(identity.clone()), Some("sent-123")),
        (Graph, ok(identity), None),
        (Gmail, raw(202, b""), None),
        (Gmail, raw(200, b"{"), None),
        (Gmail, raw(200, br#"{"id":"one","id":"two"}"#), None),
        (Gmail, ok(json!(["sent-123"])), None),
        (Gmail, ok(json!({"id":""})), None),
        (Gmail, ok(json!({"id":42})), None),
        (Gmail, ok(json!({"id":"bad/path"})), None),
        (Gmail, ok(json!({"id":"a".repeat(2049)})), None),
        (
            Gmail,
            ok(json!({"threadId":"thread","historyId":"301","message":{"id":"nested"}})),
            None,
        ),
    ] {
        let (c, f) = client(provider, vec![response]);
        let sender = "me@example.test";
        let options = Default::default();
        assert_eq!(
            c.submit_from_checked(sender, &draft(), None, MID, &options, || Ok(Some("hold"))),
            Ok(Submission::Held("hold"))
        );
        assert_eq!(
            c.send_from_checked(sender, &draft(), None, MID, &options, || Ok(Some("hold"))),
            Ok(Some("hold"))
        );
        assert_eq!(
            c.submit_from_checked(sender, &draft(), None, MID, &options, || Ok(None::<()>)),
            Ok(Submission::Accepted {
                provider_id: expected.map(str::to_owned),
            })
        );
        let requests = f.done();
        assert_eq!(requests.len(), 2); // Profile check and submission.
        assert_eq!(requests[1].method(), Method::POST);
    }
}

#[test]
fn definite_success_rejection_and_input_validation_are_distinct() {
    for p in [Gmail, Graph] {
        let (c, f) = client(p, vec![raw(401, b""), raw(429, b""), raw(202, b"")]);
        assert_eq!(c.send(&draft(), None, MID), Err(Error::Unauthorized));
        assert_eq!(
            c.send(&draft(), None, MID),
            Err(Error::RateLimited { retry_after: 60 })
        );
        assert_eq!(c.send(&draft(), None, MID), Ok(()));
        let mut wrong = draft();
        wrong.account_id = "personal".into();
        assert_eq!(c.send(&wrong, None, MID), Err(Error::AccountMismatch));
        wrong = draft();
        wrong.to.clear();
        assert_eq!(c.send(&wrong, None, MID), Err(Error::Invalid));
        assert_eq!(c.reconcile("bad\r\n@id"), Err(Error::Invalid));
        assert_eq!(f.done().len(), 4);
    }
}

#[test]
fn discovery_maps_well_known_folders_and_preserves_nested_custom_ids() {
    let (c, f) = client(
        Gmail,
        vec![ok(
            json!({"labels":[{"id":"INBOX","name":"Inbox"},{"id":"Label_1","type":"user","name":"Work"},{"id":"STARRED","name":"Starred"}]}),
        )],
    );
    assert_eq!(
        c.folders()
            .unwrap()
            .iter()
            .map(|x| x.id.as_str())
            .collect::<Vec<_>>(),
        ["archive", "inbox", "Label_1"]
    );
    f.done();
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"value":[{"id":"In","displayName":"Localized","childFolderCount":1}]})),
            ok(json!({"id":"In"})),
            ok(json!({"value":[{"id":"custom","displayName":"Work","childFolderCount":0}]})),
            ok(json!({"id":"Arc"})),
            ok(json!({"id":"Del"})),
            ok(json!({"id":"Sent"})),
            ok(json!({"id":"Draft"})),
            ok(json!({"id":"Junk"})),
        ],
    );
    let folders = c.folders().unwrap();
    assert_eq!(folders[0].id, "inbox");
    assert_eq!(folders[1].id, "custom");
    assert!(f.done()[3].url().path().ends_with("/In/childFolders"));
}

#[test]
fn malformed_or_partial_pages_do_not_advance_checkpoints() {
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"value":[],"@odata.nextLink":NEXT,"@odata.deltaLink":DELTA})),
            ok(json!({"value":[]})),
            ok(json!({"value":[graph_msg("m1","InboxID=")],"@odata.deltaLink":DELTA})),
            Err(Error::Offline),
        ],
    );
    assert_eq!(c.backfill("InboxID=", None, 25), Err(Error::Protocol));
    assert_eq!(c.backfill("InboxID=", None, 25), Err(Error::Protocol));
    assert_eq!(c.backfill("InboxID=", None, 25), Err(Error::Offline));
    f.done();
    let (c, f) = client(
        Gmail,
        vec![
            ok(json!({"historyId":"301","history":[{"id":"301","messages":[{"id":"m1"}]}]})),
            ok(json!({"id":"m1","raw":"%bad"})),
            ok(json!({"id":"m1"})),
        ],
    );
    assert_eq!(
        c.changes("all", Some("300"), None, 25),
        Err(Error::Protocol)
    );
    f.done();
}

#[test]
fn malicious_etags_never_reach_a_mutating_request() {
    for tag in ["*", "W/\"v1\"\r\nAuthorization: fake", "\"v1\",\"v2\""] {
        let (c, f) = client(
            Graph,
            vec![ok(json!({"id":"d1","isDraft":true,"@odata.etag":tag}))],
        );
        let prev = RemoteDraft {
            id: "d1".into(),
            revision: tag.into(),
        };
        assert_eq!(c.delete_draft(&prev), Err(Error::Protocol));
        assert!(f.done().iter().all(|r| r.method() == Method::GET));
    }
}

#[test]
fn typed_graph_search_filters_attributes_without_query_interpolation() {
    use spoke_sync::MessageFilter;
    let link = "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?$skip=20";
    let (c, f) = client(
        Graph,
        vec![
            ok(json!({"value":[],"@odata.nextLink":link})),
            ok(json!({"value":[]})),
        ],
    );
    let filter = MessageFilter {
        after: Some(1704067200),
        before: Some(1704153600),
        unread: true,
        starred: true,
        files: true,
        folder: Some("inbox".into()),
    };
    assert_eq!(
        c.filtered(&MessageFilter::default(), None, 20),
        Err(Error::Invalid)
    );
    assert_eq!(
        c.filtered(
            &MessageFilter {
                folder: Some("folder/../me".into()),
                ..Default::default()
            },
            None,
            20
        ),
        Err(Error::Invalid)
    );
    let (page, scope) = c.filtered(&filter, None, 20).unwrap();
    assert!(scope.is_complete());
    assert!(
        c.filtered(&filter, page.next.as_deref(), 20)
            .unwrap()
            .0
            .next
            .is_none()
    );
    let requests = f.done();
    assert_eq!(
        requests[1].url().path(),
        "/v1.0/me/mailFolders/inbox/messages"
    );
    assert_eq!(
        get_query(&requests[1], "$filter"),
        "receivedDateTime ge 2024-01-01T00:00:00Z and receivedDateTime lt 2024-01-02T00:00:00Z and hasAttachments eq true and isRead eq false and flag/flagStatus eq 'flagged'"
    );
    assert!(!requests[1].url().query_pairs().any(|(k, _)| k == "$search"));
    assert_eq!(requests[2].url().as_str(), link);
}
