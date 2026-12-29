//! One TLS connection carrying length-prefixed JSON. Reads are capped before
//! anything is kept, and every wait ends on cancel, expiry or a time limit.

use crate::{
    Error, Result,
    net::{NAP, Quiet, again},
    time::Wait,
    tls::Key,
    wire::{FRAME, Reason, Reply},
};
use rustls::{
    AlertDescription, CertificateError, Connection,
    server::{Accepted, AcceptedAlert, Acceptor},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        atomic::AtomicBool,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

const QUICK: Duration = Duration::from_millis(1);
/// How long to wait for the other side to read a last message.
const LINGER: Duration = Duration::from_secs(1);
const PREFIX: usize = 4;
/// A full message plus the largest TLS record, reserved up front so that
/// growing never leaves a copy of a secret behind.
const CAPACITY: usize = PREFIX + FRAME + 32 * 1024;
/// Private-use exporter label (RFC 5705, section 4).
const CODE: &[u8] = b"EXPERIMENTAL spoke pairing code";

type Frame = Zeroizing<Vec<u8>>;

pub(crate) struct Channel {
    socket: TcpStream,
    tls: Connection,
    /// Decrypted bytes that nobody has asked for yet.
    plain: Frame,
    closed: bool,
    /// What ended the connection. What came before it still counts.
    fault: Option<Error>,
    /// A message was given up on. The rest of it must not go out, or the other
    /// side would act on something this side has taken back.
    cut: bool,
    nap: Duration,
}

/// Read a phone's first message, which says what it wants to do.
pub(crate) fn hello(socket: &mut TcpStream, wait: &Wait<'_>) -> Result<Accepted> {
    let mut acceptor = Acceptor::default();
    loop {
        match acceptor.read_tls(socket) {
            Ok(0) => return Err(Error::Offline),
            Ok(_) => match acceptor.accept() {
                Ok(Some(accepted)) => return Ok(accepted),
                Ok(None) => {}
                Err((_, alert)) => {
                    farewell(socket, alert, wait);
                    return Err(Error::Protocol);
                }
            },
            Err(error) if again(&error) => {
                wait.check()?;
                thread::sleep(QUICK);
            }
            Err(_) => return Err(Error::Offline),
        }
    }
}

/// Send the alert that explains a refused connection.
pub(crate) fn farewell(socket: &mut TcpStream, mut alert: AcceptedAlert, wait: &Wait<'_>) {
    if alert.write_all(&mut Quiet(socket)).is_ok() {
        linger(socket, wait);
    }
}

/// Finish sending, then wait briefly for the other side to hang up. Closing a
/// socket that has unread input resets it, which can destroy the last message.
fn linger(socket: &mut TcpStream, wait: &Wait<'_>) {
    let wait = wait.within(LINGER);
    let mut scrap = [0; 4096];
    if socket.shutdown(Shutdown::Write).is_err() {
        return;
    }
    while wait.check().is_ok() {
        match socket.read(&mut scrap) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) if again(&error) => thread::sleep(QUICK),
            Err(_) => return,
        }
    }
}

impl Channel {
    pub(crate) fn new(socket: TcpStream, tls: impl Into<Connection>) -> Self {
        Self {
            socket,
            tls: tls.into(),
            plain: Zeroizing::new(Vec::with_capacity(CAPACITY)),
            closed: false,
            fault: None,
            cut: false,
            nap: QUICK,
        }
    }

    pub(crate) fn handshake(&mut self, protocol: &[u8], wait: &Wait<'_>) -> Result<()> {
        // More than the first message may have been read along with it.
        self.process();
        while self.tls.is_handshaking() || self.tls.wants_write() {
            if let Some(error) = self.end() {
                return Err(error);
            }
            self.step(wait)?;
        }
        if self.tls.alpn_protocol() == Some(protocol) {
            Ok(())
        } else {
            Err(Error::Unsupported)
        }
    }

    /// The key the other side proved it holds.
    pub(crate) fn peer(&self) -> Result<Key> {
        self.tls
            .peer_certificates()
            .and_then(|keys| keys.first())
            .and_then(|key| key.as_ref().try_into().ok())
            .ok_or(Error::Protocol)
    }

    /// Six digits that only the two ends of this connection share. They are
    /// TLS exporter output, so nobody else can predict or choose them.
    pub(crate) fn code(&self) -> Result<String> {
        let bytes = self
            .tls
            .export_keying_material([0; 8], CODE, None)
            .map_err(|_| Error::Internal)?;
        Ok(format!("{:06}", u64::from_be_bytes(bytes) % 1_000_000))
    }

    pub(crate) fn send<T: Serialize>(&mut self, message: &T, wait: &Wait<'_>) -> Result<()> {
        let mut frame: Frame = Zeroizing::new(Vec::with_capacity(PREFIX + FRAME));
        frame.extend_from_slice(&[0; PREFIX]);
        serde_json::to_writer(&mut *frame, message).map_err(|_| Error::Internal)?;
        let length = frame.len() - PREFIX;
        if length > FRAME {
            return Err(Error::TooLarge);
        }
        let prefix = u32::try_from(length).map_err(|_| Error::TooLarge)?;
        frame[..PREFIX].copy_from_slice(&prefix.to_be_bytes());
        self.put(&frame, wait)
    }

    pub(crate) fn put(&mut self, mut bytes: &[u8], wait: &Wait<'_>) -> Result<()> {
        if self.cut {
            return Err(Error::Offline);
        }
        while !bytes.is_empty() || self.tls.wants_write() {
            // A handshake or partial write can also read a refusal. Preserve
            // it before rustls rejects the next write with a generic I/O error.
            if let Some(error) = self.fault {
                return Err(error);
            }
            if !bytes.is_empty() {
                let taken = self.tls.writer().write(bytes).map_err(|_| Error::Offline)?;
                bytes = &bytes[taken..];
            }
            self.step(wait).inspect_err(|_| self.cut = true)?;
        }
        Ok(())
    }

    /// Wait for the next message.
    pub(crate) fn recv<T: DeserializeOwned>(&mut self, limit: usize, wait: &Wait<'_>) -> Result<T> {
        loop {
            if let Some(frame) = self.take(limit)? {
                return parse(&frame);
            }
            if let Some(error) = self.end() {
                return Err(error);
            }
            self.step(wait)?;
        }
    }

    /// Wait for the desktop's next message and unwrap a refusal.
    pub(crate) fn reply<T: DeserializeOwned>(
        &mut self,
        limit: usize,
        wait: &Wait<'_>,
    ) -> Result<T> {
        match self.recv(limit, wait)? {
            Reply::Ok(value) => Ok(value),
            Reply::Refused(reason) => Err(reason.into()),
        }
    }

    /// Look for a message without waiting. Fails once the other side is gone.
    pub(crate) fn poll<T: DeserializeOwned>(&mut self, limit: usize) -> Result<Option<T>> {
        // A peer that hung up may have said why first, so read before failing.
        let moved = self.pump();
        if let Some(frame) = self.take(limit)? {
            return parse(&frame).map(Some);
        }
        moved?;
        self.end().map_or(Ok(None), Err)
    }

    /// Watch a connection on which nothing should arrive, until `done` hangs up.
    pub(crate) fn watch(&mut self, done: &Receiver<()>, wait: &Wait<'_>) -> Result<()> {
        loop {
            wait.check()?;
            self.quiet()?;
            if done.recv_timeout(NAP) != Err(RecvTimeoutError::Timeout) {
                return Ok(());
            }
        }
    }

    /// Fails if the other side left or spoke out of turn.
    pub(crate) fn quiet(&mut self) -> Result<()> {
        self.pump()?;
        if self.plain.is_empty() {
            self.end().map_or(Ok(()), Err)
        } else {
            Err(Error::Protocol)
        }
    }

    /// Why nothing more will arrive, once that is so.
    fn end(&self) -> Option<Error> {
        self.fault.or(self.closed.then_some(Error::Offline))
    }

    /// Tell the phone why, then hang up.
    pub(crate) fn refuse(&mut self, reason: Reason, cancel: &AtomicBool) -> Error {
        let wait = Wait::new(cancel).within(LINGER);
        if self.send(&Reply::<()>::Refused(reason), &wait).is_ok() {
            self.close(cancel);
        }
        reason.into()
    }

    /// Say goodbye and give the other side a moment to read what was sent.
    pub(crate) fn close(&mut self, cancel: &AtomicBool) {
        if self.cut {
            return;
        }
        let wait = Wait::new(cancel).within(LINGER);
        self.tls.send_close_notify();
        while self.tls.wants_write() {
            match self.tls.write_tls(&mut Quiet(&mut self.socket)) {
                Ok(count) if count > 0 => {}
                Err(error) if again(&error) && wait.check().is_ok() => thread::sleep(QUICK),
                _ => return,
            }
        }
        linger(&mut self.socket, &wait);
    }

    /// Hang up if `result` is an error. The host may keep a prompt that is over
    /// for as long as it likes, and the other user should not have to wait for
    /// that.
    pub(crate) fn unless_over<T>(&mut self, result: Result<T>) -> Result<T> {
        if result.is_err() {
            self.hang_up();
        }
        result
    }

    /// One attempt to say goodbye or deliver an alert. Never blocks.
    fn hang_up(&mut self) {
        if !self.cut {
            self.tls.send_close_notify();
            while self.tls.wants_write()
                && matches!(self.tls.write_tls(&mut Quiet(&mut self.socket)), Ok(1..))
            {}
        }
        self.cut = true;
        self.closed = true;
        let _ = self.socket.shutdown(Shutdown::Write);
    }

    /// The next complete message, if it has arrived. A length over the limit
    /// fails before the body is read.
    fn take(&mut self, limit: usize) -> Result<Option<Frame>> {
        let Some(prefix) = self.plain.first_chunk::<PREFIX>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*prefix) as usize;
        if length == 0 {
            return Err(Error::Protocol);
        }
        if length > limit {
            return Err(Error::TooLarge);
        }
        let end = PREFIX + length;
        if self.plain.len() < end {
            return Ok(None);
        }
        let frame = Zeroizing::new(self.plain[PREFIX..end].to_vec());
        self.plain.drain(..end);
        Ok(Some(frame))
    }

    fn step(&mut self, wait: &Wait<'_>) -> Result<()> {
        wait.check()?;
        if self.pump()? {
            self.nap = QUICK;
        } else {
            thread::sleep(self.nap);
            self.nap = (self.nap * 2).min(NAP);
        }
        Ok(())
    }

    /// Move whatever the socket takes or gives right now.
    fn pump(&mut self) -> Result<bool> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        let mut moved = false;
        let mut broken = false;
        while !broken && self.tls.wants_write() {
            match self.tls.write_tls(&mut Quiet(&mut self.socket)) {
                Ok(count) if count > 0 => moved = true,
                Err(error) if again(&error) => break,
                // The other side may have said why before hanging up. Read on.
                _ => broken = true,
            }
        }
        if !self.closed && self.plain.len() <= FRAME {
            match self.tls.read_tls(&mut self.socket) {
                Ok(0) => {
                    self.closed = true;
                    moved = true;
                }
                Ok(_) => {
                    self.process();
                    moved = true;
                }
                Err(error) if again(&error) => {}
                Err(_) => return Err(Error::Offline),
            }
        }
        if broken && !moved {
            return Err(Error::Offline);
        }
        Ok(moved)
    }

    /// Decrypt what has been read so far. Every record carries its own proof,
    /// so those before a damaged one are genuine. They count no matter how the
    /// bytes were split on the way, and nothing from the damaged one on does.
    fn process(&mut self) {
        if let Err(error) = self.tls.process_new_packets() {
            self.fault = Some(self.explain(&error));
        }
        let mut chunk = Zeroizing::new([0; 4096]);
        loop {
            match self.tls.reader().read(&mut chunk[..]) {
                Ok(count) if count > 0 => self.plain.extend_from_slice(&chunk[..count]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => return,
                // A clean goodbye, or a connection cut short.
                _ => {
                    self.closed = true;
                    return;
                }
            }
        }
    }

    fn explain(&self, error: &rustls::Error) -> Error {
        use rustls::Error::{AlertReceived, InvalidCertificate};
        let phone = matches!(self.tls, Connection::Client(_));
        match error {
            InvalidCertificate(CertificateError::ApplicationVerificationFailure) if !phone => {
                Error::NotPaired
            }
            // A desktop says this before it proves its key, so anyone can.
            AlertReceived(AlertDescription::NoApplicationProtocol) if phone => Error::Unsupported,
            // The same goes for any other alert during the handshake. After it,
            // only the desktop with the expected key can send one.
            _ if phone && self.tls.is_handshaking() => Error::WrongDevice,
            AlertReceived(AlertDescription::AccessDenied) if phone => Error::NotPaired,
            _ => Error::Protocol,
        }
    }
}

fn parse<T: DeserializeOwned>(frame: &[u8]) -> Result<T> {
    serde_json::from_slice(frame).map_err(|_| Error::Protocol)
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.hang_up();
    }
}
