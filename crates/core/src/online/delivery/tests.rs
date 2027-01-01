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

mod claims;
mod conflicts;
mod paging;
mod senders;
mod separate;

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
    /// It picks another address to send from.
    OtherSender,
    /// It asks for answers at another address.
    Redirected,
    /// It formats a few words. The plain text stays the same.
    Restyled,
    /// It adds something that cannot be saved again from here.
    Unreadable,
    Trashed,
    Deleted,
    Sent,
    /// It sends it, and Sent lists it under another Message-ID.
    Renamed,
}
/// The copy is still a draft, but it holds work that is not ours.
const EDITS: [Change; 6] = [
    Change::Rewritten,
    Change::Uncopied,
    Change::OtherSender,
    Change::Redirected,
    Change::Restyled,
    Change::Unreadable,
];

/// A draft or a sent message at the provider.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    key: u32,
    version: u32,
    gmail_at: i64,
    /// As the adapters name it.
    folder: &'static str,
    draft: bool,
    unreadable: bool,
    /// It has an HTML version too, with the same words as the plain one.
    styled: bool,
    mime: String,
}
impl Item {
    fn internet_id(&self) -> &str {
        let mut lines = self.mime.lines();
        let id = lines.find_map(|line| line.strip_prefix("Message-ID: "));
        id.unwrap()
    }
    /// What the provider hands out as MIME. Only this shows any formatting.
    fn source(&self) -> String {
        if !self.styled {
            return self.mime.clone();
        }
        let (head, text) = self.mime.split_once("\r\n\r\n").unwrap();
        let text = text.trim_end();
        let html = text.replace("our slot", "<b>our slot</b>");
        assert_ne!(html, text);
        let lines = head.split("\r\n");
        let (own, common): (Vec<_>, Vec<_>) = lines.partition(|l| l.starts_with("Content-"));
        let (own, common) = (own.join("\r\n"), common.join("\r\n"));
        format!(
            "{common}\r\nContent-Type: multipart/alternative; boundary=\"both\"\r\n\r\n\
            --both\r\n{own}\r\n\r\n{text}\r\n\
            --both\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<div>{html}</div>\r\n\
            --both--\r\n"
        )
    }
    /// Gmail numbers drafts and messages separately, and every edit makes another message.
    fn gmail(&self) -> Value {
        let labels = match self.folder {
            "sent" => json!(["SENT"]),
            "trash" => json!(["DRAFT", "TRASH"]),
            _ => json!(["DRAFT"]),
        };
        let raw = URL_SAFE_NO_PAD.encode(self.source());
        json!({
            "id": format!("m{}v{}", self.key, self.version),
            "threadId": "thread",
            "historyId": self.version.to_string(),
            "internalDate": (self.gmail_at * 1000).to_string(),
            "labelIds": labels,
            "payload": {"headers":[{"name":"Message-ID","value":self.internet_id()},
                {"name":"From","value":parse_mime(self.mime.as_bytes()).unwrap().from}]},
            "raw": if self.unreadable { Value::Null } else { json!(raw) },
        })
    }
    /// Exchange keeps the ID of an item when it is changed, moved or sent. The body is what it
    /// returns to a client that prefers text, so it does not tell whether there is formatting.
    fn graph(&self) -> Value {
        let m = parse_mime(self.mime.as_bytes()).unwrap();
        let person = |a: &String| json!({"emailAddress":{"address":a}});
        let people = |list: &[String]| -> Value { list.iter().map(person).collect() };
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
            // The mailbox stays the sender, whatever address the message is from.
            "sender": {"emailAddress":{"address":ME}},
            "from": {"emailAddress":{"name":m.sender_name,"address":m.from}},
            "replyTo": if m.reply_to.is_empty() { json!([]) } else { json!([person(&m.reply_to)]) },
            "toRecipients": people(&m.to),
            "ccRecipients": people(&m.cc),
            "bccRecipients": people(&m.bcc),
            "attachments": if self.unreadable { files } else { json!([]) },
        })
    }
}

/// Graph leaves out what a request does not select, except for the ETag.
fn selected(request: &WireRequest, mut item: Value) -> Value {
    let query = |name: &str| {
        let mut pairs = request.url().query_pairs();
        let found = pairs.find(|(key, _)| key == name);
        found.map(|(_, value)| value.into_owned())
    };
    let Some(fields) = query("$select") else {
        return item;
    };
    let files = query("$expand").is_some_and(|e| e.starts_with("attachments"));
    item.as_object_mut().unwrap().retain(|key, _| {
        let wanted = fields.split(',').any(|field| field == key.as_str());
        wanted || key.starts_with('@') || (files && key == "attachments")
    });
    item
}

#[derive(Default)]
struct Server {
    graph: bool,
    senders: Option<Value>,
    items: Vec<Item>,
    serial: u32,
    /// Every request, except for what never changes: the profile and the names of the folders.
    calls: Vec<String>,
    /// Unfiltered Sent offsets and history cursors for this mailbox.
    sent_pages: Vec<usize>,
    sent_history: Vec<String>,
    /// No connection can be made. Nothing leaves the device, and the transport can prove it.
    unplugged: bool,
    /// Requests with this in their path end with this status, or without an answer if it is 0.
    failure: Option<(&'static str, u16)>,
    /// The item disappeared between the version check and DELETE.
    gone_on_delete: bool,
    /// The recent list has caught up but the search index has not.
    draft_index_lags: bool,
    /// A second client sends a known draft after the last Sent check.
    send_on_draft_refresh: bool,
    /// The send lands just after the original Sent check and before the next draft read.
    send_on_draft_lookup: bool,
    /// A listed draft's first metadata read fails.
    metadata_error: Option<u16>,
    /// The draft is listed, then removed as its contents are fetched.
    gone_on_compare: bool,
    /// The server returns an error without deleting anything.
    reject_delete: Option<u16>,
    /// Writes get through, but nobody hears about it.
    mute: bool,
    /// Raised by the next request for a single draft.
    window: Option<Cancel>,
    send_on_read: bool,
}
impl Server {
    fn answer(&mut self, request: &WireRequest) -> Reply {
        let path = request.url().path();
        let path = path.trim_start_matches("/gmail/v1/users/me");
        let path = path.trim_start_matches("/v1.0/me").trim_start_matches('/');
        let parts = path.split('/').collect::<Vec<_>>();
        match parts[..] {
            ["profile"] => return ok(json!({"emailAddress":ME,"historyId":"150"})),
            [""] => return ok(json!({"id":"dana","mail":ME})),
            ["mailFolders", name] => return ok(json!({"id":name,"parentFolderId":"root"})),
            _ => {}
        }
        if self.unplugged {
            // As in `Http`, only a write is told apart from one whose answer was lost.
            return Err(if request.method() == Method::GET {
                Remote::Offline
            } else {
                Remote::NotConnected
            });
        }
        self.calls.push(format!("{} {path}", request.method()));
        if self.send_on_draft_lookup
            && request.method() == Method::GET
            && matches!(
                parts.as_slice(),
                ["drafts", ..] | ["mailFolders", "drafts", "messages"]
            )
        {
            self.send_on_draft_lookup = false;
            self.change(Change::Sent);
        }
        if self.send_on_draft_refresh
            && matches!(parts.as_slice(), ["messages", _])
            && request.method() == Method::GET
            && request
                .url()
                .query_pairs()
                .any(|(k, v)| k == "$select" && v == "id,isDraft,changeKey,parentFolderId")
        {
            self.send_on_draft_refresh = false;
            self.change(Change::Renamed);
        }
        if matches!(parts.as_slice(), ["drafts", _])
            && request.method() == Method::GET
            && request
                .url()
                .query_pairs()
                .any(|(k, v)| k == "format" && v == "metadata")
            && let Some(code) = self.metadata_error.take()
        {
            if code == 404 {
                self.change(Change::Deleted);
            }
            return reply(code, "");
        }
        if self.gone_on_compare
            && request.method() == Method::GET
            && (matches!(parts.as_slice(), ["messages", _, "$value"])
                || (matches!(parts.as_slice(), ["drafts", _])
                    && request
                        .url()
                        .query_pairs()
                        .any(|(k, v)| k == "format" && v == "raw")))
        {
            self.gone_on_compare = false;
            self.change(Change::Deleted);
            return reply(404, "");
        }
        if let Some(status) = self.reject_delete
            && request.method() == Method::DELETE
        {
            return reply(status, "");
        }
        if self.gone_on_delete && request.method() == Method::DELETE {
            self.change(Change::Deleted);
            return reply(404, "");
        }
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
        let body = || serde_json::from_slice::<Value>(request.body()).unwrap();
        let mime = |message: &Value| {
            let raw = URL_SAFE_NO_PAD.decode(message["raw"].as_str().unwrap());
            String::from_utf8(raw.unwrap()).unwrap()
        };
        let show = |i: &Item| json!({"id":format!("r{}", i.key),"message":i.gmail()});
        // A message that was sent is no draft any more.
        let draft = |i: &Item| i.draft && path.get(1) == Some(&format!("r{}", i.key).as_str());
        match (request.method().as_str(), path) {
            ("GET", ["settings", "sendAs"]) => {
                ok(self.senders.clone().expect("unexpected sender discovery"))
            }
            ("GET", ["messages"]) => self.gmail_sent(request),
            ("GET", ["history"]) => self.gmail_sent_history(request),
            ("GET", ["drafts"]) => {
                let mut query = request.url().query_pairs();
                let wanted = query.find(|(key, _)| key == "q");
                let id = wanted
                    .as_ref()
                    .map(|(_, q)| q.strip_prefix("rfc822msgid:").unwrap());
                if self.draft_index_lags && wanted.is_some() {
                    return ok(json!({"drafts":[]}));
                }
                let drafts = self.items.iter().filter(|i| i.folder == "drafts");
                let matches = drafts.filter(|i| id.is_none_or(|id| id == i.internet_id()));
                let ids = matches.map(|i| json!({"id":format!("r{}", i.key)}));
                ok(json!({"drafts":ids.collect::<Value>()}))
            }
            ("GET", ["messages", id]) => {
                let found = self.items.iter().find(|i| i.gmail()["id"] == *id);
                found.map_or(reply(404, ""), |i| {
                    let mut message = i.gmail();
                    if let Some(old) = i
                        .mime
                        .lines()
                        .find_map(|l| l.strip_prefix("X-Google-Original-Message-ID: "))
                    {
                        message["payload"]["headers"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"name":"X-Google-Original-Message-ID","value":old}));
                    }
                    ok(message)
                })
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
                    self.items[at].styled = false;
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
                let found = found.map(|i| selected(request, i));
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
                    let body = self.items[at].source();
                    if std::mem::take(&mut self.send_on_read) {
                        self.change(Change::Sent);
                    }
                    return reply(200, body);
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
                ok(selected(request, self.items[at].graph()))
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    fn add(&mut self, folder: &'static str, mime: String) {
        self.serial += 1;
        self.items.push(Item {
            key: self.serial,
            version: 1,
            gmail_at: 1_798_106_400,
            folder,
            draft: folder == "drafts",
            unreadable: false,
            styled: false,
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
            Change::OtherSender => item.mime = item.mime.replace(ME, "office@northwind.example"),
            Change::Redirected => {
                let header = "Reply-To: office@northwind.example\r\n";
                item.mime.insert_str(0, header);
            }
            Change::Restyled => item.styled = true,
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
        self.styled = false;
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
        engine.push(&self.account.id, &self.client(), cancel, None)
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
        self.draft_at(now() - 60)
    }
    fn draft_at(&self, created: i64) -> Draft {
        self.mailbox(|m| {
            let mut draft = compose::compose(m, None, Mode::New, None, created).unwrap();
            draft.to = "renewals@filings.example".into();
            draft.bcc = "lee@northwind.example".into();
            draft.subject = "Filing slot".into();
            draft.body = "Please keep our slot.".into();
            draft.revision = 1;
            m.save(&draft, created + 10).unwrap();
            draft
        })
    }
    fn uploaded_reply(&self) -> Draft {
        self.uploaded_reply_to(ME)
    }
    fn uploaded_reply_to(&self, address: &str) -> Draft {
        let draft = self.mailbox(|m| {
            m.apply(
                &Page {
                    messages: vec![Message {
                        account_id: m.account.id.clone(),
                        id: "original".into(),
                        thread_id: "thread".into(),
                        internet_id: "filing@example.test".into(),
                        subject: "Filing slot".into(),
                        from: "renewals@filings.example".into(),
                        to: vec![address.into()],
                        folder: "inbox".into(),
                        at: now() - 300,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
            let mut draft =
                compose::compose(m, Some("thread".into()), Mode::Reply, None, now() - 60).unwrap();
            draft.bcc = "lee@northwind.example".into();
            draft.body = "Please keep our slot.".into();
            draft.revision = 1;
            m.save(&draft, now() - 50).unwrap();
            draft
        });
        self.push().unwrap();
        assert_eq!(self.server().drafts(), 1);
        assert!(self.server().items[0].mime.contains("filing@example.test"));
        draft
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
    #[track_caller]
    fn assert_missing_review_required(&self, draft: &Draft) {
        let result =
            self.mailbox(|m| m.queue_if_current(draft, now() - 40, Some(draft.revision), false));
        assert_eq!(result, Err(spoke_store::Error::DraftMissing));
        assert_eq!(self.state(), None);
        assert_eq!(
            self.mailbox(|m| m.draft(&draft.id)),
            Ok(Some(draft.clone()))
        );
    }
    /// An explicit send after reviewing the provider's missing copy.
    fn queue_after_review(&self, draft: &Draft) {
        self.mailbox(|m| m.queue_if_current(draft, now() - 40, Some(draft.revision), true))
            .unwrap();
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
fn a_reply_survives_a_version_check_and_removes_its_provider_copy() {
    each(|mut f| {
        let d = f.uploaded_reply();
        f.restart();
        f.server().change(Change::Touched);
        f.hear(false);
        assert_eq!(f.trouble().as_deref(), Some("unconfirmed"));
        f.push().unwrap();
        assert_eq!(f.trouble(), None);
        f.queue(&d);
        f.server().change(Change::Touched);
        f.push().unwrap();
        assert_eq!(f.state(), None);
        assert_eq!(f.server().sends(), 1);
        assert_eq!(f.server().drafts(), 0);
    });
}

#[test]
fn cleanup_recognizes_a_revised_reply_only_when_its_parent_still_matches() {
    for changed in [false, true] {
        each(|mut f| {
            let d = f.uploaded_reply();
            f.mailbox(|m| m.discard(&d.id)).unwrap();
            f.restart();
            f.server().change(Change::Touched);
            if changed {
                let mut server = f.server();
                let mime = &mut server.items[0].mime;
                *mime = mime.replace("filing@example.test", "unrelated@example.test");
            }
            f.push().unwrap();
            assert_eq!(f.server().drafts(), usize::from(changed));
            assert_eq!(f.server().sends(), 0);
        });
    }
}

#[test]
fn a_copy_with_our_own_content_holds_nothing_up() {
    each(|f| {
        let draft = f.uploaded();
        f.queue(&draft);
        f.server().calls.clear();
        f.push().unwrap();
        // No Sent search for a brand-new Message-ID. The last read before POST checks the draft.
        let expected = if f.server().graph {
            vec![
                "GET messages/item1",
                "GET messages/item1",
                "POST sendMail",
                "GET messages/item1",
                "DELETE messages/item1",
            ]
        } else {
            vec![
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
    let taken = [
        Change::Trashed,
        Change::Deleted,
        Change::Sent,
        Change::Renamed,
    ];
    for change in EDITS.into_iter().chain(taken) {
        each(|mut f| {
            let draft = f.uploaded();
            // It becomes due while this device is asleep, so no feed has reported anything.
            f.queue(&draft);
            f.server().change(change);
            let theirs = f.server().items.clone();
            f.push().unwrap();
            let edited = EDITS.contains(&change);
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
                f.queue(&draft);
            } else {
                let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
                let back = f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true));
                assert_eq!(back, Ok(draft.clone()));
                assert_eq!(f.trouble().as_deref(), Some("missing"));
                f.assert_missing_review_required(&draft);
                f.queue_after_review(&draft);
            }
            // Even after the user takes it back, check Sent before submitting.
            // Graph keeps an immutable ID when the Message-ID changes.
            let already_sent =
                change == Change::Sent || (change == Change::Renamed && f.server().graph);
            f.push().unwrap();
            assert_eq!(
                (f.state(), f.server().sends()),
                (None, usize::from(!already_sent)),
                "{change:?}"
            );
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
        f.server().unplugged = true;
        assert!(f.push().is_err());
        // The upload never left, so no copy can exist and none is in doubt.
        assert_eq!(f.server().calls, [""; 0]);
        assert_eq!(f.trouble().as_deref(), Some("retrying"));
        f.server().unplugged = false;
        f.queue(&draft);
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
        assert_eq!(f.server().items.len(), 1);
    });
}

#[test]
fn a_lost_answer_without_any_trace_waits_for_a_person() {
    each(|mut f| {
        let draft = f.draft();
        f.server().failure = Some(("", 0));
        f.push().unwrap();
        assert_eq!(f.trouble().as_deref(), Some("unconfirmed"));
        // A later attempt that cannot connect says nothing about the first one.
        f.server().unplugged = true;
        f.mailbox(|m| m.retry_draft(&draft.id)).unwrap();
        assert!(f.push().is_err());
        assert_eq!(f.trouble().as_deref(), Some("unconfirmed"));

        f.server().unplugged = false;
        f.server().failure = None;
        f.server().calls.clear();
        f.queue(&draft);
        f.push().unwrap();
        // It looked and found nothing. That is no proof that nobody has sent the copy.
        let calls = std::mem::take(&mut f.server().calls);
        assert!(!calls.is_empty() && calls.iter().all(|c| c.starts_with("GET ")));
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        f.push().unwrap();
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().calls, [""; 0]);
        assert_eq!(f.state().as_deref(), Some("uncertain"));

        let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        let back = f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true));
        assert_eq!(back, Ok(draft.clone()));
        f.queue_after_review(&draft);
        f.push().unwrap();
        assert_eq!((f.state(), f.server().sends()), (None, 1));
    });
}

#[test]
fn an_upload_without_an_answer_is_looked_for_before_the_message_goes_out() {
    let gone = [
        Change::Sent,
        Change::Renamed,
        Change::Trashed,
        // This looks as if it never arrived, or as if it was sent under another Message-ID.
        Change::Deleted,
    ];
    let cases = [(None, None), (Some(Change::Touched), None)]
        .into_iter()
        .chain(EDITS.map(|change| (Some(change), Some("failed"))))
        .chain(gone.map(|change| (Some(change), Some("uncertain"))));
    for (change, held) in cases {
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
            let theirs = f.server().items.clone();
            f.queue(&draft);
            f.push().unwrap();
            assert_eq!(f.state().as_deref(), held, "{change:?}");
            let sends = usize::from(held.is_none());
            assert_eq!(f.server().sends(), sends, "{change:?}");
            if held.is_none() {
                assert_eq!(f.server().drafts(), 0, "{change:?} leaves a copy");
                return;
            }
            // It stays held, and what the other client has is left alone.
            f.push().unwrap();
            assert_eq!(f.state().as_deref(), held, "{change:?}");
            assert_eq!(f.server().sends(), 0, "{change:?}");
            assert_eq!(f.server().items, theirs, "{change:?}");
        });
    }
}

#[test]
fn an_edit_or_a_discard_here_leaves_the_work_of_another_client_alone() {
    let edits = [
        Some("Please keep our slot on Friday."),
        // Saved again without a change. The same words are still not the same draft.
        Some("Please keep our slot."),
        None,
    ];
    for change in EDITS.into_iter().chain([Change::Touched]) {
        for (edit, lost) in edits.into_iter().flat_map(|e| [(e, false), (e, true)]) {
            each(|f| {
                let case = format!("{change:?}, {edit:?}, answer lost: {lost}");
                let mut draft = f.draft();
                f.server().mute = lost;
                f.push().unwrap();
                f.server().mute = false;
                f.server().change(change);
                let theirs = f.server().items.clone();
                f.server().calls.clear();
                if let Some(text) = edit {
                    draft.revision += 1;
                    draft.body = text.into();
                    f.mailbox(|m| m.save(&draft, now() - 10)).unwrap();
                    // Without this, an upload whose answer was lost waits a few seconds.
                    f.mailbox(|m| m.retry_draft(&draft.id)).unwrap();
                } else {
                    f.mailbox(|m| m.discard(&draft.id)).unwrap();
                }
                f.push().unwrap();
                f.push().unwrap();
                let kept = Vec::from_iter(edit.map(|_| draft.clone()));
                assert_eq!(f.mailbox(|m| m.drafts()), Ok(kept), "{case}");
                if change == Change::Touched {
                    // Only the version is new, so it is still ours to replace or delete.
                    assert_eq!(f.trouble(), None, "{case}");
                    let server = f.server();
                    assert_eq!(server.items.len(), usize::from(edit.is_some()), "{case}");
                    let holds = |text: &str| server.items[0].mime.contains(text);
                    assert!(edit.is_none_or(holds), "{case}");
                    return;
                }
                let trouble = edit.map(|_| "conflict");
                assert_eq!(f.trouble().as_deref(), trouble, "{case}");
                let server = f.server();
                assert_eq!(server.items, theirs, "{case}");
                assert!(!server.calls.is_empty(), "{case}");
                let reads = server.calls.iter().all(|c| c.starts_with("GET "));
                assert!(reads, "{case}: {:?}", server.calls);
            });
        }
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
            let decision = final_check(&f.client(), &job, None, &Cancel::default());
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
        // The recipients and the text are ours. Only the look itself can tell the difference.
        (Change::OtherSender, false, true, Some("conflict")),
        (Change::Redirected, false, true, Some("conflict")),
        (Change::Restyled, false, true, Some("conflict")),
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

#[test]
fn a_look_while_a_message_waits_stops_it_or_goes_on_from_the_new_version() {
    for change in EDITS.into_iter().chain([Change::Touched]) {
        each(|f| {
            let draft = f.uploaded();
            // It can still be undone, so the look at the copy comes before the message is due.
            f.mailbox(|m| m.queue(&draft, now())).unwrap();
            f.server().change(change);
            f.hear(false);
            let theirs = f.server().items.clone();
            f.server().calls.clear();
            f.push().unwrap();
            let calls = std::mem::take(&mut f.server().calls);
            assert!(!calls.is_empty(), "{change:?}");
            assert!(calls.iter().all(|c| c.starts_with("GET ")), "{change:?}");
            assert_eq!(f.server().items, theirs, "{change:?}");
            let job = f.mailbox(|m| m.claim(now() + 900)).unwrap();
            if change == Change::Touched {
                let job = job.unwrap();
                let decision = final_check(&f.client(), &job, None, &Cancel::default());
                assert_eq!(decision, Ok(None));
            } else {
                // Accepting the new version here would let the message out without another look.
                assert!(job.is_none(), "{change:?}");
                assert_eq!(f.state().as_deref(), Some("failed"), "{change:?}");
                assert_eq!(f.trouble().as_deref(), Some("conflict"), "{change:?}");
            }
        });
    }
}

#[test]
fn reverting_an_edit_after_a_lost_send_does_not_send_the_same_message_again() {
    for seen_in_feed in [false, true] {
        each(|mut f| {
            let mut draft = f.draft();
            f.queue(&draft);
            f.server().mute = true;
            assert!(f.push().is_err());
            f.server().mute = false;
            assert_eq!(f.server().sends(), 1);
            let lost = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
            f.mailbox(|m| m.abandon(&draft.id, &lost.internet_id, true))
                .unwrap();
            let original = draft.body.clone();
            draft.revision += 1;
            draft.body.push_str(" Please call today.");
            f.mailbox(|m| m.save(&draft, now() - 40)).unwrap();
            if seen_in_feed {
                f.hear(true);
                assert!(!f.mailbox(|m| m.earlier_sends()).unwrap()[0].unchanged);
            }
            f.restart();
            draft.revision += 1;
            draft.body = original;
            f.mailbox(|m| m.save(&draft, now() - 35)).unwrap();
            if seen_in_feed {
                assert!(f.mailbox(|m| m.earlier_sends()).unwrap()[0].unchanged);
                let queued = f.mailbox(|m| m.queue(&draft, now() - 30)).unwrap();
                assert_eq!(queued.state, "submitted");
            } else {
                f.queue(&draft);
            }
            f.push().unwrap();
            assert_eq!(f.server().sends(), 1);
            assert_eq!(f.state(), None);
        });
    }
}

#[test]
fn queue_requires_acknowledgement_when_the_gmail_copy_disappears_without_an_edit() {
    let f = Fixture::new(Provider::Gmail);
    let draft = f.uploaded();
    let mut request = json!({
        "op": "queue", "draft": draft, "sender": ME, "expectedRevision": draft.revision
    });
    f.server().change(Change::Touched);
    f.hear(false);
    f.server().change(Change::Deleted);
    f.push().unwrap();
    assert_eq!(f.trouble().as_deref(), Some("missing"));

    let engine = f.engine.as_ref().unwrap();
    assert_eq!(
        engine.execute(serde_json::from_value(request.clone()).unwrap()),
        Err(Error::Store(spoke_store::Error::DraftMissing))
    );
    assert_eq!(f.state(), None);
    assert_eq!(f.mailbox(|m| m.draft(&draft.id)), Ok(Some(draft.clone())));
    assert_eq!(f.trouble().as_deref(), Some("missing"));

    request["acknowledgeMissing"] = json!(true);
    let queued = engine
        .execute(serde_json::from_value(request).unwrap())
        .unwrap();
    assert_eq!(queued["draftId"], draft.id);
    assert_eq!(f.state().as_deref(), Some("queued"));
    assert_eq!(f.server().sends(), 0);
}

#[test]
fn missing_copy_in_sent_is_found_before_another_submission() {
    for keep_local in [false, true] {
        each(|mut f| {
            let draft = f.uploaded();
            f.server().change(Change::Touched);
            f.hear(false);
            f.server().change(Change::Sent);
            f.push().unwrap();
            assert_eq!(f.trouble().as_deref(), Some("missing"));
            if keep_local {
                assert_eq!(f.mailbox(|m| m.keep_local(&draft.id)), Ok(draft.clone()));
            }
            f.restart();
            f.assert_missing_review_required(&draft);
            f.queue_after_review(&draft);
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0);
            assert_eq!(f.state(), None);
            assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
        });
    }
}

#[test]
fn a_different_version_in_sent_never_consumes_the_local_draft() {
    each(|mut f| {
        let draft = f.uploaded();
        f.server().change(Change::Touched);
        f.hear(false);
        f.server().change(Change::Rewritten);
        f.server().change(Change::Sent);
        f.push().unwrap();
        assert_eq!(f.trouble().as_deref(), Some("missing"));
        f.restart();
        f.queue_after_review(&draft);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
        assert!(!held.submitted);
        assert_eq!(
            f.mailbox(|m| m.cancel(&draft.id)),
            Err(spoke_store::Error::Uncertain)
        );
        assert_eq!(
            f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true)),
            Ok(draft)
        );
    });
}

#[test]
fn a_moved_graph_copy_is_recognized_even_after_uploading_a_replacement() {
    for renewed in [false, true] {
        for place in ["archive", "trash", "sent"] {
            let mut f = Fixture::new(Provider::Graph);
            let draft = f.uploaded();
            f.server().change(Change::Touched);
            f.hear(false);
            f.server().change(Change::Renamed);
            f.server().items[0].folder = place;
            f.push().unwrap();
            assert_eq!(f.trouble().as_deref(), Some("missing"));
            if renewed {
                f.mailbox(|m| m.retry_draft(&draft.id)).unwrap();
                f.push().unwrap();
                assert_eq!(f.server().drafts(), 1);
            }
            f.restart();
            f.assert_missing_review_required(&draft);
            f.queue_after_review(&draft);
            f.push().unwrap();
            assert_eq!(f.server().sends(), 0, "renewed={renewed} folder={place}");
            assert_eq!(f.state(), None, "renewed={renewed} folder={place}");
            assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
            f.push().unwrap();
            assert_eq!(f.server().drafts(), 0);
        }
    }
}

#[test]
fn a_graph_send_between_comparison_and_post_is_held() {
    let f = Fixture::new(Provider::Graph);
    let draft = f.uploaded();
    f.queue(&draft);
    f.server().change(Change::Touched);
    f.server().send_on_read = true;
    f.push().unwrap();
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    f.hear(true);
    assert_eq!(f.state(), None);
}

#[test]
fn original_gmail_identifier_finds_the_renamed_copy_without_rewriting_its_headers() {
    let mut f = Fixture::new(Provider::Gmail);
    let draft = f.uploaded();
    let original = f.server().items[0].internet_id().to_string();
    f.server().change(Change::Touched);
    f.hear(false);
    f.server().change(Change::Renamed);
    f.server().items[0]
        .mime
        .insert_str(0, &format!("X-Google-Original-Message-ID: {original}\r\n"));
    f.push().unwrap();
    assert_eq!(f.trouble().as_deref(), Some("missing"));
    f.restart();
    f.queue_after_review(&draft);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.state(), None);
    assert_eq!(f.mailbox(|m| m.drafts()), Ok(vec![]));
    assert_eq!(f.server().items[0].internet_id(), "<renamed@paper.example>");
}

#[test]
fn gmail_acceptance_links_a_reply_even_if_the_provider_changes_the_message_id() {
    let mut f = Fixture::new(Provider::Gmail);
    let mut draft = f.draft();
    draft.remind_at = Some(now() + 86_400);
    draft.revision += 1;
    f.mailbox(|m| m.save(&draft, now() - 45)).unwrap();
    f.queue(&draft);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 1);
    f.restart();
    let reminder = || f.mailbox(|m| m.reminders().unwrap()[0].state.clone());
    assert_eq!(reminder(), "active");
    let parent = "replacement@mail.gmail.com";
    let incoming = Message {
        account_id: f.account.id.clone(),
        id: "reply".into(),
        thread_id: "separate".into(),
        internet_id: "answer@filings.example".into(),
        in_reply_to: parent.into(),
        from: draft.to.clone(),
        folder: "inbox".into(),
        at: now(),
        ..Message::default()
    };
    let copy = Message {
        account_id: f.account.id.clone(),
        // This exact item key came back from messages.send.
        id: "sent".into(),
        thread_id: "original".into(),
        internet_id: parent.into(),
        from: ME.into(),
        folder: "sent".into(),
        at: now(),
        ..Message::default()
    };
    for (message, expected) in [(incoming, "active"), (copy, "answered")] {
        f.mailbox(|m| {
            m.apply(
                &Page {
                    messages: vec![message],
                    ..Page::default()
                },
                None,
            )
        })
        .unwrap();
        assert_eq!(reminder(), expected);
    }
    f.push().unwrap();
    assert_eq!((f.state(), f.server().sends()), (None, 1));
}
