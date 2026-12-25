//! Reads and writes the protocol within fixed limits. Whatever a server sends is
//! understood, skipped, or ends the session. It cannot cause a panic or use up memory.
use crate::{Error, Result};
use std::io::{ErrorKind, Read, Write};

const CHUNK: usize = 16 * 1024;
/// Text of one response without its literals. A search in a very large mailbox needs it.
const MAX_TEXT: usize = 16 * 1024 * 1024;
const MAX_VALUES: usize = 100_000;
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    /// An atom, number, flag, NIL or the name of a FETCH item such as `BODY[]`.
    Atom(Vec<u8>),
    /// A quoted string or a literal.
    Text(Vec<u8>),
    /// A literal above the limit of the command. Its bytes are gone.
    Skipped,
    List(Vec<Value>),
}

impl Value {
    pub fn is(&self, atom: &str) -> bool {
        matches!(self, Self::Atom(a) if a.eq_ignore_ascii_case(atom.as_bytes()))
    }

    /// The text of an atom or string. Other values and invalid UTF-8 have none.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Atom(b) | Self::Text(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    pub fn number<T: std::str::FromStr>(&self) -> Option<T> {
        match self {
            Self::Atom(b) if b.iter().all(u8::is_ascii_digit) => self.text()?.parse().ok(),
            _ => None,
        }
    }

    pub fn list(&self) -> &[Value] {
        match self {
            Self::List(values) => values,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Ok,
    No,
    Bad,
    Bye,
    Preauth,
}

/// A condition with its response code, for example `UIDNEXT 7`. The text for people
/// is dropped, because it can repeat private data.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Status {
    pub kind: Kind,
    pub code: Vec<Value>,
}

impl Status {
    /// The arguments of this response code, if it was sent.
    pub fn code(&self, name: &str) -> Option<&[Value]> {
        let (first, rest) = self.code.split_first()?;
        first.is(name).then_some(rest)
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Response {
    /// The server waits for the rest of a command.
    Continue,
    /// The result of the command with this tag.
    Done(Vec<u8>, Status),
    Status(Status),
    /// `* SEARCH`, which can hold a number for every message.
    Numbers(Vec<u32>),
    Data(Vec<Value>),
}

pub(super) struct Wire<S> {
    io: S,
    /// What was read. The part from `at` to `end` was not looked at yet.
    buffer: Vec<u8>,
    at: usize,
    end: usize,
    text: usize,
    values: usize,
    /// The largest literal that is kept.
    pub keep: usize,
    /// The server announced that it closes the connection.
    pub bye: bool,
}

/// A stream can end a call for its own reason, such as a closed background window.
fn reason(e: &std::io::Error) -> Option<Error> {
    e.get_ref()?.downcast_ref::<Error>().copied()
}

impl<S> Wire<S> {
    pub fn new(io: S) -> Self {
        Self {
            io,
            buffer: Vec::new(),
            at: 0,
            end: 0,
            text: 0,
            values: 0,
            keep: super::NAME_BYTES,
            bye: false,
        }
    }

    fn lost(&self) -> Error {
        if self.bye {
            Error::Server
        } else {
            Error::Offline
        }
    }
}

impl<S: Read> Wire<S> {
    fn fill(&mut self) -> Result<()> {
        (self.at, self.end) = (0, 0);
        if self.buffer.is_empty() {
            self.buffer = vec![0; CHUNK];
        }
        loop {
            match self.io.read(&mut self.buffer) {
                Ok(0) => return Err(self.lost()),
                Ok(count) => {
                    // A reader that claims more than it was given must not cause a panic.
                    self.end = count.min(CHUNK);
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(reason(&e).unwrap_or_else(|| self.lost())),
            }
        }
    }

    fn peek(&mut self) -> Result<u8> {
        if self.at == self.end {
            self.fill()?;
        }
        Ok(self.buffer[self.at])
    }

    fn next(&mut self) -> Result<u8> {
        let byte = self.peek()?;
        self.at += 1;
        self.text += 1;
        if self.text > MAX_TEXT {
            return Err(Error::Protocol);
        }
        Ok(byte)
    }

    /// Skips the rest of the line.
    fn end(&mut self) -> Result<()> {
        while self.next()? != b'\n' {}
        Ok(())
    }

    /// Reads up to a space, which is consumed, or up to the end of the line.
    fn word(&mut self) -> Result<Vec<u8>> {
        let mut word = Vec::new();
        loop {
            match self.peek()? {
                b'\r' | b'\n' => return Ok(word),
                b' ' => {
                    self.next()?;
                    return Ok(word);
                }
                _ => word.push(self.next()?),
            }
        }
    }

    pub fn response(&mut self) -> Result<Response> {
        loop {
            (self.text, self.values) = (0, 0);
            let first = self.word()?;
            match first.as_slice() {
                // Some servers send an empty line after a literal.
                b"" => self.end()?,
                b"+" => {
                    self.end()?;
                    return Ok(Response::Continue);
                }
                b"*" => return self.untagged(),
                _ => {
                    let word = self.word()?;
                    let kind = kind(&word).ok_or(Error::Protocol)?;
                    return Ok(Response::Done(first, self.status(kind)?));
                }
            }
        }
    }

    fn untagged(&mut self) -> Result<Response> {
        let word = self.word()?;
        if let Some(kind) = kind(&word) {
            let status = self.status(kind)?;
            self.bye |= kind == Kind::Bye;
            return Ok(Response::Status(status));
        }
        if word.eq_ignore_ascii_case(b"SEARCH") {
            return self.numbers().map(Response::Numbers);
        }
        let mut values = vec![Value::Atom(word)];
        values.append(&mut self.list(0)?);
        self.end()?;
        Ok(Response::Data(values))
    }

    /// Reads the numbers of a search. An extension can add `(MODSEQ 5)` at the end.
    fn numbers(&mut self) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        loop {
            match self.peek()? {
                b' ' => _ = self.next()?,
                b'0'..=b'9' => {
                    let number = Value::Atom(self.word()?).number();
                    out.push(number.ok_or(Error::Protocol)?);
                }
                b'(' | b'\r' | b'\n' => {
                    self.end()?;
                    return Ok(out);
                }
                _ => return Err(Error::Protocol),
            }
        }
    }

    /// Reads the code in brackets, if any, and drops the text after it. Such text can
    /// end like a literal, so it must not be read as data.
    fn status(&mut self, kind: Kind) -> Result<Status> {
        let mut code = Vec::new();
        if self.peek()? == b'[' {
            self.next()?;
            let mut text = Vec::new();
            loop {
                match self.peek()? {
                    b'\r' | b'\n' => break,
                    b']' => {
                        text.extend_from_slice(b"\r\n");
                        code = Wire::new(text.as_slice()).list(0).unwrap_or_default();
                        break;
                    }
                    _ => text.push(self.next()?),
                }
            }
        }
        self.end()?;
        Ok(Status { kind, code })
    }

    /// Reads values up to the end of a list or line. A list that is not closed ends
    /// with its line, so one bad response does not spoil the ones after it.
    fn list(&mut self, depth: usize) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        loop {
            let value = match self.peek()? {
                b'\r' | b'\n' => return Ok(out),
                b' ' => {
                    self.next()?;
                    continue;
                }
                b')' => {
                    self.next()?;
                    if depth > 0 {
                        return Ok(out);
                    }
                    continue;
                }
                b'(' if depth < MAX_DEPTH => {
                    self.next()?;
                    Value::List(self.list(depth + 1)?)
                }
                b'(' => return Err(Error::Protocol),
                b'"' => self.quoted()?,
                b'{' => self.literal()?,
                _ => self.atom()?,
            };
            self.values += 1;
            if self.values > MAX_VALUES {
                return Err(Error::Protocol);
            }
            out.push(value);
        }
    }

    fn quoted(&mut self) -> Result<Value> {
        self.next()?;
        let mut text = Vec::new();
        loop {
            match self.peek()? {
                b'\r' | b'\n' => return Err(Error::Protocol),
                _ => match self.next()? {
                    b'"' => return Ok(Value::Text(text)),
                    b'\\' => text.push(self.next()?),
                    byte => text.push(byte),
                },
            }
        }
    }

    fn atom(&mut self) -> Result<Value> {
        let mut text = Vec::new();
        loop {
            match self.peek()? {
                b' ' | b'(' | b')' | b'"' | b'\r' | b'\n' => return Ok(Value::Atom(text)),
                b'{' if text == b"~" => return self.literal(),
                // The section of a FETCH item can contain spaces and a list.
                b'[' if [&b"BODY"[..], b"BINARY", b"BINARY.SIZE"]
                    .iter()
                    .any(|name| text.eq_ignore_ascii_case(name)) =>
                {
                    while !matches!(self.peek()?, b']' | b'\r' | b'\n') {
                        text.push(self.next()?);
                    }
                }
                _ => text.push(self.next()?),
            }
        }
    }

    fn literal(&mut self) -> Result<Value> {
        self.next()?;
        let mut digits = Vec::new();
        while self.peek()?.is_ascii_digit() {
            digits.push(self.next()?);
        }
        let mut left: u64 = Value::Atom(digits).number().ok_or(Error::Protocol)?;
        if self.peek()? == b'+' {
            self.next()?;
        }
        if self.next()? != b'}' {
            return Err(Error::Protocol);
        }
        if self.peek()? == b'\r' {
            self.next()?;
        }
        if self.next()? != b'\n' {
            return Err(Error::Protocol);
        }
        let keep = left <= self.keep as u64;
        let mut data = Vec::new();
        while left > 0 {
            self.peek()?;
            let part = &self.buffer[self.at..self.end];
            let part = &part[..part.len().min(usize::try_from(left).unwrap_or(usize::MAX))];
            if keep {
                data.extend_from_slice(part);
            }
            self.at += part.len();
            left -= part.len() as u64;
        }
        Ok(if keep {
            Value::Text(data)
        } else {
            Value::Skipped
        })
    }
}

impl<S: Write> Wire<S> {
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.io
            .write_all(bytes)
            .and_then(|()| self.io.flush())
            .map_err(|e| reason(&e).unwrap_or_else(|| self.lost()))
    }
}

fn kind(word: &[u8]) -> Option<Kind> {
    let kinds = [
        ("OK", Kind::Ok),
        ("NO", Kind::No),
        ("BAD", Kind::Bad),
        ("BYE", Kind::Bye),
        ("PREAUTH", Kind::Preauth),
    ];
    kinds
        .into_iter()
        .find_map(|(name, kind)| word.eq_ignore_ascii_case(name.as_bytes()).then_some(kind))
}
