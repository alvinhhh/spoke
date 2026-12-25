//! What becomes of a draft and of a waiting message once another client changes, sends or deletes the
//! provider's copy. A small mailbox answers like Gmail or Graph, over the actual worker, store and
//! adapters. There is no network fallback.
use super::*;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use spoke_model::Page;
use spoke_sync::{Method, Request as WireRequest, Response, parse_mime};
use std::sync::MutexGuard;
use tempfile::TempDir;

const KEY: [u8; 32] = [71; 32];
const ME: &str = "dana@northwind.example";
const SENDS: [&str; 2] = ["POST messages/send", "POST sendMail"];

type Reply = spoke_sync::Result<Response>;

fn reply(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Ok(Response {
        status,
        retry_after: None,
        body: body.into(),
    })
}
fn ok(body: Value) -> Reply {
    reply(200, body.to_string())
}

/// What the other client does to the copy.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    /// It opens or files it. The content is the same, but the version is new.
    Touched,
    Rewritten,
    /// It takes a hidden recipient off.
    Uncopied,
    /// It adds something that cannot be saved again from here.
    Unreadable,
    Trashed,
    Deleted,
    Sent,
    /// It sends it, and Sent lists it under another Message-ID.
    Renamed,
}

/// A draft or a sent message at the provider.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    key: u32,
    version: u32,
    /// As the adapters name it.
    folder: &'static str,
    draft: bool,
    unreadable: bool,
    mime: String,
}
impl Item {
    fn internet_id(&self) -> &str {
        let mut lines = self.mime.lines();
        let id = lines.find_map(|line| line.strip_prefix("Message-ID: "));
        id.unwrap()
    }
    /// Gmail numbers drafts and messages separately, and every edit makes another message.
    fn gmail(&self) -> Value {
        let labels = match self.folder {
            "sent" => json!(["SENT"]),
            "trash" => json!(["DRAFT", "TRASH"]),
            _ => json!(["DRAFT"]),
        };
        let raw = URL_SAFE_NO_PAD.encode(&self.mime);
        json!({
            "id": format!("m{}v{}", self.key, self.version),
            "threadId": "thread",
            "historyId": self.version.to_string(),
            "internalDate": "1798106400000",
            "labelIds": labels,
            "payload": {"headers":[{"name":"Message-ID","value":self.internet_id()}]},
            "raw": if self.unreadable { Value::Null } else { json!(raw) },
        })
    }
    /// Exchange keeps the ID of an item when it is changed, moved or sent.
    fn graph(&self) -> Value {
        let m = parse_mime(self.mime.as_bytes()).unwrap();
        let people = |list: &[String]| -> Value {
            let person = |a: &String| json!({"emailAddress":{"address":a}});
            list.iter().map(person).collect()
        };
        let folder = match self.folder {
            "sent" => "sentitems",
            "trash" => "deleteditems",
            other => other,
        };
        let files = json!([{"@odata.type":"#microsoft.graph.itemAttachment"}]);
        json!({
            "id": format!("item{}", self.key),
            "@odata.etag": format!("W/\"{}v{}\"", self.key, self.version),
            "changeKey": format!("{}v{}", self.key, self.version),
            "conversationId": "thread",
            "parentFolderId": folder,
            "internetMessageId": self.internet_id(),
            "receivedDateTime": "2026-12-24T10:00:00Z",
            "isRead": true,
            "isDraft": self.draft,
            "flag": {"flagStatus":"notFlagged"},
            "categories": [],
            "subject": m.subject,
            "body": {"contentType":"text","content":m.body},
            "toRecipients": people(&m.to),
            "ccRecipients": people(&m.cc),
            "bccRecipients": people(&m.bcc),
            "attachments": if self.unreadable { files } else { json!([]) },
        })
    }
}

#[derive(Default)]
struct Server {
    graph: bool,
    items: Vec<Item>,
    serial: u32,
    /// Every request, except for what never changes: the profile and the names of the folders.
    calls: Vec<String>,
    /// Requests with this in their path end with this status, or without an answer if it is 0.
    failure: Option<(&'static str, u16)>,
    /// Writes get through, but nobody hears about it.
    mute: bool,
    /// Raised by the next request for a single draft.
    window: Option<Cancel>,
}
impl Server {
    fn answer(&mut self, request: &WireRequest) -> Reply {
        let path = request.url().path();
        let path = path.trim_start_matches("/gmail/v1/users/me");
        let path = path.trim_start_matches("/v1.0/me").trim_start_matches('/');
        let parts = path.split('/').collect::<Vec<_>>();
        match parts[..] {
            ["profile"] => return ok(json!({"emailAddress":ME})),
            [""] => return ok(json!({"id":"dana","mail":ME})),
            ["mailFolders", name] => return ok(json!({"id":name,"parentFolderId":"root"})),
            _ => {}
        }
        self.calls.push(format!("{} {path}", request.method()));
        if parts.len() == 2
            && request.method() == Method::GET
            && let Some(window) = self.window.take()
        {
            window.store(true, Ordering::Release);
        }
        if let Some((part, status)) = self.failure
            && path.contains(part)
        {
            return if status == 0 {
                Err(Remote::Offline)
            } else {
                reply(status, "")
            };
        }
        let answer = if self.graph {
            self.graph(request, &parts)
        } else {
            self.gmail(request, &parts)
        };
        if self.mute && request.method() != Method::GET {
            return Err(Remote::Offline);
        }
        answer
    }
    fn gmail(&mut self, request: &WireRequest, path: &[&str]) -> Reply {
        let mut query = request.url().query_pairs();
        let wanted = query.find(|(key, _)| key == "q");
        let wanted = wanted.map(|(_, q)| q.split_once("rfc822msgid:").unwrap().1.to_owned());
        let list = |folder: &str, id: fn(&Item) -> Value| {
            let matches = |i: &&Item| wanted.as_ref().is_none_or(|id| id == i.internet_id());
            let all = self.items.iter().filter(|i| i.folder == folder);
            all.filter(matches).map(id).collect::<Value>()
        };
        let body = || serde_json::from_slice::<Value>(request.body()).unwrap();
        let mime = |message: &Value| {
            let raw = URL_SAFE_NO_PAD.decode(message["raw"].as_str().unwrap());
            String::from_utf8(raw.unwrap()).unwrap()
        };
        let show = |i: &Item| json!({"id":format!("r{}", i.key),"message":i.gmail()});
        // A message that was sent is no draft any more.
        let draft = |i: &Item| i.draft && path.get(1) == Some(&format!("r{}", i.key).as_str());
        match (request.method().as_str(), path) {
            ("GET", ["messages"]) => {
                ok(json!({"messages":list("sent", |i| json!({"id":i.gmail()["id"]}))}))
            }
            ("GET", ["drafts"]) => {
                ok(json!({"drafts":list("drafts", |i| json!({"id":format!("r{}", i.key)}))}))
            }
            ("GET", ["messages", id]) => {
                let found = self.items.iter().find(|i| i.gmail()["id"] == *id);
                found.map_or(reply(404, ""), |i| ok(i.gmail()))
            }
            ("POST", ["messages", "send"]) => {
                self.add("sent", mime(&body()));
                ok(json!({"id":"sent"}))
            }
            ("POST", ["drafts"]) => {
                self.add("drafts", mime(&body()["message"]));
                ok(show(self.items.last().unwrap()))
            }
            (verb, ["drafts", _]) => {
                let Some(at) = self.items.iter().position(draft) else {
                    return reply(404, "");
                };
                if verb == "DELETE" {
                    self.items.remove(at);
                    return reply(204, "");
                }
                if verb == "PUT" {
                    self.items[at].mime = mime(&body()["message"]);
                    self.items[at].version += 1;
                }
                ok(show(&self.items[at]))
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    fn graph(&mut self, request: &WireRequest, path: &[&str]) -> Reply {
        let mime = || {
            let raw = STANDARD.decode(request.body()).unwrap();
            String::from_utf8(raw).unwrap()
        };
        match (request.method().as_str(), path) {
            ("GET", ["messages"] | ["mailFolders", _, "messages"]) => {
                let mut query = request.url().query_pairs();
                let filter = query.find(|(key, _)| key == "$filter").unwrap().1;
                let all = self.items.iter().map(Item::graph);
                let found = all.filter(|i| {
                    let id = i["internetMessageId"].as_str().unwrap();
                    let here = path.len() == 1 || i["parentFolderId"] == path[1];
                    here && filter == format!("internetMessageId eq '{id}'")
                });
                ok(json!({"value":found.collect::<Vec<_>>()}))
            }
            ("POST", ["sendMail"]) => {
                self.add("sent", mime());
                reply(202, "")
            }
            ("POST", ["messages"]) => {
                self.add("drafts", mime());
                ok(self.items.last().unwrap().graph())
            }
            (verb, ["messages", id, rest @ ..]) => {
                let Some(at) = self.items.iter().position(|i| i.graph()["id"] == *id) else {
                    return reply(404, "");
                };
                if rest == ["$value"] {
                    return reply(200, self.items[at].mime.as_str());
                }
                if verb != "GET" {
                    let current = self.items[at].graph()["@odata.etag"].clone();
                    assert_eq!(request.if_match(), current.as_str(), "a blind write");
                }
                if verb == "DELETE" {
                    self.items.remove(at);
                    return reply(204, "");
                }
                if verb == "PATCH" {
                    let patch: Value = serde_json::from_slice(request.body()).unwrap();
                    let item = &mut self.items[at];
                    let text = patch["body"]["content"].as_str().unwrap();
                    item.rewrite(text);
                    item.version += 1;
                }
                ok(self.items[at].graph())
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    fn add(&mut self, folder: &'static str, mime: String) {
        self.serial += 1;
        self.items.push(Item {
            key: self.serial,
            version: 1,
            folder,
            draft: folder == "drafts",
            unreadable: false,
            mime,
        });
    }
    /// Another client has the only draft open.
    fn change(&mut self, what: Change) {
        let at = self.items.iter().position(|i| i.draft).unwrap();
        let item = &mut self.items[at];
        item.version += 1;
        match what {
            Change::Touched => {}
            Change::Rewritten => item.rewrite("Please cancel our slot."),
            Change::Uncopied => {
                let lines = item.mime.split_inclusive("\r\n");
                item.mime = lines.filter(|line| !line.starts_with("Bcc:")).collect();
            }
            Change::Unreadable => item.unreadable = true,
            Change::Trashed => item.folder = "trash",
            Change::Deleted => {
                self.items.remove(at);
            }
            Change::Sent | Change::Renamed => (item.folder, item.draft) = ("sent", false),
        }
        if what == Change::Renamed {
            let old = self.items[at].internet_id().to_owned();
            let mime = &mut self.items[at].mime;
            *mime = mime.replace(&old, "<renamed@paper.example>");
        }
    }
    fn drafts(&self) -> usize {
        self.items.iter().filter(|i| i.draft).count()
    }
    fn sends(&self) -> usize {
        let sends = self.calls.iter().filter(|c| SENDS.contains(&c.as_str()));
        sends.count()
    }
}
impl Item {
    fn rewrite(&mut self, text: &str) {
        let (head, _) = self.mime.split_once("\r\n\r\n").unwrap();
        self.mime = format!("{head}\r\n\r\n{text}\r\n");
    }
}

struct Wire(Arc<Mutex<Server>>);
impl Transport for Wire {
    fn execute(&self, request: WireRequest) -> Reply {
        self.0.lock().unwrap().answer(&request)
    }
}

struct Fixture {
    engine: Option<Engine>,
    account: Account,
    server: Arc<Mutex<Server>>,
    dir: TempDir,
}
impl Fixture {
    fn new(provider: Provider) -> Self {
        let account = Account {
            id: identity(provider, "dana"),
            email: ME.into(),
            name: "Dana Reyes".into(),
            provider,
            aliases: vec![],
            signature: String::new(),
            sample: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let registered = engine.lock().unwrap().store.register(account.clone());
        registered.unwrap();
        Self {
            engine: Some(engine),
            account,
            server: Arc::new(Mutex::new(Server {
                graph: provider == Provider::Graph,
                ..Server::default()
            })),
            dir,
        }
    }
    fn restart(&mut self) {
        // The store has one owner, so the old one has to go first.
        self.engine = None;
        self.engine = Some(Engine::open(self.dir.path(), &KEY).unwrap());
    }
    fn server(&self) -> MutexGuard<'_, Server> {
        self.server.lock().unwrap()
    }
    fn mailbox<R>(&self, work: impl FnOnce(&mut Mailbox) -> R) -> R {
        let mut state = self.engine.as_ref().unwrap().lock().unwrap();
        work(state.store.mailbox_mut(&self.account.id).unwrap())
    }
    fn client(&self) -> Client<Wire> {
        Client::with_transport(self.account.clone(), Wire(self.server.clone())).unwrap()
    }
    /// The first half of a sync, which does the writing. The other half would ask for new mail.
    fn push(&self) -> Result<()> {
        self.push_until(&Cancel::default())
    }
    fn push_until(&self, cancel: &Cancel) -> Result<()> {
        let engine = self.engine.as_ref().unwrap();
        engine.push(&self.account.id, &self.client(), cancel)
    }
    /// The feed reports what the first item is now, with or without its hidden recipients.
    fn hear(&self, complete: bool) {
        let item = self.server().items[0].clone();
        let known = if self.server().graph {
            item.graph()
        } else {
            item.gmail()
        };
        let mut message = self
            .client()
            .message(known["id"].as_str().unwrap())
            .unwrap();
        if !complete {
            message.bcc.clear();
        }
        let page = Page {
            messages: vec![message],
            ..Page::default()
        };
        self.mailbox(|m| m.apply(&page, None)).unwrap();
    }

    /// Saved long enough ago to be uploaded.
    fn draft(&self) -> Draft {
        self.mailbox(|m| {
            let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
            draft.to = "renewals@filings.example".into();
            draft.bcc = "lee@northwind.example".into();
            draft.subject = "Filing slot".into();
            draft.body = "Please keep our slot.".into();
            draft.revision = 1;
            m.save(&draft, now() - 50).unwrap();
            draft
        })
    }
    fn uploaded(&self) -> Draft {
        let draft = self.draft();
        self.push().unwrap();
        assert_eq!(self.server().drafts(), 1);
        assert_eq!(self.trouble(), None);
        draft
    }
    /// Approves a message whose undo delay is over.
    fn queue(&self, draft: &Draft) {
        self.mailbox(|m| m.queue(draft, now() - 40)).unwrap();
    }
    /// The state of the only message in the outbox.
    fn state(&self) -> Option<String> {
        let rows = self.mailbox(|m| m.outbox()).unwrap();
        rows.first().map(|o| o.state.clone())
    }
    fn trouble(&self) -> Option<String> {
        let rows = self.mailbox(|m| m.draft_troubles()).unwrap();
        rows.first().map(|t| t.state.clone())
    }
}
/// The providers name drafts and their versions differently.
fn each(test: impl Fn(Fixture)) {
    for provider in [Provider::Gmail, Provider::Graph] {
        test(Fixture::new(provider));
    }
}

#[test]
fn a_copy_with_our_own_content_holds_nothing_up() {
    each(|f| {
        let draft = f.uploaded();
        f.queue(&draft);
        f.server().calls.clear();
        f.push().unwrap();
        // The look at the copy comes right before the message goes out, and costs one request.
        let expected = if f.server().graph {
            [
                "GET mailFolders/sentitems/messages",
                "GET messages",
                "GET messages/item1",
                "POST sendMail",
                "GET messages/item1",
                "DELETE messages/item1",
            ]
        } else {
            [
                "GET messages",
                "GET messages",
                "GET drafts/r1",
                "POST messages/send",
                "GET drafts/r1",
                "DELETE drafts/r1",
            ]
        };
        assert_eq!(f.server().calls, expected);
        assert_eq!(f.state(), None);
    });
    each(|f| {
        let draft = f.uploaded();
        f.queue(&draft);
        f.server().change(Change::Touched);
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
        assert_eq!(f.server().drafts(), 0);
    });
}

#[test]
fn a_message_waits_for_a_person_once_another_client_took_its_copy() {
    for change in [
        Change::Rewritten,
        Change::Uncopied,
        Change::Unreadable,
        Change::Trashed,
        Change::Deleted,
        Change::Sent,
        Change::Renamed,
    ] {
        each(|mut f| {
            let draft = f.uploaded();
            // It becomes due while this device is asleep, so no feed has reported anything.
            f.queue(&draft);
            f.server().change(change);
            let theirs = f.server().items.clone();
            f.push().unwrap();
            let edited = matches!(
                change,
                Change::Rewritten | Change::Uncopied | Change::Unreadable
            );
            let state = if edited { "failed" } else { "uncertain" };
            assert_eq!(f.state().as_deref(), Some(state), "{change:?}");
            // It never left, so there is nothing to look for either.
            f.server().calls.clear();
            f.push().unwrap();
            f.restart();
            f.push().unwrap();
            assert_eq!(f.server().calls, [""; 0], "{change:?}");
            assert_eq!(f.state().as_deref(), Some(state), "{change:?}");
            assert_eq!(f.mailbox(|m| m.draft(&draft.id)), Ok(Some(draft.clone())));

            // They take it back, and are told why it was held.
            if edited {
                assert_eq!(f.mailbox(|m| m.cancel(&draft.id)), Ok(draft.clone()));
                assert_eq!(f.trouble().as_deref(), Some("conflict"));
                let early = f.mailbox(|m| m.queue(&draft, now() - 40));
                assert_eq!(early, Err(spoke_store::Error::Conflict));
                f.mailbox(|m| m.keep_local(&draft.id)).unwrap();
            } else {
                let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
                let back = f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true));
                assert_eq!(back, Ok(draft.clone()));
                assert_eq!(f.trouble().as_deref(), Some("missing"));
            }
            // Only now it goes out, and what the other client has is left alone.
            f.queue(&draft);
            f.push().unwrap();
            assert_eq!((f.state(), f.server().sends()), (None, 1), "{change:?}");
            assert_eq!(f.server().items[..theirs.len()], theirs, "{change:?}");
        });
    }
}

#[test]
fn a_message_that_was_sent_elsewhere_is_done_once_sent_lists_it() {
    each(|f| {
        let draft = f.uploaded();
        f.queue(&draft);
        // Graph knows the item by its ID, even if the Message-ID was replaced.
        let renamed = f.server().graph;
        f.server().change(if renamed {
            Change::Renamed
        } else {
            Change::Sent
        });
        f.push().unwrap();
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        f.hear(true);
        assert_eq!(f.state(), None);
        assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn a_message_written_offline_needs_no_decision() {
    each(|f| {
        let draft = f.draft();
        f.server().failure = Some(("", 0));
        f.push().unwrap();
        assert_eq!(f.trouble().as_deref(), Some("unconfirmed"));
        f.server().failure = None;
        f.queue(&draft);
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
    });
}

#[test]
fn an_upload_without_an_answer_is_looked_for_before_the_message_goes_out() {
    for (change, held) in [
        (None, None),
        (Some(Change::Touched), None),
        (Some(Change::Rewritten), Some("failed")),
        (Some(Change::Uncopied), Some("failed")),
        (Some(Change::Unreadable), Some("failed")),
        (Some(Change::Sent), Some("uncertain")),
        // This looks as if it never arrived.
        (Some(Change::Deleted), None),
    ] {
        each(|f| {
            let draft = f.draft();
            f.server().mute = true;
            f.push().unwrap();
            f.server().mute = false;
            assert_eq!(f.server().drafts(), 1);
            assert_eq!(f.trouble().as_deref(), Some("unconfirmed"));
            if let Some(change) = change {
                f.server().change(change);
            }
            f.queue(&draft);
            f.push().unwrap();
            assert_eq!(f.state().as_deref(), held, "{change:?}");
            let sends = usize::from(held.is_none());
            assert_eq!(f.server().sends(), sends, "{change:?}");
            if held.is_none() {
                assert_eq!(f.server().drafts(), 0, "{change:?} leaves a copy");
            }
        });
    }
}

#[test]
fn a_look_that_fails_or_is_interrupted_leaves_the_message_in_the_queue() {
    for status in [0, 401, 429, 503] {
        each(|f| {
            let draft = f.uploaded();
            f.queue(&draft);
            let copy = if f.server().graph { "/item1" } else { "/r1" };
            f.server().failure = Some((copy, status));
            assert!(f.push().is_err(), "{status}");
            assert_eq!(f.state().as_deref(), Some("queued"), "{status}");
            assert_eq!(f.server().sends(), 0);
            // The next attempt looks again.
            f.server().failure = None;
            f.server().change(Change::Sent);
            let job = f.mailbox(|m| m.claim(now() + 900)).unwrap().unwrap();
            let decision = preflight(&f.client(), &job, &Cancel::default());
            assert_eq!(decision, Ok(Some(SendOutcome::Missing)));
        });
    }
    each(|f| {
        let draft = f.uploaded();
        f.queue(&draft);
        let cancel = Cancel::default();
        f.server().window = Some(cancel.clone());
        assert_eq!(f.push_until(&cancel), Err(Error::Cancelled));
        assert_eq!(f.state().as_deref(), Some("queued"));
        assert_eq!(f.server().sends(), 0);
    });
}

#[test]
fn news_of_a_copy_leads_to_a_look_and_never_to_a_write() {
    for (change, complete, looks, trouble) in [
        // The feed already shows that this is our own content.
        (Change::Touched, true, false, None),
        // It can omit hidden recipients, which proves nothing.
        (Change::Touched, false, true, None),
        (Change::Rewritten, true, true, Some("conflict")),
        (Change::Uncopied, true, true, Some("conflict")),
        (Change::Trashed, true, true, Some("missing")),
        (Change::Sent, true, true, Some("missing")),
    ] {
        each(|f| {
            // Graph lists the very item that was the draft. At Gmail the draft could still exist.
            let looks = looks && !(change == Change::Sent && f.server().graph);
            let mut draft = f.uploaded();
            f.server().change(change);
            f.hear(complete);
            if looks {
                assert_eq!(f.trouble().as_deref(), Some("unconfirmed"), "{change:?}");
            }
            f.server().calls.clear();
            f.push().unwrap();
            f.push().unwrap();
            let calls = std::mem::take(&mut f.server().calls);
            assert_eq!(!calls.is_empty(), looks, "{change:?}");
            assert!(calls.iter().all(|c| c.starts_with("GET ")), "{change:?}");
            assert_eq!(f.trouble().as_deref(), trouble, "{change:?}");
            assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![draft.clone()]));
            if trouble.is_some() {
                return;
            }
            // The next edit goes on from the version that was found.
            draft.revision += 1;
            draft.body = "Please keep our slot on Friday.".into();
            f.mailbox(|m| m.save(&draft, now() - 10)).unwrap();
            f.push().unwrap();
            assert_eq!(f.trouble(), None);
            let server = f.server();
            assert!(server.items[0].mime.contains("on Friday"));
            assert_eq!((server.items.len(), server.items[0].version), (1, 3));
        });
    }
}
