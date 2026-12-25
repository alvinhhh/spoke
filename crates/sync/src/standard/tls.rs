//! Implicit TLS on receipt. Submission can require a STARTTLS upgrade before
//! any authentication. The client cannot disable name or chain validation.
use crate::{Error, Result};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAX_SESSION_BYTES: usize = 160 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const IO_TIMEOUT: Duration = Duration::from_secs(25);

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

fn remaining(until: Instant) -> Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(Error::WindowClosed)
    } else {
        Ok(left)
    }
}

fn resolve(host: &str, port: u16, until: Instant) -> Result<Vec<SocketAddr>> {
    // The OS resolver has no deadline on several targets. Bound the number
    // of outstanding lookups if a broken resolver outlives its caller.
    static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    let timeout = remaining(until)?.min(CONNECT_TIMEOUT);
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
    receiver
        .recv_timeout(timeout)
        .map_err(|_| Error::Offline)?
        .map_err(|_| Error::Offline)
}

pub(super) struct Socket {
    stream: TcpStream,
    deadline: Instant,
    budget: usize,
}

impl Socket {
    fn timeout(&self) -> io::Result<Duration> {
        remaining(self.deadline)
            .map(|d| d.min(IO_TIMEOUT))
            .map_err(io::Error::other)
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.budget == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.stream.set_read_timeout(Some(self.timeout()?))?;
        let n = buf.len().min(self.budget);
        let read = self.stream.read(&mut buf[..n])?;
        self.budget -= read;
        Ok(read)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.timeout()?))?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(super) type Secure = StreamOwned<ClientConnection, Socket>;
type Upgrade = fn(&mut Socket) -> Result<()>;

pub(super) fn open(
    host: &str,
    port: u16,
    deadline: Instant,
    upgrade: Option<Upgrade>,
) -> Result<Secure> {
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::Invalid)?;
    let mut stream = None;
    for addr in resolve(host, port, deadline)? {
        if let Ok(socket) =
            TcpStream::connect_timeout(&addr, remaining(deadline)?.min(CONNECT_TIMEOUT))
        {
            stream = Some(socket);
            break;
        }
    }
    let mut socket = Socket {
        stream: stream.ok_or(Error::Offline)?,
        deadline,
        budget: MAX_SESSION_BYTES,
    };
    if let Some(start) = upgrade {
        start(&mut socket)?;
    }
    handshake(name, socket)
}

fn handshake(name: ServerName<'static>, mut socket: Socket) -> Result<Secure> {
    let mut connection = ClientConnection::new(config(), name).map_err(|_| Error::Invalid)?;
    // Complete certificate and hostname verification before giving the
    // protocol implementation a writer that can see credentials.
    while connection.is_handshaking() {
        connection
            .complete_io(&mut socket)
            .map_err(|e| match e.kind() {
                io::ErrorKind::InvalidData => Error::Certificate,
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
            open("invalid.example", 993, Instant::now(), None),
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
        };
        wire.budget = 0;
        assert_eq!(
            wire.read(&mut [0; 2]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        wire.budget = MAX_SESSION_BYTES;
        assert!(handshake(ServerName::try_from("mail.example.test").unwrap(), wire).is_err());
        fake.join().unwrap();
    }
}
