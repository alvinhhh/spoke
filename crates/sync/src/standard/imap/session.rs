//! One signed-in connection and the commands that this client uses.
use super::{
    NAME_BYTES,
    folders::{self, Listed},
    uids::Uids,
    wire::{Kind, Response, Status, Value, Wire},
};
use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Write},
};
use time::{OffsetDateTime, macros::format_description};
use zeroize::Zeroizing;

/// Commands sent without waiting for each result. Few enough that the results fit
/// the buffers of the connection while nobody reads them.
const PIPELINE: usize = 50;
/// Used when a server asks for a pause without saying how long.
const PAUSE: u64 = 60;

/// What the server offers. An extension is only used if it is listed here.
#[derive(Clone, Copy, Debug, Default)]
struct Caps {
    supported: bool,
    /// Folder names are UTF-8 instead of modified UTF-7.
    unicode: bool,
    plain: bool,
    initial_response: bool,
    login_disabled: bool,
    id: bool,
    condstore: bool,
    esearch: bool,
    special_use: bool,
    moves: bool,
}

impl Caps {
    fn read(names: &[Value]) -> Self {
        let has = |name: &str| names.iter().any(|v| v.is(name));
        // A server that also offers IMAP4rev1 follows it until told otherwise, so the
        // extensions that IMAP4rev2 includes count only if it is the sole version.
        let second = has("IMAP4rev2") && !has("IMAP4rev1");
        Self {
            supported: second || has("IMAP4rev1"),
            unicode: second,
            plain: has("AUTH=PLAIN"),
            initial_response: second || has("SASL-IR"),
            login_disabled: has("LOGINDISABLED"),
            id: has("ID"),
            condstore: has("CONDSTORE") || has("QRESYNC"),
            esearch: second || has("ESEARCH"),
            special_use: has("SPECIAL-USE") && (second || has("LIST-EXTENDED")),
            moves: second || has("MOVE"),
        }
    }
}

/// The state of a folder that shows whether it has to be opened again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Mark {
    pub validity: u32,
    pub messages: u32,
    pub next: u32,
    pub unseen: u32,
    pub modseq: u64,
}

#[derive(Debug, Default)]
pub(super) struct Selected {
    pub validity: u32,
    /// Zero if the server did not say.
    pub next: u32,
    /// Zero if the folder does not record changes.
    pub modseq: u64,
    pub writable: bool,
    /// Flags that last, or `None` if the server did not list them.
    pub permanent: Option<Vec<String>>,
}

/// What a FETCH response says about one message.
#[derive(Debug, Default)]
pub(super) struct Item {
    pub uid: u32,
    pub flags: Option<Vec<String>>,
    pub date: Option<i64>,
    pub size: Option<u64>,
    pub body: Option<Vec<u8>>,
}

pub(super) enum Part<'a> {
    Text(&'a str),
    /// A string that needs quotes, or a literal that the server has to ask for.
    Name(&'a str),
    /// A line that the server has to ask for.
    Answer(&'a str),
}
use Part::{Answer, Name, Text};

pub(super) struct Session<S> {
    wire: Wire<S>,
    tag: u32,
    caps: Option<Caps>,
    /// Messages in the open folder, kept current from what the server reports.
    pub exists: u32,
    /// The highest UID that the last command did not get to. A server can limit how many
    /// messages a command looks at, and then starts with the newest (RFC 9738).
    pub rest: Option<u32>,
    /// A command ended without a result, so the connection cannot be used any more.
    pub lost: bool,
}

fn quotable(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' '..=b'~'))
}

fn quote(line: &mut Vec<u8>, text: &str) {
    line.push(b'"');
    for byte in text.bytes() {
        if matches!(byte, b'"' | b'\\') {
            line.push(b'\\');
        }
        line.push(byte);
    }
    line.push(b'"');
}

/// The reason for a refusal. `other` stands for a server that gives none.
fn refusal(status: &Status, other: Error) -> Error {
    if status.kind == Kind::Bad {
        return Error::Protocol;
    }
    let code = status.code.first().and_then(Value::text).unwrap_or("");
    match code.to_ascii_uppercase().as_str() {
        "AUTHENTICATIONFAILED" | "AUTHORIZATIONFAILED" | "EXPIRED" => Error::Unauthorized,
        "NOPERM" | "CONTACTADMIN" | "PRIVACYREQUIRED" | "OVERQUOTA" => Error::Forbidden,
        "NONEXISTENT" => Error::NotFound,
        "CANNOT" | "TRYCREATE" => Error::Unsupported,
        "EXPUNGEISSUED" => Error::Conflict,
        "THROTTLED" => Error::RateLimited { retry_after: PAUSE },
        "UNAVAILABLE" | "INUSE" | "SERVERBUG" | "CORRUPTION" => Error::Server,
        "CLIENTBUG" => Error::Protocol,
        _ => other,
    }
}

pub(super) fn accept(status: Status, other: Error) -> Result<Status> {
    match status.kind {
        Kind::Ok => Ok(status),
        _ => Err(refusal(&status, other)),
    }
}

/// Authentication and command refusals do not establish source disappearance.
pub(super) fn unconfirmed(error: Error) -> Error {
    match error {
        Error::NotFound => Error::Server,
        other => other,
    }
}

impl<S: Read + Write> Session<S> {
    /// Reads the greeting and signs in. PLAIN is preferred, as RFC 9051 asks.
    pub fn start(io: impl Into<super::Endpoint<S>>, username: &str, secret: &str) -> Result<Self> {
        let unusable = |s: &str| s.is_empty() || s.contains(char::is_control);
        if unusable(username) || unusable(secret) {
            return Err(Error::Invalid);
        }
        let endpoint = io.into();
        let (io, greeting) = endpoint.stream.begin();
        let mut session = Self {
            wire: Wire::new(io),
            tag: 0,
            caps: None,
            exists: 0,
            rest: None,
            lost: false,
        };
        // After STARTTLS there is no second greeting. Start with empty
        // capabilities so sign-in uses only the encrypted server response.
        if greeting {
            match session.receive()? {
                Response::Status(s) if s.kind == Kind::Ok => {}
                Response::Status(s) if s.kind == Kind::Bye => {
                    return Err(refusal(&s, Error::Server));
                }
                // PREAUTH would open a mailbox without checking whose it is.
                _ => return Err(Error::Protocol),
            }
        }
        session.sign_in(username, secret)?;
        let caps = session.capabilities()?;
        if endpoint.netease && caps.id {
            // NetEase requests identification after login. RFC 2971 permits
            // just the product name. A refusal leaves the session usable.
            let status = session.run(&[Text(r#"ID ("name" "Spoke")"#)], |_| Ok(()))?;
            if !matches!(status.kind, Kind::Ok | Kind::No | Kind::Bad) {
                return Err(Error::Protocol);
            }
        }
        Ok(session)
    }

    fn sign_in(&mut self, username: &str, secret: &str) -> Result<()> {
        let caps = self.capabilities()?;
        // They can change with the sign-in, so the server has to list them again.
        self.caps = None;
        let status = if caps.plain {
            let mut plain = Zeroizing::new(Vec::with_capacity(username.len() + secret.len() + 2));
            for part in [username, secret] {
                plain.push(0);
                plain.extend_from_slice(part.as_bytes());
            }
            let mut encoded = Zeroizing::new(vec![0; plain.len().div_ceil(3) * 4]);
            STANDARD
                .encode_slice(plain.as_slice(), encoded.as_mut_slice())
                .map_err(|_| Error::Invalid)?;
            let encoded = std::str::from_utf8(&encoded).map_err(|_| Error::Invalid)?;
            if caps.initial_response {
                self.run(&[Text("AUTHENTICATE PLAIN "), Text(encoded)], |_| Ok(()))
            } else {
                self.run(&[Text("AUTHENTICATE PLAIN"), Answer(encoded)], |_| Ok(()))
            }
        } else if caps.login_disabled {
            return Err(Error::Unsupported);
        } else {
            let command = [Text("LOGIN "), Name(username), Text(" "), Name(secret)];
            self.run(&command, |_| Ok(()))
        }?;
        if status.code("LIMIT").is_some() {
            return Err(Error::RateLimited { retry_after: PAUSE });
        }
        accept(status, Error::Unauthorized).map(drop)
    }

    fn capabilities(&mut self) -> Result<Caps> {
        if self.caps.is_none() {
            let status = self.run(&[Text("CAPABILITY")], |_| Ok(()))?;
            accept(status, Error::Server)?;
        }
        match self.caps {
            Some(caps) if caps.supported => Ok(caps),
            Some(_) => Err(Error::Unsupported),
            None => Err(Error::Protocol),
        }
    }

    pub fn can_move(&self) -> bool {
        self.caps.is_some_and(|c| c.moves)
    }

    /// Reads one response and remembers what applies to the whole session.
    fn receive(&mut self) -> Result<Response> {
        let response = self.wire.response()?;
        match &response {
            Response::Status(s) | Response::Done(_, s) => {
                if let Some(names) = s.code("CAPABILITY") {
                    self.caps = Some(Caps::read(names));
                }
                // Everything before this belonged to the folder that was open.
                if s.code("CLOSED").is_some() {
                    self.exists = 0;
                }
                if let Some([_, uid]) = s.code("MESSAGELIMIT") {
                    let uid: u32 = uid.number().ok_or(Error::Protocol)?;
                    self.rest = uid.checked_sub(1).filter(|&uid| uid > 0);
                }
            }
            Response::Data(v) if v[0].is("CAPABILITY") => {
                self.caps = Some(Caps::read(&v[1..]));
            }
            Response::Data(v) if v.get(1).is_some_and(|v| v.is("EXISTS")) => {
                self.exists = v[0].number().ok_or(Error::Protocol)?;
            }
            Response::Data(v) if v.get(1).is_some_and(|v| v.is("EXPUNGE")) => {
                self.exists = self.exists.saturating_sub(1);
            }
            _ => {}
        }
        Ok(response)
    }

    fn next_tag(&mut self) -> String {
        self.tag += 1;
        format!("S{}", self.tag)
    }

    /// Runs one command and returns its result, which can be a refusal. An error means
    /// that the connection is unusable and that the result is unknown.
    fn run(
        &mut self,
        parts: &[Part<'_>],
        each: impl FnMut(Response) -> Result<()>,
    ) -> Result<Status> {
        self.rest = None;
        let status = self.converse(parts, each);
        self.lost |= status.is_err();
        status
    }

    fn converse(
        &mut self,
        parts: &[Part<'_>],
        mut each: impl FnMut(Response) -> Result<()>,
    ) -> Result<Status> {
        let tag = self.next_tag();
        // Room for the credentials, so that growing the line leaves no copy of them.
        let room = parts
            .iter()
            .map(|(Text(s) | Name(s) | Answer(s))| 2 * s.len() + 16);
        let mut line = Zeroizing::new(Vec::with_capacity(tag.len() + 16 + room.sum::<usize>()));
        line.extend_from_slice(tag.as_bytes());
        line.push(b' ');
        for part in parts {
            let answer = match part {
                Text(text) => {
                    line.extend_from_slice(text.as_bytes());
                    continue;
                }
                Name(name) if quotable(name) => {
                    quote(&mut line, name);
                    continue;
                }
                Name(name) => {
                    line.extend_from_slice(format!("{{{}}}", name.len()).as_bytes());
                    name
                }
                Answer(answer) => answer,
            };
            line.extend_from_slice(b"\r\n");
            self.wire.send(&line)?;
            line.clear();
            loop {
                match self.receive()? {
                    Response::Continue => break,
                    Response::Done(t, status) if t == tag.as_bytes() => return Ok(status),
                    Response::Done(..) => return Err(Error::Protocol),
                    other => each(other)?,
                }
            }
            line.extend_from_slice(answer.as_bytes());
        }
        line.extend_from_slice(b"\r\n");
        self.wire.send(&line)?;
        loop {
            match self.receive()? {
                Response::Done(t, status) if t == tag.as_bytes() => return Ok(status),
                Response::Done(..) | Response::Continue => return Err(Error::Protocol),
                other => each(other)?,
            }
        }
    }

    pub fn list(&mut self) -> Result<Vec<Listed>> {
        self.list_with_coverage().map(|(folders, _)| folders)
    }

    /// Sync can use partial results. Creating a missing folder requires a complete list.
    pub fn list_with_coverage(&mut self) -> Result<(Vec<Listed>, bool)> {
        let caps = self.capabilities()?;
        let plain = r#"LIST "" "*""#;
        let extended = r#"LIST "" "*" RETURN (SPECIAL-USE)"#;
        let mut found = Vec::new();
        for command in [extended, plain] {
            if command == extended && !caps.special_use {
                continue;
            }
            found.clear();
            let mut complete = !caps.special_use || command == extended;
            let status = self.run(&[Text(command)], |response| {
                if let Response::Data(v) = response
                    && v[0].is("LIST")
                {
                    if let Some(item) = folders::listed(&v[1..], caps.unicode) {
                        found.push(item);
                    } else {
                        complete = false;
                    }
                }
                Ok(())
            })?;
            if status.kind == Kind::Ok || command == plain {
                accept(status, Error::Server)?;
                return Ok((found, complete));
            }
        }
        Err(Error::Protocol)
    }

    pub fn create_archive(&mut self) -> Result<()> {
        let status = self.run(&[Text(r#"CREATE "Archive""#)], |_| Ok(()))?;
        // Another client may have created it since LIST. The caller lists again.
        if status.kind == Kind::No
            && status
                .code
                .first()
                .is_some_and(|code| code.is("ALREADYEXISTS"))
        {
            return Ok(());
        }
        accept(status, Error::Unsupported).map(drop)
    }

    /// Asks for the state of many folders at once. Only the explicit
    /// NONEXISTENT response code proves a missing mailbox. A plain NO
    /// can report temporary loss of access, even for an unlisted folder.
    pub fn marks(&mut self, names: &[&str]) -> Result<Vec<Result<Mark>>> {
        let modseq = self.capabilities()?.condstore;
        let items = if modseq {
            " (UIDVALIDITY MESSAGES UIDNEXT UNSEEN HIGHESTMODSEQ)"
        } else {
            " (UIDVALIDITY MESSAGES UIDNEXT UNSEEN)"
        };
        let mut out: Vec<Result<Mark>> = names.iter().map(|_| Err(Error::Protocol)).collect();
        let (quoted, literal): (Vec<usize>, Vec<usize>) =
            (0..names.len()).partition(|&i| quotable(names[i]));
        for i in literal {
            let mut mark = None;
            let status = self.run(&[Text("STATUS "), Name(names[i]), Text(items)], |r| {
                mark = mark.or(state(&r)
                    .filter(|(name, _)| name == names[i])
                    .map(|(_, mark)| mark));
                Ok(())
            })?;
            out[i] = accept(status, Error::Server).and_then(|_| mark.ok_or(Error::Protocol));
        }
        for chunk in quoted.chunks(PIPELINE) {
            let mut waiting = HashMap::new();
            let mut lines = Vec::new();
            for &i in chunk {
                let tag = self.next_tag();
                lines.extend_from_slice(tag.as_bytes());
                lines.extend_from_slice(b" STATUS ");
                quote(&mut lines, names[i]);
                lines.extend_from_slice(items.as_bytes());
                lines.extend_from_slice(b"\r\n");
                waiting.insert(tag.into_bytes(), i);
            }
            self.wire.send(&lines)?;
            while !waiting.is_empty() {
                match self.receive()? {
                    Response::Done(tag, status) => {
                        let i = waiting.remove(&tag).ok_or(Error::Protocol)?;
                        if let Err(e) = accept(status, Error::Server) {
                            out[i] = Err(e);
                        }
                    }
                    Response::Continue => return Err(Error::Protocol),
                    // Match by name only while the command is outstanding. Late
                    // data must not replace a completed result or refusal.
                    other => {
                        if let Some((name, mark)) = state(&other)
                            && let Some(&i) = waiting.values().find(|&&i| names[i] == name)
                        {
                            out[i] = Ok(mark);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Opens a folder. Without `write` the server refuses every change to it. The inner
    /// error is a refusal, after which the connection can still be used.
    pub fn open(&mut self, name: &str, write: bool) -> Result<Result<Selected>> {
        self.exists = 0;
        let mut now = Selected::default();
        let (mut sticky, mut counted) = (true, false);
        let command = if write { "SELECT " } else { "EXAMINE " };
        let status = self.run(&[Text(command), Name(name)], |response| {
            let status = match response {
                Response::Status(status) => status,
                Response::Data(v) => {
                    counted |= v.get(1).is_some_and(|v| v.is("EXISTS"));
                    return Ok(());
                }
                _ => return Ok(()),
            };
            let number = |name| status.code(name)?.first()?.number::<u64>();
            let small = |name| number(name).and_then(|n| u32::try_from(n).ok());
            if status.code("CLOSED").is_some() {
                now = Selected::default();
                counted = false;
            }
            now.validity = small("UIDVALIDITY").unwrap_or(now.validity);
            now.next = small("UIDNEXT").unwrap_or(now.next);
            now.modseq = number("HIGHESTMODSEQ").unwrap_or(now.modseq);
            sticky &= status.code("UIDNOTSTICKY").is_none();
            if let Some(flags) = status.code("PERMANENTFLAGS") {
                now.permanent = flags.first().map(|f| texts(f.list()));
            }
            Ok(())
        })?;
        // Only an explicit NONEXISTENT means removal. Servers can refuse
        // access to an existing folder with an unqualified NO.
        let inbox = name == folders::INBOX;
        let status = match accept(
            status,
            if inbox {
                Error::Server
            } else {
                Error::Forbidden
            },
        ) {
            Ok(status) => status,
            Err(e) => return Ok(Err(e)),
        };
        // A folder of unknown size must not look empty.
        if !counted {
            return Ok(Err(Error::Protocol));
        }
        now.writable = write && status.code("READ-ONLY").is_none();
        // Without lasting UIDs no message could be found again.
        if now.validity == 0 || !sticky {
            return Ok(Err(Error::Unsupported));
        }
        Ok(Ok(now))
    }

    /// Lets the server report changes that it held back.
    pub fn settle(&mut self) -> Result<()> {
        let status = self.run(&[Text("NOOP")], |_| Ok(()))?;
        accept(status, Error::Server).map(drop)
    }

    /// Up to which UID the last command has to be repeated, if the server only looked at
    /// the newest messages. `last` is the highest UID that it was asked for.
    fn older(&self, last: Option<u32>) -> Result<Option<u32>> {
        match (self.rest, last) {
            (Some(rest), Some(last)) if rest >= last => Err(Error::Protocol),
            (rest, _) => Ok(rest),
        }
    }

    pub fn search(&mut self, criteria: &str) -> Result<Uids> {
        let extended = self.capabilities()?.esearch;
        let options = if extended { "RETURN (ALL) " } else { "" };
        let mut found = Uids::default();
        let mut last = None;
        loop {
            let within = last.map_or(String::new(), |last| format!("UID 1:{last} "));
            let command = format!("UID SEARCH {options}{within}{criteria}");
            let tag = format!("S{}", self.tag + 1);
            let status = self.run(&[Text(&command)], |response| {
                match response {
                    Response::Numbers(uids) => found.extend(uids),
                    Response::Data(v) if v[0].is("ESEARCH") => {
                        if let Some(uids) = extended_result(&v[1..], &tag)? {
                            found = found.or(&uids);
                        }
                    }
                    _ => {}
                }
                Ok(())
            })?;
            accept(status, Error::Server)?;
            last = self.older(last)?;
            if last.is_none() {
                return Ok(found);
            }
        }
    }

    /// Lists the messages between two UIDs that exist, or only those that changed after
    /// `modseq` if that is not zero.
    pub fn existing(&mut self, first: u32, last: u32, modseq: u64) -> Result<Uids> {
        let mut found = Vec::new();
        self.scan_flags(first, last, modseq, |item| found.push(item.uid))?;
        Ok(found.into_iter().collect())
    }

    /// Process flags one response at a time, following server message limits.
    pub fn scan_flags(
        &mut self,
        first: u32,
        last: u32,
        modseq: u64,
        mut each: impl FnMut(Item),
    ) -> Result<()> {
        let mut query = "(UID FLAGS)".to_owned();
        if modseq > 0 {
            query += &format!(" (CHANGEDSINCE {modseq})");
        }
        let mut last = Some(last);
        while let Some(end) = last.filter(|&end| end >= first) {
            let mut lowest = None;
            let status = self.fetch(&format!("{first}:{end}"), &query, 0, |item| {
                if (first..=end).contains(&item.uid) && item.flags.is_some() {
                    lowest = Some(lowest.unwrap_or(end).min(item.uid));
                }
                each(item);
                Ok(())
            })?;
            accept(status, Error::Server)?;
            last = self.older(last)?;
            // Some servers silently return only the newest results. A full
            // scan expects the first UID, but CHANGEDSINCE need not return it.
            if modseq == 0 && last.is_none() {
                last = lowest.filter(|&uid| uid > first).map(|uid| uid - 1);
            }
        }
        Ok(())
    }

    /// Fetches items by UID. Messages that do not exist are left out by the server.
    /// `keep` limits the size of each body, larger ones count as missing.
    pub fn fetch(
        &mut self,
        set: &str,
        items: &str,
        keep: usize,
        mut each: impl FnMut(Item) -> Result<()>,
    ) -> Result<Status> {
        let command = format!("UID FETCH {set} {items}");
        let body = requested_body(items);
        self.wire.keep = keep.max(NAME_BYTES);
        let status = self.run(&[Text(&command)], |response| {
            if let Some(item) = item(response, body.as_deref(), false)? {
                each(item)?;
            }
            Ok(())
        });
        self.wire.keep = NAME_BYTES;
        status
    }

    /// A malformed FETCH must not look like a vanished UID. Require a single
    /// unambiguous answer for this UID, allowing updates for other UIDs.
    pub fn source(&mut self, uid: u32, header: bool) -> Result<Option<Item>> {
        let fields = if header {
            "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])"
        } else {
            "(UID FLAGS)"
        };
        let command = format!("UID FETCH {uid} {fields}");
        let body = requested_body(fields);
        let mut found = None;
        let status = self.run(&[Text(&command)], |response| {
            match &response {
                Response::Data(v) if v.get(1).is_some_and(|v| v.is("FETCH")) => {}
                Response::Status(s)
                    if s.kind != Kind::Ok
                        || s.code("CLOSED").is_some()
                        || s.code("UIDVALIDITY").is_some() =>
                {
                    return Err(Error::Protocol);
                }
                _ => return Ok(()),
            }
            let got = item(response, body.as_deref(), true)?.ok_or(Error::Protocol)?;
            if got.uid == uid {
                if got.flags.is_none() || found.is_some() {
                    return Err(Error::Protocol);
                }
                found = Some(got);
            }
            Ok(())
        })?;
        if self.rest.is_some() || status.code("MESSAGELIMIT").is_some() {
            return Err(Error::Server);
        }
        // A refused FETCH does not establish that the source is gone.
        accept(status, Error::Server).map_err(unconfirmed)?;
        Ok(found)
    }

    /// Changes flags and returns the result with the flags that the server reported.
    pub fn store(&mut self, uid: u32, change: &str) -> Result<(Status, Option<Vec<String>>)> {
        let command = format!("UID STORE {uid} {change}");
        let mut flags = None;
        let status = self.run(&[Text(&command)], |response| {
            if let Some(item) = item(response, None, false)?.filter(|item| item.uid == uid) {
                flags = item.flags.or(flags.take());
            }
            Ok(())
        })?;
        Ok((status, flags))
    }

    /// Moves one message. The second value is its new UIDVALIDITY and UID, if the
    /// server confirmed exactly this message.
    pub fn relocate(&mut self, uid: u32, name: &str) -> Result<(Status, Option<(u32, u32)>)> {
        let command = format!("UID MOVE {uid} ");
        let mut copied = None;
        let mut expunged = false;
        let mut record = |status: &Status| -> Result<()> {
            if status.code("COPYUID").is_some() {
                let new = copy(status, uid).ok_or(Error::Protocol)?;
                if status.kind != Kind::Ok || copied.is_some_and(|previous| previous != new) {
                    return Err(Error::Protocol);
                }
                copied = Some(new);
            }
            Ok(())
        };
        let status = self.run(&[Text(&command), Name(name)], |response| {
            match response {
                Response::Status(status) => record(&status)?,
                Response::Data(v) => expunged |= v.get(1).is_some_and(|v| v.is("EXPUNGE")),
                _ => {}
            }
            Ok(())
        })?;
        // Some servers send the code at the end instead.
        record(&status)?;
        // A partial move can leave a copy even if the command failed.
        if status.kind != Kind::Ok && (copied.is_some() || expunged) {
            return Err(Error::Ambiguous);
        }
        Ok((status, copied))
    }

    /// Signs out. The work is done, so a failure no longer matters.
    pub fn close(mut self) {
        let _ = self.run(&[Text("LOGOUT")], |_| Ok(()));
    }
}

fn texts(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(Value::text)
        .map(str::to_owned)
        .collect()
}

/// Reads `STATUS name (item value ...)`.
fn state(response: &Response) -> Option<(String, Mark)> {
    let Response::Data(values) = response else {
        return None;
    };
    let [first, name, items] = values.as_slice() else {
        return None;
    };
    if !first.is("STATUS") {
        return None;
    }
    let (pairs, remainder) = items.list().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let number = |name: &str| pairs.iter().find(|p| p[0].is(name))?[1].number::<u64>();
    let small = |name: &str| number(name).and_then(|n| u32::try_from(n).ok());
    let mark = Mark {
        validity: small("UIDVALIDITY")?,
        messages: small("MESSAGES")?,
        next: small("UIDNEXT").unwrap_or_default(),
        unseen: small("UNSEEN").unwrap_or_default(),
        modseq: number("HIGHESTMODSEQ").unwrap_or_default(),
    };
    Some((folders::canonical(name.text()?), mark))
}

/// Reads the result of an extended search. `None` means that it is not for `tag`.
fn extended_result(mut values: &[Value], tag: &str) -> Result<Option<Uids>> {
    if let Some((Value::List(about), rest)) = values.split_first() {
        let ours = matches!(about.as_slice(), [name, of]
            if name.is("TAG") && of.text().is_some_and(|t| t.eq_ignore_ascii_case(tag)));
        if !ours {
            return Ok(None);
        }
        values = rest;
    }
    if values.is_empty() {
        return Ok(Some(Uids::default()));
    }
    // Without this word the numbers would be positions, not UIDs.
    let Some((_, values)) = values.split_first().filter(|(v, _)| v.is("UID")) else {
        return Err(Error::Protocol);
    };
    match values.chunks(2).find(|pair| pair[0].is("ALL")) {
        None => Ok(Some(Uids::default())),
        Some(pair) => pair
            .get(1)
            .and_then(Value::text)
            .and_then(Uids::parse)
            .map(Some)
            .ok_or(Error::Protocol),
    }
}

/// Reads `COPYUID validity source target`, but only for exactly this message.
fn copy(status: &Status, uid: u32) -> Option<(u32, u32)> {
    let [validity, source, target] = status.code("COPYUID")? else {
        return None;
    };
    let one = |v: &Value| v.number::<u32>().filter(|&n| n > 0);
    (one(source) == Some(uid)).then_some((one(validity)?, one(target)?))
}

/// We request at most one section. The response omits PEEK and must identify
/// that exact section, so a header or byte range cannot stand in for BODY[].
fn requested_body(fields: &str) -> Option<String> {
    let (_, rest) = fields.split_once("BODY.PEEK[")?;
    let (section, _) = rest.split_once(']')?;
    Some(format!("BODY[{section}]"))
}

fn item(response: Response, body: Option<&str>, strict: bool) -> Result<Option<Item>> {
    let Response::Data(mut values) = response else {
        return Ok(None);
    };
    if !values.get(1).is_some_and(|v| v.is("FETCH")) {
        return Ok(None);
    }
    if values.len() != 3 || values[0].number::<u32>().is_none_or(|n| n == 0) {
        return Err(Error::Protocol);
    }
    let Some(Value::List(list)) = values.pop() else {
        return Err(Error::Protocol);
    };
    let mut item = Item::default();
    // NIL and oversized literals still consume the one allowed body field.
    let mut seen_body = false;
    let mut list = list.into_iter();
    while let Some(name) = list.next() {
        if !matches!(name, Value::Atom(_)) {
            return Err(Error::Protocol);
        }
        let name = name.text().ok_or(Error::Protocol)?.to_ascii_uppercase();
        let value = list.next().ok_or(Error::Protocol)?;
        match name.as_str() {
            "UID" if item.uid != 0 => return Err(Error::Protocol),
            "UID" => {
                item.uid = value.number().filter(|&n| n > 0).ok_or(Error::Protocol)?;
            }
            "FLAGS" if item.flags.is_some() => return Err(Error::Protocol),
            "FLAGS" => {
                let Value::List(flags) = value else {
                    return Err(Error::Protocol);
                };
                let mut names = Vec::with_capacity(flags.len());
                for flag in flags {
                    let Value::Atom(bytes) = flag else {
                        return Err(Error::Protocol);
                    };
                    names.push(String::from_utf8(bytes).map_err(|_| Error::Protocol)?);
                }
                item.flags = Some(names);
            }
            "INTERNALDATE" => item.date = value.text().and_then(date),
            "RFC822.SIZE" => item.size = value.number(),
            _ if name.starts_with("BODY[") || name.starts_with("BODY.PEEK[") => {
                if seen_body || body != Some(name.as_str()) {
                    return Err(Error::Protocol);
                }
                seen_body = true;
                match value {
                    Value::Text(data) => item.body = Some(data),
                    Value::Skipped if !strict => {}
                    v if !strict && v.is("NIL") => {}
                    _ => return Err(Error::Protocol),
                }
            }
            _ => {}
        }
    }
    if item.uid == 0 && seen_body {
        return Err(Error::Protocol);
    }
    // Unsolicited FLAGS updates can have just a sequence number.
    Ok((item.uid > 0).then_some(item))
}

/// Reads a date such as `17-Jul-1996 02:44:25 -0700`. A short day starts with a space.
fn date(text: &str) -> Option<i64> {
    let text = text.trim();
    let zero = if text.as_bytes().get(1) == Some(&b'-') {
        "0"
    } else {
        ""
    };
    let format = format_description!(
        "[day]-[month repr:short case_sensitive:false]-[year] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]"
    );
    let date = OffsetDateTime::parse(&format!("{zero}{text}"), format).ok()?;
    Some(date.unix_timestamp())
}

#[test]
fn ordinary_fetch_requires_one_valid_list_when_flags_are_present() {
    fn parse(line: &[u8]) -> Result<Option<Item>> {
        item(Wire::new(line).response()?, None, false)
    }

    for line in [
        &b"* 1 FETCH (UID 7 FLAGS () flags (\\Deleted))\r\n"[..],
        b"* 1 FETCH (UID 7 FLAGS NIL)\r\n",
        b"* 1 FETCH (UID 7 FLAGS (\\Deleted (\\Seen)))\r\n",
        b"* 1 FETCH (UID 7 FLAGS (\"keyword\"))\r\n",
        b"* 1 FETCH (UID 7 FLAGS (\\Seen \xff))\r\n",
    ] {
        assert!(matches!(parse(line), Err(Error::Protocol)), "{line:?}");
    }

    assert!(parse(b"* 1 FETCH (FLAGS (\\Seen))\r\n").unwrap().is_none());
    let update = parse(b"* 1 FETCH (MODSEQ (42) FLAGS (\\Seen $Label1) UID 7)\r\n")
        .unwrap()
        .unwrap();
    assert_eq!(update.uid, 7);
    assert_eq!(update.flags.unwrap(), [r"\Seen", "$Label1"]);
    let cleared = parse(b"* 1 FETCH (UID 7 FLAGS () MODSEQ (43))\r\n")
        .unwrap()
        .unwrap();
    assert!(cleared.flags.unwrap().is_empty());
}
