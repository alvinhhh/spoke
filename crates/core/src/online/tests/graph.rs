//! Synthetic Microsoft Graph exchanges over the actual scheduler, store and adapter.
//!
//! Standing facts are answered at any time: the profile, the folders, the content of known mail
//! registered pages, and a change feed without news. Other requests must match the next step or the
//! test fails. There is no network fallback. A test that leaves the order open turns on `lookups`.
use super::super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use spoke_model::{Draft, Message};
use spoke_store::View;
use spoke_sync::{Method, Request as WireRequest, Response, parse_mime};
use tempfile::TempDir;
use url::Url;

#[path = "inbox_burst.rs"]
mod inbox_burst;
#[path = "recovery.rs"]
mod recovery;

type Reply = spoke_sync::Result<Response>;
/// ID, well-known name, display name and parent.
type Folder = (&'static str, &'static str, &'static str, &'static str);

const KEY: [u8; 32] = [53; 32];
/// The directory object of the user. It outlives every change of the address.
const SUBJECT: &str = "7d0f3a52-1c44-4e0b-9b57-2f6a1d8c9e10";
const SUCCESSOR: &str = "b1c25e6f-93d0-4a77-8a0e-5c0d7f24e3aa";
const ME: &str = "dana@northwind.example";
const DESK: &str = "renewals@filings.example";

// Folder IDs end in padding, which has to survive in paths and links.
const ROOT: &str = "AAMkAGc3ludGhldGljAAAAAAEIAAA=";
const INBOX: &str = "AAMkAGc3ludGhldGljAAAAAAEMAAA=";
const ARCHIVE: &str = "AAMkAGc3ludGhldGljAAAAAAFIAAA=";
const DRAFTS: &str = "AAMkAGc3ludGhldGljAAAAAAEPAAA=";
const SENT: &str = "AAMkAGc3ludGhldGljAAAAAAEJAAA=";
const TRASH: &str = "AAMkAGc3ludGhldGljAAAAAAEKAAA=";
const FILINGS: &str = "AAMkAGc3ludGhldGljAAAb3kZaAAA=";
const DELETIONS: &str = "AAMkAGc3ludGhldGljAAAAAAEbAAA=";
const FOLDERS: [Folder; 7] = [
    (INBOX, "inbox", "Inbox", ROOT),
    (ARCHIVE, "archive", "Archive", ROOT),
    (DRAFTS, "drafts", "Drafts", ROOT),
    (SENT, "sentitems", "Sent Items", ROOT),
    (TRASH, "deleteditems", "Deleted Items", ROOT),
    (FILINGS, "", "Filings", INBOX),
    // Every mailbox has this one, but no listing shows it.
    (
        DELETIONS,
        "recoverableitemsdeletions",
        "Deletions",
        "hidden",
    ),
];
const SENT_LOOKUP: &str = "mailFolders/sentitems/messages";
const DRAFT_LOOKUP: &str = "mailFolders/drafts/messages";
const CONTEXT: &str = "https://graph.microsoft.com/v1.0/$metadata#Collection(message)";

/// A request as the provider sees it.
#[derive(Clone)]
struct Call {
    verb: Method,
    url: Url,
    prefer: String,
    if_match: Option<String>,
    kind: Option<&'static str>,
    body: Vec<u8>,
}
impl Call {
    fn path(&self) -> &str {
        let path = self.url.path().trim_start_matches("/v1.0/me");
        path.trim_start_matches('/')
    }
    /// What the script names: the path below the mailbox, or the whole link of a continuation.
    fn target(&self) -> &str {
        if self.url.as_str().contains("token=") {
            self.url.as_str()
        } else {
            self.path()
        }
    }
    fn query(&self, key: &str) -> Option<String> {
        let mut pairs = self.url.query_pairs();
        pairs.find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
    }
    fn json(&self) -> Value {
        assert_eq!(self.kind, Some("application/json"));
        serde_json::from_slice(&self.body).unwrap()
    }
    /// Graph takes MIME as base64 text.
    fn mime(&self) -> String {
        assert_eq!(self.kind, Some("text/plain"));
        String::from_utf8(STANDARD.decode(&self.body).unwrap()).unwrap()
    }
    fn message(&self) -> Message {
        parse_mime(self.mime().as_bytes()).unwrap()
    }
}
fn names(calls: &[Call]) -> Vec<String> {
    let name = |c: &Call| format!("{} {}", c.verb, c.path());
    calls.iter().map(name).collect()
}

/// The next request, and how it is answered.
struct Step {
    verb: Method,
    target: String,
    answer: Box<dyn FnOnce(&Call) -> Reply + Send>,
}
fn step(verb: Method, target: impl Into<String>, answer: Reply) -> Step {
    Step {
        verb,
        target: target.into(),
        answer: Box::new(move |_| answer),
    }
}
fn get(target: impl Into<String>, body: Value) -> Step {
    step(Method::GET, target, ok(body))
}
/// A lookup without a match.
fn nothing(target: &str) -> Step {
    get(target, json!({"value":[]}))
}
fn throttled(verb: Method, target: impl Into<String>) -> Step {
    let reply = error(429, "ApplicationThrottled").map(|r| Response {
        retry_after: Some(120),
        ..r
    });
    step(verb, target, reply)
}
/// Stores the posted MIME as a draft and returns the new resource.
fn creation(name: &'static str) -> Step {
    Step {
        verb: Method::POST,
        target: "messages".into(),
        answer: Box::new(move |call| raw(201, posted(name, call).resource().to_string())),
    }
}

fn raw(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Ok(Response {
        status,
        retry_after: None,
        body: body.into(),
    })
}
fn ok(body: Value) -> Reply {
    raw(200, body.to_string())
}
fn error(status: u16, code: &str) -> Reply {
    let detail = json!({"date":"2026-12-24T10:00:00","request-id":"synthetic"});
    let body = json!({"error":{"code":code,"message":"Synthetic failure.","innerError":detail}});
    raw(status, body.to_string())
}

/// The first page of a folder, without a token.
fn listing(folder: &str) -> String {
    format!("mailFolders/{folder}/messages/delta")
}
/// Links name the folder in another form than the request did.
fn link(folder: &str, token: &str) -> String {
    let folder = folder.replace('=', "%3D");
    format!("https://graph.microsoft.com/v1.0/me/mailfolders('{folder}')/messages/delta?${token}")
}
fn skip(folder: &str, token: &str) -> String {
    link(folder, &format!("skiptoken={token}"))
}
fn delta(folder: &str, token: &str) -> String {
    link(folder, &format!("deltatoken={token}"))
}
/// More pages follow this one.
fn partial(items: &[Value], next: String) -> Value {
    json!({"@odata.context":CONTEXT,"value":items,"@odata.nextLink":next})
}
/// The last page. Its link asks for whatever changes from here on.
fn complete(items: &[Value], later: String) -> Value {
    json!({"@odata.context":CONTEXT,"value":items,"@odata.deltaLink":later})
}
/// The first listing of a folder on a single page. Its feed starts at `1`.
fn holds(folder: &str, mail: &[&Mail]) -> Step {
    let items: Vec<_> = mail.iter().map(|m| m.state()).collect();
    get(listing(folder), complete(&items, delta(folder, "1")))
}
fn news(folder: &str, since: &str, items: &[Value], later: &str) -> Step {
    let page = complete(items, delta(folder, later));
    get(delta(folder, since), page)
}

/// Change keys are base64. Nothing may quote or fold their characters.
fn change_key(version: u32) -> String {
    format!("CQAAABYAAADsynthetic/KzowPT+{version:04}=")
}
fn etag(version: u32) -> String {
    format!("W/\"{}\"", change_key(version))
}
fn conversation(name: &str) -> String {
    format!("AAQkAGc3ludGhldGljABAA{name}=")
}
fn person(id: &str, mail: Value, sign_in: &str) -> Value {
    json!({"id":id,"displayName":"Dana Reyes","mail":mail,"userPrincipalName":sign_in})
}
fn people(list: &[String]) -> Value {
    let person = |a: &String| json!({"emailAddress":{"name":a,"address":a}});
    list.iter().map(person).collect()
}

/// A message in the mailbox. Its listed state and its content describe the same facts.
#[derive(Clone)]
struct Mail {
    id: String,
    thread: String,
    folder: &'static str,
    version: u32,
    at: &'static str,
    read: bool,
    draft: bool,
    mime: String,
}
fn mail(name: &str, from: &str, subject: &str, text: &str) -> Mail {
    Mail {
        id: format!("AAkALgAAAAAAHYQDEapmEc2byACqAC-EWg0A{name}"),
        thread: conversation(name),
        folder: INBOX,
        version: 1,
        at: "2026-12-01T08:00:00Z",
        read: false,
        draft: false,
        mime: format!(
            "From: {from}\r\nTo: {ME}\r\nSubject: {subject}\r\nMessage-ID: <{name}@mail.example>\r\n\
            MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
        ),
    }
}
/// The draft that Exchange makes of a posted message.
fn posted(name: &str, call: &Call) -> Mail {
    Mail {
        folder: DRAFTS,
        draft: true,
        mime: call.mime(),
        ..mail(name, "", "", "")
    }
}
impl Mail {
    fn path(&self) -> String {
        format!("messages/{}", self.id)
    }
    /// The same message after another device moved it.
    fn moved(&self, folder: &'static str) -> Self {
        Self {
            folder,
            version: self.version + 1,
            ..self.clone()
        }
    }
    /// The same message after another client changed its text.
    fn rewritten(&self, text: &str) -> Self {
        let (head, _) = self.mime.split_once("\r\n\r\n").unwrap();
        Self {
            mime: format!("{head}\r\n\r\n{text}\r\n"),
            version: self.version + 1,
            ..self.clone()
        }
    }
    fn answering(self, id: &str) -> Self {
        Self {
            mime: format!("In-Reply-To: <{id}>\r\nReferences: <{id}>\r\n{}", self.mime),
            ..self
        }
    }
    /// All that a feed says once a message has left its folder, for whatever reason.
    fn gone(&self) -> Value {
        let kind = "#microsoft.graph.message";
        json!({"@odata.type":kind,"id":self.id,"@removed":{"reason":"deleted"}})
    }
    fn internet_id(&self) -> &str {
        let mut headers = self.mime.lines();
        let id = headers.find_map(|line| line.strip_prefix("Message-ID: "));
        id.unwrap()
    }
    fn state(&self) -> Value {
        json!({
            "@odata.type": "#microsoft.graph.message",
            "@odata.etag": etag(self.version),
            "id": self.id,
            "changeKey": change_key(self.version),
            "conversationId": self.thread,
            "parentFolderId": self.folder,
            "internetMessageId": self.internet_id(),
            "receivedDateTime": self.at,
            "isRead": self.read,
            "flag": {"flagStatus":"notFlagged"},
            "categories": [],
            "bccRecipients": []
        })
    }
    /// The whole resource, as a write returns it and as a draft is read back.
    fn resource(&self) -> Value {
        let m = parse_mime(self.mime.as_bytes()).unwrap();
        // Exchange stores properties. Its text has other line endings and one more of them.
        let text = format!("{}\r\n", m.body.replace('\n', "\r\n"));
        let mut item = self.state();
        item["isDraft"] = json!(self.draft);
        item["subject"] = json!(m.subject);
        item["body"] = json!({"contentType":"text","content":text});
        item["from"] = people(&[m.from])[0].clone();
        item["sender"] = item["from"].clone();
        item["replyTo"] = json!([]);
        item["toRecipients"] = people(&m.to);
        item["ccRecipients"] = people(&m.cc);
        item["bccRecipients"] = people(&m.bcc);
        item["attachments"] = json!([]);
        item
    }
}

/// The provider's side. Tests change it as another device or an outage would.
struct Server {
    profile: Value,
    folders: Vec<Folder>,
    /// What the mailbox holds, by message ID.
    mail: BTreeMap<String, Mail>,
    /// Reusable GET responses for listings that can interleave in any order.
    pages: BTreeMap<String, Value>,
    /// Whether messages can be read by ID or Message-ID at any time.
    lookups: bool,
    paired_reads: bool,
    /// Requests that fail every time, by a part of their path.
    broken: Option<(&'static str, u16, &'static str)>,
    online: bool,
    script: VecDeque<Step>,
    calls: Vec<Call>,
}
impl Server {
    fn answer(&mut self, request: WireRequest) -> Reply {
        let call = Call {
            verb: request.method().clone(),
            url: request.url().clone(),
            prefer: request.prefer().unwrap_or_default().into(),
            if_match: request.if_match().map(str::to_owned),
            kind: request.content_type(),
            body: request.body().to_vec(),
        };
        let mailbox = "https://graph.microsoft.com/v1.0/me";
        assert!(call.url.as_str().starts_with(mailbox));
        // Only immutable IDs survive a move, so every single request has to ask for them.
        assert!(call.prefer.starts_with(r#"IdType="ImmutableId""#));
        let next = self.script.front();
        let planned = next.is_some_and(|s| s.verb == call.verb && s.target == call.target());
        let mut reply = if !self.online {
            Err(Remote::Offline)
        } else if planned {
            (self.script.pop_front().unwrap().answer)(&call)
        } else {
            self.standing(&call).unwrap_or_else(|| {
                let next = next.map_or("nothing", |s| &s.target);
                panic!("unlisted {} {}, expected {next}", call.verb, call.target())
            })
        };
        if let Some(fields) = call.query("$select")
            && let Ok(response) = &mut reply
            && response.status == 200
        {
            let expanded = call.query("$expand").unwrap_or_default();
            let mut body = serde_json::from_slice(&response.body).unwrap();
            select(&mut body, &format!("{fields},{expanded}"));
            response.body = body.to_string().into();
        }
        self.calls.push(call);
        reply
    }
    fn standing(&self, call: &Call) -> Option<Reply> {
        if call.verb != Method::GET {
            return None;
        }
        if let Some((part, status, code)) = self.broken
            && call.path().replace("%3D", "=").contains(part)
        {
            return Some(error(status, code));
        }
        if let Some(page) = self.pages.get(call.target()) {
            return Some(ok(page.clone()));
        }
        if call.query("$deltatoken").is_some() {
            return Some(ok(complete(&[], call.url.to_string())));
        }
        let show = |f: &Folder| {
            let children = self.folders.iter().filter(|child| child.3 == f.0).count();
            json!({"id":f.0,"displayName":f.2,"parentFolderId":f.3,"childFolderCount":children})
        };
        let list = |id: &str| {
            let children = self.folders.iter().filter(|child| child.3 == id);
            ok(json!({"value":children.map(show).collect::<Vec<_>>()}))
        };
        let path: Vec<_> = call.path().split('/').collect();
        Some(match path[..] {
            [""] => ok(self.profile.clone()),
            ["mailFolders"] => list(ROOT),
            ["mailFolders", id, "childFolders"] => list(id),
            ["mailFolders", id] => {
                let found = self.folders.iter().find(|f| f.0 == id || f.1 == id);
                found.map_or(error(404, "ErrorItemNotFound"), |f| ok(show(f)))
            }
            ["messages", id, "$value"] => raw(200, self.mail.get(id)?.mime.as_str()),
            ["messages", id] if self.lookups => {
                let found = self.mail.get(id);
                found.map_or(error(404, "ErrorItemNotFound"), |m| ok(m.resource()))
            }
            ["messages"] | ["mailFolders", _, "messages"] if self.lookups => {
                let filter = call.query("$filter")?;
                let within = path
                    .get(1)
                    .map(|name| self.folders.iter().find(|f| f.1 == *name));
                let found = self.mail.values().filter(|m| {
                    filter == format!("internetMessageId eq '{}'", m.internet_id())
                        && within.is_none_or(|folder| folder.is_some_and(|f| f.0 == m.folder))
                });
                ok(json!({"value":found.map(Mail::resource).collect::<Vec<_>>()}))
            }
            _ => return None,
        })
    }
}
/// Leaves what a request selected, and annotations such as the ETag.
fn select(body: &mut Value, fields: &str) {
    if let Some(Value::Array(items)) = body.get_mut("value") {
        items.iter_mut().for_each(|item| select(item, fields));
    } else if let Some(item) = body.as_object_mut() {
        item.retain(|key, _| key.starts_with('@') || fields.split(',').any(|f| f == key));
    }
}

struct Wire(Arc<Mutex<Server>>);
impl Transport for Wire {
    fn concurrent_reads(&self) -> bool {
        self.0.lock().unwrap().paired_reads
    }

    fn execute(&self, request: WireRequest) -> Reply {
        self.0.lock().unwrap().answer(request)
    }
}

struct Fixture {
    engine: Option<Engine>,
    account: Account,
    server: Arc<Mutex<Server>>,
    dir: TempDir,
}
impl Fixture {
    fn new(folders: &[&str], mail: &[&Mail]) -> Self {
        let server = Server {
            // The sign-in name often differs from the address.
            profile: person(
                SUBJECT,
                json!("Dana@Northwind.example"),
                "dreyes@northwind.example",
            ),
            folders: FOLDERS
                .into_iter()
                .filter(|f| f.0 == DELETIONS || folders.contains(&f.0))
                .collect(),
            mail: BTreeMap::new(),
            pages: BTreeMap::new(),
            lookups: false,
            paired_reads: false,
            broken: None,
            online: true,
            script: VecDeque::new(),
            calls: vec![],
        };
        let account = Account {
            id: identity(Provider::Graph, SUBJECT),
            email: ME.into(),
            name: "Dana Reyes".into(),
            provider: Provider::Graph,
            aliases: vec![],
            signature: String::new(),
            sample: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &KEY).unwrap();
        let registered = engine.lock().unwrap().store.register(account.clone());
        registered.unwrap();
        let f = Self {
            engine: Some(engine),
            account,
            server: Arc::new(Mutex::new(server)),
            dir,
        };
        f.mailbox(|m| m.set("subject", &SUBJECT)).unwrap();
        mail.iter().for_each(|m| f.know(m));
        f
    }
    fn restart(&mut self) {
        // The store has one owner, so the old one has to go first.
        self.engine = None;
        self.engine = Some(Engine::open(self.dir.path(), &KEY).unwrap());
    }
    fn engine(&self) -> &Engine {
        self.engine.as_ref().unwrap()
    }
    fn server(&self) -> MutexGuard<'_, Server> {
        self.server.lock().unwrap()
    }
    fn mailbox<R>(&self, work: impl FnOnce(&mut Mailbox) -> R) -> R {
        let mut state = self.engine().lock().unwrap();
        work(state.store.mailbox_mut(&self.account.id).unwrap())
    }

    fn expect(&self, steps: impl IntoIterator<Item = Step>) {
        self.server().script.extend(steps);
    }
    fn know(&self, mail: &Mail) {
        self.server().mail.insert(mail.id.clone(), mail.clone());
    }
    /// The draft that the last creation left in the mailbox, whether or not its answer arrived.
    fn uploaded(&self, name: &str) -> Mail {
        let calls = self.writes();
        let creation = calls.iter().rfind(|c| c.path() == "messages").unwrap();
        let draft = posted(name, creation);
        self.know(&draft);
        draft
    }
    /// Every request that could have changed the mailbox.
    fn writes(&self) -> Vec<Call> {
        let mut calls = self.server().calls.clone();
        calls.retain(|c| c.verb != Method::GET);
        calls
    }
    fn done(&self) {
        let left = self.server().script.front().map(|s| s.target.clone());
        assert_eq!(left, None, "missing request");
    }

    /// `Engine::online` from the point where it has a token, over the synthetic connection.
    fn run(&self, query: Option<&str>) -> Result<Value> {
        let (id, engine) = (&self.account.id, self.engine());
        let (generation, failures) = self.mailbox(|m| {
            (
                m.generation.clone(),
                plan_page(m, Poll::Foreground(now())).unwrap().failures,
            )
        });
        let wire = Wire(self.server.clone());
        let result = Client::with_transport_bound(self.account.clone(), wire, SUBJECT)
            .map_err(|e| engine.network_error(id, e))
            .and_then(|client| {
                let client = if failures >= 2 && query.is_none() {
                    client.skip_failing_content()
                } else {
                    client
                };
                let query = query.map(str::to_owned);
                engine.pull(&self.account, &client, query, &Arc::default())
            });
        record_result(&mut engine.lock().unwrap(), id, &generation, &result).unwrap();
        if query.is_none() {
            self.mailbox(|m| record_refresh(m, &result)).unwrap();
        }
        result
    }
    fn wake(&self, cancel: &Cancel, deadline: Instant) -> Result<Value> {
        self.background(SyncMode::Background, cancel, deadline)
    }
    /// A whole background check, with time for all of its pages.
    fn check(&self, mode: SyncMode) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(20);
        self.background(mode, &Arc::default(), deadline)
    }
    fn background(&self, mode: SyncMode, cancel: &Cancel, deadline: Instant) -> Result<Value> {
        let mut client =
            Client::with_transport_bound(self.account.clone(), Wire(self.server.clone()), SUBJECT)?;
        self.engine()
            .background(&self.account, &mut client, cancel, deadline, mode)
    }

    fn sync(&self) -> Result<Value> {
        self.run(None)
    }
    fn search(&self, query: &str) -> Result<Value> {
        self.run(Some(query))
    }
    /// Runs until nothing is left to load.
    fn settle(&self) {
        let rests = (0..12).any(|_| self.sync().unwrap()["more"] == false);
        assert!(rests, "the scheduler never comes to rest");
    }

    /// One command of a native client.
    fn ask(&self, mut command: Value) -> Result<Value> {
        command["accountId"] = json!(self.account.id);
        let command = serde_json::from_value(command).unwrap();
        self.engine().execute(command)
    }
    fn status(&self) -> Value {
        self.ask(json!({"op":"status"})).unwrap()
    }
    fn issues(&self) -> Value {
        self.ask(json!({"op":"deliveryIssues"})).unwrap()
    }
    /// A local search, while a group is open that does not contain the message.
    fn find(&self, query: &str) -> Value {
        let command = json!({"op":"list","view":"important","query":query});
        self.ask(command).unwrap()
    }
    /// The folder of every row that a local search shows.
    fn places(&self, query: &str) -> Vec<String> {
        let page = self.find(query);
        let rows = page["rows"].as_array().unwrap().iter();
        rows.map(|r| r["folder"].as_str().unwrap().into()).collect()
    }
    fn cursor(&self, folder: &str) -> Option<String> {
        let state = self.mailbox(|m| m.get::<SyncState>("sync")).unwrap();
        let mut streams = state.unwrap_or_default().streams.into_iter();
        streams.find(|s| s.folder == folder)?.cursor
    }

    /// Every change feed page requested since the given call.
    fn feeds(&self, start: usize) -> Vec<String> {
        let server = self.server();
        let urls = server.calls[start..].iter().map(|c| c.url.to_string());
        urls.filter(|url| url.contains("token=")).collect()
    }
    fn tune(&self, change: impl FnOnce(&mut SyncState)) {
        self.mailbox(|m| {
            let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
            change(&mut state);
            m.set("sync", &state).unwrap();
        });
    }
    /// What a native client is told about the reminders that are due.
    fn alert(&self) -> Value {
        let command = request::ReminderAlertsCommand::List {};
        let answer = self.engine().execute(Request::ReminderAlerts { command });
        answer.unwrap()["mailboxes"][0].clone()
    }

    /// A draft to the filing desk, old enough for autosave.
    fn draft(&self, text: &str) -> Draft {
        self.mailbox(|m| {
            let mut draft = compose::compose(m, None, Mode::New, None, now() - 60).unwrap();
            draft.to = DESK.into();
            draft.subject = "Filing slot".into();
            draft.body = text.into();
            draft.revision = 1;
            m.save(&draft, now() - 50).unwrap();
            draft
        })
    }
    fn edit(&self, draft: &mut Draft, text: &str) {
        draft.body = text.into();
        draft.revision += 1;
        self.mailbox(|m| m.save(draft, now() - 10)).unwrap();
    }
    fn retry(&self, draft: &Draft) {
        let command = json!({"op":"retryDraft","draftId":draft.id});
        self.ask(command).unwrap();
    }
    /// Approves a send whose undo delay is over.
    fn queue(&self, draft: &Draft) {
        self.mailbox(|m| m.queue(draft, now() - 40)).unwrap();
    }
}

#[test]
fn another_person_at_the_same_address_gets_no_request_and_no_queued_mail() {
    let f = Fixture::new(&[INBOX], &[]);
    f.queue(&f.draft("Please keep our slot."));
    for (profile, expected) in [
        // The address was given to a successor.
        (person(SUCCESSOR, json!(ME), ME), Error::WrongAccount),
        // Same person at another address. No mail operations until reviewed.
        (
            person(
                SUBJECT,
                json!("dana@fabrikam.example"),
                "dana@fabrikam.example",
            ),
            Error::AddressChanged,
        ),
        // A sign-in name can differ from the actual SMTP address.
        (
            person(SUBJECT, json!(null), "different@fabrikam.example"),
            Error::WrongAccount,
        ),
        // A guest entry has no mailbox address of its own.
        (
            person(
                SUBJECT,
                json!(null),
                "dana_northwind.example#EXT#@fabrikam.example",
            ),
            Error::WrongAccount,
        ),
    ] {
        f.server().profile = profile;
        assert_eq!(f.sync(), Err(expected));
        assert_eq!(f.search("renewal"), Err(expected));
    }
    // Only the profile was ever requested, and nothing here has moved on.
    assert_eq!(names(&f.server().calls), ["GET "; 8]);
    assert_eq!(f.ask(json!({"op":"outbox"})).unwrap()[0]["state"], "queued");
    assert_eq!(f.cursor("inbox"), None);

    // The scheduler refuses the stored profile of another account before it looks at the token. An
    // empty token is refused next, so this cannot reach a network either.
    for (subject, refusal) in [
        (SUCCESSOR, Error::WrongAccount),
        (SUBJECT, Error::Unauthorized),
    ] {
        f.mailbox(|m| m.set("subject", &subject)).unwrap();
        assert_eq!(f.ask(json!({"op":"sync","token":""})), Err(refusal));
    }

    // Some accounts have nothing but a sign-in name, in any case.
    f.server().profile = person(SUBJECT, json!(null), "DANA@northwind.example");
    f.expect([
        step(Method::POST, "sendMail", raw(202, "")),
        holds(INBOX, &[]),
    ]);
    f.sync().unwrap();
    assert_eq!(names(&f.writes()), ["POST sendMail"]);
    assert_eq!(f.ask(json!({"op":"outbox"})).unwrap(), json!([]));
    f.done();
}

#[test]
fn a_stale_cursor_restarts_one_folder_and_spares_mail_until_it_is_looked_up() {
    let alpha = mail("alpha", "ana@paper.example", "Alpha", "One.");
    let beta = mail("beta", "ana@paper.example", "Beta", "Two.");
    let gamma = mail("gamma", "ana@paper.example", "Gamma", "Three.");
    let renewal = Mail {
        folder: FILINGS,
        ..mail("renewal", DESK, "Filing renewal", "Due soon.")
    };
    let mut f = Fixture::new(&[INBOX, FILINGS], &[&alpha, &beta, &gamma, &renewal]);
    f.expect([
        get(
            listing(INBOX),
            partial(&[alpha.state(), beta.state()], skip(INBOX, "a")),
        ),
        get(
            skip(INBOX, "a"),
            complete(&[gamma.state()], delta(INBOX, "1")),
        ),
        get(gamma.path(), gamma.state()),
        // A page without mail is not the end of a folder.
        get(listing(FILINGS), partial(&[], skip(FILINGS, "b"))),
        get(
            skip(FILINGS, "b"),
            complete(&[renewal.state()], delta(FILINGS, "1")),
        ),
        get(renewal.path(), renewal.state()),
    ]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let first = f.server().calls.last_mut().unwrap().clone();
    assert_eq!(first.path(), format!("{}/$value", alpha.path()));
    // The next start goes on with the second page.
    f.restart();
    f.settle();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    assert_eq!(f.cursor(FILINGS), Some(delta(FILINGS, "1")));
    assert_eq!(f.mailbox(|m| m.count()), Ok(4));
    assert_eq!(f.status()["incomplete"], false);

    // Other devices change all three messages in the inbox while its cursor runs out.
    let read = Mail {
        read: true,
        version: 2,
        ..alpha.clone()
    };
    let filed = gamma.moved(FILINGS);
    let expired = error(410, "SyncStateNotFound");
    f.expect([step(Method::GET, delta(INBOX, "1"), expired)]);
    let recovering = json!({"more":true,"changed":0,"recovering":true});
    assert_eq!(f.sync(), Ok(recovering));
    f.restart();
    assert_eq!(f.cursor("inbox"), None);
    assert_eq!(f.cursor(FILINGS), Some(delta(FILINGS, "1")));
    for kept in ["alpha", "beta", "gamma"] {
        assert_eq!(f.places(kept), ["inbox"]);
        assert_eq!(f.find(kept)["incomplete"], true);
    }

    // The new listing mentions one of them. The other two are asked for before anything is dropped.
    f.expect([
        get(listing(INBOX), complete(&[read.state()], delta(INBOX, "9"))),
        step(Method::GET, beta.path(), error(404, "ErrorItemNotFound")),
        get(filed.path(), filed.state()),
    ]);
    f.settle();
    f.done();
    assert_eq!(f.find("alpha")["rows"][0]["unread"], false);
    assert!(f.places("beta").is_empty());
    assert_eq!(f.places("gamma"), [FILINGS]);
    assert_eq!(f.places("renewal"), [FILINGS]);
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "9")));
    assert_eq!(f.status()["incomplete"], false);
    assert!(f.writes().is_empty());
}

#[test]
fn a_restarted_inbox_relist_checks_current_state_before_reusing_cached_mail() {
    let head = mail("front", DESK, "Front", "Latest.");
    let same = mail("fixed", DESK, "Unchanged", "Keep this.");
    let edit = mail("edit", DESK, "Deadline", "Monday.");
    let read = mail("read", DESK, "Notice", "Read elsewhere.");
    let moved = mail("filed", DESK, "Filed", "Keep on file.");
    let missing = mail("omitted", DESK, "Omitted", "Still cached.");
    let initial = [&head, &same, &edit, &read, &moved, &missing];
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &initial);
    f.expect([holds(INBOX, &initial), holds(ARCHIVE, &[])]);
    f.settle();
    f.expect([step(
        Method::GET,
        delta(INBOX, "1"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.restart();
    assert_eq!(f.status()["historyChecked"], 0);
    assert_eq!(f.cursor("inbox"), None);
    let ids = initial.map(|item| item.id.as_str());
    let pending = |f: &Fixture| f.mailbox(|m| m.listing_rechecks(&ids).unwrap());
    assert_eq!(pending(&f).len(), initial.len());

    // The first page establishes the Inbox boundary and settles only its own ID.
    let next = skip(INBOX, "older");
    f.expect([get(listing(INBOX), partial(&[head.state()], next.clone()))]);
    f.sync().unwrap();
    f.done();
    f.restart();
    assert_eq!(f.status()["historyChecked"], 1);
    let remaining = pending(&f);
    assert_eq!(remaining.len(), initial.len() - 1);
    assert!(!remaining.contains_key(&head.id));

    // The continuation repeats the settled boundary and predates all three changes.
    // Even a matching change key is insufficient if the read state or folder differs.
    let rows = [&head, &same, &edit, &read, &moved].map(Mail::state);
    f.know(&edit.rewritten("Friday."));
    f.know(&Mail {
        read: true,
        ..read.clone()
    });
    f.know(&Mail {
        folder: ARCHIVE,
        ..moved.clone()
    });
    f.server().lookups = true;
    let start = f.server().calls.len();
    f.expect([get(next, partial(&rows, skip(INBOX, "last")))]);
    let page = f.sync().unwrap();
    f.server().lookups = false;
    f.done();
    let mut requests = names(&f.server().calls[start..]);
    requests.retain(|name| name.starts_with("GET messages/"));
    let mut expected = Vec::new();
    for item in [&head, &same, &edit, &read, &moved] {
        expected.push(format!("GET {}", item.path()));
        if item.id != same.id {
            expected.push(format!("GET {}/$value", item.path()));
        }
    }
    requests.sort();
    expected.sort();
    assert_eq!(
        requests
            .iter()
            .filter(|url| url.ends_with("/$value"))
            .count(),
        4
    );
    assert_eq!(requests, expected);
    assert_eq!(page["checked"], 5);
    assert_eq!(page["changed"], 4);

    f.restart();
    assert_eq!(f.status()["historyChecked"], 6);
    assert_eq!(pending(&f).len(), 1);
    f.mailbox(|m| {
        let current = m.message(&edit.id).unwrap();
        assert_eq!(current.revision, change_key(2));
        assert_eq!(current.body.trim(), "Friday.");
        assert!(!m.message(&read.id).unwrap().unread);
        assert_eq!(m.message(&same.id).unwrap().body.trim(), "Keep this.");
        assert_eq!(m.next_recheck(i64::MAX).unwrap(), Some(missing.id.clone()));
    });
    assert_eq!(f.places("filed"), ["archive"]);
    assert_eq!(f.places("omitted"), ["inbox"]);

    // Absence from every page still requires a separate lookup before deletion.
    f.expect([
        get(skip(INBOX, "last"), complete(&[], delta(INBOX, "2"))),
        step(Method::GET, missing.path(), error(404, "ErrorItemNotFound")),
    ]);
    f.settle();
    f.done();
    f.restart();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert_eq!(f.mailbox(|m| m.next_recheck(i64::MAX)).unwrap(), None);
    assert!(f.places("omitted").is_empty());
    assert_eq!(f.mailbox(|m| m.count()), Ok(5));
    assert!(f.status()["historyChecked"].is_null());
    assert_eq!(f.status()["incomplete"], false);
    assert!(f.writes().is_empty());
}

#[test]
fn a_full_page_of_unchanged_outlook_mail_advances_without_downloading_bodies() {
    let messages: Vec<_> = (0..13)
        .map(|i| mail(&format!("memo{i}"), DESK, "Memo", "Already on this device."))
        .collect();
    let initial: Vec<_> = messages.iter().collect();
    let mut f = Fixture::new(&[INBOX], &initial);
    f.server().paired_reads = true;
    f.server().lookups = true;
    f.expect([holds(INBOX, &initial)]);
    f.settle();
    f.expect([step(
        Method::GET,
        delta(INBOX, "1"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    let next = skip(INBOX, "older");
    f.expect([get(
        listing(INBOX),
        partial(&[messages[0].state()], next.clone()),
    )]);
    f.sync().unwrap();
    f.restart();

    let start = f.server().calls.len();
    let older = &messages[1..];
    let rows: Vec<_> = older.iter().map(Mail::state).collect();
    f.expect([get(next, complete(&rows, delta(INBOX, "2")))]);
    let page = f.sync().unwrap();
    f.done();
    let mut gets = names(&f.server().calls[start..]);
    gets.retain(|name| name.starts_with("GET messages/"));
    let mut expected: Vec<_> = older.iter().map(|m| format!("GET {}", m.path())).collect();
    gets.sort();
    expected.sort();
    assert_eq!(gets, expected);
    assert_eq!(page["checked"], older.len());
    assert_eq!(page["changed"], 0);
    f.restart();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), messages.len() as i64);
    assert_eq!(f.mailbox(|m| m.next_recheck(i64::MAX)).unwrap(), None);
    assert_eq!(f.status()["historyPending"], false);
}

#[test]
fn a_wake_totals_verified_mail_even_if_the_last_page_is_quiet() {
    let first = mail("first", DESK, "Monday", "Delivery");
    let second = mail("second", DESK, "Tuesday", "Invoice");
    let third = mail("third", DESK, "Wednesday", "Pickup");
    let cached = [&first, &second, &third];
    let f = Fixture::new(&[INBOX], &cached);
    f.server().lookups = true;
    f.expect([holds(INBOX, &cached)]);
    f.settle();
    f.expect([step(
        Method::GET,
        delta(INBOX, "1"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.expect([get(
        listing(INBOX),
        partial(&[first.state()], skip(INBOX, "older")),
    )]);
    f.sync().unwrap();
    let start = f.server().calls.len();
    f.expect([
        get(
            skip(INBOX, "older"),
            partial(&[second.state()], skip(INBOX, "oldest")),
        ),
        get(
            skip(INBOX, "oldest"),
            partial(&[third.state()], skip(INBOX, "end")),
        ),
        get(skip(INBOX, "end"), complete(&[], delta(INBOX, "2"))),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(wake["changed"], 0);
    assert_eq!(wake["checked"], 2);
    assert_eq!(wake["incomplete"], false);
    assert_eq!(wake["more"], false);
    assert!(
        f.server().calls[start..]
            .iter()
            .all(|request| !request.path().ends_with("/$value"))
    );
    assert!(f.check(SyncMode::Background).unwrap()["checked"].is_null());
}

#[test]
fn a_moved_message_is_one_message_whichever_folder_reports_it_first() {
    let renewal = mail("renewal", DESK, "Filing renewal", "Due soon.");
    let archived = renewal.moved(ARCHIVE);
    let returned = archived.moved(INBOX);
    let f = Fixture::new(&[INBOX, ARCHIVE], &[&renewal]);
    f.expect([holds(INBOX, &[&renewal]), holds(ARCHIVE, &[])]);
    f.settle();
    f.expect([
        // The inbox loses it before the archive says that it arrived.
        news(INBOX, "1", &[renewal.gone()], "2"),
        get(renewal.path(), archived.state()),
        news(ARCHIVE, "1", &[archived.state()], "2"),
        // On the way back the inbox has it before the archive reports a removal.
        news(INBOX, "2", &[returned.state()], "3"),
        news(ARCHIVE, "2", &[renewal.gone()], "3"),
        get(renewal.path(), returned.state()),
    ]);
    for folder in ["archive", "archive", "inbox", "inbox"] {
        f.sync().unwrap();
        assert_eq!(f.places("renewal"), [folder]);
        assert_eq!(f.mailbox(|m| m.count()), Ok(1));
        for view in ["inbox", "archive"] {
            let page = f.ask(json!({"op":"list","view":view})).unwrap();
            let shown = usize::from(view == folder);
            assert_eq!(page["rows"].as_array().unwrap().len(), shown);
            if shown == 1 {
                assert!(page["rows"][0].get("inboxArrival").is_none());
            }
        }
    }
    f.done();
}

#[test]
fn a_removal_counts_once_the_message_itself_is_gone() {
    let renewal = mail("renewal", DESK, "Filing renewal", "Due soon.");
    let mut f = Fixture::new(&[INBOX], &[&renewal]);
    f.expect([holds(INBOX, &[&renewal])]);
    f.settle();
    f.expect([
        news(INBOX, "1", &[renewal.gone()], "2"),
        step(Method::GET, renewal.path(), Err(Remote::Offline)),
    ]);
    assert_eq!(f.sync(), Err(Error::Offline));
    f.restart();
    let kept = f.find("renewal");
    assert_eq!(kept["rows"][0]["folder"], "inbox");
    assert_eq!(
        (&kept["incomplete"], &kept["offline"]),
        (&json!(true), &json!(true))
    );
    // The change is not used up. The same page comes again.
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    f.expect([
        news(INBOX, "1", &[renewal.gone()], "2"),
        step(Method::GET, renewal.path(), error(404, "ErrorItemNotFound")),
    ]);
    assert_eq!(f.sync().unwrap()["changed"], 1);
    let gone = f.find("renewal");
    assert_eq!(gone["rows"], json!([]));
    assert_eq!(
        (&gone["incomplete"], &gone["offline"]),
        (&json!(false), &json!(false))
    );
    f.done();
}

#[test]
fn archiving_here_wins_a_race_and_is_undone_from_the_current_version() {
    let renewal = mail("renewal", DESK, "Filing renewal", "Due soon.");
    // Another device marks it as read while it is being archived here.
    let read = Mail {
        read: true,
        version: 2,
        ..renewal.clone()
    };
    let archived = read.moved(ARCHIVE);
    let returned = archived.moved(INBOX);
    let f = Fixture::new(&[INBOX, ARCHIVE], &[&renewal]);
    f.expect([holds(INBOX, &[&renewal]), holds(ARCHIVE, &[])]);
    f.settle();
    let key = json!({"accountId":f.account.id,"threadId":renewal.thread});
    let archive = json!({"op":"mutate","keys":[key],"action":{"kind":"archive"}});
    let receipt = f.ask(archive).unwrap()["receipt"].clone();
    assert_eq!(f.places("renewal"), ["archive"]);
    let target = format!("{}/move", renewal.path());
    f.expect([
        get(renewal.path(), renewal.state()),
        step(
            Method::POST,
            &target,
            error(412, "ErrorIrresolvableConflict"),
        ),
        get(renewal.path(), read.state()),
        step(
            Method::POST,
            &target,
            raw(201, archived.resource().to_string()),
        ),
        // Both folders then report our own change.
        news(INBOX, "1", &[renewal.gone()], "2"),
        get(renewal.path(), archived.state()),
        news(ARCHIVE, "1", &[archived.state()], "2"),
    ]);
    f.settle();
    f.done();
    let row = f.find("renewal")["rows"][0].clone();
    assert_eq!(
        (&row["folder"], &row["unread"]),
        (&json!("archive"), &json!(false))
    );
    let status = f.status();
    assert_eq!(
        (&status["pending"], &status["failed"]),
        (&json!(0), &json!(0))
    );

    f.ask(json!({"op":"undo","receipt":receipt})).unwrap();
    assert_eq!(f.places("renewal"), ["inbox"]);
    f.expect([
        get(renewal.path(), archived.state()),
        step(
            Method::POST,
            &target,
            raw(201, returned.resource().to_string()),
        ),
        news(INBOX, "2", &[returned.state()], "3"),
        news(ARCHIVE, "2", &[renewal.gone()], "3"),
        get(renewal.path(), returned.state()),
    ]);
    f.settle();
    f.done();
    assert_eq!(f.places("renewal"), ["inbox"]);
    let moves: Vec<_> = f
        .writes()
        .iter()
        .map(|c| (c.json()["destinationId"].clone(), c.if_match.clone()))
        .collect();
    assert_eq!(
        moves,
        [
            (json!(ARCHIVE), Some(etag(1))),
            (json!(ARCHIVE), Some(etag(2))),
            (json!(INBOX), Some(etag(3))),
        ]
    );
}

const NOTICE: &str = "From: State Filings <notices@filings.example>\r\n\
    To: dana@northwind.example\r\n\
    Subject: Filing renewal\r\n\
    Message-ID: <renewal@mail.example>\r\n\
    MIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=\"part\"\r\n\r\n\
    --part\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
    Your filing is due on 31 January. Unsubscribe from these notices below.\r\n\
    --part\r\nContent-Type: application/pdf\r\n\
    Content-Disposition: attachment; filename=\"notice.pdf\"\r\n\
    Content-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQ=\r\n--part--\r\n";

#[test]
fn a_buried_renewal_found_by_search_survives_an_outage_before_sync_is_complete() {
    let fresh = mail("fresh", "ana@paper.example", "Lunch", "Noon.");
    let older = mail("older", "ana@paper.example", "Minutes", "Attached.");
    let renewal = Mail {
        folder: FILINGS,
        at: "2026-03-02T09:30:00Z",
        mime: NOTICE.into(),
        ..mail("renewal", "", "", "")
    };
    let mut f = Fixture::new(&[INBOX, FILINGS], &[&fresh, &older, &renewal]);
    f.expect([
        get(listing(INBOX), partial(&[fresh.state()], skip(INBOX, "a"))),
        get("messages", json!({"value":[renewal.state()]})),
    ]);
    f.sync().unwrap();
    let before = f.find("filing renewal");
    assert_eq!(
        (&before["rows"], &before["incomplete"]),
        (&json!([]), &json!(true))
    );
    let found = json!({"more":false,"changed":1,"incomplete":false});
    assert_eq!(f.search("filing renewal"), Ok(found));
    let row = f.find("filing renewal")["rows"][0].clone();
    assert_eq!(
        (&row["category"], &row["folder"]),
        (&json!("newsletters"), &json!(FILINGS))
    );
    let calls = f.server().calls.clone();
    let asked = calls.iter().find(|c| c.path() == "messages").unwrap();
    // Unquoted local terms are conjunctive, including across fields.
    assert_eq!(asked.query("$search").unwrap(), "\"filing AND renewal\"");
    // Graph refuses a search that is also sorted or filtered.
    assert_eq!(
        (asked.query("$orderby"), asked.query("$filter")),
        (None, None)
    );

    f.server().online = false;
    assert_eq!(f.sync(), Err(Error::Offline));
    assert_eq!(f.search("filing renewal"), Err(Error::Offline));
    f.restart();
    let cached = f.find("filing renewal");
    assert_eq!(cached["rows"], json!([row]));
    assert_eq!(
        (&cached["incomplete"], &cached["offline"]),
        (&json!(true), &json!(true))
    );
    let thread = f.ask(json!({"op":"thread","threadId":renewal.thread}));
    let thread = thread.unwrap();
    let body = &thread[0]["body"];
    assert!(body.as_str().unwrap().contains("due on 31 January"));
    let part = &thread[0]["attachmentInfo"][0];
    assert_eq!(part["bytes"], 8);
    let file = f.ask(
        json!({"op":"attachment","messageId":renewal.id,"index":0,"fileVersion":part["version"]}),
    );
    let expected = json!({"name":"notice.pdf","mime":"application/pdf","data":"JVBERi0xLjQ="});
    assert_eq!(file, Ok(expected));

    // Loading resumes on the second page and reaches the folder without a duplicate.
    f.server().online = true;
    f.expect([
        get(
            skip(INBOX, "a"),
            complete(&[older.state()], delta(INBOX, "1")),
        ),
        get(older.path(), older.state()),
        holds(FILINGS, &[&renewal]),
    ]);
    f.settle();
    f.done();
    let after = f.find("filing renewal");
    assert_eq!(after["rows"], json!([row]));
    assert_eq!(
        (&after["incomplete"], &after["offline"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(f.mailbox(|m| m.count()), Ok(3));
}

#[test]
fn an_interrupted_draft_is_found_again_and_takes_the_later_edit() {
    let mut f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([
        step(Method::POST, "messages", Err(Remote::Offline)),
        holds(INBOX, &[]),
    ]);
    f.sync().unwrap();
    f.restart();
    assert_eq!(f.issues()["drafts"][0]["state"], "unconfirmed");
    f.edit(&mut draft, "Please keep our slot. Friday works too.");
    // The first lookup comes too early. That is no reason for a second draft.
    f.retry(&draft);
    f.expect([nothing(DRAFT_LOOKUP)]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.issues()["drafts"][0]["state"], "unconfirmed");
    // It did arrive, with the text from before the connection broke.
    f.retry(&draft);
    let copy = f.uploaded("copy");
    let edited = copy.rewritten(&draft.body);
    f.expect([
        get(DRAFT_LOOKUP, json!({"value":[copy.resource()]})),
        get(copy.path(), copy.resource()),
        get(copy.path(), copy.resource()),
        step(Method::PATCH, copy.path(), ok(edited.resource())),
        holds(DRAFTS, &[&edited]),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.issues()["drafts"], json!([]));
    assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([draft]));
    let writes = f.writes();
    let update = format!("PATCH {}", copy.path());
    assert_eq!(names(&writes), ["POST messages", &update]);
    assert_eq!(writes[1].if_match, Some(etag(1)));
    let patch = writes[1].json();
    assert_eq!(patch["body"]["content"], draft.body);
    let id = format!("<{}>", writes[0].message().internet_id);
    assert_eq!(patch["internetMessageId"], id);
    let filter = format!("internetMessageId eq '{id}'");
    let server = f.server();
    let lookups = server.calls.iter().filter(|c| c.path() == DRAFT_LOOKUP);
    assert!(
        lookups
            .clone()
            .all(|c| c.query("$filter").as_ref() == Some(&filter))
    );
    assert_eq!(lookups.count(), 2);
}

#[test]
fn sending_also_removes_the_copy_that_an_interrupted_save_left_behind() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let draft = f.draft("Please keep our slot.");
    f.expect([
        step(Method::POST, "messages", Err(Remote::Offline)),
        holds(INBOX, &[]),
    ]);
    f.sync().unwrap();
    let copy = f.uploaded("copy");
    f.queue(&draft);
    f.expect([
        // Another client could have sent or changed the copy, so it is looked at first.
        get(DRAFT_LOOKUP, json!({"value":[copy.resource()]})),
        get(copy.path(), copy.resource()),
        // Verify the last read still names an unsent draft before POST.
        get(copy.path(), copy.resource()),
        step(Method::POST, "sendMail", raw(202, "")),
        get(DRAFT_LOOKUP, json!({"value":[copy.resource()]})),
        get(copy.path(), copy.resource()),
        get(copy.path(), copy.resource()),
        step(Method::DELETE, copy.path(), raw(204, "")),
        holds(DRAFTS, &[]),
    ]);
    f.settle();
    f.done();
    let writes = f.writes();
    let removal = format!("DELETE {}", copy.path());
    assert_eq!(names(&writes), ["POST messages", "POST sendMail", &removal]);
    assert_eq!(writes[2].if_match, Some(etag(1)));
    // With a shared ID the lookup could return the message that is being sent.
    assert_ne!(
        writes[0].message().internet_id,
        writes[1].message().internet_id
    );
    for op in ["drafts", "outbox"] {
        assert_eq!(f.ask(json!({"op":op})).unwrap(), json!([]));
    }
}

#[test]
fn an_edit_made_elsewhere_stops_the_upload_and_both_texts_survive() {
    let mut f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let ours = f.uploaded("copy");
    f.edit(&mut draft, "Please keep our slot on Friday.");
    // Outlook saves another text between our check and our write.
    let theirs = ours.rewritten("Cancel the slot.");
    f.know(&theirs);
    f.expect([
        get(ours.path(), ours.resource()),
        step(
            Method::PATCH,
            ours.path(),
            error(412, "ErrorIrresolvableConflict"),
        ),
        get(ours.path(), theirs.resource()),
        get(ours.path(), theirs.resource()),
        holds(DRAFTS, &[&theirs]),
    ]);
    f.settle();
    f.done();
    f.restart();
    // Later rounds do not touch it either.
    f.settle();
    let issue = json!([{"draftId":draft.id,"state":"conflict","retryAt":0}]);
    assert_eq!(f.issues()["drafts"], issue);
    assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([draft]));
    let update = format!("PATCH {}", ours.path());
    let writes = f.writes();
    assert_eq!(names(&writes), ["POST messages", &update]);
    assert_eq!(writes[1].if_match, Some(etag(1)));

    // The user keeps the local text. It becomes another draft next to theirs.
    let kept = f.ask(json!({"op":"keepLocal","draftId":draft.id}));
    let mut expected = json!(draft);
    expected["newComposition"] = json!(true);
    assert_eq!(kept, Ok(expected));
    f.expect([creation("second")]);
    f.sync().unwrap();
    f.done();
    let writes = f.writes();
    assert_eq!(names(&writes), ["POST messages", &update, "POST messages"]);
    let (first, second) = (writes[0].message(), writes[2].message());
    assert_ne!(first.internet_id, second.internet_id);
    assert_eq!(second.body.trim_end(), draft.body);
    assert_eq!(f.issues()["drafts"], json!([]));
}

#[test]
fn a_new_change_key_on_our_own_text_is_no_conflict() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let saved = f.uploaded("copy");
    // Exchange processes the item once more. The text is what we wrote.
    let stamped = Mail {
        version: 2,
        ..saved.clone()
    };
    f.edit(&mut draft, "Please keep our slot on Friday.");
    let second = stamped.rewritten(&draft.body);
    let look = || get(saved.path(), stamped.resource());
    f.expect([
        look(),
        look(),
        look(),
        look(),
        step(Method::PATCH, saved.path(), ok(second.resource())),
        holds(DRAFTS, &[&second]),
    ]);
    f.settle();
    f.done();
    // The next edit continues from the version that this write returned.
    f.edit(&mut draft, "Please keep our slot on Monday.");
    let third = second.rewritten(&draft.body);
    f.expect([
        get(saved.path(), second.resource()),
        step(Method::PATCH, saved.path(), ok(third.resource())),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.issues()["drafts"], json!([]));
    let writes = f.writes();
    let update = format!("PATCH {}", saved.path());
    assert_eq!(names(&writes), ["POST messages", &update, &update]);
    assert_eq!(writes[1].if_match, Some(etag(2)));
    assert_eq!(writes[2].if_match, Some(etag(3)));
    assert_eq!(writes[2].json()["body"]["content"], draft.body);
}

#[test]
fn an_update_whose_answer_was_lost_is_recognised_as_our_own() {
    let mut f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let first = f.uploaded("copy");
    f.edit(&mut draft, "Please keep our slot on Friday.");
    f.expect([
        get(first.path(), first.resource()),
        step(Method::PATCH, first.path(), Err(Remote::Offline)),
    ]);
    f.sync().unwrap();
    f.done();
    f.restart();
    assert_eq!(f.issues()["drafts"][0]["state"], "unconfirmed");
    // It had arrived. The next edit has to go on from there.
    let second = first.rewritten(&draft.body);
    f.know(&second);
    f.edit(&mut draft, "Please keep our slot on Monday.");
    f.retry(&draft);
    let third = second.rewritten(&draft.body);
    let look = || get(first.path(), second.resource());
    f.expect([
        look(),
        look(),
        look(),
        look(),
        step(Method::PATCH, first.path(), ok(third.resource())),
        holds(DRAFTS, &[&third]),
    ]);
    f.settle();
    f.done();
    assert_eq!(f.issues()["drafts"], json!([]));
    let writes = f.writes();
    let update = format!("PATCH {}", first.path());
    assert_eq!(names(&writes), ["POST messages", &update, &update]);
    assert_eq!(writes[1].if_match, Some(etag(1)));
    assert_eq!(writes[2].if_match, Some(etag(2)));
    assert_eq!(writes[2].json()["body"]["content"], draft.body);
}

/// What Exchange keeps if it drops the hidden recipients.
fn bare(mail: Mail) -> Mail {
    let lines = mail.mime.split_inclusive("\r\n");
    let mime = lines.filter(|line| !line.starts_with("Bcc:")).collect();
    Mail { mime, ..mail }
}
/// We notice that, but no answer to the correction arrives.
fn unanswered_correction() -> [Step; 2] {
    let target = mail("copy", "", "", "").path();
    [
        Step {
            verb: Method::POST,
            target: "messages".into(),
            answer: Box::new(|call| raw(201, bare(posted("copy", call)).resource().to_string())),
        },
        step(Method::PATCH, target, Err(Remote::Offline)),
    ]
}

#[test]
fn a_lost_correction_of_hidden_recipients_is_no_conflict() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("");
    draft.bcc = "lee@northwind.example".into();
    f.edit(&mut draft, "Please keep our slot.");
    f.expect(unanswered_correction());
    f.expect([holds(INBOX, &[])]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.issues()["drafts"][0]["state"], "unconfirmed");
    // Only the answer was lost. The copy is complete, so the next save goes on from it.
    let corrected = Mail {
        version: 2,
        ..f.uploaded("copy")
    };
    f.know(&corrected);
    f.server().lookups = true;
    f.retry(&draft);
    let saved = Mail {
        version: 3,
        ..corrected.clone()
    };
    f.expect([step(Method::PATCH, saved.path(), ok(saved.resource()))]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.issues()["drafts"], json!([]));
    let update = f.writes().pop().unwrap();
    assert_eq!(update.if_match, Some(etag(2)));
    let hidden = update.json()["bccRecipients"].clone();
    assert_eq!(hidden[0]["emailAddress"]["address"], draft.bcc);
}

#[test]
fn a_copy_without_its_hidden_recipients_is_left_to_the_user() {
    // Either Exchange dropped them and the correction never arrived, or the copy was complete and
    // the user has removed them in Outlook. Without the first version both look the same.
    for removed in [false, true] {
        let f = Fixture::new(&[INBOX, DRAFTS], &[]);
        let mut draft = f.draft("");
        draft.bcc = "lee@northwind.example".into();
        f.edit(&mut draft, "Please keep our slot.");
        if removed {
            f.expect([step(Method::POST, "messages", Err(Remote::Offline))]);
        } else {
            f.expect(unanswered_correction());
        }
        f.expect([holds(INBOX, &[])]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.issues()["drafts"][0]["state"], "unconfirmed");
        let copy = Mail {
            version: 1 + u32::from(removed),
            ..bare(f.uploaded("copy"))
        };
        f.know(&copy);
        f.server().lookups = true;
        let before = f.writes().len();
        f.retry(&draft);
        f.sync().unwrap();
        // Adding the recipient again would undo a decision. Leaving it out here would lose one.
        let issue = json!([{"draftId":draft.id,"state":"conflict","retryAt":0}]);
        assert_eq!(f.issues()["drafts"], issue);
        assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([draft]));
        let refused = f.mailbox(|m| m.queue(&draft, now()));
        assert_eq!(refused, Err(spoke_store::Error::Conflict));
        assert_eq!(f.writes().len(), before);
        // The user keeps the version of this device, with everyone it is meant for.
        f.ask(json!({"op":"keepLocal","draftId":draft.id})).unwrap();
        f.expect([creation("second"), holds(DRAFTS, &[&copy])]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.issues()["drafts"], json!([]));
        let writes = f.writes().split_off(before);
        assert_eq!(names(&writes), ["POST messages"]);
        assert_eq!(writes[0].message().bcc, [draft.bcc]);
    }
}

#[test]
fn a_file_added_later_stays_on_this_device_until_the_message_is_sent() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let copy = f.uploaded("copy");
    draft.attachments.push(spoke_model::Attachment {
        name: "slot.pdf".into(),
        mime: "application/pdf".into(),
        data: "JVBERi0xLjQ=".into(),
    });
    // An update cannot carry the file. Without it the copy would look complete, so nothing is
    // written, also not for later edits.
    f.edit(&mut draft, "Please keep our slot, see the file.");
    f.expect([get(copy.path(), copy.resource()), holds(DRAFTS, &[&copy])]);
    f.settle();
    f.edit(&mut draft, "Please keep our slot, see the attached file.");
    f.retry(&draft);
    f.expect([get(copy.path(), copy.resource())]);
    f.sync().unwrap();
    f.done();
    let issue = json!([{"draftId":draft.id,"state":"rejected","retryAt":0}]);
    assert_eq!(f.issues()["drafts"], issue);
    assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([draft]));
    assert_eq!(names(&f.writes()), ["POST messages"]);
    // The recipient gets everything, and the outdated copy goes away.
    f.queue(&draft);
    f.expect([
        // Nobody else has changed or sent the outdated copy.
        get(copy.path(), copy.resource()),
        // Verify the last read still names an unsent draft before POST.
        get(copy.path(), copy.resource()),
        step(Method::POST, "sendMail", raw(202, "")),
        get(copy.path(), copy.resource()),
        step(Method::DELETE, copy.path(), raw(204, "")),
    ]);
    f.sync().unwrap();
    f.done();
    let writes = f.writes();
    let removal = format!("DELETE {}", copy.path());
    assert_eq!(names(&writes), ["POST messages", "POST sendMail", &removal]);
    let sent = writes[1].message();
    assert_eq!(sent.attachments, draft.attachments);
    assert_eq!(
        sent.body.trim_end(),
        spoke_sync::with_spoke_footer(&draft.body)
    );
}

#[test]
fn a_throttled_draft_is_created_later_and_not_searched_for() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let draft = f.draft("Please keep our slot.");
    f.expect([throttled(Method::POST, "messages")]);
    let before = now();
    assert_eq!(f.sync(), Err(Error::RateLimited));
    f.done();
    let issue = f.issues()["drafts"][0].clone();
    assert_eq!(
        (&issue["draftId"], &issue["state"]),
        (&json!(draft.id), &json!("retrying"))
    );
    let at = issue["retryAt"].as_i64().unwrap();
    assert!((before + 120..=now() + 120).contains(&at));
    // A refusal leaves no doubt. Nothing was created, so there is nothing to look for.
    let early = f.mailbox(|m| m.claim_draft(now() + 60)).unwrap();
    assert!(early.is_none());
    let due = f.mailbox(|m| m.claim_draft(now() + 121)).unwrap().unwrap();
    assert_eq!((due.reconcile, due.remote), (false, None));
    let id = f.writes()[0].message().internet_id;
    assert_eq!(due.delivery.internet_id, id);
}

#[test]
fn an_edit_made_elsewhere_does_not_go_unnoticed_until_the_next_local_edit() {
    let f = Fixture::new(&[INBOX, DRAFTS], &[]);
    let draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let ours = f.uploaded("copy");
    f.expect([holds(DRAFTS, &[&ours])]);
    f.settle();
    // The user goes on writing in Outlook. Nothing is waiting to be uploaded here.
    let theirs = ours.rewritten("Please cancel our slot.");
    f.know(&theirs);
    f.server().lookups = true;
    f.expect([news(DRAFTS, "1", &[theirs.state()], "2")]);
    f.settle();
    f.sync().unwrap();
    f.done();
    assert_eq!(names(&f.writes()), ["POST messages"]);
    let adopted = f.ask(json!({"op":"drafts"})).unwrap()[0]["body"] == "Please cancel our slot.";
    let flagged = f.issues()["drafts"] != json!([]);
    let sendable = f.mailbox(|m| m.queue(&draft, now())).is_ok();
    assert!(
        adopted || flagged || !sendable,
        "the outdated text can be sent without a warning"
    );
}

#[test]
fn a_draft_thrown_away_elsewhere_is_not_edited_in_the_trash() {
    let f = Fixture::new(&[INBOX, DRAFTS, TRASH], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    // In Deleted Items it keeps its ID, is still a draft and would accept a write.
    let trashed = f.uploaded("copy").moved(TRASH);
    f.edit(&mut draft, "Please keep our slot on Friday.");
    f.expect([
        get(trashed.path(), trashed.resource()),
        get(trashed.path(), trashed.resource()),
        holds(DRAFTS, &[]),
        holds(TRASH, &[&trashed]),
    ]);
    f.settle();
    f.done();
    let issue = json!([{"draftId":draft.id,"state":"missing","retryAt":0}]);
    assert_eq!(f.issues()["drafts"], issue);
    assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([draft]));
    assert_eq!(names(&f.writes()), ["POST messages"]);
    // Only a person can ask for another copy.
    f.retry(&draft);
    f.expect([creation("second")]);
    f.sync().unwrap();
    f.done();
    let writes = f.writes();
    assert_eq!(names(&writes), ["POST messages", "POST messages"]);
    let (first, second) = (writes[0].message(), writes[1].message());
    assert_ne!(first.internet_id, second.internet_id);
    assert_eq!(second.body.trim_end(), draft.body);
    assert_eq!(f.issues()["drafts"], json!([]));
}

#[test]
fn a_lost_send_response_cannot_cost_the_next_inbox_check() {
    let arrived = mail("new", DESK, "Fresh arrival", "Overnight.");
    let mut f = Fixture::new(&[INBOX], &[&arrived]);
    f.expect([get(listing(INBOX), partial(&[], skip(INBOX, "older")))]);
    f.sync().unwrap();
    f.mailbox(|m| {
        let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
        state.last_inbox_check -= 60;
        m.set("sync", &state).unwrap();
    });
    f.queue(&f.draft("First note."));
    f.queue(&f.draft("Second note."));
    f.expect([step(Method::POST, "sendMail", error(504, "UnknownError"))]);
    assert_eq!(f.sync(), Err(Error::Uncertain));
    f.restart();
    f.expect([get(
        listing(INBOX),
        partial(&[arrived.state()], skip(INBOX, "unused")),
    )]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("overnight"), ["inbox"]);
    assert_eq!(names(&f.writes()), ["POST sendMail"]);
    let outbox = f.ask(json!({"op":"outbox"})).unwrap();
    let rows = outbox.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row["state"] == "uncertain"));
    assert!(rows.iter().any(|row| row["state"] == "queued"));
}

#[test]
fn an_unanswered_send_is_never_repeated_and_the_sent_copy_settles_it() {
    let mut f = Fixture::new(&[INBOX, SENT], &[]);
    let draft = f.draft("Please keep our slot.");
    f.queue(&draft);
    f.expect([step(Method::POST, "sendMail", error(504, "UnknownError"))]);
    assert_eq!(f.sync(), Err(Error::Uncertain));
    f.restart();
    let submitted = f.writes()[0].clone();
    let id = submitted.message().internet_id;
    let copy = Mail {
        folder: SENT,
        mime: submitted.mime(),
        ..mail("sent", "", "", "")
    };
    f.know(&copy);
    // Exchange keeps outgoing mail in Drafts until it is handed over. That proves nothing.
    let waiting = Mail {
        folder: DRAFTS,
        draft: true,
        ..copy.clone()
    };
    // Losing the submission response reserves one incoming read before reconciliation.
    f.expect([holds(INBOX, &[])]);
    f.sync().unwrap();
    f.done();
    f.expect([
        nothing(SENT_LOOKUP),
        get("messages", json!({"value":[waiting.resource()]})),
        news(INBOX, "1", &[], "2"),
    ]);
    f.sync().unwrap();
    let issue = f.issues()["uncertain"][0].clone();
    assert_eq!(
        (&issue["draftId"], &issue["internetId"]),
        (&json!(draft.id), &json!(id))
    );
    let cancel = json!({"op":"cancelSend","draftId":draft.id});
    let uncertain = Error::Store(spoke_store::Error::Uncertain);
    assert_eq!(f.ask(cancel), Err(uncertain));
    // The next lookup finds nothing, then the Sent folder is listed.
    f.expect([
        nothing(SENT_LOOKUP),
        nothing("messages"),
        holds(SENT, &[&copy]),
    ]);
    f.settle();
    f.done();
    // Nothing is left to look for.
    f.settle();
    assert_eq!(f.ask(json!({"op":"outbox"})).unwrap(), json!([]));
    assert_eq!(f.ask(json!({"op":"drafts"})).unwrap(), json!([]));
    assert_eq!(f.issues()["uncertain"], json!([]));
    assert_eq!(names(&f.writes()), ["POST sendMail"]);
    let filter = format!("internetMessageId eq '<{id}>'");
    let calls = f.server().calls.clone();
    let mut lookups = calls.iter().filter_map(|c| c.query("$filter"));
    assert!(lookups.all(|asked| asked == filter));
}

#[test]
fn throttling_inside_a_page_stores_nothing_and_holds_back_later_requests() {
    let alpha = mail("alpha", "ana@paper.example", "Alpha", "One.");
    let beta = mail("beta", "ana@paper.example", "Beta", "Two.");
    let mut f = Fixture::new(&[INBOX], &[&alpha, &beta]);
    f.expect([
        holds(INBOX, &[&alpha, &beta]),
        throttled(Method::GET, format!("{}/$value", alpha.path())),
    ]);
    let before = now();
    assert_eq!(f.sync(), Err(Error::RateLimited));
    f.done();
    let until = f.status()["retryAfter"].as_i64().unwrap();
    assert!((before + 120..=now() + 120).contains(&until));
    assert_eq!(f.mailbox(|m| m.count()), Ok(0));
    assert_eq!(f.cursor("inbox"), None);
    // The commands themselves wait, also after a restart. Without the pause they would refuse the
    // empty token instead, so this cannot reach a network either.
    f.restart();
    for command in [
        json!({"op":"sync","token":""}),
        json!({"op":"sync","token":"","inboxFirst":true}),
        json!({"op":"remoteSearch","token":"","query":"alpha"}),
    ] {
        assert_eq!(f.ask(command), Err(Error::RateLimited));
    }
    assert_eq!(f.status()["retryAfter"], until);
    assert_eq!(f.status()["incomplete"], true);
    // The time is up. The same page is loaded once more, now in full.
    f.mailbox(|m| m.set("retryAfter", &(now() - 1))).unwrap();
    f.expect([holds(INBOX, &[&alpha, &beta])]);
    f.settle();
    f.done();
    assert_eq!(f.mailbox(|m| m.count()), Ok(2));
    assert_eq!(f.status()["retryAfter"], json!(null));
}

#[test]
fn a_throttled_send_waits_in_the_queue_and_is_not_in_doubt() {
    let f = Fixture::new(&[INBOX], &[]);
    f.queue(&f.draft("Please keep our slot."));
    f.expect([throttled(Method::POST, "sendMail")]);
    assert_eq!(f.sync(), Err(Error::RateLimited));
    f.done();
    assert_eq!(f.ask(json!({"op":"outbox"})).unwrap()[0]["state"], "queued");
    assert_eq!(f.issues()["uncertain"], json!([]));
    // Nobody picks it up before the time is up. Then it is the same message.
    let id = f.writes()[0].message().internet_id;
    let early = f.mailbox(|m| m.claim(now() + 60)).unwrap();
    assert!(early.is_none());
    let due = f.mailbox(|m| m.claim(now() + 121)).unwrap();
    assert_eq!(due.unwrap().internet_id, id);
}

#[test]
fn a_reply_read_on_another_device_ends_the_follow_up() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    let mut draft = f.draft("Can you confirm our slot?");
    let due = now() + 3 * 86_400;
    draft.remind_at = Some(due);
    draft.revision += 1;
    f.queue(&draft);
    f.expect([
        step(Method::POST, "sendMail", raw(202, "")),
        holds(INBOX, &[]),
    ]);
    f.sync().unwrap();
    let submitted = f.writes()[0].clone();
    let id = submitted.message().internet_id;
    let thread = conversation("slot");
    // Someone who was not asked writes in the same conversation.
    let aside = Mail {
        thread: thread.clone(),
        ..mail("aside", "lee@northwind.example", "Re: Filing slot", "Wait.")
    }
    .answering(&id);
    // The phone showed the answer first and archived it, so the inbox here never has it.
    let answer = Mail {
        thread: thread.clone(),
        folder: ARCHIVE,
        read: true,
        version: 3,
        ..mail(
            "answer",
            "Filing Desk <Renewals@Filings.example>",
            "Re: Filing slot",
            "Confirmed.",
        )
    }
    .answering(&id);
    let copy = Mail {
        thread: thread.clone(),
        folder: SENT,
        mime: submitted.mime(),
        ..mail("sent", "", "", "")
    };
    for m in [&aside, &answer, &copy] {
        f.know(m);
    }
    f.expect([
        news(INBOX, "1", &[aside.state()], "2"),
        holds(ARCHIVE, &[&answer]),
        holds(SENT, &[&copy]),
    ]);
    // The answer is known before the Sent copy is. That copy must not bring the reminder back.
    for expected in ["active", "answered", "answered"] {
        f.sync().unwrap();
        let reminders = f.ask(json!({"op":"reminders"})).unwrap();
        assert_eq!(reminders[0]["state"], expected);
    }
    f.done();
    f.restart();
    let reminder = json!([{"draftId":draft.id,"threadId":thread,"due":due,"state":"answered"}]);
    assert_eq!(f.ask(json!({"op":"reminders"})), Ok(reminder));
    let late = f.mailbox(|m| m.list(View::Reminders, "", due + 1, 10, Arc::default()));
    assert_eq!(late, Ok(vec![]));
    assert_eq!(names(&f.writes()), ["POST sendMail"]);
}

#[test]
fn a_new_folder_missing_on_its_first_read_needs_another_folder_walk() {
    let mut f = Fixture::new(&[INBOX, FILINGS], &[]);
    f.expect([
        holds(INBOX, &[]),
        step(
            Method::GET,
            listing(FILINGS),
            error(404, "ErrorFolderNotFound"),
        ),
    ]);
    f.settle();
    f.done();
    f.restart();
    let status = f.status();
    assert_eq!(status["incomplete"], true);
    assert_eq!(status["folderListPaused"], false);
    assert_eq!(status["historyStalled"], false);
    assert!(status["historyRetryAfter"].is_null());
    assert!(
        f.mailbox(|m| m.get::<i64>("lastFullRefresh"))
            .unwrap()
            .is_none()
    );
    f.tune(|sync| {
        assert!(sync.retry_discovery > now());
        sync.retry_discovery = now() - 1;
    });
    // A failed verification still has a previous folder list to use.
    f.expect([step(Method::GET, "mailFolders", Err(Remote::Server))]);
    f.check(SyncMode::Background).unwrap();
    f.done();
    f.restart();
    let status = f.status();
    assert_eq!(status["incomplete"], true);
    assert_eq!(status["folderListPaused"], false);
    assert_eq!(status["historyStalled"], false);
    f.tune(|sync| sync.retry_discovery = now() - 1);
    f.expect([holds(FILINGS, &[])]);
    f.settle();
    f.done();
    assert_eq!(f.status()["incomplete"], false);
    assert!(f.cursor(FILINGS).is_some());
}

#[test]
fn removed_folder_checks_each_message_before_the_next_rotation_finishes() {
    let a = mail("a", DESK, "Filed April", "April").moved(ARCHIVE);
    let b = mail("b", DESK, "Filed May", "May").moved(ARCHIVE);
    let c = mail("c", DESK, "Filed June", "June").moved(ARCHIVE);
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT, TRASH], &[&a, &b, &c]);
    f.expect([
        holds(INBOX, &[]),
        holds(ARCHIVE, &[&a, &b, &c]),
        holds(SENT, &[]),
        holds(TRASH, &[]),
    ]);
    f.settle();
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        let archive = &mut sync.streams[1];
        assert_eq!(archive.cursor, Some(delta(ARCHIVE, "1")));
        archive.cursor = None;
        archive.change_started = Some(now());
    });
    f.expect([
        step(
            Method::GET,
            listing(ARCHIVE),
            error(404, "ErrorFolderNotFound"),
        ),
        step(Method::GET, a.path(), error(404, "ErrorItemNotFound")),
        step(Method::GET, b.path(), error(404, "ErrorItemNotFound")),
        step(Method::GET, c.path(), error(404, "ErrorItemNotFound")),
    ]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.restart();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 3);
    // If the last feed always fails, no successful request ever wraps
    // the rotation. A healthy page can still confirm these removals.
    f.tune(|sync| {
        let last = sync.streams.last_mut().unwrap();
        assert_eq!(last.folder, "trash");
        last.failures = 2;
    });
    f.server().broken = Some((TRASH, 403, "ErrorAccessDenied"));
    let checked = f.sync().unwrap();
    assert_eq!(checked["changed"], 3);
    assert_eq!(checked["more"], true, "the folder pass still has work");
    assert_eq!(checked["incomplete"], true);
    f.done();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 0);
    f.server().broken = None;
    f.settle();
    assert_eq!(f.status()["incomplete"], false);
}

#[test]
fn mail_deleted_between_a_search_and_the_first_listing_of_its_folder_disappears() {
    let renewal = Mail {
        folder: FILINGS,
        ..mail("renewal", DESK, "Filing renewal", "Due soon.")
    };
    let f = Fixture::new(&[INBOX, FILINGS], &[&renewal]);
    f.expect([
        holds(INBOX, &[]),
        get("messages", json!({"value":[renewal.state()]})),
    ]);
    f.sync().unwrap();
    f.search("filing renewal").unwrap();
    assert_eq!(f.places("filing renewal"), [FILINGS]);
    // Another device deletes it. A first listing reports no removals, it is just not there.
    f.expect([
        holds(FILINGS, &[]),
        step(Method::GET, renewal.path(), error(404, "ErrorItemNotFound")),
    ]);
    f.settle();
    let left = f.places("filing renewal");
    assert!(left.is_empty(), "deleted mail stays in the cache for good");
    f.done();
}

#[test]
fn an_archive_search_starts_inside_the_folder_and_resumes_after_restart() {
    let notice = Mail {
        folder: ARCHIVE,
        ..mail("renewal", DESK, "Filing reminder", "Renewal due Friday.")
    };
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[&notice]);
    let query = "filing renewal folder:archive";
    // An older build used a mailbox-wide collection. Its first thousand
    // matches may all be in Inbox, ahead of every message in Archive.
    let old = "https://graph.microsoft.com/v1.0/me/messages?$skiptoken=old";
    f.mailbox(|m| {
        m.set(
            "remoteSearch",
            &json!({
                "query": query, "next": json!([980, old]).to_string(), "hits": 980, "limited": true
            }),
        )
    })
    .unwrap();
    f.restart();
    let next = "https://graph.microsoft.com/v1.0/me/mailFolders/archive/messages?$skiptoken=recent";
    f.expect([get(
        "mailFolders/archive/messages",
        json!({"value":[],"@odata.nextLink":next}),
    )]);
    let first = f.search(query).unwrap();
    assert_eq!(first["more"], true);
    assert_eq!(first["incomplete"], true);
    let calls = f.server().calls.clone();
    let req = calls
        .iter()
        .find(|c| c.path() == "mailFolders/archive/messages")
        .unwrap();
    assert_eq!(req.query("$search").unwrap(), "\"filing AND renewal\"");
    assert_eq!(req.query("$filter"), None);
    f.restart();
    f.expect([
        get(next, json!({"value":[notice.state()]})),
        get(format!("messages/{}", notice.id), notice.state()),
    ]);
    assert_eq!(
        f.search(query).unwrap(),
        json!({"more":false, "incomplete":false, "changed":1})
    );
    assert_eq!(f.places(query), ["archive"]);
    assert!(f.places("filing renewal folder:inbox").is_empty());
    f.restart();
    f.server().online = false;
    assert_eq!(f.places(query), ["archive"]);
    f.done();
}

#[test]
fn a_stale_search_page_restarts_the_search_and_asks_for_no_sign_in() {
    let renewal = mail("renewal", DESK, "Filing renewal", "Due soon.");
    let mut f = Fixture::new(&[INBOX], &[&renewal]);
    let next = "https://graph.microsoft.com/v1.0/me/messages?$search=%22renewal%22&$skiptoken=old";
    f.expect([get("messages", json!({"value":[],"@odata.nextLink":next}))]);
    assert_eq!(f.search("renewal").unwrap()["more"], true);
    // The same search some days later. The stored link has run out.
    f.restart();
    f.expect([
        step(Method::GET, next, error(400, "BadRequest")),
        get("messages", json!({"value":[renewal.state()]})),
    ]);
    let mut result = f.search("renewal");
    if result.as_ref().is_ok_and(|r| r["more"] == true) {
        result = f.search("renewal");
    }
    assert_eq!(result.map(|r| r["more"].clone()), Ok(json!(false)));
    assert_eq!(f.places("renewal"), ["inbox"]);
    f.done();
}

/// Failures that can last for one folder while the others work.
const LASTING: [(u16, &str); 2] = [
    (403, "ErrorAccessDenied"),
    (500, "ErrorInternalServerError"),
];

#[test]
fn a_folder_that_keeps_failing_neither_holds_up_the_inbox_nor_looks_complete() {
    for (status, code) in LASTING {
        let fresh = mail("fresh", "ana@paper.example", "Lunch", "Noon.");
        let filed = Mail {
            folder: ARCHIVE,
            ..mail("filed", DESK, "Filed", "For the record.")
        };
        let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[&fresh, &filed]);
        f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
        f.settle();
        f.server().broken = Some((ARCHIVE, status, code));
        f.sync().unwrap();
        let partial = f.sync().unwrap();
        assert_eq!(partial["partial"], true);
        assert_eq!(partial["incomplete"], true);
        assert_ne!(f.status()["offline"], true);
        assert_eq!(f.status()["historyStalled"], false);
        let last = f.server().calls.last().unwrap().url.to_string();
        assert_eq!(last, delta(ARCHIVE, "1"));
        // New mail arrives while the archive fails. No round may forget that something is missing.
        f.expect([news(INBOX, "1", &[fresh.state()], "2")]);
        for round in 0..7 {
            let complete = f.find("filed")["incomplete"] == false;
            assert!(!complete, "round {round} of {code}");
            let _ = f.sync();
        }
        f.done();
        assert_eq!(f.places("lunch"), ["inbox"], "{code}");
        assert_eq!(f.status()["historyStalled"], true);
        // The archive goes on from where it was.
        f.server().broken = None;
        f.expect([news(ARCHIVE, "1", &[filed.state()], "2")]);
        for _ in 0..4 {
            f.sync().unwrap();
        }
        f.done();
        f.settle();
        assert_eq!(f.places("filed"), ["archive"]);
        assert_eq!(f.status()["incomplete"], false);
        assert_eq!(f.status()["historyStalled"], false);
    }
}

#[test]
fn a_folder_list_that_keeps_failing_does_not_hold_up_the_inbox() {
    for (status, code) in LASTING {
        let fresh = mail("fresh", "ana@paper.example", "Lunch", "Noon.");
        let f = Fixture::new(&[INBOX, FILINGS], &[&fresh]);
        f.expect([holds(INBOX, &[]), holds(FILINGS, &[])]);
        f.settle();
        // An hour later the folders are listed again, but not those inside the inbox.
        f.mailbox(|m| {
            let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
            state.discovered -= 4000;
            m.set("sync", &state).unwrap();
        });
        f.server().broken = Some(("childFolders", status, code));
        f.expect([news(INBOX, "1", &[fresh.state()], "2")]);
        for _ in 0..4 {
            let _ = f.sync();
        }
        assert_eq!(
            f.places("lunch"),
            ["inbox"],
            "after {code} in the folder list"
        );
        assert_eq!(f.status()["historyStalled"], false, "allow one failed walk");
        assert!(f.status()["historyRetryAfter"].is_null());
        f.tune(|sync| sync.retry_discovery = 0);
        for _ in 0..4 {
            let _ = f.sync();
        }
        let waiting = f.status();
        assert_eq!(waiting["historyStalled"], true);
        assert_eq!(waiting["historyPending"], false);
        assert_eq!(waiting["folderListPaused"], true);
        assert!(waiting["historyRetryAfter"].as_i64().unwrap_or(0) > now());
        assert!(waiting["retryAfter"].is_null(), "Inbox is not on hold");
        f.tune(|sync| assert_eq!(waiting["historyRetryAfter"], sync.retry_discovery));
        f.server().broken = None;
        f.tune(|sync| sync.retry_discovery = 0);
        for _ in 0..4 {
            f.sync().unwrap();
        }
        assert_eq!(f.status()["historyStalled"], false);
        assert!(f.status()["historyRetryAfter"].is_null());
        assert_eq!(f.status()["folderListPaused"], false);
        f.done();
    }
}

#[test]
fn unreadable_content_counts_against_its_own_folder_only() {
    let damaged = Mail {
        folder: ARCHIVE,
        ..mail("damaged", DESK, "Filing renewal", "Due soon.")
    };
    let fresh = mail("fresh", "ana@paper.example", "Lunch", "Noon.");
    let f = Fixture::new(&[INBOX, ARCHIVE], &[&damaged, &fresh]);
    let refused = |m: &Mail| {
        let target = format!("{}/$value", m.path());
        step(Method::GET, target, error(500, "ErrorInternalServerError"))
    };
    f.expect([
        holds(INBOX, &[]),
        holds(ARCHIVE, &[&damaged]),
        refused(&damaged),
        holds(ARCHIVE, &[&damaged]),
        refused(&damaged),
    ]);
    for _ in 0..5 {
        let _ = f.sync();
    }
    f.done();
    assert!(f.places("renewal").is_empty());
    // Two rounds have failed in the archive, so it may take the headers alone. The inbox may not
    // when its first message fails.
    f.server().lookups = true;
    f.expect([news(INBOX, "1", &[fresh.state()], "2"), refused(&fresh)]);
    let _ = f.sync();
    f.done();
    assert!(f.places("lunch").is_empty());
    f.expect([
        holds(ARCHIVE, &[&damaged]),
        refused(&damaged),
        news(INBOX, "1", &[fresh.state()], "2"),
    ]);
    let _ = f.sync();
    assert_eq!(f.places("renewal"), ["archive"]);
    for _ in 0..4 {
        f.sync().unwrap();
    }
    f.done();
    // Both are complete in the end, with their text.
    assert_eq!(f.places("noon"), ["inbox"]);
    assert_eq!(f.places("due soon"), ["archive"]);
    assert_eq!(f.status()["incomplete"], false);
}

#[test]
fn another_archive_folder_is_listed_from_the_start() {
    let filed = Mail {
        folder: FILINGS,
        ..mail("filed", DESK, "Filed", "For the record.")
    };
    let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[&filed]);
    f.expect([
        holds(INBOX, &[]),
        holds(ARCHIVE, &[]),
        holds(FILINGS, &[&filed]),
    ]);
    f.settle();
    // Outlook lets the user choose the archive folder. The well-known name follows the choice.
    for folder in &mut f.server().folders {
        folder.1 = match folder.0 {
            ARCHIVE => "",
            FILINGS => "archive",
            _ => folder.1,
        };
    }
    f.expect([get(
        listing(FILINGS),
        complete(&[filed.state()], delta(FILINGS, "2")),
    )]);
    let rounds: Vec<_> = (0..5).map(|_| f.sync()).collect();
    let cursor = f.cursor("archive");
    assert_eq!(cursor, Some(delta(FILINGS, "2")), "{rounds:?}");
    assert_eq!(f.places("filed"), ["archive"]);
    f.done();
}

#[test]
fn a_scheduled_message_that_another_device_sent_does_not_go_out_again() {
    let f = Fixture::new(&[INBOX, DRAFTS, SENT], &[]);
    let mut draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let copy = f.uploaded("copy");
    draft.send_at = Some(now() + 3600);
    draft.revision += 1;
    f.queue(&draft);
    // The user finds the draft on the phone and sends it from there. It keeps its Message-ID.
    let sent = Mail {
        draft: false,
        ..copy.moved(SENT)
    };
    f.expect([holds(DRAFTS, &[]), holds(SENT, &[&sent])]);
    f.settle();
    f.done();
    let again = f.mailbox(|m| m.claim(now() + 3601)).unwrap();
    assert!(again.is_none(), "the recipient would get it twice");
}

#[test]
fn a_device_that_wakes_up_late_does_not_repeat_a_send_from_the_phone() {
    let f = Fixture::new(&[INBOX, DRAFTS, SENT], &[]);
    let draft = f.draft("Please keep our slot.");
    f.expect([creation("copy"), holds(INBOX, &[])]);
    f.sync().unwrap();
    let copy = f.uploaded("copy");
    // The message becomes due while this device is asleep. By then the user has sent the synced
    // draft from the phone, and no feed has told us yet.
    f.queue(&draft);
    f.know(&Mail {
        draft: false,
        ..copy.moved(SENT)
    });
    f.server().lookups = true;
    f.expect([step(Method::POST, "sendMail", raw(202, ""))]);
    let _ = f.sync();
    let writes = names(&f.writes());
    assert_eq!(writes, ["POST messages"], "the recipient gets it twice");
    let outbox = f.ask(json!({"op":"outbox"})).unwrap();
    assert!(
        outbox
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["state"] != "queued")
    );
}

#[test]
fn an_uploaded_reply_does_not_pose_as_the_latest_mail_of_its_thread() {
    let question = mail(
        "question",
        "Ana <ana@paper.example>",
        "Quote",
        "Can you confirm?",
    );
    let f = Fixture::new(&[INBOX, DRAFTS], &[&question]);
    f.expect([holds(INBOX, &[&question]), holds(DRAFTS, &[])]);
    f.settle();
    let row = || f.ask(json!({"op":"list"})).unwrap()["rows"][0].clone();
    let before = row();
    let command = json!({"op":"compose","mode":"reply","threadId":question.thread});
    let mut reply: Draft = serde_json::from_value(f.ask(command).unwrap()).unwrap();
    f.edit(&mut reply, "Not yet decided.");
    f.expect([creation("reply")]);
    f.sync().unwrap();
    // The folder then lists our own upload in the same conversation.
    let copy = Mail {
        thread: question.thread.clone(),
        at: "2026-12-02T08:00:00Z",
        ..f.uploaded("reply")
    };
    f.expect([news(DRAFTS, "1", &[copy.state()], "2")]);
    f.sync().unwrap();
    f.done();
    let shown = |row: Value| ["sender", "preview", "at", "category"].map(|key| row[key].clone());
    assert_eq!(shown(row()), shown(before));
}

#[test]
fn reply_check_reads_graph_without_delivering_mail_or_creating_remote_drafts() {
    let reply = mail("reply", DESK, "Revised estimate", "USD 650");
    let f = Fixture::new(&[INBOX], &[&reply]);
    let draft = f.draft("This delivery must remain queued.");
    f.queue(&draft);
    let note = f.draft("An unfinished edit.");
    f.expect([holds(INBOX, &[&reply])]);
    let mut client =
        Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT).unwrap();
    let result = f
        .engine()
        .background(
            &f.account,
            &mut client,
            &Arc::default(),
            Instant::now() + Duration::from_secs(20),
            SyncMode::ReceiveOnly,
        )
        .unwrap();
    f.done();
    assert_eq!(result["changed"], 1);
    assert!(f.server().calls.iter().all(|call| call.verb == Method::GET));
    f.mailbox(|m| {
        assert_eq!(m.outbox().unwrap()[0].state, "queued");
        assert_eq!(m.draft(&note.id).unwrap(), Some(note));
    });
}

#[test]
fn a_short_wake_checks_inbox_and_finishes_the_interrupted_rotation() {
    let lunch = mail("lunch", DESK, "Lunch", "Friday noon");
    let filing = Mail {
        folder: FILINGS,
        ..mail("due", DESK, "Permit", "Thursday")
    };
    let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[&lunch, &filing]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
    f.settle();
    f.sync().unwrap();
    f.server().broken = Some((ARCHIVE, 500, "ErrorInternalServerError"));
    let start = f.server().calls.len();
    f.expect([
        news(INBOX, "1", &[lunch.state()], "2"),
        news(FILINGS, "1", &[filing.state()], "2"),
    ]);
    let answer = f
        .wake(&Arc::default(), Instant::now() + Duration::from_secs(20))
        .unwrap();
    f.done();
    assert_eq!(answer["changed"], 2);
    assert_eq!(answer["more"], false);
    assert_eq!(answer["incomplete"], true);
    let feeds: Vec<_> = f.server().calls[start..]
        .iter()
        .filter(|c| c.query("$deltatoken").is_some())
        .map(|call| call.url.to_string())
        .collect();
    assert_eq!(
        feeds,
        [delta(INBOX, "1"), delta(ARCHIVE, "1"), delta(FILINGS, "1")]
    );
    f.server().broken = None;
    f.settle();
    assert_eq!(f.status()["incomplete"], false);
    assert_eq!(f.places("lunch"), ["inbox"]);
    assert_eq!(f.places("permit"), [FILINGS]);
}

#[test]
fn a_receive_only_wake_preserves_partial_after_a_later_folder_succeeds() {
    let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
    f.settle();

    f.expect([
        step(
            Method::GET,
            delta(ARCHIVE, "1"),
            error(500, "ErrorInternalServerError"),
        ),
        news(FILINGS, "1", &[], "2"),
    ]);
    let wake = f.check(SyncMode::ReceiveOnly).unwrap();
    f.done();
    assert_eq!(f.cursor(FILINGS), Some(delta(FILINGS, "2")));
    assert_eq!(wake["more"], false);
    assert_eq!(wake["incomplete"], true);
    assert_eq!(wake["partial"], true);

    f.expect([news(ARCHIVE, "1", &[], "2")]);
    let healthy = f.check(SyncMode::ReceiveOnly).unwrap();
    f.done();
    assert_ne!(healthy["partial"], true);
    assert_eq!(healthy["incomplete"], false);
    assert_eq!(healthy["more"], false);
}

#[test]
fn a_closed_window_or_cancellation_never_starts_another_page() {
    let f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    let answer = f.wake(&Arc::default(), Instant::now()).unwrap();
    assert_eq!(answer["more"], true);
    assert_eq!(answer["changed"], 0);
    assert_eq!(answer["partial"], true, "no successful read this wake");
    let cancel = Arc::new(AtomicBool::new(true));
    assert_eq!(
        f.wake(&cancel, Instant::now() + Duration::from_secs(20)),
        Err(Error::Cancelled)
    );
    // The synthetic profile is bound before the window starts.
    assert!(f.server().calls.iter().all(|call| call.path().is_empty()));
}

#[test]
fn incoming_mail_during_import_does_not_replace_the_saved_history_page() {
    let before = now();
    let mut old = mail("old", DESK, "Earlier note", "January.");
    old.at = "2026-01-01T08:00:00Z";
    let known = mail("known", DESK, "A recent note", "February.");
    let new = mail("arrived", DESK, "Arrived during import", "Today.");
    let mut f = Fixture::new(&[INBOX], &[&old, &known, &new]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history")),
    )]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let first = f.status()["inboxCheckedAt"].as_i64().unwrap();
    assert!((before..=now()).contains(&first));
    let earlier = first - 60;
    f.mailbox(|m| {
        let mut state = m.get::<Value>("sync").unwrap().unwrap();
        state["last_inbox_check"] = json!(earlier);
        state["inbox_checked_at"] = json!(earlier);
        m.set("sync", &state).unwrap();
    });
    f.restart();
    f.expect([get(
        listing(INBOX),
        partial(
            &[new.state(), known.state(), old.state()],
            skip(INBOX, "unrelated"),
        ),
    )]);
    let page = f.sync().unwrap();
    assert_eq!(page["more"], true);
    assert_eq!(page["incomplete"], true);
    assert_eq!(f.places("arrived"), ["inbox"]);
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() >= first);
    assert!(f.status()["lastSyncedAt"].is_null());
    // Finishing the older listing later isn't another fresh Inbox read.
    f.mailbox(|m| {
        let mut state = m.get::<Value>("sync").unwrap().unwrap();
        state["inbox_checked_at"] = json!(earlier);
        m.set("sync", &state).unwrap();
    });
    assert_eq!(
        f.server()
            .calls
            .iter()
            .filter(|c| c.path() == format!("{}/$value", known.path()))
            .count(),
        1
    );
    f.restart();
    f.expect([
        get(
            skip(INBOX, "history"),
            complete(&[old.state()], delta(INBOX, "1")),
        ),
        get(old.path(), old.state()),
    ]);
    let history = f.sync().unwrap();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    if history["more"] == true {
        f.settle();
    }
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 3);
    assert_eq!(f.places("arrived"), ["inbox"]);
    assert!(f.status()["lastSyncedAt"].as_i64().unwrap() >= first);
}

#[test]
fn sparse_wakes_and_timeouts_cannot_pin_a_mailbox_to_the_front_page() {
    for failure in [None, Some(Remote::WindowClosed), Some(Remote::Offline)] {
        let recent = mail("recent", DESK, "Current", "Today.");
        let older = mail("history", DESK, "Previous", "Earlier.");
        let mut f = Fixture::new(&[INBOX], &[&recent, &older]);
        f.expect([get(
            listing(INBOX),
            partial(&[recent.state()], skip(INBOX, "older")),
        )]);
        f.sync().unwrap();
        let elapse = |f: &Fixture| {
            f.mailbox(|m| {
                let mut s = m.get::<SyncState>("sync").unwrap().unwrap();
                s.last_inbox_check -= 180;
                s.inbox_checked_at = Some(s.last_inbox_check);
                m.set("sync", &s).unwrap()
            });
        };
        elapse(&f);
        if let Some(error) = failure {
            let last = f.status()["inboxCheckedAt"].as_i64().unwrap();
            f.expect([step(Method::GET, listing(INBOX), Err(error))]);
            assert!(f.sync().is_err());
            assert_eq!(f.status()["inboxCheckedAt"], last);
        } else {
            f.expect([get(
                listing(INBOX),
                partial(&[recent.state()], skip(INBOX, "newer")),
            )]);
            assert_eq!(f.sync().unwrap()["more"], true);
        }
        f.done();
        elapse(&f);
        f.restart();
        f.expect([
            get(
                skip(INBOX, "older"),
                complete(&[older.state()], delta(INBOX, "1")),
            ),
            get(older.path(), older.state()),
        ]);
        f.settle();
        f.done();
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    }
}

#[test]
fn a_short_continuation_cannot_spend_the_next_full_import_window() {
    let today = mail("today", DESK, "Today", "Current.");
    let old = mail("past", DESK, "Past", "Older.");
    let later = mail("later", DESK, "Later", "Arrived while asleep.");
    let mut f = Fixture::new(&[INBOX], &[&today, &old, &later]);
    f.expect([get(
        listing(INBOX),
        partial(&[today.state()], skip(INBOX, "older")),
    )]);
    f.sync().unwrap();
    let age = |f: &Fixture| {
        f.mailbox(|m| {
            let mut cursor = m.get::<SyncState>("sync").unwrap().unwrap();
            cursor.last_inbox_check -= 1800;
            m.set("sync", &cursor).unwrap();
        });
    };
    age(&f);
    // The recent check leaves too little time for a slower history page.
    f.expect([
        get(
            listing(INBOX),
            partial(&[today.state()], skip(INBOX, "head")),
        ),
        step(Method::GET, skip(INBOX, "older"), Err(Remote::WindowClosed)),
    ]);
    f.check(SyncMode::Background).unwrap();
    f.done();
    age(&f);
    f.restart();
    // A fresh window should start with the saved continuation. Once that
    // succeeds, check recent arrivals without waiting for another wake.
    f.expect([
        get(
            skip(INBOX, "older"),
            partial(&[old.state()], skip(INBOX, "oldest")),
        ),
        get(old.path(), old.state()),
        get(
            listing(INBOX),
            partial(&[later.state(), today.state()], skip(INBOX, "ignored")),
        ),
        step(
            Method::GET,
            skip(INBOX, "oldest"),
            Err(Remote::WindowClosed),
        ),
    ]);
    f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(f.places("past"), ["inbox"]);
    assert_eq!(f.places("later"), ["inbox"]);
}

#[test]
fn an_interrupted_folder_walk_leaves_the_next_refresh_for_new_mail() {
    let fresh = mail("fresh", DESK, "Fresh message", "Just now.");
    let mut f = Fixture::new(&[INBOX], &[&fresh]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.mailbox(|m| {
        let mut s = m.get::<SyncState>("sync").unwrap().unwrap();
        s.discovered -= 4000;
        m.set("sync", &s).unwrap();
    });
    f.expect([step(Method::GET, "mailFolders", Err(Remote::WindowClosed))]);
    assert!(f.sync().is_err());
    assert_eq!(f.status()["historyStalled"], false);
    f.done();
    // The next background run may be much later than the five-minute retry.
    f.mailbox(|m| {
        let mut s = m.get::<SyncState>("sync").unwrap().unwrap();
        assert!(s.retry_discovery > now());
        s.retry_discovery -= 1800;
        s.last_inbox_check -= 1800;
        m.set("sync", &s).unwrap();
    });
    f.restart();
    f.expect([news(INBOX, "1", &[fresh.state()], "2")]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("fresh"), ["inbox"]);
    assert_eq!(f.status()["historyStalled"], false);
    assert_eq!(
        f.server()
            .calls
            .iter()
            .filter(|c| c.path() == "mailFolders")
            .count(),
        2
    );
    f.expect([step(Method::GET, "mailFolders", Err(Remote::WindowClosed))]);
    assert!(f.sync().is_err());
    f.done();
}

#[test]
fn discovery_can_run_while_inbox_has_older_pages_in_an_eight_folder_rotation() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.discovered -= 7200;
        sync.last_inbox_check -= 7200;
        let inbox = &mut sync.streams[0];
        inbox.cursor = None;
        inbox.next = Some(skip(INBOX, "backfill"));
        for number in 1..8 {
            let folder = format!("project{number}");
            sync.streams.push(Stream {
                cursor: Some(delta(&folder, "1")),
                folder,
                ..Default::default()
            });
        }
        sync.turn = 1;
    });
    let start = f.server().calls.len();
    f.expect([
        get(listing(INBOX), partial(&[], skip(INBOX, "head"))),
        step(Method::GET, "mailFolders", Err(Remote::WindowClosed)),
    ]);
    f.check(SyncMode::Background).unwrap();
    f.done();
    let server = f.server();
    let checked = server.calls[start..]
        .iter()
        .take_while(|c| c.path() != "mailFolders")
        .filter(|c| c.query("$deltatoken").is_some())
        .count();
    assert!(checked >= 2);
    drop(server);
    f.tune(|sync| {
        assert_eq!(sync.streams[0].next, Some(skip(INBOX, "backfill")));
        assert!(sync.resume_import);
    });
}

#[test]
fn discovery_survives_a_timeout_fetching_the_next_message_page() {
    let mut f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|sync| sync.discovered -= 7200);
    f.server().folders.push(FOLDERS[1]);
    f.expect([step(
        Method::GET,
        delta(INBOX, "1"),
        Err(Remote::WindowClosed),
    )]);
    assert_eq!(f.sync(), Err(Error::Cancelled));
    f.done();
    f.restart();
    f.tune(|sync| {
        assert!(sync.streams.iter().any(|s| s.folder == "archive"));
        assert_eq!(sync.retry_discovery, 0);
        assert!(!sync.discovery_due(now()));
    });
    f.expect([holds(ARCHIVE, &[])]);
    f.settle();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "1")));
}

#[test]
fn a_spare_read_timeout_keeps_a_completed_folder_pass_settled() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|s| s.discovered -= 7200);
    f.expect([
        news(INBOX, "1", &[], "2"),
        step(Method::GET, delta(INBOX, "2"), Err(Remote::WindowClosed)),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert_eq!(wake["incomplete"], false);
    assert_eq!(wake["more"], false);
    assert_ne!(wake["partial"], true);
    assert_eq!(f.status()["incomplete"], false);
}

#[test]
fn a_quiet_wake_is_incomplete_if_the_window_closes_after_discovering_a_new_folder() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|sync| sync.discovered -= 7200);
    f.server().folders.push(FOLDERS[1]);

    // The quiet Inbox delta finishes the rotation. The spare page discovers
    // Archive, then the window closes on the next Inbox read.
    f.expect([
        news(INBOX, "1", &[], "2"),
        step(Method::GET, delta(INBOX, "2"), Err(Remote::WindowClosed)),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    f.tune(|sync| {
        let archive = sync.streams.iter().find(|s| s.folder == "archive").unwrap();
        assert!(archive.cursor.is_none());
    });
    assert_eq!(wake["incomplete"], true);
    assert_eq!(wake["more"], true);
    f.mailbox(|m| record_refresh(m, &Ok(wake))).unwrap();
    assert!(
        f.mailbox(|m| m.get::<i64>("lastFullRefresh"))
            .unwrap()
            .is_none()
    );
    assert_eq!(f.status()["incomplete"], true);
    assert_eq!(f.status()["historyPending"], true);

    f.expect([holds(ARCHIVE, &[])]);
    let healthy = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "1")));
    assert_eq!(healthy["incomplete"], false);
    f.mailbox(|m| record_refresh(m, &Ok(healthy))).unwrap();
    assert!(
        f.mailbox(|m| m.get::<i64>("lastFullRefresh"))
            .unwrap()
            .is_some()
    );
}

#[test]
fn an_active_folder_walk_does_not_report_its_reserved_retry_as_a_pause() {
    let f = Arc::new(Fixture::new(&[INBOX, ARCHIVE], &[]));
    let reader = Arc::downgrade(&f);
    f.expect([
        holds(INBOX, &[]),
        Step {
            verb: Method::GET,
            target: "mailFolders".into(),
            answer: Box::new(move |_| {
                let status = reader.upgrade().unwrap().status();
                assert_eq!(status["folderListPaused"], false);
                assert_eq!(status["historyStalled"], false);
                assert!(status["historyRetryAfter"].is_null());
                Err(Remote::WindowClosed)
            }),
        },
    ]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["incomplete"], true);
    f.done();
    assert_eq!(f.status()["folderListPaused"], true);
}

#[test]
fn an_unfinished_first_walk_stops_being_active_when_the_process_exits() {
    let f = Arc::new(Fixture::new(&[INBOX, ARCHIVE], &[]));
    let reader = Arc::downgrade(&f);
    let snapshot = Arc::new(Mutex::new(None));
    let saved = snapshot.clone();
    f.expect([
        holds(INBOX, &[]),
        Step {
            verb: Method::GET,
            target: "mailFolders".into(),
            answer: Box::new(move |_| {
                let owner = reader.upgrade().unwrap();
                *saved.lock().unwrap() = owner.mailbox(|m| m.get::<Value>("sync")).unwrap();
                Err(Remote::WindowClosed)
            }),
        },
    ]);
    f.check(SyncMode::Background).unwrap();
    f.done();
    // Restore exactly what reached disk before the transport returned.
    let mut f = Arc::into_inner(f).unwrap();
    let saved = snapshot.lock().unwrap().take().unwrap();
    f.mailbox(|m| m.set("sync", &saved)).unwrap();
    f.restart();
    let state = f.status();
    assert_eq!(state["folderListPaused"], true);
    assert_eq!(state["historyStalled"], true);
    assert!(
        state["historyRetryAfter"]
            .as_i64()
            .is_some_and(|at| at > now())
    );
    assert!(state["retryAfter"].is_null());
}

#[test]
fn a_first_folder_walk_that_runs_out_of_time_reports_the_pause_across_restarts() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([
        holds(INBOX, &[]),
        step(Method::GET, "mailFolders", Err(Remote::WindowClosed)),
    ]);
    let interrupted = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(interrupted["incomplete"], true);
    f.restart();
    let inbox = f.check(SyncMode::Background).unwrap();
    assert_eq!(inbox["incomplete"], true);
    assert_eq!(inbox["more"], false);
    let paused = f.status();
    assert_eq!(paused["historyPending"], false);
    assert_eq!(paused["historyStalled"], true);
    assert_eq!(paused["folderListPaused"], true);
    assert!(
        paused["historyRetryAfter"]
            .as_i64()
            .is_some_and(|at| at > now())
    );
    assert!(paused["retryAfter"].is_null());

    f.tune(|s| s.retry_discovery = now() - 1);
    f.expect([holds(ARCHIVE, &[])]);
    let resumed = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(resumed["incomplete"], false);
    assert_eq!(resumed["more"], false);
    assert_eq!(f.status()["historyStalled"], false);
    assert!(f.status()["historyRetryAfter"].is_null());
}

#[test]
fn an_overdue_folder_walk_stays_quiet_while_inbox_gets_its_turn() {
    let f = Fixture::new(&[INBOX, FILINGS], &[]);
    f.expect([holds(INBOX, &[]), holds(FILINGS, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.discovered -= 7200;
        sync.last_inbox_check -= 7200;
        sync.discovery_failures = 2;
        sync.retry_discovery = now() - 1;
    });
    f.server().broken = Some(("childFolders", 500, "ErrorInternalServerError"));
    let start = f.server().calls.len();
    assert_eq!(f.sync().unwrap()["more"], true);
    {
        let server = f.server();
        let calls = &server.calls[start..];
        assert!(calls.iter().any(|c| c.target() == delta(INBOX, "1")));
        assert!(!calls.iter().any(|c| c.path() == "mailFolders"));
    }
    let between = f.status();
    assert_eq!(between["historyStalled"], false);
    assert_eq!(between["historyPending"], false);
    assert_eq!(between["folderListPaused"], false);
    assert_eq!(between["incomplete"], true);
    f.sync().unwrap();
    let after = f.status();
    assert_eq!(after["folderListPaused"], true);
    assert!(after["historyRetryAfter"].as_i64().unwrap_or(0) > now());
    f.done();
}

#[test]
fn widely_spaced_foreground_pages_check_inbox_then_find_folders() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.discovered -= 7200;
        sync.last_inbox_check -= 7200;
    });
    let start = f.server().calls.len();
    assert_eq!(f.sync().unwrap()["more"], true);
    assert!(
        f.server().calls[start..]
            .iter()
            .any(|c| c.target() == delta(INBOX, "1"))
    );
    assert!(
        !f.server().calls[start..]
            .iter()
            .any(|c| c.path() == "mailFolders")
    );

    // Other accounts can hold up the next page beyond the Inbox interval.
    f.tune(|sync| sync.last_inbox_check -= 30);
    f.sync().unwrap();
    f.done();
    assert_eq!(
        f.server().calls[start..]
            .iter()
            .filter(|c| c.path() == "mailFolders")
            .count(),
        1
    );
}

#[test]
fn slow_foreground_checks_discover_folders_before_inbox_finishes_listing() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([get(listing(INBOX), partial(&[], skip(INBOX, "older")))]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let start = f.server().calls.len();
    f.expect([
        get(listing(INBOX), complete(&[], delta(INBOX, "front"))),
        get(skip(INBOX, "older"), partial(&[], skip(INBOX, "more"))),
    ]);
    for _ in 0..2 {
        sleep_between_checks(&mut f);
        assert_eq!(f.sync().unwrap()["more"], true);
    }
    f.done();
    assert_eq!(
        f.server().calls[start..]
            .iter()
            .filter(|c| c.path() == "mailFolders")
            .count(),
        1
    );
    f.tune(|s| {
        assert!(s.streams.iter().any(|feed| feed.folder == "archive"));
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "more")));
    });
}

#[test]
fn sparse_background_wakes_check_inbox_and_archive_before_retrying_discovery() {
    let f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.done();

    let inbox = delta(INBOX, "1");
    let archive = delta(ARCHIVE, "1");
    for wake in 1..=3 {
        // Each wake comes after both the discovery interval and the retry delay.
        f.tune(|sync| {
            let gap = 4000;
            sync.discovered -= gap;
            sync.retry_discovery = (sync.retry_discovery - gap).max(0);
            sync.last_inbox_check -= gap;
            for stream in &mut sync.streams {
                stream.pending_since = stream.pending_since.map(|at| at - gap);
                stream.checked_at = stream.checked_at.map(|at| at - gap);
            }
        });
        let start = f.server().calls.len();
        f.expect([step(Method::GET, "mailFolders", Err(Remote::WindowClosed))]);
        f.check(SyncMode::Background).unwrap();
        f.done();

        let server = f.server();
        let mut feeds = server.calls[start..]
            .iter()
            .take_while(|call| call.path() != "mailFolders")
            .filter(|call| call.query("$deltatoken").is_some())
            .map(Call::target);
        assert_eq!(feeds.next(), Some(inbox.as_str()), "wake {wake}");
        assert!(feeds.any(|url| url == archive), "wake {wake}");
    }
}

#[test]
fn unreadable_recent_body_does_not_hold_back_other_mail_during_import() {
    let bad = mail("damaged", DESK, "Broken item", "Bad download.");
    let new = mail("new", DESK, "This morning", "Fresh message.");
    let mut f = Fixture::new(&[INBOX], &[&bad, &new]);
    f.expect([get(listing(INBOX), partial(&[], skip(INBOX, "old0")))]);
    f.sync().unwrap();
    f.server().lookups = true;
    for attempt in 0..3 {
        f.mailbox(|m| {
            let mut s = m.get::<SyncState>("sync").unwrap().unwrap();
            s.last_inbox_check -= 1800;
            m.set("sync", &s).unwrap()
        });
        f.restart();
        f.expect([
            get(
                listing(INBOX),
                partial(&[new.state(), bad.state()], skip(INBOX, "side")),
            ),
            step(
                Method::GET,
                format!("{}/$value", bad.path()),
                error(500, "ErrorInternalServerError"),
            ),
        ]);
        let page = f.sync().unwrap();
        f.done();
        if attempt < 2 {
            assert_eq!(page["partial"], true);
            f.expect([get(
                skip(INBOX, &format!("old{attempt}")),
                partial(&[], skip(INBOX, &format!("old{}", attempt + 1))),
            )]);
            f.sync().unwrap();
            f.done();
        }
    }
    assert_eq!(f.places("morning"), ["inbox"]);
    assert_eq!(f.places("broken"), ["inbox"]);
    assert_eq!(
        f.mailbox(|m| m.get::<SyncState>("sync").unwrap().unwrap().streams[0]
            .next
            .clone()),
        Some(skip(INBOX, "old2"))
    );
}

#[test]
fn foreground_refresh_rechecks_an_overdue_inbox_without_skipping_a_folder() {
    let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
    f.settle();
    f.sync().unwrap();
    f.mailbox(|m| {
        let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
        assert_eq!(state.turn, 1);
        state.last_inbox_check -= 60;
        m.set("sync", &state).unwrap();
    });
    f.expect([news(INBOX, "1", &[], "2"), news(ARCHIVE, "1", &[], "2")]);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.done();
}

#[test]
fn a_slow_combined_refresh_reaches_new_folders_even_when_inbox_is_always_due() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
    assert_eq!(f.sync().unwrap()["more"], true);
    for _ in 0..10 {
        // Another mailbox can occupy the client between any two pages.
        sleep_between_checks(&mut f);
        if f.sync().unwrap()["more"] == false {
            f.done();
            assert_eq!(f.status()["incomplete"], false);
            assert_eq!(f.status()["historyPending"], false);
            return;
        }
    }
    panic!("the combined refresh never reached the end of the folder pass");
}

#[test]
fn a_routine_folder_rotation_does_not_look_like_backfill() {
    let f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    assert_eq!(f.sync().unwrap()["incomplete"], true);
    f.settle();
    let routine = f.sync().unwrap();
    assert_eq!(routine["more"], true);
    assert_eq!(routine["incomplete"], false);
    assert_eq!(f.status()["incomplete"], false);
    f.done();
}

fn add_quiet_folders(sync: &mut SyncState) {
    let quiet = (0..36).map(|n| {
        let folder = format!("project{n}");
        Stream {
            cursor: Some(delta(&folder, "1")),
            checked_at: Some(now()),
            folder,
            ..Default::default()
        }
    });
    sync.streams.splice(1..1, quiet);
}

/// Two saved listings behind 36 quiet feeds. Sent is replacing a lost cursor.
fn parallel_listings() -> Fixture {
    let f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([INBOX, ARCHIVE, SENT].map(|folder| holds(folder, &[])));
    f.settle();
    f.tune(|sync| {
        for (stream, folder) in sync.streams[1..].iter_mut().zip([ARCHIVE, SENT]) {
            stream.cursor = None;
            stream.next = Some(skip(folder, "a"));
            stream.change_started = (folder == SENT).then(now);
        }
        add_quiet_folders(sync);
    });
    f
}

#[test]
fn overlapping_rechecks_include_the_finished_folder_until_the_last_page() {
    let item = mail("paper", DESK, "Notebook", "A new cover.").moved(ARCHIVE);
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[&item]);
    f.expect([
        holds(INBOX, &[]),
        holds(ARCHIVE, &[&item]),
        holds(SENT, &[]),
    ]);
    f.settle();
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        for (stream, (folder, count)) in sync.streams[1..]
            .iter_mut()
            .zip([(ARCHIVE, 4000), (SENT, 200)])
        {
            stream.cursor = None;
            stream.change_started = Some(now());
            stream.next = Some(skip(folder, "last"));
            stream.rechecked = Some(count);
        }
    });
    assert_eq!(f.status()["historyChecked"], 4200);
    // The saved count is separate from which folder can run this turn.
    f.tune(|sync| sync.streams[1].failures = 2);
    assert_eq!(f.status()["historyChecked"], 4200);
    assert_eq!(f.status()["historyStalled"], true);
    f.tune(|sync| sync.streams[1].failures = 0);
    f.server().lookups = true;
    f.expect([get(
        skip(ARCHIVE, "last"),
        complete(&[item.state()], delta(ARCHIVE, "2")),
    )]);
    f.sync().unwrap();
    f.done();
    f.restart();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    assert_eq!(f.status()["historyChecked"], 4201);
    // Changes in a finished folder belong to its normal feed.
    f.tune(|sync| {
        sync.turn = 1;
        sync.listings.borrowed = 3;
    });
    f.expect([news(ARCHIVE, "2", &[item.state()], "3")]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "3")));
    assert_eq!(f.status()["historyChecked"], 4201);
    f.tune(|sync| sync.streams[2].retry_after = now() + 300);
    assert_eq!(f.status()["historyPending"], false);
    assert!(f.status()["historyChecked"].is_null());
    f.tune(|sync| sync.streams[2].retry_after = 0);
    assert_eq!(f.status()["historyChecked"], 4201);

    f.expect([get(skip(SENT, "last"), complete(&[], delta(SENT, "2")))]);
    f.settle();
    f.done();
    f.restart();
    assert_eq!(f.status()["historyPending"], false);
    assert!(f.status()["historyChecked"].is_null());
    f.tune(|sync| {
        assert!(sync.streams.iter().all(|s| s.rechecked.is_none()));
        let inbox = &mut sync.streams[0];
        inbox.cursor = None;
        inbox.change_started = Some(now());
        inbox.rechecked = Some(3);
    });
    assert_eq!(f.status()["historyChecked"], 3);
}

#[test]
fn an_empty_mailbox_retires_old_counts_when_the_last_initial_listing_expires() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    // Archive started over with some mail still present. The mailbox
    // emptied before its next page, without ever gaining a live anchor.
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        sync.streams[0].rechecked = Some(8);
        let archive = &mut sync.streams[1];
        archive.cursor = None;
        archive.next = Some(skip(ARCHIVE, "lost"));
        archive.rechecked = Some(1);
    });
    assert_eq!(f.status()["historyChecked"], 9);
    f.expect([step(
        Method::GET,
        skip(ARCHIVE, "lost"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.done();
    f.restart();
    assert!(f.status()["historyChecked"].is_null());
    f.tune(|sync| assert!(sync.streams.iter().all(|s| s.rechecked.is_none())));
}

#[test]
fn removing_the_last_rechecking_folder_retires_the_finished_counts() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        sync.streams[0].rechecked = Some(8);
        let archive = &mut sync.streams[1];
        archive.cursor = None;
        archive.change_started = Some(now());
        archive.rechecked = Some(1);
    });
    assert_eq!(f.status()["historyChecked"], 9);
    f.expect([step(
        Method::GET,
        listing(ARCHIVE),
        error(404, "ErrorFolderNotFound"),
    )]);
    f.sync().unwrap();
    f.done();
    f.restart();
    f.tune(|sync| {
        assert_eq!(sync.streams.len(), 1);
        assert!(sync.streams[0].rechecked.is_none());
    });
    assert!(f.status()["historyChecked"].is_null());
}

#[test]
fn a_quiet_foreground_check_only_hands_off_to_ready_mail_history() {
    let mut f = Fixture::new(&[INBOX], &[]);
    let older = skip(INBOX, "older");
    f.expect([get(listing(INBOX), partial(&[], older.clone()))]);
    let first = f.sync().unwrap();
    assert_eq!(first["changed"], 0);
    assert_eq!(first["historyReady"], true);
    f.tune(|s| {
        s.discovered = now();
        s.last_inbox_check -= 60;
    });
    f.restart();
    f.expect([get(listing(INBOX), complete(&[], delta(INBOX, "front")))]);
    let front = f.sync().unwrap();
    assert_eq!(front["changed"], 0);
    assert_eq!(front["more"], true);
    assert_eq!(front["historyReady"], true);
    f.expect([get(older, complete(&[], delta(INBOX, "1")))]);
    let finished = f.sync().unwrap();
    assert_eq!(finished["more"], false);
    assert!(finished.get("historyReady").is_none());
    assert_eq!(f.status()["historyPending"], false);
    f.done();
}

#[test]
fn a_paused_inbox_listing_still_receives_new_mail() {
    let mut f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    let retry = now() + 300;
    f.tune(|sync| {
        let stream = &mut sync.streams[0];
        stream.cursor = None;
        stream.retry_after = retry;
        stream.expirations = 2;
        stream.change_started = Some(now() - 90);
        sync.last_inbox_check = now();
    });
    f.restart();
    let letter = mail("receipt", DESK, "Receipt", "Arrived while waiting.");
    f.know(&letter);
    f.expect([get(
        listing(INBOX),
        complete(&[letter.state()], delta(INBOX, "front")),
    )]);
    let front = f.check(SyncMode::BackgroundInboxFirst).unwrap();
    assert_eq!(front["more"], false);
    assert!(front.get("resumeAt").is_none());
    assert!(front.get("historyReady").is_none());
    assert_eq!(f.places("receipt"), ["inbox"]);
    assert_eq!(f.status()["historyStalled"], true);
    assert!(f.cursor("inbox").is_none());
    f.tune(|s| {
        assert_eq!(s.streams[0].retry_after, retry);
        s.streams[0].retry_after = now() - 1;
    });
    f.expect([get(
        listing(INBOX),
        complete(&[letter.state()], delta(INBOX, "2")),
    )]);
    f.settle();
    assert_eq!(f.status()["historyStalled"], false);
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    f.done();
}

#[test]
fn a_paused_inbox_yields_slow_foreground_pages_to_archive() {
    for importing in [false, true] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
        f.settle();
        f.tune(|sync| {
            let inbox = &mut sync.streams[0];
            inbox.cursor = None;
            inbox.retry_after = now() + 3600;
            inbox.expirations = 8;
            inbox.change_started = Some(now() - 90);
            if importing {
                sync.streams[1].cursor = None;
                sync.streams[1].next = Some(skip(ARCHIVE, "a"));
            }
        });
        let page = if importing {
            skip(ARCHIVE, "a")
        } else {
            delta(ARCHIVE, "1")
        };
        f.expect([
            get(listing(INBOX), complete(&[], delta(INBOX, "front"))),
            get(page, complete(&[], delta(ARCHIVE, "2"))),
        ]);
        sleep_between_checks(&mut f);
        assert_eq!(f.sync().unwrap()["more"], true);
        sleep_between_checks(&mut f);
        let last = f.sync().unwrap();
        assert_eq!(last["more"], false);
        assert_eq!(last["incomplete"], true);
        f.done();
        assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    }
}

// The public commands must still refuse a request after reopening the
// mailbox. Advance the stored deadline only after testing that boundary.
fn resume_after_throttle(f: &mut Fixture) {
    let until = f.status()["retryAfter"].as_i64().unwrap();
    assert!(until > now());
    f.restart();
    assert_eq!(
        f.ask(json!({"op":"sync","token":""})),
        Err(Error::RateLimited)
    );
    assert_eq!(f.status()["retryAfter"], until);
    f.mailbox(|m| m.set("retryAfter", &(now() - 1))).unwrap();
}

#[test]
fn interrupted_initial_inbox_does_not_prevent_folder_discovery() {
    for limited in [true, false] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        if limited {
            f.expect([throttled(Method::GET, listing(INBOX))]);
            assert_eq!(f.sync(), Err(Error::RateLimited));
            resume_after_throttle(&mut f);
        } else {
            f.expect([step(Method::GET, listing(INBOX), Err(Remote::WindowClosed))]);
            assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
            f.restart();
        }
        f.done();
        assert!(f.status()["inboxCheckedAt"].is_null());
        f.expect([holds(ARCHIVE, &[]), holds(INBOX, &[])]);
        if limited {
            assert_eq!(f.sync().unwrap()["more"], true);
            assert!(f.status()["inboxCheckedAt"].is_null());
            assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "1")));
            f.settle();
        } else {
            f.check(SyncMode::Background).unwrap();
        }
        f.done();
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
        assert_eq!(f.status()["historyPending"], false);
    }
}

#[test]
fn interrupted_background_inbox_shares_the_next_wake_with_an_older_listing() {
    for error in [Remote::WindowClosed, Remote::Offline] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
        f.settle();
        f.tune(|s| {
            s.turn = 0;
            s.streams[1].cursor = None;
            s.streams[1].next = Some(skip(ARCHIVE, "older"));
        });
        let start = f.server().calls.len();
        f.expect([step(Method::GET, delta(INBOX, "1"), Err(error))]);
        let result = f.check(SyncMode::Background);
        if error == Remote::WindowClosed {
            assert_eq!(result.unwrap()["more"], true);
        } else {
            assert_eq!(result, Err(Error::Offline));
        }
        f.done();
        sleep_between_checks(&mut f);
        f.expect([
            get(skip(ARCHIVE, "older"), complete(&[], delta(ARCHIVE, "2"))),
            news(INBOX, "1", &[], "2"),
        ]);
        f.check(SyncMode::Background).unwrap();
        f.done();
        assert_eq!(
            &f.feeds(start)[..3],
            [delta(INBOX, "1"), skip(ARCHIVE, "older"), delta(INBOX, "1")]
        );
        assert_eq!(f.status()["historyPending"], false);
    }
}

#[test]
fn a_recovery_page_returns_to_inbox_before_continuing_a_long_folder_pass() {
    for cutoff in [Remote::WindowClosed, Remote::Offline] {
        let mut f = parallel_listings();
        if cutoff == Remote::WindowClosed {
            f.tune(|s| s.turn = 1);
        }
        f.expect([step(Method::GET, delta(INBOX, "1"), Err(cutoff))]);
        let result = f.check(SyncMode::Background);
        if cutoff == Remote::Offline {
            assert_eq!(result, Err(Error::Offline));
        } else {
            assert_eq!(result.unwrap()["more"], true);
        }
        f.done();
        sleep_between_checks(&mut f);
        let letter = mail("arrival", DESK, "New arrival", "Ready for pickup.");
        f.know(&letter);
        let start = f.server().calls.len();
        f.expect([
            get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
            news(INBOX, "1", &[letter.state()], "2"),
            get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
        ]);
        f.check(SyncMode::Background).unwrap();
        f.done();
        assert_eq!(
            &f.feeds(start)[..2],
            [skip(ARCHIVE, "a"), delta(INBOX, "1")]
        );
        assert_eq!(f.places("arrival"), ["inbox"]);
    }
}

#[test]
fn a_second_interruption_returns_the_wake_to_inbox() {
    for archive in [listing(ARCHIVE), skip(ARCHIVE, "saved")] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
        f.settle();
        f.tune(|sync| {
            sync.turn = 0;
            sync.streams[1].cursor = None;
            sync.streams[1].next = (archive != listing(ARCHIVE)).then(|| archive.clone());
        });
        let start = f.server().calls.len();
        for target in [delta(INBOX, "1"), archive.clone()] {
            f.expect([step(Method::GET, target, Err(Remote::WindowClosed))]);
            assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
            f.done();
            sleep_between_checks(&mut f);
        }
        f.expect([
            news(INBOX, "1", &[], "2"),
            get(&archive, complete(&[], delta(ARCHIVE, "2"))),
        ]);
        f.check(SyncMode::Background).unwrap();
        f.done();
        let visits = f.server().calls[start..]
            .iter()
            .filter(|call| call.target() == delta(INBOX, "1") || call.target() == archive)
            .map(|call| call.target().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            visits,
            [
                delta(INBOX, "1"),
                archive.clone(),
                delta(INBOX, "1"),
                archive
            ]
        );
        assert_eq!(f.status()["historyPending"], false);
    }
}

#[test]
fn an_interrupted_folder_walk_gives_the_next_sparse_wake_back_to_inbox() {
    for new in [true, false] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        let inbox = if new {
            listing(INBOX)
        } else {
            f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
            f.settle();
            f.tune(|s| s.discovered -= 4000);
            delta(INBOX, "1")
        };
        for target in [inbox.clone(), "mailFolders".to_owned(), inbox.clone()] {
            let start = f.server().calls.len();
            f.expect([step(Method::GET, &target, Err(Remote::WindowClosed))]);
            assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
            f.done();
            let first = f.server().calls[start..]
                .iter()
                .find(|c| c.target() == inbox || c.path() == "mailFolders")
                .map(|c| c.target().to_owned());
            assert_eq!(first.as_ref(), Some(&target));
            sleep_between_checks(&mut f);
            f.tune(|s| s.retry_discovery = (s.retry_discovery - 4000).max(0));
        }
    }
}

#[test]
fn interrupted_listings_alternate_with_inbox_across_short_wakes() {
    let mut f = parallel_listings();
    let checked = f.status()["inboxCheckedAt"].clone();
    assert!(!checked.is_null());
    for target in [
        delta(INBOX, "1"),
        skip(ARCHIVE, "a"),
        delta(INBOX, "1"),
        skip(SENT, "a"),
        delta(INBOX, "1"),
    ] {
        f.expect([step(Method::GET, target, Err(Remote::WindowClosed))]);
        assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
        f.done();
        sleep_between_checks(&mut f);
        assert_eq!(f.status()["inboxCheckedAt"], checked);
    }
}

#[test]
fn an_interrupted_first_archive_page_leaves_the_next_wake_to_inbox_then_sent() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([INBOX, ARCHIVE, SENT].map(|folder| holds(folder, &[])));
    f.settle();
    f.tune(|s| {
        s.turn = 1;
        // The next live slot must repay Archive before borrowing for Sent.
        s.listings.borrowed = 3;
        s.streams[1].cursor = None;
        s.streams[1].checked_at = None;
        s.streams[2].cursor = None;
        s.streams[2].next = Some(skip(SENT, "a"));
    });

    f.expect([
        news(INBOX, "1", &[], "2"),
        step(Method::GET, listing(ARCHIVE), Err(Remote::WindowClosed)),
    ]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
    f.done();
    sleep_between_checks(&mut f);

    let start = f.server().calls.len();
    f.expect([
        get(skip(SENT, "a"), partial(&[], skip(SENT, "b"))),
        step(Method::GET, listing(ARCHIVE), Err(Remote::WindowClosed)),
    ]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
    f.done();
    assert_eq!(f.feeds(start), [delta(INBOX, "2"), skip(SENT, "a")]);
    f.tune(|s| assert_eq!(s.streams[2].next, Some(skip(SENT, "b"))));
}

#[test]
fn repeated_archive_continuation_timeouts_leave_a_turn_for_unstarted_sent() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([INBOX, ARCHIVE, SENT].map(|folder| holds(folder, &[])));
    f.settle();
    f.tune(|s| {
        s.turn = 1;
        s.streams[1].cursor = None;
        s.streams[1].next = Some(skip(ARCHIVE, "saved"));
        s.streams[2].cursor = None;
        s.streams[2].checked_at = None;
    });

    let cutoff = || {
        step(
            Method::GET,
            skip(ARCHIVE, "saved"),
            Err(Remote::WindowClosed),
        )
    };
    f.expect([news(INBOX, "1", &[], "2"), cutoff()]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
    f.done();
    sleep_between_checks(&mut f);

    f.expect([holds(SENT, &[]), cutoff()]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
    f.done();
    assert_eq!(f.cursor("sent"), Some(delta(SENT, "1")));
    f.tune(|s| {
        assert!(s.streams[1].cursor.is_none());
        assert_eq!(s.streams[1].next, Some(skip(ARCHIVE, "saved")));
    });
}

#[test]
fn refresh_checks_new_mail_with_an_interrupted_inbox_or_archive() {
    for folder in [INBOX, ARCHIVE] {
        let mut f = parallel_listings();
        let target = if folder == INBOX {
            delta(INBOX, "1")
        } else {
            f.tune(|s| {
                s.turn = s.streams.len() - 2;
                s.listings.resume_after_inbox = true;
            });
            skip(ARCHIVE, "a")
        };
        f.expect([step(Method::GET, target, Err(Remote::WindowClosed))]);
        assert_eq!(f.sync(), Err(Error::Cancelled));
        f.done();
        sleep_between_checks(&mut f);

        let fresh = mail("fresh", DESK, "Delivery notice", "Your delivery is ready.");
        f.know(&fresh);
        f.expect([news(INBOX, "1", &[fresh.state()], "2")]);
        let mut client =
            Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT)
                .unwrap();
        f.engine()
            .foreground_page(
                &f.account,
                &mut client,
                None,
                &Arc::default(),
                SyncMode::InboxFirst,
            )
            .unwrap();
        f.done();
        assert_eq!(f.places("Delivery"), ["inbox"]);
        f.tune(|s| {
            for folder in [ARCHIVE, SENT] {
                assert!(
                    s.streams
                        .iter()
                        .any(|stream| stream.next == Some(skip(folder, "a")))
                );
            }
        });
    }
}

#[test]
fn a_short_reply_check_cannot_cancel_the_next_import_attempt() {
    let mut f = parallel_listings();
    for mode in [SyncMode::Background, SyncMode::ReceiveOnly] {
        f.expect([step(
            Method::GET,
            delta(INBOX, "1"),
            Err(Remote::WindowClosed),
        )]);
        assert_eq!(f.check(mode).unwrap()["more"], true);
        f.done();
        sleep_between_checks(&mut f);
    }
    let start = f.server().calls.len();
    f.expect([
        get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
        get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
    ]);
    f.check(SyncMode::Background).unwrap();
    assert_eq!(f.feeds(start).first(), Some(&skip(ARCHIVE, "a")));
    f.done();
    assert!(f.writes().is_empty());
}

#[test]
fn an_explicit_inbox_check_still_leads_when_an_older_listing_is_owed() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|s| {
        s.turn = 0;
        s.streams[1].cursor = None;
        s.streams[1].next = Some(skip(ARCHIVE, "pending"));
    });
    f.expect([throttled(Method::GET, delta(INBOX, "1"))]);
    assert_eq!(f.sync(), Err(Error::RateLimited));
    resume_after_throttle(&mut f);
    f.expect([
        news(INBOX, "1", &[], "2"),
        get(skip(ARCHIVE, "pending"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    let start = f.server().calls.len();
    f.check(SyncMode::BackgroundInboxFirst).unwrap();
    f.done();
    assert_eq!(
        &f.feeds(start)[..2],
        [delta(INBOX, "1"), skip(ARCHIVE, "pending")]
    );
    assert_eq!(f.status()["historyPending"], false);
}

#[test]
fn a_quiet_archive_does_not_delay_the_next_inbox_check_after_a_throttle() {
    for overdue in [false, true] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
        f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
        f.settle();
        f.tune(|s| {
            s.turn = 0;
            if overdue {
                s.discovered -= 7200;
                s.last_inbox_check = s.discovered;
            }
        });
        f.expect([throttled(Method::GET, delta(INBOX, "1"))]);
        assert_eq!(f.sync(), Err(Error::RateLimited));
        resume_after_throttle(&mut f);
        sleep_between_checks(&mut f);
        let start = f.server().calls.len();
        f.expect([news(INBOX, "1", &[], "2")]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.feeds(start), [delta(INBOX, "1")]);
        assert_eq!(
            f.server().calls[start..]
                .iter()
                .any(|c| c.path() == "mailFolders"),
            overdue
        );
    }
}

#[test]
fn interrupted_archive_shares_the_rotation_with_an_unstarted_sent_folder() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(SENT, &[])]);
    f.settle();
    f.tune(|s| {
        s.turn = 1;
        s.listings.resume_after_inbox = true;
        for stream in &mut s.streams[1..] {
            stream.cursor = None;
            stream.checked_at = None;
        }
    });
    f.expect([throttled(Method::GET, listing(ARCHIVE))]);
    assert_eq!(f.sync(), Err(Error::RateLimited));
    resume_after_throttle(&mut f);
    sleep_between_checks(&mut f);
    f.expect([holds(SENT, &[]), holds(ARCHIVE, &[])]);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.cursor("sent"), Some(delta(SENT, "1")));
    assert!(f.cursor("archive").is_none());
    f.settle();
    f.done();
    assert_eq!(f.status()["historyPending"], false);
}

#[test]
fn a_throttled_first_turn_inbox_yields_the_next_foreground_page() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([INBOX, ARCHIVE, SENT].map(|folder| holds(folder, &[])));
    f.settle();
    f.tune(|s| {
        s.turn = 0;
        for (stream, folder) in s.streams[1..].iter_mut().zip([ARCHIVE, SENT]) {
            stream.cursor = None;
            stream.next = Some(skip(folder, "older"));
        }
    });
    for folder in [ARCHIVE, SENT] {
        sleep_between_checks(&mut f);
        f.expect([throttled(Method::GET, delta(INBOX, "1"))]);
        assert_eq!(f.sync(), Err(Error::RateLimited));
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
        resume_after_throttle(&mut f);
        sleep_between_checks(&mut f);
        let start = f.server().calls.len();
        f.expect([get(
            skip(folder, "older"),
            complete(&[], delta(folder, "2")),
        )]);
        f.sync().unwrap();
        assert_eq!(f.feeds(start), [skip(folder, "older")]);
        f.done();
    }
    sleep_between_checks(&mut f);
    let start = f.server().calls.len();
    f.sync().unwrap();
    assert_eq!(f.feeds(start), [delta(INBOX, "1")]);
    f.settle();
    assert_eq!(f.status()["historyPending"], false);
}

#[test]
fn an_interrupted_first_turn_inbox_listing_yields_without_losing_its_link() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|s| {
        s.turn = 0;
        s.resume_import = true;
        s.streams[0].cursor = None;
        s.streams[0].next = Some(skip(INBOX, "older"));
        s.streams[1].cursor = None;
        s.streams[1].next = Some(skip(ARCHIVE, "older"));
    });
    sleep_between_checks(&mut f);
    f.expect([step(
        Method::GET,
        skip(INBOX, "older"),
        Err(Remote::WindowClosed),
    )]);
    assert_eq!(f.sync(), Err(Error::Cancelled));
    f.done();
    sleep_between_checks(&mut f);
    let start = f.server().calls.len();
    f.expect([get(
        skip(ARCHIVE, "older"),
        complete(&[], delta(ARCHIVE, "2")),
    )]);
    f.sync().unwrap();
    assert_eq!(f.feeds(start), [skip(ARCHIVE, "older")]);
    f.done();
    f.tune(|s| assert_eq!(s.streams[0].next, Some(skip(INBOX, "older"))));
}

#[test]
fn a_throttled_archive_does_not_keep_the_next_inbox_turn() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|s| {
        s.turn = 1;
        s.listings.resume_after_inbox = true;
    });
    sleep_between_checks(&mut f);
    f.expect([throttled(Method::GET, delta(ARCHIVE, "1"))]);
    assert_eq!(f.sync(), Err(Error::RateLimited));
    f.done();
    f.mailbox(|m| m.clear("retryAfter")).unwrap();
    sleep_between_checks(&mut f);
    let start = f.server().calls.len();
    f.sync().unwrap();
    assert_eq!(f.feeds(start), [delta(INBOX, "1")]);
}

#[test]
fn a_paused_inbox_keeps_receiving_during_archive_and_reply_checks() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|sync| {
        let inbox = &mut sync.streams[0];
        inbox.cursor = None;
        inbox.retry_after = now() + 3600;
        inbox.expirations = 8;
        inbox.change_started = Some(now() - 90);
    });
    for (i, mode) in [
        SyncMode::Background,
        SyncMode::Background,
        SyncMode::ReceiveOnly,
    ]
    .into_iter()
    .enumerate()
    {
        sleep_between_checks(&mut f);
        let subject = format!("Delivery{i}");
        let letter = mail(
            &format!("note{i}"),
            DESK,
            &subject,
            "New mail during a pause",
        );
        f.know(&letter);
        f.expect([get(
            listing(INBOX),
            complete(&[letter.state()], delta(INBOX, "front")),
        )]);
        let result = f.check(mode).unwrap();
        f.done();
        assert_eq!(result["incomplete"], true);
        assert_eq!(f.places(&subject), ["inbox"]);
        assert_eq!(f.status()["historyStalled"], true);
        assert!(f.cursor("inbox").is_none());
    }
}

#[test]
fn inbox_listing_gets_five_pages_after_an_explicit_front_check() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([get(listing(INBOX), partial(&[], skip(INBOX, "0")))]);
    f.sync().unwrap();
    f.tune(|sync| {
        add_quiet_folders(sync);
        sync.discovered = now();
        sync.turn = 1;
    });
    let start = f.server().calls.len();
    f.expect([get(listing(INBOX), complete(&[], delta(INBOX, "front")))]);
    f.expect((0..5).map(|n| {
        get(
            skip(INBOX, &n.to_string()),
            partial(&[], skip(INBOX, &(n + 1).to_string())),
        )
    }));
    assert_eq!(
        f.check(SyncMode::BackgroundInboxFirst).unwrap()["more"],
        true
    );
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            skip(INBOX, "0"),
            delta("project0", "1"),
            skip(INBOX, "1"),
            skip(INBOX, "2"),
            delta("project1", "1"),
            skip(INBOX, "3"),
            skip(INBOX, "4"),
        ]
    );
}

#[test]
fn inbox_and_archive_history_drain_across_restart_and_recurring_inbox_checks() {
    const PAGES: usize = 10;
    let busy = [("inbox", INBOX), ("archive", ARCHIVE)];
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT, TRASH, FILINGS, DRAFTS], &[]);
    f.server().lookups = true;
    for folder in [SENT, TRASH, FILINGS, DRAFTS] {
        f.server()
            .pages
            .insert(listing(folder), complete(&[], delta(folder, "1")));
    }
    let mut arrival = mail("newfiling", DESK, "New filing", "Received during import.");
    arrival.at = "2025-12-02T08:00:00Z";
    let mut front = vec![arrival.state()];
    let link = |folder: &str, n: usize| skip(folder, &n.to_string());
    for (name, folder) in busy {
        let mut target = listing(folder);
        for n in 0..PAGES {
            let id = format!("{name}{n}");
            let mut item = mail(&id, DESK, &id, "Earlier filing.");
            item.folder = folder;
            item.at = if n == 0 {
                "2025-12-01T08:00:00Z"
            } else {
                "2025-11-01T08:00:00Z"
            };
            if folder == INBOX && n < 2 {
                front.push(item.state());
            }
            f.know(&item);
            let next = link(folder, n + 1);
            let page = if n + 1 == PAGES {
                complete(&[item.state()], delta(folder, "end"))
            } else {
                partial(&[item.state()], next.clone())
            };
            f.server().pages.insert(target, page);
            target = next;
        }
    }

    // Wait for both listings to have saved pages, regardless of the folder rotation.
    let saved = |f: &Fixture| {
        let state = f.mailbox(|m| m.get::<SyncState>("sync")).unwrap().unwrap();
        state
            .streams
            .into_iter()
            .filter_map(|s| s.next)
            .collect::<Vec<_>>()
    };
    for _ in 0..PAGES {
        assert_eq!(f.sync().unwrap()["more"], true);
        if saved(&f).len() == busy.len() {
            break;
        }
    }
    let before = saved(&f);
    assert_eq!(before.len(), busy.len());
    f.restart();
    assert_eq!(saved(&f), before);
    f.know(&arrival);
    f.server()
        .pages
        .insert(listing(INBOX), partial(&front, skip(INBOX, "front")));

    // Other accounts take long enough to make Inbox due between groups of pulls.
    f.tune(|s| s.last_inbox_check -= 60);
    for _ in 0..3 {
        assert_eq!(f.sync().unwrap()["more"], true);
    }
    assert_eq!(f.status()["historyPending"], true);
    let inbox = f
        .engine()
        .execute(Request::List {
            account_id: None,
            view: Some(View::Inbox),
            query: None,
            limit: None,
            offset: None,
        })
        .unwrap();
    let rows = inbox["rows"].as_array().unwrap();
    let new = rows
        .iter()
        .find(|row| row["threadId"] == arrival.thread)
        .unwrap();
    assert!(new["inboxArrival"].is_number());

    let mut quiet_handoffs = 0;
    let drained = (0..6 * PAGES).any(|pull| {
        if pull < 2 * PAGES && pull % 3 == 0 {
            f.tune(|s| s.last_inbox_check -= 60);
        }
        let page = f.sync().unwrap();
        if page["historyReady"] == true {
            assert_eq!(page["changed"], 0);
            assert_eq!(page["more"], true);
            assert_eq!(page["incomplete"], true);
            quiet_handoffs += 1;
        }
        page["more"] == false
    });
    let feeds = f.feeds(0);
    for (name, folder) in busy {
        let prefix = skip(folder, "");
        let links = feeds.iter().filter(|url| url.starts_with(&prefix));
        let expected: Vec<_> = (1..PAGES).map(|n| link(folder, n)).collect();
        assert_eq!(links.cloned().collect::<Vec<_>>(), expected, "{name}");
        assert_eq!(f.cursor(name), Some(delta(folder, "end")));
    }
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), (2 * PAGES + 1) as i64);
    assert_eq!(f.status()["historyPending"], false);
    let inbox_start = listing(INBOX);
    // One initial listing and at least two checks for new mail during the import.
    assert!(
        f.server()
            .calls
            .iter()
            .filter(|call| call.path() == inbox_start)
            .count()
            >= 3
    );
    assert!(quiet_handoffs > 0);
    assert!(drained, "the scheduler never came to rest");
}

#[test]
fn parallel_listings_share_slow_foreground_pages_across_restarts() {
    let mut f = parallel_listings();
    let start = f.server().calls.len();
    f.expect([ARCHIVE, SENT].map(|folder| get(skip(folder, "a"), partial(&[], skip(folder, "b")))));
    let mut client =
        Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT).unwrap();
    f.engine()
        .foreground_page(
            &f.account,
            &mut client,
            None,
            &Arc::default(),
            SyncMode::InboxFirst,
        )
        .unwrap();
    // Work on other accounts makes Inbox due before every ordinary page.
    for page in 0..5 {
        if page % 2 == 0 {
            f.restart();
        }
        f.tune(|sync| sync.last_inbox_check -= 60);
        assert_eq!(f.sync().unwrap()["more"], true);
    }
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            delta(INBOX, "1"),
            skip(ARCHIVE, "a"),
            delta(INBOX, "1"),
            skip(SENT, "a"),
            delta(INBOX, "1"),
            delta("project0", "1"),
        ]
    );
}

#[test]
fn parallel_listings_use_spare_live_pages_and_finish_within_the_wake_budget() {
    for mode in [
        SyncMode::Background,
        SyncMode::BackgroundInboxFirst,
        SyncMode::ReceiveOnly,
    ] {
        let f = parallel_listings();
        f.tune(|sync| {
            let live = &mut sync.streams[21];
            live.next = Some(skip("project20", "news"));
            live.change_started = Some(now());
        });
        let start = f.server().calls.len();
        f.expect([
            get(
                skip("project20", "news"),
                complete(&[], delta("project20", "2")),
            ),
            get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
            get(skip(SENT, "a"), partial(&[], skip(SENT, "b"))),
            get(skip(ARCHIVE, "b"), complete(&[], delta(ARCHIVE, "2"))),
            get(skip(SENT, "b"), complete(&[], delta(SENT, "2"))),
        ]);
        let result = f.check(mode).unwrap();
        f.done();
        assert_eq!(
            f.feeds(start),
            [
                delta(INBOX, "1"),
                skip("project20", "news"),
                delta("project0", "1"),
                skip(ARCHIVE, "a"),
                skip(SENT, "a"),
                delta("project1", "1"),
                skip(ARCHIVE, "b"),
                skip(SENT, "b"),
            ]
        );
        // The listings finished. Only the ordinary folder pass remains.
        assert_eq!(result["incomplete"], false);
        assert_eq!(result["more"], true);
        let next = f.server().calls.len();
        f.sync().unwrap();
        assert_eq!(f.feeds(next), [delta("project2", "1")]);
        assert!(f.writes().is_empty());
    }
}

#[test]
fn an_expired_retry_cannot_erase_a_missed_page_from_this_wake() {
    let f = parallel_listings();
    f.expect([
        step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::Server)),
        get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
        step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::Expired)),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(wake["incomplete"], true);
    assert_eq!(wake["partial"], true);
}

#[test]
fn a_listing_that_recovers_during_the_wake_leaves_no_missed_read() {
    let f = parallel_listings();
    f.expect([
        step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::Server)),
        get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
        get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    assert_eq!(wake["incomplete"], false);
    assert_ne!(wake["partial"], true);
}

#[test]
fn a_recovered_listing_does_not_inherit_a_failure_from_another_wake() {
    let f = parallel_listings();
    // An older failed folder sits beyond this eight-page wake.
    f.tune(|s| s.streams[32].failures = 1);
    f.expect([
        step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::Server)),
        get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
        get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    let wake = f.check(SyncMode::Background).unwrap();
    f.done();
    f.tune(|s| assert_eq!(s.streams[32].failures, 1));
    assert_eq!(wake["incomplete"], true);
    assert_ne!(wake["partial"], true);
}

#[test]
fn one_transient_listing_failure_gets_a_retry_before_the_rest_of_the_rotation() {
    for (error, recovered) in [
        (Remote::Offline, true),
        (Remote::Server, true),
        (Remote::Server, false),
    ] {
        let mut f = parallel_listings();
        f.tune(|sync| sync.turn = 1);
        let start = f.server().calls.len();
        let retry = if recovered {
            get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2")))
        } else {
            step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::Server))
        };
        f.expect([
            step(Method::GET, skip(ARCHIVE, "a"), Err(error)),
            get(skip(SENT, "a"), complete(&[], delta(SENT, "2"))),
            retry,
        ]);
        let first = f.sync();
        if matches!(error, Remote::Offline) {
            assert!(matches!(first, Err(Error::Offline)));
        } else {
            assert_eq!(first.unwrap()["partial"], true);
        }
        f.restart();
        f.sync().unwrap();
        f.sync().unwrap();
        assert_eq!(f.sync().unwrap()["incomplete"], !recovered);
        assert_eq!(f.status()["historyStalled"], !recovered);
        f.sync().unwrap();
        f.done();
        assert_eq!(
            f.feeds(start),
            [
                skip(ARCHIVE, "a"),
                skip(SENT, "a"),
                delta("project0", "1"),
                skip(ARCHIVE, "a"),
                delta("project1", "1"),
            ]
        );
    }
}

#[test]
fn parallel_listings_leave_a_failed_page_for_its_regular_turn() {
    let mut f = parallel_listings();
    f.tune(|sync| sync.turn = 1);
    let start = f.server().calls.len();
    f.expect([
        step(
            Method::GET,
            skip(ARCHIVE, "a"),
            error(403, "ErrorAccessDenied"),
        ),
        get(skip(SENT, "a"), partial(&[], skip(SENT, "b"))),
        get(skip(SENT, "b"), complete(&[], delta(SENT, "2"))),
    ]);
    assert_eq!(f.sync().unwrap()["partial"], true);
    f.restart();
    for _ in 0..3 {
        assert_eq!(f.sync().unwrap()["incomplete"], true);
    }
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            skip(ARCHIVE, "a"),
            skip(SENT, "a"),
            delta("project0", "1"),
            skip(SENT, "b"),
        ]
    );
    f.tune(|sync| sync.turn = sync.streams.len() - 2);
    f.expect([get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2")))]);
    assert_eq!(f.sync().unwrap()["incomplete"], false);
    assert_eq!(f.sync().unwrap()["more"], false);
    f.done();
}

#[test]
fn foreground_delta_advances_after_a_front_check_without_an_active_listing() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.tune(|sync| {
        add_quiet_folders(sync);
        sync.turn = 1;
        sync.last_inbox_check -= 60;
        sync.streams[0].next = Some(skip(INBOX, "a"));
        sync.streams[0].change_started = Some(now());
    });
    let start = f.server().calls.len();
    f.expect([
        get(listing(INBOX), complete(&[], delta(INBOX, "peek"))),
        get(skip(INBOX, "a"), partial(&[], skip(INBOX, "b"))),
        get(skip(INBOX, "b"), partial(&[], skip(INBOX, "c"))),
    ]);
    for _ in 0..4 {
        f.sync().unwrap();
    }
    f.done();
    assert_eq!(
        f.feeds(start),
        [skip(INBOX, "a"), skip(INBOX, "b"), delta("project0", "1")]
    );
}

fn busy_delta(sync: &mut SyncState) {
    let live = &mut sync.streams[21];
    live.next = Some(skip("project20", "a"));
    live.change_started = Some(now());
}

#[test]
fn parallel_listings_and_a_long_delta_share_a_full_wake() {
    let f = parallel_listings();
    f.tune(busy_delta);
    let start = f.server().calls.len();
    f.expect([
        get(skip("project20", "a"), partial(&[], skip("project20", "b"))),
        get(skip("project20", "b"), partial(&[], skip("project20", "c"))),
        get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
        get(skip("project20", "c"), partial(&[], skip("project20", "d"))),
        get(skip(SENT, "a"), partial(&[], skip(SENT, "b"))),
    ]);
    assert_eq!(f.check(SyncMode::Background).unwrap()["more"], true);
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            delta(INBOX, "1"),
            skip("project20", "a"),
            delta("project0", "1"),
            skip("project20", "b"),
            skip(ARCHIVE, "a"),
            delta("project1", "1"),
            skip("project20", "c"),
            skip(SENT, "a"),
        ]
    );
}

#[test]
fn a_regular_timeout_after_borrowed_pages_cannot_occupy_every_short_wake() {
    let mut f = parallel_listings();
    f.tune(|sync| {
        busy_delta(sync);
        sync.turn = 1;
        sync.listings.borrowed = 3;
    });
    let start = f.server().calls.len();
    f.expect([
        step(
            Method::GET,
            delta("project0", "1"),
            Err(Remote::WindowClosed),
        ),
        get(skip("project20", "a"), partial(&[], skip("project20", "b"))),
        get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    for wake in 0..3 {
        let client =
            Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT)
                .unwrap();
        let read = |poll| {
            f.engine()
                .pull_page(&f.account, &client, None, &Arc::default(), poll)
        };
        read(Poll::Wake).unwrap();
        let next = read(Poll::Continue(Slot::of(1)));
        if wake == 0 {
            assert_eq!(next, Err(Error::Cancelled));
        } else {
            next.unwrap();
        }
        f.restart();
    }
    f.done();
    assert_eq!(
        f.feeds(start)
            .into_iter()
            .skip(1)
            .step_by(2)
            .collect::<Vec<_>>(),
        [
            delta("project0", "1"),
            skip("project20", "a"),
            skip(ARCHIVE, "a")
        ]
    );
    f.tune(|sync| {
        assert_eq!(
            sync.turn, 1,
            "the interrupted folder is still owed its page"
        )
    });
}

#[test]
fn two_page_wakes_resume_after_a_borrowed_listing_times_out() {
    let mut f = parallel_listings();
    f.tune(busy_delta);
    let start = f.server().calls.len();
    f.expect([
        get(skip("project20", "a"), partial(&[], skip("project20", "b"))),
        step(Method::GET, skip(ARCHIVE, "a"), Err(Remote::WindowClosed)),
        get(skip("project20", "b"), partial(&[], skip("project20", "c"))),
        get(skip("project20", "c"), partial(&[], skip("project20", "d"))),
        get(skip(SENT, "a"), partial(&[], skip(SENT, "b"))),
    ]);
    for wake in 0..6 {
        let client =
            Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT)
                .unwrap();
        let read = |poll| {
            f.engine()
                .pull_page(&f.account, &client, None, &Arc::default(), poll)
        };
        read(Poll::Wake).unwrap();
        let second = read(Poll::Continue(Slot::of(1)));
        if wake == 1 {
            assert_eq!(second, Err(Error::Cancelled));
        } else {
            second.unwrap();
        }
        f.restart();
    }
    f.done();
    let feeds = f.feeds(start);
    assert_eq!(feeds.len(), 12);
    assert!(feeds.iter().step_by(2).all(|url| *url == delta(INBOX, "1")));
    assert_eq!(
        feeds.into_iter().skip(1).step_by(2).collect::<Vec<_>>(),
        [
            skip("project20", "a"),
            skip(ARCHIVE, "a"),
            skip("project20", "b"),
            delta("project0", "1"),
            skip("project20", "c"),
            skip(SENT, "a"),
        ]
    );
    f.tune(|sync| {
        let archive = &sync.streams[sync.streams.len() - 2];
        assert_eq!(archive.next, Some(skip(ARCHIVE, "a")));
        assert_eq!(archive.failures, 0);
    });
}

#[test]
fn an_expired_outlook_change_page_replays_the_folder_checkpoint_once() {
    let existing = mail("kept", DESK, "Saved note", "Already in the Inbox.");
    let arrived = mail("late", DESK, "New note", "Arrived during the restart.");
    let mut f = Fixture::new(&[INBOX], &[&existing, &arrived]);
    f.expect([holds(INBOX, &[&existing])]);
    f.settle();
    let stale = skip(INBOX, "first");
    f.expect([
        get(delta(INBOX, "1"), partial(&[], stale.clone())),
        step(Method::GET, stale, error(410, "SyncStateNotFound")),
    ]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let earlier = now() - 60;
    f.tune(|s| {
        s.inbox_checked_at = Some(earlier);
        s.inbox_gap = true;
    });
    f.restart();
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.done();
    f.restart();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.tune(|s| assert!(s.inbox_gap));
    assert_eq!(f.status()["historyPending"], false);
    assert_eq!(f.mailbox(|m| m.next_recheck(i64::MAX)).unwrap(), None);
    f.expect([news(INBOX, "1", &[arrived.state()], "2")]);
    f.settle();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    f.tune(|s| assert!(!s.inbox_gap));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);

    // A successful pass restores the replay allowance. Losing both tokens
    // during one pass still falls back to a single replacement listing.
    for tag in ["next", "replayed"] {
        let skip = skip(INBOX, tag);
        f.expect([
            get(delta(INBOX, "2"), partial(&[], skip.clone())),
            step(Method::GET, skip, error(410, "SyncStateNotFound")),
        ]);
        assert_eq!(f.sync().unwrap()["more"], true);
        f.restart();
        assert_eq!(f.sync().unwrap()["recovering"], true);
        f.restart();
        assert_eq!(f.status()["historyPending"], tag == "replayed");
    }
    assert_eq!(f.cursor("inbox"), None);
    f.expect([holds(INBOX, &[&existing, &arrived])]);
    f.settle();
    f.done();
    assert_eq!(f.status()["historyPending"], false);
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
}

#[test]
fn an_expired_archive_page_remains_a_live_feed_after_restart() {
    for check_inbox_first in [true, false] {
        let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
        f.expect([INBOX, ARCHIVE, SENT].map(|folder| holds(folder, &[])));
        f.settle();
        f.tune(|s| {
            s.turn = 1;
            s.last_inbox_check = now();
        });
        let stale = skip(ARCHIVE, "lost");
        f.expect([
            get(delta(ARCHIVE, "1"), partial(&[], stale.clone())),
            step(Method::GET, stale, error(410, "SyncStateNotFound")),
        ]);
        assert_eq!(f.sync().unwrap()["incomplete"], true);
        assert_eq!(f.sync().unwrap()["recovering"], true);
        f.done();
        f.restart();
        assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "1")));
        if check_inbox_first {
            // A successful Inbox check cannot make local search look complete.
            f.tune(|s| s.last_inbox_check = 0);
            f.expect([news(INBOX, "1", &[], "2")]);
            let inbox = f.sync().unwrap();
            assert_eq!(inbox["more"], true);
            assert_eq!(inbox["incomplete"], true);
            f.done();
            f.restart();
            assert_eq!(f.status()["incomplete"], true);
            assert_eq!(f.find("Receipt")["incomplete"], true);
            assert_eq!(f.status()["historyPending"], false);
        }
        // Archive still has an outstanding page, then Sent gets its turn.
        let start = f.server().calls.len();
        f.expect([news(ARCHIVE, "1", &[], "2"), news(SENT, "1", &[], "2")]);
        f.settle();
        assert_eq!(f.feeds(start), [delta(ARCHIVE, "1"), delta(SENT, "1")]);
        f.done();
        assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
        assert_eq!(f.cursor("sent"), Some(delta(SENT, "2")));
        assert_eq!(f.status()["incomplete"], false);
    }
}

#[test]
fn a_broken_archive_delta_replays_its_own_anchor_after_retries() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    let select_archive = |f: &Fixture| {
        f.tune(|s| {
            s.turn = 1;
            s.last_inbox_check = now();
        });
    };
    select_archive(&f);
    f.expect([get(delta(ARCHIVE, "1"), partial(&[], skip(ARCHIVE, "bad")))]);
    assert_eq!(f.sync().unwrap()["more"], true);
    for attempt in 1..=5 {
        f.restart();
        select_archive(&f);
        f.expect([get(
            skip(ARCHIVE, "bad"),
            partial(&[], skip(ARCHIVE, "bad")),
        )]);
        let page = f.sync().unwrap();
        assert_eq!(page["partial"], true);
        assert_eq!(page["changed"], 0);
        f.done();
        assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "1")));
        assert_eq!(f.status()["historyStalled"], attempt >= 2);
    }
    f.restart();
    f.expect([news(INBOX, "1", &[], "2"), news(ARCHIVE, "1", &[], "2")]);
    f.settle();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    assert_eq!(f.status()["historyStalled"], false);
}

#[test]
fn a_cycling_archive_listing_pauses_without_resetting_the_inbox() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        let archive = &mut sync.streams[1];
        archive.cursor = None;
        archive.change_started = Some(now());
        archive.expirations = 1;
    });
    f.expect([
        get(listing(ARCHIVE), partial(&[], skip(ARCHIVE, "a"))),
        get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
        get(skip(ARCHIVE, "b"), partial(&[], skip(ARCHIVE, "a"))),
    ]);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.restart();
    // Inbox can take its regular turns between Archive pages.
    f.settle();
    f.done();
    f.restart();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    f.expect([news(INBOX, "1", &[], "2")]);
    let live = f.sync().unwrap();
    assert_eq!(live["more"], false);
    assert_eq!(live["incomplete"], true);
    assert!(live["resumeAt"].is_null());
    f.done();
    let status = f.status();
    assert_eq!(status["historyPending"], false);
    assert_eq!(status["historyStalled"], true);
    assert!(
        status["historyRetryAfter"]
            .as_i64()
            .is_some_and(|at| at > now())
    );
    f.tune(|s| {
        assert!(s.streams[1].next.is_none());
        assert!(s.streams[1].checkpoint.is_none());
        s.turn = 1;
        s.streams[1].retry_after = now() - 1;
    });
    f.expect([
        get(listing(ARCHIVE), partial(&[], skip(ARCHIVE, "a"))),
        get(skip(ARCHIVE, "a"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    f.settle();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    assert_eq!(f.status()["historyStalled"], false);
}

#[test]
fn a_stale_archive_does_not_restart_other_folders_or_count_their_first_import() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(SENT, &[])]);
    f.settle();
    f.tune(|sync| {
        sync.turn = 1;
        sync.last_inbox_check = now();
        let archive = &mut sync.streams[1];
        archive.cursor = None;
        archive.change_started = Some(now());
        archive.next = Some(skip(ARCHIVE, "lost"));
        archive.rechecked = Some(72);
        archive.expirations = 1;
        let sent = &mut sync.streams[2];
        sent.cursor = None;
        sent.next = Some(skip(SENT, "older"));
    });
    assert_eq!(f.status()["historyChecked"], 72);
    f.expect([
        step(
            Method::GET,
            skip(ARCHIVE, "lost"),
            error(410, "SyncStateNotFound"),
        ),
        get(skip(SENT, "older"), complete(&[], delta(SENT, "2"))),
    ]);
    let recovery = f.sync().unwrap();
    assert!(recovery["resumeAt"].is_null());
    assert_eq!(recovery["more"], true);
    f.restart();
    let while_importing = f.status();
    assert_eq!(while_importing["historyPending"], true);
    assert_eq!(while_importing["historyStalled"], true);
    assert!(while_importing["historyRetryAfter"].as_i64().unwrap_or(0) > now());
    assert!(while_importing["retryAfter"].is_null());
    assert!(while_importing["historyChecked"].is_null());
    f.settle();
    f.done();
    assert_eq!(f.cursor("sent"), Some(delta(SENT, "2")));
    assert_eq!(f.status()["historyPending"], false);
    f.tune(|sync| {
        assert_eq!(sync.streams[1].rechecked, Some(0));
        assert_eq!(
            while_importing["historyRetryAfter"],
            sync.streams[1].retry_after
        );
        sync.streams[1].retry_after = now() - 1;
    });
    f.expect([get(listing(ARCHIVE), complete(&[], delta(ARCHIVE, "3")))]);
    f.settle();
    f.done();
    assert_eq!(f.status()["incomplete"], false);
    f.tune(|sync| {
        assert_eq!(sync.streams[1].expirations, 0);
        assert_eq!(sync.streams[1].rechecked, None);
    });
}

#[test]
fn history_retry_time_describes_only_scheduled_folder_pauses() {
    let f = parallel_listings();
    let first = now() + 300;
    f.tune(|sync| {
        sync.streams[0].retry_after = first + 60;
        sync.streams[1].retry_after = first;
    });
    assert_eq!(f.status()["historyRetryAfter"], first);
    f.tune(|sync| sync.discovery_failures = 2);
    assert_eq!(f.status()["historyStalled"], true);
    assert!(f.status()["historyRetryAfter"].is_null());
    f.tune(|sync| sync.retry_discovery = first + 120);
    assert_eq!(f.status()["historyRetryAfter"], first);
    assert_eq!(f.status()["folderListPaused"], false);
    f.tune(|sync| sync.retry_discovery = first - 60);
    assert_eq!(f.status()["historyRetryAfter"], first - 60);
    assert_eq!(f.status()["folderListPaused"], true);
    f.tune(|sync| sync.streams[2].failures = 2);
    assert!(f.status()["historyRetryAfter"].is_null());
    assert_eq!(f.status()["folderListPaused"], false);
    f.tune(|sync| {
        sync.streams[2].failures = 0;
        sync.retry_discovery = now() - 1;
    });
    assert_eq!(f.status()["historyRetryAfter"], first);
    assert_eq!(f.status()["folderListPaused"], false);
    f.tune(|sync| {
        sync.discovery_failures = 0;
        sync.streams[2].failures = 2;
    });
    assert!(f.status()["historyRetryAfter"].is_null());
    f.tune(|sync| {
        sync.streams[2].failures = 0;
        sync.streams[1].retry_after = now() - 1;
    });
    assert_eq!(f.status()["historyRetryAfter"], first + 60);
}

#[test]
fn paused_streams_yield_inbox_live_listing_and_regular_pages() {
    let f = parallel_listings();
    f.tune(|sync| {
        let pause = now() + 3600;
        sync.turn = 1;
        sync.streams[0].next = Some(skip(INBOX, "paused"));
        sync.streams[0].retry_after = pause;
        sync.streams[1].next = Some(skip("project0", "paused"));
        sync.streams[1].retry_after = pause;
        let archive = sync.streams.len() - 2;
        sync.streams[archive].retry_after = pause;
    });
    let start = f.server().calls.len();
    f.expect([get(skip(SENT, "a"), complete(&[], delta(SENT, "2")))]);
    f.check(SyncMode::BackgroundInboxFirst).unwrap();
    f.done();
    let feeds = f.feeds(start);
    assert_eq!(&feeds[..2], [delta("project1", "1"), skip(SENT, "a")]);
    assert_eq!(feeds.len(), 8);
    f.tune(|sync| sync.streams[0].retry_after = now() - 1);
    f.expect([step(Method::GET, listing(INBOX), Err(Remote::WindowClosed))]);
    f.check(SyncMode::BackgroundInboxFirst).unwrap();
    f.done();
}

/// A mailbox at rest with a reminder that is due, and the answer that would end it. The inbox has
/// to be the first folder. The others follow in the order of `FOLDERS`, subfolders last.
fn awaited(folders: &[&str]) -> (Fixture, Mail) {
    let f = Fixture::new(folders, &[]);
    let mut draft = f.draft("Can you confirm our slot?");
    draft.remind_at = Some(now() - 5);
    draft.revision += 1;
    f.queue(&draft);
    f.expect([
        step(Method::POST, "sendMail", raw(202, "")),
        holds(INBOX, &[]),
    ]);
    f.sync().unwrap();
    let submitted = f.writes()[0].clone();
    let thread = conversation("slot");
    let copy = Mail {
        thread: thread.clone(),
        folder: SENT,
        mime: submitted.mime(),
        ..mail("sent", "", "", "")
    };
    let answer = Mail {
        thread,
        ..mail("answer", DESK, "Re: Filing slot", "Confirmed.")
    }
    .answering(&submitted.message().internet_id);
    f.know(&copy);
    f.know(&answer);
    f.expect(folders[1..].iter().map(|&folder| {
        if folder == SENT {
            holds(SENT, &[&copy])
        } else {
            holds(folder, &[])
        }
    }));
    f.settle();
    f.done();
    f.mailbox(|m| m.set_reminder_alerts(true)).unwrap();
    (f, answer)
}

#[test]
fn a_due_reminder_checks_filed_replies_before_borrowing_history() {
    for foreground in [false, true] {
        let (f, answer) = awaited(&[INBOX, ARCHIVE, SENT, TRASH, FILINGS]);
        let answer = answer.moved(FILINGS);
        f.know(&answer);
        f.tune(|sync| {
            sync.streams[1].cursor = None;
            sync.streams[1].next = Some(skip(ARCHIVE, "a"));
        });
        let start = f.server().calls.len();
        f.expect([
            get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
            news(FILINGS, "1", &[answer.state()], "2"),
        ]);
        if foreground {
            f.sync().unwrap();
            assert_eq!(f.alert()["notify"], false);
            for _ in 0..4 {
                f.sync().unwrap();
            }
        } else {
            // No alert evaluation yet. The OS can start a reply check first.
            f.expect([step(
                Method::GET,
                skip(ARCHIVE, "b"),
                Err(Remote::WindowClosed),
            )]);
            f.check(SyncMode::ReceiveOnly).unwrap();
        }
        f.done();
        assert_eq!(
            &f.feeds(start)[..5],
            [
                delta(INBOX, "1"),
                skip(ARCHIVE, "a"),
                delta(SENT, "1"),
                delta(TRASH, "1"),
                delta(FILINGS, "1"),
            ]
        );
        assert!(f.alert()["id"].is_null());
    }
}

#[test]
fn an_expired_reminder_hold_allows_listing_pages_during_a_fresh_folder_pass() {
    let (f, _) = awaited(&[INBOX, ARCHIVE, SENT, TRASH]);
    f.tune(|sync| {
        sync.streams[1].cursor = None;
        sync.streams[1].next = Some(skip(ARCHIVE, "a"));
    });
    f.sync().unwrap();
    assert_eq!(f.alert()["notify"], false);
    f.mailbox(|m| {
        let mut hold = m.get::<Hold>(ALERT_HOLD).unwrap().unwrap();
        hold.since -= SETTLE_SECONDS;
        m.set(ALERT_HOLD, &hold).unwrap();
    });
    f.expect([
        get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
        get(skip(ARCHIVE, "b"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.done();
    assert_eq!(f.alert()["notify"], true);
}

#[test]
fn a_filed_reply_cancels_the_reminder_before_the_folder_pass_finishes() {
    let (mut f, answer) = awaited(&[INBOX, ARCHIVE, SENT]);
    let answer = answer.moved(ARCHIVE);
    f.know(&answer);
    let ready = f.alert();
    assert_eq!(ready["notify"], true);
    f.expect([
        news(INBOX, "1", &[], "2"),
        news(ARCHIVE, "1", &[answer.state()], "2"),
    ]);

    // No nextLink for Inbox. The archived answer has its own delta feed.
    assert_eq!(f.sync().unwrap()["more"], true);
    f.restart();
    let waiting = f.alert();
    assert_eq!(waiting["id"], ready["id"]);
    assert_eq!(waiting["revision"], ready["revision"]);
    assert_eq!(waiting["notify"], false);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert!(f.alert()["id"].is_null());
    f.settle();
    f.done();
    assert_eq!(
        f.ask(json!({"op":"reminders"})).unwrap()[0]["state"],
        "answered"
    );
}

#[test]
fn a_missing_folder_does_not_release_an_alert_ahead_of_a_healthy_folder() {
    let (f, answer) = awaited(&[INBOX, ARCHIVE, SENT, FILINGS]);
    let answer = answer.moved(FILINGS);
    f.know(&answer);
    f.expect([news(FILINGS, "1", &[answer.state()], "2")]);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.server().broken = Some((ARCHIVE, 403, "ErrorAccessDenied"));
    assert_eq!(f.sync().unwrap()["partial"], true);
    assert_eq!(f.alert()["notify"], false);
    f.settle();
    f.done();
    assert!(f.alert()["id"].is_null());
}

#[test]
fn unfinished_history_and_a_failed_folder_do_not_hold_a_completed_inbox() {
    let (f, _) = awaited(&[INBOX, ARCHIVE, SENT]);
    f.tune(|sync| {
        sync.streams[1].cursor = None;
        sync.streams[1].next = Some(skip(ARCHIVE, "years"));
        sync.streams[2].failures = 1;
    });
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.alert()["notify"], true);
    f.done();
}

#[test]
fn a_resumed_inbox_check_visits_earlier_folders_after_the_rotation_wraps() {
    let (mut f, answer) = awaited(&[INBOX, ARCHIVE, SENT, TRASH]);
    let answer = answer.moved(ARCHIVE);
    f.know(&answer);
    f.sync().unwrap();
    f.sync().unwrap();
    // The phone sleeps after Archive. A rule files the reply while it sleeps.
    f.tune(|sync| {
        assert_eq!(sync.turn, 2);
        sync.last_inbox_check -= 120;
        for start in sync
            .streams
            .iter_mut()
            .filter_map(|s| s.pending_since.as_mut())
        {
            *start -= 120;
        }
    });
    f.restart();
    let start = f.server().calls.len();
    f.expect([news(ARCHIVE, "1", &[answer.state()], "2")]);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.alert()["notify"], false);
    f.sync().unwrap();
    assert_eq!(f.sync().unwrap()["more"], true);
    f.restart();
    assert_eq!(f.alert()["notify"], false);
    assert_eq!(f.sync().unwrap()["more"], false);
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            delta(INBOX, "1"),
            delta(SENT, "1"),
            delta(TRASH, "1"),
            delta(ARCHIVE, "1")
        ]
    );
    assert!(f.alert()["id"].is_null());
}

#[test]
fn a_single_page_replacement_inbox_does_not_skip_filed_answers() {
    let (f, answer) = awaited(&[INBOX, ARCHIVE, SENT]);
    let answer = answer.moved(ARCHIVE);
    f.know(&answer);
    f.expect([
        step(
            Method::GET,
            delta(INBOX, "1"),
            error(410, "SyncStateNotFound"),
        ),
        holds(INBOX, &[]),
        news(ARCHIVE, "1", &[answer.state()], "2"),
    ]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.alert()["notify"], false);
    f.settle();
    f.done();
    assert!(f.alert()["id"].is_null());
}

#[test]
fn losing_a_priority_feed_keeps_the_next_regular_folder_in_line() {
    let (f, answer) = awaited(&[INBOX, ARCHIVE, SENT, TRASH, FILINGS]);
    let answer = answer.moved(ARCHIVE);
    f.know(&answer);
    f.tune(|sync| {
        let stream = &mut sync.streams[3];
        assert_eq!(stream.cursor, Some(delta(TRASH, "1")));
        stream.cursor = None;
        stream.change_started = Some(now());
    });
    let start = f.server().calls.len();
    f.expect([
        step(
            Method::GET,
            listing(TRASH),
            error(404, "ErrorFolderNotFound"),
        ),
        news(ARCHIVE, "1", &[answer.state()], "2"),
    ]);
    f.check(SyncMode::ReceiveOnly).unwrap();
    assert_eq!(
        &f.feeds(start)[..2],
        [delta(INBOX, "1"), delta(ARCHIVE, "1")]
    );
    f.done();
    assert!(f.alert()["id"].is_null());
}

fn sleep_between_checks(f: &mut Fixture) {
    f.restart();
    f.tune(|sync| {
        sync.last_inbox_check -= 120;
        for stream in &mut sync.streams {
            if let Some(at) = &mut stream.pending_since {
                *at -= 120;
            }
            if let Some(at) = &mut stream.checked_at {
                *at -= 120;
            }
        }
    });
}

#[test]
fn spare_pages_after_a_suspension_pick_up_a_newly_filed_reply() {
    let (mut f, answer) = awaited(&[INBOX, ARCHIVE, SENT]);
    let answer = answer.moved(ARCHIVE);
    f.know(&answer);
    f.tune(|sync| {
        for number in 0..6 {
            let folder = format!("project{number}");
            sync.streams.push(Stream {
                cursor: Some(delta(&folder, "1")),
                folder,
                ..Default::default()
            });
        }
    });
    // Eight non-Inbox folders. The next wake crosses the end of the rotation.
    for _ in 0..2 {
        assert_eq!(f.check(SyncMode::ReceiveOnly).unwrap()["more"], true);
        sleep_between_checks(&mut f);
    }
    // Archive was already checked last wake. Only one folder is outstanding.
    // The reminder becomes due now, after delivery of the reply to Archive.
    f.expect([news(ARCHIVE, "1", &[answer.state()], "2")]);
    let start = f.server().calls.len();
    let result = f.check(SyncMode::ReceiveOnly).unwrap();
    assert_eq!(result["more"], false);
    assert!(f.alert()["id"].is_null(), "a reply was already available");
    assert!(f.feeds(start).len() <= 8);
    f.done();
}

#[test]
fn a_quiet_mailbox_larger_than_one_wake_finishes_after_sleep() {
    for extra in [6, 14, 27] {
        let (mut f, _) = awaited(&[INBOX, ARCHIVE, SENT]);
        f.tune(|sync| {
            for number in 0..extra {
                let folder = format!("project{number}");
                sync.streams.push(Stream {
                    cursor: Some(delta(&folder, "1")),
                    folder,
                    ..Default::default()
                });
            }
        });
        let start = f.server().calls.len();
        // One Inbox and at most seven folder deltas per wake. Account for
        // one fresh check of folders already visited before a suspension.
        let max_wakes = (2 * (extra + 2_usize)).div_ceil(7);
        let mut more = true;
        for _ in 0..max_wakes {
            sleep_between_checks(&mut f);
            let result = f.check(SyncMode::ReceiveOnly).unwrap();
            assert_eq!(result["incomplete"], false);
            more = result["more"] == true;
            if !more {
                break;
            }
        }
        assert!(
            !more,
            "a quiet mailbox with {extra} extra folders never finished"
        );
        let feeds = f.feeds(start);
        for number in 0..extra {
            assert!(feeds.contains(&delta(&format!("project{number}"), "1")));
        }
        // An alert that just became due still gets one bounded wait when
        // the available pages could not cover every stale folder.
        assert_eq!(f.alert()["notify"], false);
        f.mailbox(|m| assert!(alert_for_mailbox(m, now() + 45).unwrap().notify));
        f.done();
    }
}

#[test]
fn a_quiet_folder_pass_releases_the_alert_on_completion_or_timeout() {
    let (mut f, _) = awaited(&[INBOX, ARCHIVE, SENT]);
    let ready = f.alert();
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.alert()["notify"], false);
    let hold = f.mailbox(|m| m.get::<Hold>(ALERT_HOLD)).unwrap().unwrap();
    f.restart();
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.alert()["notify"], false);
    f.mailbox(|m| {
        assert!(alert_for_mailbox(m, hold.since + 45).unwrap().notify);
        m.set("offline", &true).unwrap();
        assert!(alert_for_mailbox(m, now()).unwrap().notify);
        m.set("offline", &false).unwrap();
    });
    assert_eq!(f.sync().unwrap()["more"], false);
    f.done();
    assert_eq!(f.alert(), ready);
}

#[test]
fn a_reply_on_a_later_delta_page_cancels_an_unannounced_follow_up() {
    let (mut f, answer) = awaited(&[INBOX, SENT]);
    let ready = f.alert();
    assert_eq!(ready["notify"], true);
    f.expect([
        get(delta(INBOX, "1"), partial(&[], skip(INBOX, "later"))),
        get(
            skip(INBOX, "later"),
            complete(&[answer.state()], delta(INBOX, "2")),
        ),
        get(answer.path(), answer.state()),
    ]);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.restart();
    let waiting = f.alert();
    assert_eq!(waiting["id"], ready["id"]);
    assert_eq!(waiting["revision"], ready["revision"]);
    assert_eq!(waiting["notify"], false);
    f.mailbox(|m| {
        assert!(alert_for_mailbox(m, now() + 46).unwrap().notify);
        m.set("offline", &true).unwrap();
        assert!(alert_for_mailbox(m, now()).unwrap().notify);
        m.set("offline", &false).unwrap();
    });
    f.settle();
    f.done();
    assert!(f.alert()["id"].is_null());
    assert_eq!(
        f.ask(json!({"op":"reminders"})).unwrap()[0]["state"],
        "answered"
    );
}

#[test]
fn one_check_follows_the_inbox_to_a_reply_many_pages_later() {
    for mode in [SyncMode::ReceiveOnly, SyncMode::Background] {
        let quiet = mode == SyncMode::ReceiveOnly;
        let (mut f, answer) = awaited(&[INBOX, ARCHIVE, SENT, TRASH, FILINGS]);
        assert_eq!(f.alert()["notify"], true);
        // Two approved messages wait as well. One push sends one of them.
        for text in ["First note.", "Second note."] {
            f.queue(&f.draft(text));
        }
        if !quiet {
            f.expect([step(Method::POST, "sendMail", raw(202, ""))]);
        }
        f.expect([
            get(delta(INBOX, "1"), partial(&[], skip(INBOX, "a"))),
            get(skip(INBOX, "a"), partial(&[], skip(INBOX, "b"))),
            get(skip(INBOX, "b"), partial(&[], skip(INBOX, "c"))),
            get(skip(INBOX, "c"), partial(&[], skip(INBOX, "d"))),
            get(
                skip(INBOX, "d"),
                complete(&[answer.state()], delta(INBOX, "2")),
            ),
            get(answer.path(), answer.state()),
        ]);
        let start = f.server().calls.len();
        let result = f.check(mode).unwrap();
        f.done();
        // Eight pages. The rotation gets the third and the sixth, and what the inbox leaves over.
        assert_eq!(
            f.feeds(start),
            [
                delta(INBOX, "1"),
                skip(INBOX, "a"),
                delta(ARCHIVE, "1"),
                skip(INBOX, "b"),
                skip(INBOX, "c"),
                delta(SENT, "1"),
                skip(INBOX, "d"),
                delta(TRASH, "1"),
            ]
        );
        assert_eq!(result["more"], true);
        assert!(f.alert()["id"].is_null());
        let reminders = f.ask(json!({"op":"reminders"})).unwrap();
        assert_eq!(reminders[0]["state"], "answered");
        // The first write belongs to the message that was answered.
        let sent: &[&str] = if quiet { &[] } else { &["POST sendMail"] };
        assert_eq!(names(&f.writes()[1..]), sent);
        let outbox = f.mailbox(|m| m.outbox()).unwrap();
        let queued = outbox.iter().filter(|item| item.state == "queued");
        assert_eq!(queued.count(), 2 - sent.len());
        if quiet {
            // The next check resumes the rotation where this one left it.
            f.restart();
            let start = f.server().calls.len();
            assert_eq!(f.check(mode).unwrap()["more"], false);
            assert_eq!(f.feeds(start), [delta(INBOX, "2"), delta(FILINGS, "1")]);
        }
    }
}

#[test]
fn an_inbox_that_never_finishes_leaves_pages_for_every_other_folder() {
    let mut f = Fixture::new(&[INBOX, ARCHIVE, SENT, TRASH, FILINGS], &[]);
    f.expect([INBOX, ARCHIVE, SENT, TRASH, FILINGS].map(|folder| holds(folder, &[])));
    f.settle();
    f.done();
    f.expect((0..12).map(|page| {
        let target = match page {
            0 => delta(INBOX, "1"),
            _ => skip(INBOX, &format!("page{page}")),
        };
        let next = skip(INBOX, &format!("page{}", page + 1));
        get(target, partial(&[], next))
    }));
    let start = f.server().calls.len();
    for check in 1..=2 {
        assert_eq!(f.check(SyncMode::ReceiveOnly).unwrap()["more"], true);
        assert_eq!(f.feeds(start).len(), 8 * check);
        f.restart();
    }
    f.done();
    let mut others = f.feeds(start);
    others.retain(|url| url.contains("deltatoken=") && *url != delta(INBOX, "1"));
    let expected = [ARCHIVE, SENT, TRASH, FILINGS].map(|folder| delta(folder, "1"));
    assert_eq!(others, expected);
    assert!(f.writes().is_empty());
}

#[test]
fn a_live_folder_is_followed_while_the_inbox_is_failing() {
    let f = Fixture::new(&[INBOX, ARCHIVE, SENT, TRASH], &[]);
    f.expect([INBOX, ARCHIVE, SENT, TRASH].map(|folder| holds(folder, &[])));
    f.settle();
    f.expect([
        get(delta(ARCHIVE, "1"), partial(&[], skip(ARCHIVE, "a"))),
        get(skip(ARCHIVE, "a"), partial(&[], skip(ARCHIVE, "b"))),
        get(skip(ARCHIVE, "b"), complete(&[], delta(ARCHIVE, "2"))),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.server().broken = Some((INBOX, 500, "ErrorInternalServerError"));
    let start = f.server().calls.len();
    let result = f.check(SyncMode::ReceiveOnly).unwrap();
    f.done();
    assert_eq!(
        f.feeds(start),
        [
            delta(INBOX, "1"),
            skip(ARCHIVE, "a"),
            delta(SENT, "1"),
            skip(ARCHIVE, "b"),
            delta(TRASH, "1"),
        ]
    );
    assert_eq!(result["more"], false);
    assert_eq!(result["incomplete"], true);
}

#[test]
fn a_fresh_feed_holds_an_alert_once_whatever_an_older_feed_does() {
    let (mut f, _) = awaited(&[INBOX, ARCHIVE, SENT]);
    let ready = f.alert();
    f.expect([get(
        delta(ARCHIVE, "1"),
        partial(&[], skip(ARCHIVE, "busy")),
    )]);
    f.tune(|sync| sync.turn = 1);
    f.sync().unwrap();
    // The archive has been at it for a minute and holds nothing back any more.
    f.tune(|sync| sync.streams[1].change_started = Some(now() - 60));
    assert_eq!(f.alert()["notify"], true);
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "new")))]);
    f.tune(|sync| sync.turn = 0);
    f.sync().unwrap();
    f.done();
    let waiting = f.alert();
    assert_eq!(waiting["notify"], false);
    assert_eq!(waiting["id"], ready["id"]);
    assert_eq!(waiting["revision"], ready["revision"]);
    f.restart();
    assert_eq!(f.alert()["notify"], false);

    // The inbox finishes and starts again, as it would all day in a busy mailbox.
    let hold = f.mailbox(|m| m.get::<Hold>(ALERT_HOLD)).unwrap().unwrap();
    assert_eq!(json!(hold.id), ready["id"]);
    f.tune(|sync| sync.streams[0].change_started = Some(hold.since + 40));
    let notify = |f: &Fixture, after: i64| {
        f.mailbox(|m| alert_for_mailbox(m, hold.since + after).unwrap().notify)
    };
    assert!(!notify(&f, 44));
    f.restart();
    assert!(notify(&f, 45));
    assert!(notify(&f, 60));
    // Another alert has a wait of its own, for the same feed.
    f.mailbox(|m| {
        m.set_reminder_alerts(false).unwrap();
        m.set_reminder_alerts(true).unwrap();
    });
    assert!(!notify(&f, 60));
    assert!(notify(&f, 85));
}

#[test]
fn only_a_healthy_feed_of_new_mail_holds_an_alert() {
    let (f, _) = awaited(&[INBOX, ARCHIVE, SENT]);
    // Older mail of a folder that is listed again.
    f.expect([get(listing(ARCHIVE), partial(&[], skip(ARCHIVE, "years")))]);
    f.tune(|sync| {
        sync.turn = 1;
        sync.streams[1].cursor = None;
        // Isolate Inbox retries. A healthy, unchecked Sent feed would have
        // a separate reason to defer the alert during this pass.
        sync.streams[2].failures = 1;
    });
    f.sync().unwrap();
    assert_eq!(f.alert()["notify"], true);

    let inbox = |step: Option<Step>| {
        f.expect(step);
        f.tune(|sync| sync.turn = 0);
        f.sync()
    };
    let page = |from, next| get(from, partial(&[], skip(INBOX, next)));
    inbox(Some(page(delta(INBOX, "1"), "a"))).unwrap();
    assert_eq!(f.alert()["notify"], false);

    f.server().broken = Some((INBOX, 500, "ErrorInternalServerError"));
    assert_eq!(inbox(None).unwrap()["partial"], true);
    assert_eq!(f.alert()["notify"], true);

    f.server().broken = None;
    inbox(Some(page(skip(INBOX, "a"), "b"))).unwrap();
    assert_eq!(f.alert()["notify"], false);

    let limited = inbox(Some(throttled(Method::GET, skip(INBOX, "b"))));
    assert_eq!(limited, Err(Error::RateLimited));
    assert_eq!(f.alert()["notify"], true);

    f.mailbox(|m| m.clear("retryAfter")).unwrap();
    assert_eq!(f.alert()["notify"], false);
    f.server().online = false;
    assert_eq!(inbox(None), Err(Error::Offline));
    assert_eq!(f.alert()["notify"], true);
    f.done();
}

#[test]
fn last_sync_requires_finished_mail_and_survives_partial_refresh_and_reopen() {
    let mut f = Fixture::new(&[INBOX], &[]);
    assert_eq!(f.status().get("lastSyncedAt"), Some(&Value::Null));
    let before = now();
    f.expect([holds(INBOX, &[])]);
    f.settle();
    let at = f.status()["lastSyncedAt"].as_i64().unwrap();
    assert!((before..=now()).contains(&at));

    // A provider search can return a complete page without checking the inbox.
    let earlier = at - 320;
    f.mailbox(|m| m.set("lastFullRefresh", &earlier)).unwrap();
    f.mailbox(|m| {
        let mut state = m.get::<Value>("sync").unwrap().unwrap();
        state["inbox_checked_at"] = json!(earlier);
        m.set("sync", &state).unwrap();
    });
    f.expect([get("messages", json!({"value":[]}))]);
    f.search("filing renewal").unwrap();
    assert_eq!(f.status()["lastSyncedAt"], earlier);
    f.expect([step(Method::GET, delta(INBOX, "1"), Err(Remote::Offline))]);
    assert_eq!(f.sync(), Err(Error::Offline));
    f.done();
    f.restart();
    let status = f.status();
    assert_eq!(status["lastSyncedAt"], earlier);
    assert_eq!(status["inboxCheckedAt"], earlier);
    assert_eq!(status["offline"], true);
    assert_eq!(
        f.mailbox(|m| m.get::<i64>("lastFullRefresh")).unwrap(),
        None
    );
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "late")))]);
    assert_eq!(f.sync().unwrap()["more"], true);
    assert_eq!(f.status()["lastSyncedAt"], earlier);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.expect([get(skip(INBOX, "late"), complete(&[], delta(INBOX, "2")))]);
    f.settle();
    assert!(f.status()["lastSyncedAt"].as_i64().unwrap() >= at);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() >= at);
    f.done();
    f.mailbox(|m| m.set("lastFullRefresh", &(now() + 3600)))
        .unwrap();
    assert_eq!(f.status().get("lastSyncedAt"), Some(&Value::Null));
    f.mailbox(|m| {
        let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
        state.inbox_checked_at = Some(now() + 3600);
        m.set("sync", &state).unwrap();
    });
    assert_eq!(f.status().get("inboxCheckedAt"), Some(&Value::Null));
}
