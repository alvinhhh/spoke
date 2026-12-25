//! Address checks and socket handling shared by both sides.

use crate::{Error, Result, time::Wait};
use socket2::{SockRef, TcpKeepalive};
use std::{
    io::{self, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

/// Longest pause between looks at a socket or a cancel flag.
pub(crate) const NAP: Duration = Duration::from_millis(32);
const CONNECT: Duration = Duration::from_secs(5);

/// Loopback and private ranges. A phone never dials anything else, and a
/// desktop never answers anything else.
pub(crate) fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

/// A local address with a port, without zone or flow details.
pub(crate) fn local(address: SocketAddr) -> Result<SocketAddr> {
    if address.port() != 0 && is_local(address.ip()) {
        Ok(SocketAddr::new(address.ip(), address.port()))
    } else {
        Err(Error::Address)
    }
}

pub(crate) fn prepare(socket: &TcpStream) -> Result<()> {
    socket
        .set_nonblocking(true)
        .and_then(|()| socket.set_nodelay(true))
        .map_err(|_| Error::Offline)?;
    // Writing to a phone that hung up must not end the host process. Rust sets
    // this on its own sockets, but a Swift or C listener may not have. `Quiet`
    // does the same for Linux and Android.
    #[cfg(target_vendor = "apple")]
    SockRef::from(socket)
        .set_nosigpipe(true)
        .map_err(|_| Error::Offline)?;
    // Notice a peer that vanished without closing, such as a sleeping laptop.
    let probe = TcpKeepalive::new()
        .with_time(Duration::from_secs(10))
        .with_interval(Duration::from_secs(5));
    let _ = SockRef::from(socket).set_tcp_keepalive(&probe);
    Ok(())
}

/// Writes without SIGPIPE on Linux. The standard library turns the signal off
/// for plain writes there, but not for the vectored ones that rustls makes.
/// Leaving `write_vectored` to its default turns them into plain writes.
pub(crate) struct Quiet<'a>(pub(crate) &'a mut TcpStream);

impl Write for Quiet<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Dial a local address. Every connection a phone makes starts here, so no
/// scanned, stored or later address leads anywhere else.
///
/// Connecting cannot be interrupted, so it runs on a thread that is left to
/// finish on its own when the wait ends first.
pub(crate) fn connect(address: SocketAddr, wait: &Wait<'_>) -> Result<TcpStream> {
    let address = local(address)?;
    wait.check()?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("spoke-pair-connect".into())
        .spawn(move || {
            let _ = sender.send(TcpStream::connect_timeout(&address, CONNECT));
        })
        .map_err(|_| Error::Internal)?;
    loop {
        match receiver.recv_timeout(NAP) {
            Ok(Ok(socket)) => {
                prepare(&socket)?;
                return Ok(socket);
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Err(Error::Offline),
            Err(RecvTimeoutError::Timeout) => wait.check()?,
        }
    }
}

/// Whether the call should be repeated later.
pub(crate) fn again(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
