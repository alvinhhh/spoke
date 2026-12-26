//! Plaintext negotiation for accounts explicitly configured to require an
//! upgrade. These functions have no access to credentials or mailbox data.
//! Only a new, verified TLS session can progress to authentication.
use crate::{Error, Result};
use std::io::{BufRead, BufReader, Read, Write};

/// Both variants contain an encrypted stream. An upgraded connection has
/// already consumed its one greeting, before the TLS handshake.
pub(super) enum Incoming<S> {
    Implicit(S),
    Upgraded(S),
}

impl<S> Incoming<S> {
    pub(super) fn begin(self) -> (S, bool) {
        match self {
            Self::Implicit(io) => (io, true),
            Self::Upgraded(io) => (io, false),
        }
    }
}

#[cfg(test)]
impl<S: Read + Write> From<S> for Incoming<S> {
    fn from(io: S) -> Self {
        Self::Implicit(io)
    }
}

fn line(io: &mut impl BufRead, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io.take(limit)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| Error::Offline)?;
    if bytes.is_empty() {
        return Err(Error::Offline);
    }
    let text = bytes.strip_suffix(b"\r\n").ok_or(Error::Protocol)?;
    if text.is_empty() || text.iter().any(|c| matches!(c, b'\0' | b'\r' | b'\n')) {
        return Err(Error::Protocol);
    }
    bytes.truncate(bytes.len() - 2);
    Ok(bytes)
}

// Do not discard read-ahead data across a protocol boundary. After the
// upgrade reply, the next bytes on the socket must belong to TLS.
fn boundary<S>(io: &BufReader<S>) -> Result<()> {
    if !io.buffer().is_empty() {
        return Err(Error::Protocol);
    }
    Ok(())
}

fn request<S: Write>(io: &mut BufReader<S>, command: &[u8]) -> Result<()> {
    boundary(io)?;
    let io = io.get_mut();
    io.write_all(command)
        .and_then(|_| io.flush())
        .map_err(|_| Error::Offline)
}

fn word(line: &[u8]) -> &[u8] {
    line.split(|&b| b == b' ').next().unwrap_or_default()
}

/// RFC 9051 §6.2.1. No capabilities from this exchange survive the upgrade.
pub(super) fn imap<S: Read + Write>(io: &mut S) -> Result<()> {
    let mut io = BufReader::new(io);
    let greeting = line(&mut io, 8192)?;
    let status = greeting.strip_prefix(b"* ").ok_or(Error::Protocol)?;
    if word(status).eq_ignore_ascii_case(b"BYE") {
        return Err(Error::Server);
    }
    if !word(status).eq_ignore_ascii_case(b"OK") {
        return Err(Error::Protocol);
    }
    request(&mut io, b"T1 STARTTLS\r\n")?;
    for _ in 0..16 {
        let response = line(&mut io, 8192)?;
        if let Some(untagged) = response.strip_prefix(b"* ") {
            let kind = word(untagged);
            if kind.eq_ignore_ascii_case(b"BYE") {
                return Err(Error::Server);
            }
            if kind.eq_ignore_ascii_case(b"OK") || kind.eq_ignore_ascii_case(b"CAPABILITY") {
                continue;
            }
            return Err(Error::Protocol);
        }
        let result = response.strip_prefix(b"T1 ").ok_or(Error::Protocol)?;
        let status = word(result);
        // NO can mean a temporary outage. Only BAD rejects the command
        // itself. No pre-authentication reply can invalidate a password.
        if status.eq_ignore_ascii_case(b"NO") {
            return Err(Error::Server);
        }
        if status.eq_ignore_ascii_case(b"BAD") {
            return Err(Error::Unsupported);
        }
        if !status.eq_ignore_ascii_case(b"OK") {
            return Err(Error::Protocol);
        }
        return boundary(&io);
    }
    Err(Error::Protocol)
}

/// RFC 2595 §4. Request STLS before issuing any authentication command.
pub(super) fn pop3<S: Read + Write>(io: &mut S) -> Result<()> {
    let mut io = BufReader::new(io);
    match word(&line(&mut io, 512)?) {
        b"+OK" => {}
        b"-ERR" => return Err(Error::Server),
        _ => return Err(Error::Protocol),
    }
    request(&mut io, b"STLS\r\n")?;
    let response = line(&mut io, 512)?;
    match word(&response) {
        b"+OK" => boundary(&io),
        // STLS may be temporarily unavailable even when supported.
        b"-ERR" => Err(Error::Server),
        _ => Err(Error::Protocol),
    }
}
