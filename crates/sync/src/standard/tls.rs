//! The only path to a usable mail socket is a verified TLS handshake.
//! An explicit upgrade, when configured, runs before any authentication.
use crate::{Error, Result};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAX_SESSION_BYTES: usize = 160 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const IO_TIMEOUT: Duration = Duration::from_secs(25);
const CANCEL_INTERVAL: Duration = Duration::from_millis(500);

fn config() -> Arc<ClientConfig> {
    static TLS: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    TLS.get_or_init(|| {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Use the same provider as reqwest on all four targets, including
        // the cross-compiled Windows build. Do not rely on a global default.
        #[allow(
            deprecated,
            reason = "rustls 0.23 deprecates the ring provider used by this workspace"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("TLS versions supported by ring")
            .with_root_certificates(roots)
            .with_no_client_auth();
        // Never put an authentication exchange into 0-RTT.
        config.enable_early_data = false;
        Arc::new(config)
    })
    .clone()
}

fn remaining(until: Instant, stop: &AtomicBool) -> Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() || stop.load(Ordering::Acquire) {
        Err(Error::WindowClosed)
    } else {
        Ok(left)
    }
}

fn resolve(host: &str, port: u16, until: Instant, stop: &AtomicBool) -> Result<Vec<SocketAddr>> {
    // The OS resolver has no deadline on several targets. Bound the number
    // of outstanding lookups if a broken resolver outlives its caller.
    static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    let deadline = Instant::now() + remaining(until, stop)?.min(CONNECT_TIMEOUT);
    if IN_FLIGHT.fetch_add(1, Ordering::AcqRel) >= 8 {
        IN_FLIGHT.fetch_sub(1, Ordering::Release);
        return Err(Error::Offline);
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let host = host.to_owned();
    std::thread::Builder::new()
        .name("mail-dns".into())
        .spawn(move || {
            let result = (host.as_str(), port).to_socket_addrs().map(|addresses| {
                addresses
                    .filter(|target| {
                        let ip = target.ip().to_canonical();
                        !ip.is_loopback() && !ip.is_multicast() && !ip.is_unspecified()
                    })
                    .take(16)
                    .collect()
            });
            IN_FLIGHT.fetch_sub(1, Ordering::Release);
            let _ = sender.send(result);
        })
        .map_err(|_| {
            IN_FLIGHT.fetch_sub(1, Ordering::Release);
            Error::Offline
        })?;
    loop {
        let wait = remaining(deadline, stop)?.min(CANCEL_INTERVAL);
        match receiver.recv_timeout(wait) {
            Ok(resolved) => return resolved.map_err(|_| Error::Offline),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
            Err(_) => return Err(Error::Offline),
        }
    }
}

pub(super) struct Socket {
    stream: TcpStream,
    deadline: Instant,
    budget: usize,
    stop: Arc<AtomicBool>,
}

impl Socket {
    /// After the SMTP terminator, losing the reply can make a safe retry
    /// impossible. Keep both timeouts and the byte budget on this one socket.
    pub(super) fn commit_submission(&mut self) -> Result<()> {
        remaining(self.deadline, &self.stop)?;
        self.stop = Arc::default();
        Ok(())
    }

    fn timeout(&self, until: Instant) -> io::Result<Duration> {
        remaining(until, &self.stop).map_err(io::Error::other)
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.budget == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let n = buf.len().min(self.budget);
        let until = self.deadline.min(Instant::now() + IO_TIMEOUT);
        loop {
            let wait = self.timeout(until)?.min(CANCEL_INTERVAL);
            self.stream.set_read_timeout(Some(wait))?;
            match self.stream.read(&mut buf[..n]) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) && Instant::now() < until =>
                {
                    continue;
                }
                result => {
                    let read = result?;
                    self.budget -= read;
                    // Cancellation may have arrived while the reply was in flight.
                    self.timeout(until)?;
                    return Ok(read);
                }
            }
        }
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(self.timeout(self.deadline)?.min(IO_TIMEOUT)))?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.timeout(self.deadline)?;
        self.stream.flush()
    }
}

pub(super) type Secure = StreamOwned<ClientConnection, Socket>;
pub(super) type Upgrade = fn(&mut Socket) -> Result<()>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadState {
    Idle,
    Pending,
    Closed,
}

/// Inspect plaintext and any complete records already at the socket. TLS
/// tickets and a peer closing after a valid reply are not another answer.
/// This connection belongs to one operation and is never shared.
pub(super) fn read_state(io: &mut Secure) -> Result<ReadState> {
    let (conn, socket) = (&mut io.conn, &mut io.sock);
    socket
        .stream
        .set_nonblocking(true)
        .map_err(|_| Error::Offline)?;
    let mut inspect = || {
        // Bound a burst of control records and charge the normal read budget.
        let mut left = socket.budget.min(64 * 1024);
        loop {
            let state = conn.process_new_packets().map_err(|_| Error::Protocol)?;
            if state.plaintext_bytes_to_read() > 0 {
                return Ok(ReadState::Pending);
            }
            if state.peer_has_closed() {
                return Ok(ReadState::Closed);
            }
            if left == 0 {
                return Err(Error::Protocol);
            }
            let mut available = Read::by_ref(&mut socket.stream).take(left as u64);
            match conn.read_tls(&mut available) {
                Ok(0) => return Ok(ReadState::Closed),
                Ok(n) => {
                    left -= n;
                    socket.budget -= n;
                }
                Err(e)
                    if e.kind() == io::ErrorKind::Interrupted
                        && socket.timeout(socket.deadline).is_ok() =>
                {
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(if socket.timeout(socket.deadline).is_ok() {
                        ReadState::Idle
                    } else {
                        ReadState::Closed
                    });
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    return Ok(ReadState::Closed);
                }
                Err(_) => return Err(Error::Offline),
            }
        }
    };
    let result = inspect();
    socket
        .stream
        .set_nonblocking(false)
        .map_err(|_| Error::Offline)?;
    result
}

pub(super) fn open(
    host: &str,
    port: u16,
    deadline: Instant,
    upgrade: Option<Upgrade>,
    stop: Arc<AtomicBool>,
) -> Result<Secure> {
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::Invalid)?;
    let mut stream = None;
    for addr in resolve(host, port, deadline, &stop)? {
        if let Ok(socket) =
            TcpStream::connect_timeout(&addr, remaining(deadline, &stop)?.min(CONNECT_TIMEOUT))
        {
            stream = Some(socket);
            break;
        }
    }
    let socket = Socket {
        stream: stream.ok_or(Error::Offline)?,
        deadline,
        stop,
        budget: MAX_SESSION_BYTES,
    };
    secure(name, socket, upgrade, config())
}

#[cfg(any(test, feature = "loopback-tests"))]
pub(super) fn test_config(certificate: Vec<u8>) -> Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    roots
        .add(certificate.into())
        .map_err(|_| Error::Certificate)?;
    Ok(Arc::new(
        ClientConfig::builder_with_provider(config().crypto_provider().clone())
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Certificate)?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

#[cfg(any(test, feature = "loopback-tests"))]
pub(super) fn loopback(
    host: &str,
    port: u16,
    deadline: Instant,
    upgrade: Option<Upgrade>,
    stop: Arc<AtomicBool>,
    trust: Arc<ClientConfig>,
) -> Result<Secure> {
    let name = ServerName::try_from(host)
        .map_err(|_| Error::Invalid)?
        .to_owned();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let socket = Socket {
        stream: TcpStream::connect_timeout(
            &address,
            remaining(deadline, &stop)?.min(CONNECT_TIMEOUT),
        )
        .map_err(|_| Error::Offline)?,
        deadline,
        stop,
        budget: MAX_SESSION_BYTES,
    };
    secure(name, socket, upgrade, trust)
}

fn secure(
    name: ServerName<'static>,
    mut socket: Socket,
    upgrade: Option<Upgrade>,
    tls: Arc<ClientConfig>,
) -> Result<Secure> {
    if let Some(start) = upgrade {
        start(&mut socket)?;
    }
    let mut connection = ClientConnection::new(tls, name).map_err(|_| Error::Invalid)?;
    // Complete certificate and hostname verification before giving the
    // protocol implementation a writer that can see credentials.
    while connection.is_handshaking() {
        connection
            .complete_io(&mut socket)
            .map_err(|e| match e.kind() {
                io::ErrorKind::InvalidData => {
                    match e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
                        Some(
                            rustls::Error::InvalidCertificate(_)
                            | rustls::Error::NoCertificatesPresented,
                        ) => Error::Certificate,
                        // For example, a plaintext greeting on a port configured for implicit TLS.
                        _ => Error::Protocol,
                    }
                }
                _ => Error::Offline,
            })?;
    }
    Ok(StreamOwned::new(connection, socket))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_expired_background_window_never_opens_a_socket() {
        assert!(matches!(
            open("invalid.example", 993, Instant::now(), None, Arc::default()),
            Err(Error::WindowClosed)
        ));
        assert!(!config().enable_early_data);
    }

    #[test]
    fn refuses_bad_tls_before_any_login_bytes_are_written() {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let fake = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buf = [0; 2048];
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 2 && buf[0] == 22);
            stream.write_all(b"+OK cleartext login\r\n").unwrap();
        });
        let stream = TcpStream::connect(address).unwrap();
        let mut wire = Socket {
            stream,
            deadline: Instant::now() + Duration::from_secs(5),
            budget: MAX_SESSION_BYTES,
            stop: Arc::default(),
        };
        wire.budget = 0;
        assert_eq!(
            wire.read(&mut [0; 2]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        wire.budget = MAX_SESSION_BYTES;
        assert!(matches!(
            secure(
                ServerName::try_from("mail.example.test").unwrap(),
                wire,
                None,
                config()
            ),
            Err(Error::Protocol)
        ));
        fake.join().unwrap();
    }
}

#[cfg(test)]
mod upgrade_tests;

#[cfg(test)]
mod real_server;
