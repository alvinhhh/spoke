//! Synthetic providers for the adapter tests. Nothing here reaches a network.
#![allow(dead_code)]
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use spoke_model::{Account, Attachment, Draft, Message, Provider};
use spoke_sync::{
    Client, Error, Method, Request, Response, Result, Transport, outgoing, parse_mime,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

pub const ID: &str = "draft-1@spoke.invalid";
pub const BOTH: [Provider; 2] = [Provider::Gmail, Provider::Graph];

pub fn account(provider: Provider) -> Account {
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

/// A draft with everything that an incomplete copy could lose.
pub fn draft() -> Draft {
    Draft {
        id: "local".into(),
        account_id: "work".into(),
        to: "Pat <pat@example.test>, lee@example.test".into(),
        cc: "ops@example.test".into(),
        bcc: "audit@example.test, Legal@example.test".into(),
        subject: "Renewal – 東京".into(),
        body: "First line\n\n  indented = 100%\nlast line".into(),
        attachments: vec![
            file(
                "terms.bin",
                "application/octet-stream",
                &[0, 255, 13, 10, 61],
            ),
            file("notes.txt", "text/plain", b"plain notes\r\n"),
        ],
        revision: 7,
        ..Default::default()
    }
}

pub fn file(name: &str, mime: &str, bytes: &[u8]) -> Attachment {
    Attachment {
        name: name.into(),
        mime: mime.into(),
        data: STANDARD.encode(bytes),
    }
}

pub fn reply(status: u16, body: impl AsRef<[u8]>) -> Result<Response> {
    Ok(Response {
        status,
        retry_after: None,
        body: body.as_ref().to_vec(),
    })
}

pub fn ok(body: Value) -> Result<Response> {
    reply(200, body.to_string())
}

pub fn queries(r: &Request, key: &str) -> Vec<String> {
    r.url()
        .query_pairs()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .collect()
}

pub fn body(r: &Request) -> Value {
    serde_json::from_slice(r.body()).unwrap()
}

pub fn writes(requests: &[Request]) -> usize {
    requests
        .iter()
        .filter(|r| r.method() != Method::GET)
        .count()
}

fn profile(provider: Provider) -> Value {
    match provider {
        Provider::Imap | Provider::Pop3 => unreachable!("HTTP provider fixture"),
        Provider::Gmail => json!({"emailAddress":"me@example.test","historyId":"100"}),
        Provider::Graph => json!({"id":"subject","mail":"ME@example.test","displayName":"User"}),
    }
}

fn check(r: &Request) {
    match r.url().host_str().unwrap() {
        // Without immutable IDs a moved message would look like a new one.
        "graph.microsoft.com" => assert!(r.prefer().unwrap().contains("IdType=\"ImmutableId\"")),
        "gmail.googleapis.com" => assert_eq!(r.prefer(), None),
        "openidconnect.googleapis.com" => {
            assert_eq!(
                r.url().as_str(),
                "https://openidconnect.googleapis.com/v1/userinfo"
            );
            assert_eq!(r.method().as_str(), "GET");
            assert!(r.body().is_empty());
        }
        other => panic!("unexpected host {other}"),
    }
}

/// Answers with prepared replies in order and records the requests.
#[derive(Clone, Default)]
pub struct Script {
    replies: Arc<Mutex<VecDeque<Result<Response>>>>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Script {
    pub fn new(replies: Vec<Result<Response>>) -> Self {
        let script = Self::default();
        script.replies.lock().unwrap().extend(replies);
        script
    }
    /// Connects and discards the profile request, so tests see only their own.
    pub fn client(provider: Provider, replies: Vec<Result<Response>>) -> (Client<Self>, Self) {
        let script = Self::new(vec![ok(profile(provider))]);
        let client = Client::with_transport(account(provider), script.clone()).unwrap();
        script.requests.lock().unwrap().clear();
        script.replies.lock().unwrap().extend(replies);
        (client, script)
    }
    /// Returns the requests after checking that every reply was used.
    pub fn done(&self) -> Vec<Request> {
        assert_eq!(self.replies.lock().unwrap().len(), 0, "unused replies");
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

impl Transport for Script {
    fn execute(&self, r: Request) -> Result<Response> {
        check(&r);
        self.requests.lock().unwrap().push(r);
        let mut replies = self.replies.lock().unwrap();
        replies.pop_front().expect("unexpected provider call")
    }
}

/// Answers every request with a function.
pub struct Respond<F>(pub F);

impl<F: Fn(&Request) -> Result<Response> + Send + Sync> Transport for Respond<F> {
    fn execute(&self, r: Request) -> Result<Response> {
        check(&r);
        (self.0)(&r)
    }
}

/// How the connection breaks during the next write.
#[derive(Clone, Copy, PartialEq)]
pub enum Fault {
    RequestLost,
    ReplyLost,
}

pub struct Stored {
    pub id: String,
    pub version: u32,
    pub mime: Vec<u8>,
    pub trashed: bool,
}

/// A mailbox that stores drafts and assigns a revision to each write. Gmail keeps
/// the submitted MIME. Graph keeps properties, and its MIME form has no Bcc.
#[derive(Clone)]
pub struct Mailbox {
    provider: Provider,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    drafts: Vec<Stored>,
    faults: VecDeque<Fault>,
    versions: u32,
    writes: usize,
    searchable: bool,
}

impl Mailbox {
    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            state: Arc::new(Mutex::new(State {
                searchable: true,
                ..Default::default()
            })),
        }
    }
    pub fn client(&self) -> Client<Self> {
        Client::with_transport(account(self.provider), self.clone()).unwrap()
    }
    pub fn fail_next(&self, fault: Fault) {
        self.state.lock().unwrap().faults.push_back(fault);
    }
    /// Gmail searches miss a draft until it is indexed.
    pub fn delay_index(&self) {
        self.state.lock().unwrap().searchable = false;
    }
    pub fn writes(&self) -> usize {
        self.state.lock().unwrap().writes
    }
    /// Saves a draft as another client would.
    pub fn edit(&self, index: usize, draft: &Draft, internet_id: &str) {
        let mime = outgoing(&account(self.provider), draft, None, internet_id).unwrap();
        let mut state = self.state.lock().unwrap();
        state.versions += 1;
        let version = state.versions;
        if index == state.drafts.len() {
            let id = format!("d{index}");
            state.drafts.push(Stored {
                id,
                version,
                mime,
                trashed: false,
            });
        } else {
            state.drafts[index].version = version;
            state.drafts[index].mime = mime;
        }
    }
    pub fn trash(&self, index: usize) {
        let mut state = self.state.lock().unwrap();
        state.versions += 1;
        let version = state.versions;
        state.drafts[index].version = version;
        state.drafts[index].trashed = true;
    }
    /// Returns what the mailbox holds, read without the adapter.
    pub fn stored(&self) -> Vec<Draft> {
        let state = self.state.lock().unwrap();
        state.drafts.iter().map(|d| properties(&d.mime)).collect()
    }
}

fn properties(mime: &[u8]) -> Draft {
    let m = parse_mime(mime).unwrap();
    Draft {
        account_id: "work".into(),
        to: m.to.join(", "),
        cc: m.cc.join(", "),
        bcc: m.bcc.join(", "),
        subject: m.subject,
        body: m.body,
        attachments: m.attachments,
        ..Default::default()
    }
}

impl Transport for Mailbox {
    fn execute(&self, r: Request) -> Result<Response> {
        check(&r);
        let path = r.url().path().to_owned();
        let path: Vec<&str> = path
            .trim_start_matches("/gmail/v1/users/me")
            .trim_start_matches("/v1.0/me")
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        let mut state = self.state.lock().unwrap();
        let mut fault = None;
        if r.method() != Method::GET {
            state.writes += 1;
            fault = state.faults.pop_front();
        }
        if fault == Some(Fault::RequestLost) {
            return Err(Error::Offline);
        }
        let result = match self.provider {
            Provider::Imap | Provider::Pop3 => unreachable!("HTTP provider fixture"),
            _ if matches!(path[..], [] | ["profile"]) => ok(profile(self.provider)),
            Provider::Gmail => state.gmail(&r, &path),
            Provider::Graph => state.graph(&r, &path),
        };
        if fault == Some(Fault::ReplyLost) {
            return Err(Error::Offline);
        }
        result
    }
}

impl State {
    fn position(&self, id: &str) -> Option<usize> {
        self.drafts.iter().position(|d| d.id == id)
    }
    fn write(&mut self, at: Option<usize>, mime: Vec<u8>) -> usize {
        self.versions += 1;
        let at = at.unwrap_or_else(|| {
            self.drafts.push(Stored {
                id: format!("d{}", self.versions),
                version: 0,
                mime: vec![],
                trashed: false,
            });
            self.drafts.len() - 1
        });
        self.drafts[at].version = self.versions;
        self.drafts[at].mime = mime;
        at
    }

    fn gmail(&mut self, r: &Request, path: &[&str]) -> Result<Response> {
        let show = |d: &Stored, format: &str| {
            let labels = if d.trashed {
                vec!["DRAFT", "TRASH"]
            } else {
                vec!["DRAFT"]
            };
            let mut message =
                json!({"id":format!("m{}", d.version),"threadId":"thread","labelIds":labels});
            let source = parse_mime(&d.mime).unwrap();
            match format {
                "raw" => message["raw"] = json!(URL_SAFE_NO_PAD.encode(&d.mime)),
                "metadata" => {
                    message["payload"] = json!({"headers":[
                        {"name":"Message-Id","value":format!("<{}>", source.internet_id)}]})
                }
                _ => {}
            }
            json!({"id":d.id,"message":message})
        };
        let format = queries(r, "format").pop().unwrap_or_default();
        if let ["drafts"] = path
            && r.method() == Method::GET
        {
            let wanted = queries(r, "q").pop();
            let hits: Vec<_> = self
                .drafts
                .iter()
                .rev()
                .filter(|d| !d.trashed)
                .filter(|d| match &wanted {
                    None => true,
                    Some(q) => {
                        let id = parse_mime(&d.mime).unwrap().internet_id;
                        self.searchable && *q == format!("rfc822msgid:<{id}>")
                    }
                })
                .map(|d| json!({"id":d.id}))
                .collect();
            return ok(json!({"drafts":hits}));
        }
        let at = match path {
            ["drafts"] => None,
            ["drafts", id] => match self.position(id) {
                None => return reply(404, ""),
                at => at,
            },
            other => panic!("unexpected path {other:?}"),
        };
        match *r.method() {
            Method::GET => ok(show(&self.drafts[at.unwrap()], &format)),
            Method::DELETE => {
                self.drafts.remove(at.unwrap());
                reply(204, "")
            }
            _ => {
                let raw = body(r)["message"]["raw"].as_str().unwrap().to_owned();
                let at = self.write(at, URL_SAFE_NO_PAD.decode(raw).unwrap());
                ok(show(&self.drafts[at], "minimal"))
            }
        }
    }

    fn graph(&mut self, r: &Request, path: &[&str]) -> Result<Response> {
        let show = |d: &Stored| {
            let m = parse_mime(&d.mime).unwrap();
            let people = |list: &[String]| -> Value {
                list.iter()
                    .map(|a| json!({"emailAddress":{"name":a,"address":a}}))
                    .collect()
            };
            // The service converts text to HTML unless asked not to.
            let text = r.prefer().unwrap().contains("body-content-type=\"text\"");
            let content = m.body.replace('\n', "\r\n");
            json!({
                "@odata.etag": etag(d.version),
                "id": d.id,
                "isDraft": true,
                "changeKey": d.version.to_string(),
                "parentFolderId": if d.trashed { "Trash" } else { "Drafts" },
                "conversationId": "conversation",
                "internetMessageId": format!("<{}>", m.internet_id),
                "subject": m.subject,
                "body": if text {
                    json!({"contentType":"text","content":content})
                } else {
                    json!({"contentType":"html","content":format!("<pre>{content}</pre>")})
                },
                "toRecipients": people(&m.to),
                "ccRecipients": people(&m.cc),
                "bccRecipients": people(&m.bcc),
                "attachments": m.attachments.iter().map(|a| json!({
                    "@odata.type":"#microsoft.graph.fileAttachment",
                    "name":a.name,"contentType":a.mime,"contentBytes":a.data
                })).collect::<Value>()
            })
        };
        // Only what was asked for is returned, as in the service.
        let selected = |mut item: Value| {
            let fields = queries(r, "$select").pop().unwrap_or_default();
            let expand = queries(r, "$expand").pop().unwrap_or_default();
            item.as_object_mut().unwrap().retain(|key, _| {
                key == "@odata.etag" || fields.split(',').any(|f| f == key) || expand == *key
            });
            item
        };
        let folder = |name: &str| match name {
            "inbox" => "Inbox",
            "archive" => "Archive",
            "deleteditems" => "Trash",
            "sentitems" => "Sent",
            "drafts" => "Drafts",
            "junkemail" => "Junk",
            other => panic!("unexpected folder {other}"),
        };
        let at = match path {
            ["mailFolders", "drafts", "messages"] => {
                let filter = queries(r, "$filter").pop().unwrap();
                let hits: Vec<_> = self
                    .drafts
                    .iter()
                    .filter(|d| !d.trashed)
                    .map(show)
                    .filter(|d| {
                        let id = d["internetMessageId"].as_str().unwrap();
                        filter == format!("internetMessageId eq '{id}'")
                    })
                    .map(selected)
                    .collect();
                return ok(json!({"value":hits}));
            }
            ["mailFolders", name] => return ok(json!({"id":folder(name)})),
            ["messages"] => None,
            ["messages", id, ..] => match self.position(id) {
                None => return reply(404, ""),
                at => at,
            },
            other => panic!("unexpected path {other:?}"),
        };
        if let Some(at) = at
            && r.method() != Method::GET
            && r.if_match() != Some(etag(self.drafts[at].version).as_str())
        {
            return reply(412, "");
        }
        match *r.method() {
            Method::GET if path.len() == 3 => {
                let mime = &self.drafts[at.unwrap()].mime;
                let mut draft = properties(mime);
                draft.bcc.clear();
                let id = parse_mime(mime).unwrap().internet_id;
                reply(200, rebuild(mime, &draft, &id))
            }
            Method::GET => ok(selected(show(&self.drafts[at.unwrap()]))),
            Method::POST => {
                let at = self.write(None, STANDARD.decode(r.body()).unwrap());
                reply(201, show(&self.drafts[at]).to_string())
            }
            Method::PATCH => {
                let mime = self.drafts[at.unwrap()].mime.clone();
                let mut draft = properties(&mime);
                let mut id = parse_mime(&mime).unwrap().internet_id;
                let patch = body(r);
                let people = |list: &Value| {
                    let all = list.as_array().unwrap().iter();
                    all.map(|p| p["emailAddress"]["address"].as_str().unwrap())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                for (key, value) in patch.as_object().unwrap() {
                    match key.as_str() {
                        "subject" => draft.subject = value.as_str().unwrap().into(),
                        "body" => draft.body = value["content"].as_str().unwrap().into(),
                        "toRecipients" => draft.to = people(value),
                        "ccRecipients" => draft.cc = people(value),
                        "bccRecipients" => draft.bcc = people(value),
                        "internetMessageId" => {
                            id = value.as_str().unwrap().trim_matches(['<', '>']).into()
                        }
                        other => panic!("unexpected property {other}"),
                    }
                }
                let at = self.write(at, rebuild(&mime, &draft, &id));
                ok(show(&self.drafts[at]))
            }
            _ => {
                self.drafts.remove(at.unwrap());
                reply(204, "")
            }
        }
    }
}

fn etag(version: u32) -> String {
    format!("W/\"v{version}\"")
}

/// Serializes changed properties, keeping the reply headers of the original.
fn rebuild(original: &[u8], draft: &Draft, internet_id: &str) -> Vec<u8> {
    let mut m = parse_mime(original).unwrap();
    m.references.pop();
    let parent = (!m.in_reply_to.is_empty()).then(|| Message {
        account_id: "work".into(),
        internet_id: m.in_reply_to,
        references: m.references,
        ..Default::default()
    });
    outgoing(
        &account(Provider::Graph),
        draft,
        parent.as_ref(),
        internet_id,
    )
    .unwrap()
}
