//! A small mail server in memory. It speaks enough of the protocol to test whole
//! syncs, and can be cut off, changed during a call and limited to older features.
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Read, Write},
    rc::Rc,
};

pub const MODERN: &str =
    "IMAP4rev1 AUTH=PLAIN SASL-IR LIST-EXTENDED SPECIAL-USE ESEARCH CONDSTORE UIDPLUS MOVE";
pub const BASIC: &str = "IMAP4rev1 AUTH=PLAIN";
pub const SECOND: &str = "IMAP4rev2 AUTH=PLAIN";

/// What goes wrong when a message is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    None,
    /// The server refuses the content, but not the header.
    Content,
    /// The server refuses all of it.
    Everything,
    /// The connection ends within the content.
    Crash,
    /// Even asking for the size or header ends the connection.
    Disconnect,
}

#[derive(Clone, Debug)]
pub struct Mail {
    pub uid: u32,
    pub flags: Vec<String>,
    pub modseq: u64,
    pub date: i64,
    pub raw: Vec<u8>,
    /// What the server claims, if that differs from the content.
    pub size: Option<u64>,
    pub trouble: Trouble,
}

#[derive(Clone, Debug)]
pub struct Folder {
    pub name: String,
    pub flags: String,
    pub validity: u32,
    pub next: u32,
    pub modseq: u64,
    pub mail: Vec<Mail>,
    pub permanent: Option<String>,
    pub read_only: bool,
    pub refused: bool,
    pub deny_examine: bool,
    pub status_failure: Option<&'static str>,
    pub listed: bool,
    /// Tells how many messages it has when it is opened.
    pub counted: bool,
    /// Given instead of the result of every search.
    pub search: Option<&'static str>,
}

type Event = Box<dyn FnOnce(&mut Server)>;

pub struct Server {
    pub caps: String,
    pub folders: Vec<Folder>,
    pub modseq: u64,
    /// Every command, without its tag.
    pub log: Vec<String>,
    pub logins: usize,
    /// Messages that one command looks at, the newest first. Zero means all. This is
    /// only announced if the capabilities say so.
    pub limit: usize,
    /// What someone else does after this many more commands.
    pub meanwhile: Option<(usize, Event)>,
    /// Leaves out the code that says where a moved message went.
    pub silent_moves: bool,
    /// Claims that a move worked without doing it.
    pub fake_moves: bool,
    /// Accepts a flag without storing it.
    pub fake_flags: bool,
}

pub type Shared = Rc<RefCell<Server>>;

pub fn raw(subject: &str, id: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.test>\r\nTo: pat@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{id}>\r\nDate: Thu, 1 Jan 2026 00:00:00 +0000\r\n\r\n{body}\r\n"
    )
    .into_bytes()
}

impl Mail {
    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }
}

impl Folder {
    pub fn new(name: &str, flags: &str, validity: u32) -> Self {
        Self {
            name: name.into(),
            flags: flags.into(),
            validity,
            next: 1,
            modseq: 1,
            mail: Vec::new(),
            permanent: Some(r"\Seen \Flagged \Deleted \*".into()),
            read_only: false,
            refused: false,
            deny_examine: false,
            status_failure: None,
            listed: true,
            counted: true,
            search: None,
        }
    }
}

impl Server {
    pub fn new(caps: &str) -> Self {
        Self {
            caps: caps.into(),
            folders: vec![
                Folder::new("INBOX", "", 11),
                Folder::new("Sent", r"\Sent", 12),
                Folder::new("Archive", r"\Archive", 13),
                Folder::new("Trash", r"\Trash", 14),
            ],
            modseq: 1,
            log: Vec::new(),
            logins: 0,
            limit: 0,
            meanwhile: None,
            silent_moves: false,
            fake_moves: false,
            fake_flags: false,
        }
    }

    pub fn has(&self, cap: &str) -> bool {
        self.caps.split(' ').any(|c| c == cap)
    }

    pub fn find(&self, name: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.name == name)
    }

    pub fn folder(&mut self, name: &str) -> &mut Folder {
        self.folders.iter_mut().find(|f| f.name == name).unwrap()
    }

    /// Numbers a change in this folder.
    fn change(&mut self, name: &str) -> u64 {
        self.modseq += 1;
        let modseq = self.modseq;
        self.folder(name).modseq = modseq;
        modseq
    }

    pub fn deliver(&mut self, name: &str, subject: &str) -> u32 {
        let folder = self.folder(name);
        let (validity, uid) = (folder.validity, folder.next);
        let id = format!("{validity}-{uid}-{}@example.test", name.to_lowercase());
        self.place(name, raw(subject, &id, &format!("Text of {subject}")))
    }

    pub fn place(&mut self, name: &str, raw: Vec<u8>) -> u32 {
        let modseq = self.change(name);
        let folder = self.folder(name);
        let uid = folder.next;
        folder.next += 1;
        folder.mail.push(Mail {
            uid,
            flags: Vec::new(),
            modseq,
            date: 1_767_225_600 + i64::from(uid) * 60,
            raw,
            size: None,
            trouble: Trouble::None,
        });
        uid
    }

    pub fn mail(&mut self, name: &str, uid: u32) -> &mut Mail {
        let folder = self.folder(name);
        folder.mail.iter_mut().find(|m| m.uid == uid).unwrap()
    }

    pub fn flag(&mut self, name: &str, uid: u32, flag: &str, on: bool) {
        let modseq = self.change(name);
        let mail = self.mail(name, uid);
        mail.flags.retain(|f| !f.eq_ignore_ascii_case(flag));
        if on {
            mail.flags.push(flag.into());
        }
        mail.modseq = modseq;
    }

    pub fn expunge(&mut self, name: &str, uid: u32) {
        self.change(name);
        self.folder(name).mail.retain(|m| m.uid != uid);
    }

    /// Moves a message and returns its new UID.
    pub fn shift(&mut self, name: &str, uid: u32, target: &str) -> u32 {
        let mut mail = self.mail(name, uid).clone();
        self.expunge(name, uid);
        mail.modseq = self.change(target);
        let target = self.folder(target);
        mail.uid = target.next;
        target.next += 1;
        target.mail.push(mail);
        target.next - 1
    }

    /// Gives every message a new UID, as after a repair or a restored backup.
    pub fn renumber(&mut self, name: &str) {
        let modseq = self.change(name);
        let folder = self.folder(name);
        folder.validity += 100;
        for (n, mail) in folder.mail.iter_mut().enumerate() {
            mail.uid = n as u32 + 1;
            mail.modseq = modseq;
        }
        folder.next = folder.mail.len() as u32 + 1;
    }
}

/// The folder that a connection opened, as far as it was told.
struct Open {
    name: String,
    validity: u32,
    uids: Vec<u32>,
}

/// One connection. `cut` ends it after that many bytes were sent to the client.
pub struct Connection {
    server: Shared,
    input: Vec<u8>,
    output: VecDeque<u8>,
    open: Option<Open>,
    /// A command that is not complete, and the size of the literal that it waits for.
    waiting: Option<(String, String, Option<usize>)>,
    signed_in: bool,
    pub cut: Option<usize>,
    pub error: Option<crate::Error>,
    /// Ends the connection once a command that starts like this was carried out.
    pub cut_after: Option<&'static str>,
    /// Optional last line instead of the command result before a cutoff.
    pub cut_reply: Option<&'static str>,
    /// Replace one command's reply, keeping any server-side changes it made.
    pub replace_reply: Option<(&'static str, &'static str)>,
    pub chunk: usize,
    /// Bytes sent so far, so that a test can cut at each of them.
    pub sent: Rc<RefCell<usize>>,
}

impl Connection {
    pub fn new(server: &Shared) -> Self {
        let caps = server.borrow().caps.clone();
        Self {
            server: server.clone(),
            input: Vec::new(),
            output: format!("* OK [CAPABILITY {caps}] ready\r\n")
                .bytes()
                .collect(),
            open: None,
            waiting: None,
            signed_in: false,
            cut: None,
            error: None,
            cut_after: None,
            cut_reply: None,
            replace_reply: None,
            chunk: usize::MAX,
            sent: Rc::default(),
        }
    }

    fn say(&mut self, line: &str) {
        self.output.extend(line.as_bytes());
        self.output.extend(b"\r\n");
    }

    fn end(&mut self) {
        self.cut = Some(*self.sent.borrow() + self.output.len());
    }

    fn run(&mut self) {
        loop {
            let line = self.input.windows(2).position(|w| w == b"\r\n");
            let size = self.waiting.as_ref().and_then(|w| w.2);
            let Some(end) = size.or(line).filter(|end| self.input.len() >= end + 2) else {
                return;
            };
            let text: Vec<u8> = self.input.drain(..end + 2).collect();
            assert_eq!(&text[end..], b"\r\n");
            let text = String::from_utf8(text[..end].to_vec()).unwrap();
            let (tag, command) = match self.waiting.take() {
                Some((tag, head, Some(_))) => (tag, format!("{head}\"{text}\"")),
                Some((tag, head, None)) => (tag, format!("{head} {text}")),
                None => {
                    let (tag, command) = text.split_once(' ').unwrap();
                    (tag.to_owned(), command.to_owned())
                }
            };
            let literal = command.strip_suffix('}').and_then(|c| c.rsplit_once('{'));
            if let Some((head, size)) = literal {
                self.waiting = Some((tag, head.into(), Some(size.parse().unwrap())));
                self.say("+ go on");
            } else if command == "AUTHENTICATE PLAIN" {
                self.waiting = Some((tag, command, None));
                self.say("+ ");
            } else {
                self.command(&tag, &command);
            }
        }
    }

    fn command(&mut self, tag: &str, command: &str) {
        let shared = self.server.clone();
        let mut server = shared.borrow_mut();
        let secret = command.starts_with("AUTHENTICATE") || command.starts_with("LOGIN");
        let logged = if secret {
            command.split(' ').next().unwrap()
        } else {
            command
        };
        server.log.push(logged.into());
        match server.meanwhile.take() {
            Some((0, event)) => event(&mut server),
            Some((left, event)) => server.meanwhile = Some((left - 1, event)),
            None => {}
        }
        let start = self.output.len();
        let result = self.reply(&mut server, tag, command);
        if command == "NOOP" || command.starts_with("UID ") {
            self.report(&server);
        }
        self.say(&format!("{tag} {result}"));
        if let Some((prefix, reply)) = self.replace_reply
            && command.starts_with(prefix)
        {
            self.replace_reply = None;
            self.output.truncate(start);
            self.say(&reply.replace("{tag}", tag));
        }
        if self
            .cut_after
            .is_some_and(|start| command.starts_with(start))
        {
            self.output.clear();
            if let Some(reply) = self.cut_reply {
                self.say(reply);
            }
            self.end();
        }
    }

    /// Reports which messages others removed from the open folder or added to it.
    fn report(&mut self, server: &Server) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        let now = server
            .find(&open.name)
            .filter(|f| f.validity == open.validity);
        let now: Vec<u32> = now.iter().flat_map(|f| &f.mail).map(|m| m.uid).collect();
        for n in (0..open.uids.len()).rev() {
            if !now.contains(&open.uids[n]) {
                open.uids.remove(n);
                self.say(&format!("* {} EXPUNGE", n + 1));
            }
        }
        if now.len() > open.uids.len() {
            self.say(&format!("* {} EXISTS", now.len()));
            open.uids = now;
        }
        self.open = Some(open);
    }

    fn reply(&mut self, server: &mut Server, tag: &str, command: &str) -> String {
        let (verb, rest) = command.split_once(' ').unwrap_or((command, ""));
        if !self.signed_in && !["AUTHENTICATE", "CAPABILITY"].contains(&verb) {
            return "BAD sign in first".into();
        }
        match verb {
            "CAPABILITY" => {
                self.say(&format!("* CAPABILITY {}", server.caps));
                "OK done".into()
            }
            "AUTHENTICATE" => {
                assert_eq!(rest, "PLAIN AGFkYQBwdw==", "\\0ada\\0pw");
                self.signed_in = true;
                server.logins += 1;
                "OK signed in".into()
            }
            "NOOP" => "OK done".into(),
            "LOGOUT" => {
                self.say("* BYE see you");
                "OK done".into()
            }
            "LIST" => {
                assert!(rest.starts_with(r#""" "*""#));
                let special = server.has("SPECIAL-USE") || server.has("IMAP4rev2");
                for folder in server.folders.iter().filter(|f| f.listed) {
                    let flags = if special { folder.flags.as_str() } else { "" };
                    self.say(&format!(r#"* LIST ({flags}) "/" "{}""#, folder.name));
                }
                "OK done".into()
            }
            "CREATE" if rest == r#""Archive""# => {
                if server.find("Archive").is_some() {
                    return "NO [ALREADYEXISTS] present".into();
                }
                server.folders.push(Folder::new("Archive", "", 30));
                "OK created".into()
            }
            "STATUS" => {
                let name = rest.split('"').nth(1).unwrap();
                let Some(folder) = server.find(name) else {
                    return "NO [NONEXISTENT] no such folder".into();
                };
                if folder.refused {
                    return "NO [NOPERM] not yours".into();
                }
                if let Some(error) = folder.status_failure {
                    return error.into();
                }
                let unseen = folder.mail.iter().filter(|m| !m.has("\\Seen")).count();
                let modseq = if rest.contains("HIGHESTMODSEQ") {
                    assert!(server.has("CONDSTORE"));
                    format!(" HIGHESTMODSEQ {}", folder.modseq)
                } else {
                    String::new()
                };
                self.say(&format!(
                    "* STATUS \"{name}\" (MESSAGES {} UIDNEXT {} UIDVALIDITY {} UNSEEN {unseen}{modseq})",
                    folder.mail.len(),
                    folder.next,
                    folder.validity
                ));
                "OK done".into()
            }
            "SELECT" | "EXAMINE" => {
                self.open = None;
                let Some(folder) = server.find(rest.split('"').nth(1).unwrap()) else {
                    return "NO [NONEXISTENT] no such folder".into();
                };
                if folder.refused || (verb == "EXAMINE" && folder.deny_examine) {
                    return "NO [NOPERM] not yours".into();
                }
                self.open = Some(Open {
                    name: folder.name.clone(),
                    validity: folder.validity,
                    uids: folder.mail.iter().map(|m| m.uid).collect(),
                });
                if folder.counted {
                    self.say(&format!("* {} EXISTS", folder.mail.len()));
                }
                self.say(&format!("* OK [UIDVALIDITY {}] valid", folder.validity));
                self.say(&format!("* OK [UIDNEXT {}] next", folder.next));
                if let Some(flags) = &folder.permanent {
                    self.say(&format!("* OK [PERMANENTFLAGS ({flags})] lasting"));
                }
                if server.has("CONDSTORE") {
                    self.say(&format!("* OK [HIGHESTMODSEQ {}] changes", folder.modseq));
                }
                if verb == "SELECT" && !folder.read_only {
                    "OK [READ-WRITE] done".into()
                } else {
                    "OK [READ-ONLY] done".into()
                }
            }
            "UID" => self.by_uid(server, tag, rest),
            _ => panic!("unexpected command: {command}"),
        }
    }

    fn by_uid(&mut self, server: &mut Server, tag: &str, command: &str) -> String {
        let (verb, rest) = command.split_once(' ').unwrap();
        let open = self.open.as_ref().expect("a folder is open");
        let (name, validity) = (open.name.clone(), open.validity);
        let Some(folder) = server.find(&name).filter(|f| f.validity == validity) else {
            self.say("* BYE the folder was replaced");
            self.end();
            return "NO gone".into();
        };
        let second = server.has("IMAP4rev2");
        let mut mail = folder.mail.clone();
        let last = mail.last().map_or(0, |m| m.uid);
        let number = |s: &str| if s == "*" { last } else { s.parse().unwrap() };
        let within = |set: &str, uid: u32| {
            set.split(',').any(|range| {
                let (a, b) = range.split_once(':').unwrap_or((range, range));
                let (a, b): (u32, u32) = (number(a), number(b));
                (a.min(b)..=a.max(b)).contains(&uid)
            })
        };
        match verb {
            "SEARCH" => {
                if let Some(answer) = folder.search {
                    if answer.starts_with("* SEARCH ") {
                        self.say(answer);
                        return "OK truncated".into();
                    }
                    return answer.into();
                }
                let extended = rest.starts_with("RETURN (ALL) ");
                assert!(!extended || server.has("ESEARCH") || second);
                let keys = rest.trim_start_matches("RETURN (ALL) ").split(' ');
                let keys: Vec<&str> = keys.collect();
                for pair in keys.windows(2).filter(|pair| pair[0] == "UID") {
                    mail.retain(|m| within(pair[1], m.uid));
                }
                let code = limit(server, &mut mail);
                for key in keys {
                    match key {
                        "UNSEEN" => mail.retain(|m| !m.has("\\Seen")),
                        "FLAGGED" => mail.retain(|m| m.has("\\Flagged")),
                        "DELETED" => mail.retain(|m| m.has("\\Deleted")),
                        "ALL" | "UID" => {}
                        set => assert!(set.starts_with(|c: char| c.is_ascii_digit()), "{rest}"),
                    }
                }
                let hits: Vec<String> = mail.iter().map(|m| m.uid.to_string()).collect();
                if !extended {
                    self.say(&format!("* SEARCH {}", hits.join(" ")));
                } else if hits.is_empty() {
                    self.say(&format!("* ESEARCH (TAG \"{tag}\") UID"));
                } else {
                    let hits = hits.join(",");
                    self.say(&format!("* ESEARCH (TAG \"{tag}\") UID ALL {hits}"));
                }
                format!("OK {code}done")
            }
            "FETCH" => {
                let (set, items) = rest.split_once(' ').unwrap();
                mail.retain(|m| within(set, m.uid));
                let announced = server.caps.contains("MESSAGELIMIT=");
                let code = if announced {
                    limit(server, &mut mail)
                } else {
                    String::new()
                };
                if let Some((_, since)) = items.split_once("CHANGEDSINCE ") {
                    assert!(server.has("CONDSTORE"));
                    let since: u64 = since.trim_end_matches(')').parse().unwrap();
                    assert!(since > 0);
                    mail.retain(|m| m.modseq > since);
                }
                let mut refused = false;
                for m in mail {
                    match m.trouble {
                        Trouble::Disconnect
                            if items.contains("RFC822.SIZE") || items.contains("BODY.PEEK") =>
                        {
                            self.end();
                            return "OK never sent".into();
                        }
                        Trouble::Content if items.contains("BODY.PEEK[]") => refused = true,
                        Trouble::Everything => refused = true,
                        _ => {
                            self.fetched(&m, items);
                            if m.trouble == Trouble::Crash && items.contains("BODY.PEEK[]") {
                                self.output.truncate(self.output.len() - 20);
                                self.end();
                                return "OK never sent".into();
                            }
                        }
                    }
                }
                if refused {
                    "NO some messages could not be read".into()
                } else {
                    format!("OK {code}done")
                }
            }
            "STORE" => {
                let mut parts = rest.splitn(3, ' ');
                let uid: u32 = parts.next().unwrap().parse().unwrap();
                let on = match parts.next().unwrap() {
                    "+FLAGS" => true,
                    "-FLAGS" => false,
                    other => panic!("{other}"),
                };
                let flag = parts.next().unwrap().trim_matches(['(', ')']);
                assert!(!folder.read_only);
                if mail.iter().any(|m| m.uid == uid) {
                    if !server.fake_flags {
                        server.flag(&name, uid, flag, on);
                    }
                    let flags = server.mail(&name, uid).flags.join(" ");
                    self.say(&format!("* 1 FETCH (FLAGS ({flags}) UID {uid})"));
                }
                "OK done".into()
            }
            "MOVE" => {
                assert!(server.has("MOVE") || second);
                let (uid, target) = rest.split_once(' ').unwrap();
                let uid: u32 = uid.parse().unwrap();
                let target = target.trim_matches('"');
                if server.fake_moves || !mail.iter().any(|m| m.uid == uid) {
                    return "OK done".into();
                }
                let new = server.shift(&name, uid, target);
                if !server.silent_moves {
                    let validity = server.folder(target).validity;
                    self.say(&format!("* OK [COPYUID {validity} {uid} {new}] moved"));
                }
                "OK done".into()
            }
            _ => panic!("unexpected command: UID {command}"),
        }
    }

    fn fetched(&mut self, m: &Mail, items: &str) {
        let mut line = format!("* 1 FETCH (UID {}", m.uid);
        if items.contains("FLAGS") {
            line += &format!(" FLAGS ({})", m.flags.join(" "));
        }
        if items.contains("INTERNALDATE") {
            line += &format!(" INTERNALDATE \"{}\"", date(m.date));
        }
        if items.contains("RFC822.SIZE") {
            line += &format!(" RFC822.SIZE {}", m.size.unwrap_or(m.raw.len() as u64));
        }
        self.output.extend(line.as_bytes());
        let text = String::from_utf8_lossy(&m.raw).into_owned();
        let head = text.split_inclusive("\r\n\r\n").next().unwrap();
        let section = if items.contains("BODY.PEEK[]") {
            Some(("BODY[]", m.raw.clone()))
        } else if items.contains("BODY.PEEK[HEADER]") {
            Some(("BODY[HEADER]", head.into()))
        } else if items.contains("(MESSAGE-ID)") {
            let mut fields = String::new();
            let mut selected = false;
            for line in head.lines().take_while(|line| !line.is_empty()) {
                if !line.starts_with([' ', '\t']) {
                    selected = line
                        .split_once(':')
                        .is_some_and(|(name, _)| name.eq_ignore_ascii_case("Message-ID"));
                }
                if selected {
                    fields.push_str(line);
                    fields.push_str("\r\n");
                }
            }
            fields.push_str("\r\n");
            Some(("BODY[HEADER.FIELDS (MESSAGE-ID)]", fields.into()))
        } else {
            None
        };
        if let Some((name, data)) = section {
            let start = format!(" {name} {{{}}}\r\n", data.len());
            self.output.extend(start.as_bytes());
            self.output.extend(data);
        }
        self.say(")");
    }
}

/// Keeps only the newest messages if the server has a limit. Returns the code that says
/// where it stopped, unless the server keeps that to itself.
fn limit(server: &Server, mail: &mut Vec<Mail>) -> String {
    let extra = mail.len().saturating_sub(server.limit);
    if server.limit == 0 || extra == 0 {
        return String::new();
    }
    mail.drain(..extra);
    if server.caps.contains("MESSAGELIMIT=") {
        format!("[MESSAGELIMIT {} {}] ", server.limit, mail[0].uid)
    } else {
        String::new()
    }
}

fn date(at: i64) -> String {
    let at = time::OffsetDateTime::from_unix_timestamp(at).unwrap();
    let month = at.month().to_string();
    format!(
        "{:2}-{}-{} {:02}:{:02}:{:02} +0000",
        at.day(),
        &month[..3],
        at.year(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

impl Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let sent = *self.sent.borrow();
        let left = self.cut.map_or(usize::MAX, |cut| cut.saturating_sub(sent));
        if left == 0 {
            return self.error.map_or(Ok(0), |e| Err(io::Error::other(e)));
        }
        assert!(!self.output.is_empty(), "both sides wait for each other");
        let count = [buffer.len(), self.output.len(), left, self.chunk];
        let count = count.into_iter().min().unwrap();
        for (to, from) in buffer.iter_mut().zip(self.output.drain(..count)) {
            *to = from;
        }
        *self.sent.borrow_mut() += count;
        Ok(count)
    }
}

impl Write for Connection {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cut.is_some_and(|cut| *self.sent.borrow() >= cut) {
            let broken = io::ErrorKind::BrokenPipe.into();
            return Err(self.error.map_or(broken, io::Error::other));
        }
        self.input.extend_from_slice(bytes);
        self.run();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
