//! Submits mail to the outgoing server of an account that signs in with a password.
//!
//! Except for `start_tls`, callers pass a stream whose certificate they verified and
//! which has its own timeouts. Every command waits for its reply and nothing is
//! repeated. Any error but `Ambiguous` means that the server did not take the message.

use super::tls::ReadState;
use crate::{DeliveryOptions, Error, Result, mime, outgoing_with_options};
use base64::{Engine, engine::general_purpose::STANDARD};
use spoke_model::{Account, Draft, Message};
use std::{
    io::{BufRead, BufReader, Read, Write},
    str::SplitAsciiWhitespace,
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

const MAX_REPLY: u64 = 16 * 1024;
const MAX_RECIPIENTS: usize = 500;
/// Octets in one line of a message, without its line ending.
const MAX_LINE: usize = 998;
/// Username and password together. `AUTH PLAIN` then fits a command of 512 octets.
const MAX_CREDENTIALS: usize = 370;

/// Asks for TLS on a plain connection. The handshake has to follow on the same stream.
/// Nothing the server said before it counts afterwards.
pub(super) fn start_tls<S: Read + Write>(io: &mut S) -> Result<()> {
    // Reading single bytes leaves all that follows the last reply to the handshake,
    // which fails if someone added text there.
    let mut session = Session {
        io: BufReader::with_capacity(1, io),
        in_data: false,
    };
    session.expect(&[b"220"])?;
    let hello = session.hello()?;
    extension(&hello, "STARTTLS").ok_or(Error::Unsupported)?;
    session.command(b"STARTTLS\r\n", b"220")?;
    Ok(())
}

/// Signs in and leaves without starting a message.
pub(super) fn probe<S: Read + Write>(
    io: S,
    username: &str,
    secret: &str,
    upgraded: bool,
) -> Result<()> {
    credentials(username, secret)?;
    let mut session = Session::new(io);
    let result = session.sign_in(username, secret, upgraded).map(drop);
    session.finish(result)
}

pub(super) trait SubmissionStream: Read + Write {
    /// Check for a second answer without waiting for the server to send one.
    fn read_state(&mut self) -> Result<ReadState>;
    /// Last opportunity to cancel before the server can accept this message.
    fn commit(&mut self) -> Result<()>;
}

impl SubmissionStream for super::tls::Secure {
    fn read_state(&mut self) -> Result<ReadState> {
        super::tls::read_state(self)
    }

    fn commit(&mut self) -> Result<()> {
        self.sock.commit_submission()
    }
}

/// Submits once, to every recipient or to none. After `Ambiguous` the message may be on
/// its way. Local checks come first, so a draft that fails them sends nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn submit<S: SubmissionStream>(
    io: S,
    username: &str,
    secret: &str,
    upgraded: bool,
    account: &Account,
    draft: &Draft,
    parent: Option<&Message>,
    internet_id: &str,
    options: &DeliveryOptions,
) -> Result<()> {
    credentials(username, secret)?;
    let mail = Submission::new(account, draft, parent, internet_id, options)?;
    let mut session = Session::new(io);
    let result = session
        .sign_in(username, secret, upgraded)
        .and_then(|hello| session.deliver(&hello, &mail));
    session.finish(result)
}

fn credentials(username: &str, secret: &str) -> Result<()> {
    let usable = |s: &str| !s.is_empty() && !s.contains(char::is_control);
    if !usable(username) || !usable(secret) || username.len() + secret.len() > MAX_CREDENTIALS {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Encodes a secret into one line. Its copies have their final size from the start, so
/// clearing them leaves nothing behind.
fn encoded(command: &str, secret: &str) -> Zeroizing<String> {
    let secret = Zeroizing::new(STANDARD.encode(secret));
    Zeroizing::new([command, &secret, "\r\n"].concat())
}

/// A message that passed all local checks.
struct Submission<'a> {
    from: &'a str,
    to: Vec<&'a str>,
    /// As `SIZE` counts it, before dots are doubled.
    size: usize,
    data: Vec<u8>,
}

impl<'a> Submission<'a> {
    fn new(
        account: &'a Account,
        draft: &'a Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
    ) -> Result<Self> {
        if account.sample || !account.provider.is_standard() {
            return Err(Error::AccountMismatch);
        }
        let mut to = vec![];
        for field in [&draft.to, &draft.cc, &draft.bcc] {
            for address in mime::recipients(field)? {
                if !to.contains(&address) {
                    to.push(address);
                }
            }
        }
        if to.is_empty() {
            return Err(Error::Invalid);
        }
        if to.len() > MAX_RECIPIENTS {
            return Err(Error::TooLarge);
        }
        // Only the envelope names Bcc. The message is built without knowing about it.
        let visible = Draft {
            bcc: String::new(),
            ..draft.clone()
        };
        let mut message = outgoing_with_options(account, &visible, parent, internet_id, options)?;
        if !message.ends_with(b"\r\n") {
            message.extend_from_slice(b"\r\n");
        }
        Ok(Self {
            from: &account.email,
            to,
            size: message.len(),
            data: dotted(&message)?,
        })
    }
}

/// Doubles leading dots, so that no line of the message can end it. Servers disagree
/// about other line breaks than CRLF, which could end it as well, so these are refused.
fn dotted(message: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity(message.len());
    for line in message.split_inclusive(|&b| b == b'\n') {
        let text = line.strip_suffix(b"\r\n").ok_or(Error::Invalid)?;
        let clean = |&b: &u8| b.is_ascii() && !matches!(b, 0 | b'\r');
        if text.len() > MAX_LINE || !text.iter().all(clean) {
            return Err(Error::Invalid);
        }
        if text.starts_with(b".") {
            data.push(b'.');
        }
        data.extend_from_slice(line);
    }
    Ok(data)
}

struct Session<S> {
    io: BufReader<S>,
    in_data: bool,
}

impl<S: Read + Write> Session<S> {
    fn new(io: S) -> Self {
        Self {
            io: BufReader::new(io),
            in_data: false,
        }
    }

    fn sign_in(&mut self, username: &str, secret: &str, upgraded: bool) -> Result<String> {
        if !upgraded {
            self.expect(&[b"220"])?;
        }
        let hello = self.hello()?;
        let offers = |name: &str| {
            extension(&hello, "AUTH")
                .is_some_and(|mut names| names.any(|n| n.eq_ignore_ascii_case(name)))
        };
        if offers("PLAIN") {
            let both = Zeroizing::new(["\0", username, "\0", secret].concat());
            self.command(encoded("AUTH PLAIN ", &both).as_bytes(), b"235")?;
        } else if offers("LOGIN") {
            self.command(b"AUTH LOGIN\r\n", b"334")?;
            self.command(encoded("", username).as_bytes(), b"334")?;
            self.command(encoded("", secret).as_bytes(), b"235")?;
        } else {
            return Err(Error::Unsupported);
        }
        Ok(hello)
    }

    /// Returns the reply that lists what the server supports.
    fn hello(&mut self) -> Result<String> {
        // Any server has to understand this address, and it says nothing about the device.
        let reply = self.command(b"EHLO [127.0.0.1]\r\n", b"250")?;
        Ok(String::from_utf8_lossy(&reply).into_owned())
    }

    fn deliver(&mut self, hello: &str, mail: &Submission<'_>) -> Result<()>
    where
        S: SubmissionStream,
    {
        let mut size = String::new();
        if let Some(mut values) = extension(hello, "SIZE") {
            // Zero or no number means that the server does not name its limit.
            let limit = values.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            if limit > 0 && mail.size > limit {
                return Err(Error::TooLarge);
            }
            size = format!(" SIZE={}", mail.size);
        }
        let from = format!("MAIL FROM:<{}>{size}\r\n", mail.from);
        self.expect_idle()?;
        self.command(from.as_bytes(), b"250")?;
        for address in &mail.to {
            // Stopping at the first refusal means that nobody receives the message.
            let to = format!("RCPT TO:<{address}>\r\n");
            self.expect_idle()?;
            self.send(to.as_bytes())?;
            self.expect(&[b"250", b"251"]).map_err(rejected)?;
        }
        self.expect_idle()?;
        self.command(b"DATA\r\n", b"354").map_err(rejected)?;
        // An early reply can be split across reads or TLS records. It cannot
        // be the answer to a final dot we have not written yet.
        self.in_data = true;
        self.check_data()?;
        self.send(&mail.data)?;
        self.check_data()?;
        let io = self.io.get_mut();
        io.commit()?;
        io.write_all(b".\r\n").map_err(|_| Error::Ambiguous)?;
        // A failed flush can still leave a complete answer on the read side.
        // Read it under the same deadline, but never write QUIT on that socket.
        self.in_data = io.flush().is_err();
        let result = self
            .expect(&[b"250"])
            .map(drop)
            .map_err(|e| match rejected(e) {
                e @ (Error::Unauthorized | Error::Invalid | Error::TooLarge | Error::Server) => e,
                _ => Error::Ambiguous,
            });
        // Even a temporary refusal must not authorize a retry if another
        // answer is already queued. There is no next command to answer.
        if result != Err(Error::Ambiguous)
            && !matches!(
                self.io.get_mut().read_state(),
                Ok(ReadState::Idle | ReadState::Closed)
            )
        {
            return Err(Error::Ambiguous);
        }
        result
    }

    /// A second reply can be waiting in TLS even when expect drained the reader.
    /// Never count it as the answer to a command we have yet to send.
    fn expect_idle(&mut self) -> Result<()>
    where
        S: SubmissionStream,
    {
        match self.io.get_mut().read_state()? {
            ReadState::Idle => Ok(()),
            ReadState::Closed => Err(Error::Offline),
            ReadState::Pending => Err(Error::Protocol),
        }
    }

    fn check_data(&mut self) -> Result<()>
    where
        S: SubmissionStream,
    {
        if self.io.buffer().is_empty() {
            match self.io.get_mut().read_state()? {
                ReadState::Idle => return Ok(()),
                ReadState::Closed => return Err(Error::Offline),
                ReadState::Pending => {}
            }
        }
        // A shutdown (421) or size limit (552) can arrive during DATA.
        // The server may refuse now but cannot yet have accepted the mail.
        self.expect(&[]).map(drop).map_err(rejected)
    }

    /// Ends an intact conversation. The outcome is settled, so a failure here is ignored.
    fn finish(mut self, result: Result<()>) -> Result<()> {
        if !self.in_data
            && !matches!(
                result,
                Err(Error::Offline | Error::Protocol | Error::Ambiguous)
            )
        {
            let _ = self.send(b"QUIT\r\n");
        }
        result
    }

    fn command(&mut self, line: &[u8], expected: &[u8; 3]) -> Result<Vec<u8>> {
        self.send(line)?;
        self.expect(&[expected])
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        let io = self.io.get_mut();
        io.write_all(data)
            .and_then(|()| io.flush())
            .map_err(|_| Error::Offline)
    }

    fn expect(&mut self, codes: &[&[u8; 3]]) -> Result<Vec<u8>> {
        let reply = self.reply()?;
        // We never pipeline. Reject a second buffered answer before deciding the
        // outcome, even after the final dot where a failed QUIT would be ignored.
        // A refusal immediately after 354 is handled by check_data before
        // the first byte of the message, even if both lines share a read.
        let entering_data = reply.starts_with(b"354") && codes.contains(&b"354");
        if !entering_data && !self.io.buffer().is_empty() {
            return Err(Error::Protocol);
        }
        let status = enhanced_status(&reply)?;
        if codes.iter().any(|&code| reply.starts_with(code)) {
            Ok(reply)
        } else {
            Err(refusal(&reply, status))
        }
    }

    /// Reads one complete reply. All of its lines have to repeat the same code.
    fn reply(&mut self) -> Result<Vec<u8>> {
        let mut input = self.io.by_ref().take(MAX_REPLY);
        let mut reply = vec![];
        loop {
            let start = reply.len();
            input
                .read_until(b'\n', &mut reply)
                .map_err(|_| Error::Offline)?;
            let line = &reply[start..];
            if !line.ends_with(b"\n") && input.limit() > 0 {
                return Err(Error::Offline);
            }
            let line = line.strip_suffix(b"\r\n").ok_or(Error::Protocol)?;
            let (code, text) = line.split_first_chunk::<3>().ok_or(Error::Protocol)?;
            if !matches!(code, [b'2'..=b'5', b'0'..=b'5', b'0'..=b'9'])
                || !reply.starts_with(code)
                || text.iter().any(|&b| b.is_ascii_control() && b != b'\t')
            {
                return Err(Error::Protocol);
            }
            match text.first() {
                Some(b'-') => {}
                None | Some(b' ') => return Ok(reply),
                Some(_) => return Err(Error::Protocol),
            }
        }
    }
}

/// An enhanced status, when present, must agree with the reply and its other lines.
/// Free-form text such as an IP address is not a status.
fn enhanced_status(reply: &[u8]) -> Result<Option<&[u8]>> {
    let mut status = None;
    for line in reply.split(|&b| b == b'\n') {
        let Some(text) = line.get(4..) else { continue };
        let Some(token) = text.split(u8::is_ascii_whitespace).find(|t| !t.is_empty()) else {
            continue;
        };
        let [class @ (b'2' | b'4' | b'5'), b'.', rest @ ..] = token else {
            continue;
        };
        let mut parts = rest.split(|&b| b == b'.');
        let field = |s: &[u8]| (1..=3).contains(&s.len()) && s.iter().all(u8::is_ascii_digit);
        if !parts.next().is_some_and(field)
            || !parts.next().is_some_and(field)
            || parts.next().is_some()
        {
            continue;
        }
        if *class != reply[0] || status.is_some_and(|previous| previous != token) {
            return Err(Error::Protocol);
        }
        status = Some(token);
    }
    Ok(status)
}

/// Finds an extension and its parameters. The first line only names the server.
fn extension<'a>(hello: &'a str, name: &str) -> Option<SplitAsciiWhitespace<'a>> {
    hello.lines().skip(1).find_map(|line| {
        let mut words = line.get(4..)?.split_ascii_whitespace();
        words.next()?.eq_ignore_ascii_case(name).then_some(words)
    })
}

/// Explains a complete reply other than the expected one.
fn refusal(reply: &[u8], status: Option<&[u8]>) -> Error {
    // Too many recipients. Other temporary refusals can pass with time, this one cannot.
    if matches!(status, Some(b"4.5.3" | b"5.5.3")) {
        return Error::TooLarge;
    }
    match &reply[..3] {
        b"432" | b"530" | b"534" | b"535" => Error::Unauthorized,
        b"552" => Error::TooLarge,
        b"500" | b"502" | b"503" | b"504" => Error::Unsupported,
        [b'4', ..] => Error::Server,
        [b'5', ..] => Error::Forbidden,
        _ => Error::Protocol,
    }
}

/// Once the sender is accepted, a refusal is about the message and not the account.
fn rejected(e: Error) -> Error {
    match e {
        Error::Forbidden | Error::Unsupported => Error::Invalid,
        e => e,
    }
}
