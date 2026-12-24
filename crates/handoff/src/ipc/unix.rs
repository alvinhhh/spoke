//! A Unix socket in a directory only this user can open.
use super::Endpoint;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, ErrorKind, Read, Write},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::Instant,
};

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
    stopped: UnixStream,
    /// Held so that only one app listens. The system releases it even after a crash.
    lock: File,
}

/// Wakes the listener, for good.
pub struct Stop(UnixStream);

pub struct Stream(UnixStream);

/// `ResourceBusy` means another app of this user is listening.
pub fn listen(endpoint: &Endpoint) -> io::Result<(Listener, Stop)> {
    let dir = directory(endpoint)?;
    match DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => check_private(&dir)?,
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("lock"))?;
    lock.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => ErrorKind::ResourceBusy.into(),
        TryLockError::Error(e) => e,
    })?;
    let path = dir.join("socket");
    // Holding the lock means any socket here was left by an app that is gone.
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let socket = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    socket.set_nonblocking(true)?;
    let (stop, stopped) = UnixStream::pair()?;
    let listener = Listener {
        socket,
        path,
        stopped,
        lock,
    };
    Ok((listener, Stop(stop)))
}

impl Listener {
    /// The next connection from this user, or `None` when stopped or out of time.
    pub fn accept(&self, until: Instant) -> io::Result<Option<Stream>> {
        let ready = wait(&self.socket, libc::POLLIN, Some(&self.stopped), until);
        match ready.and_then(|()| self.socket.accept()) {
            Ok((socket, _)) => Ok(Stream::new(socket).ok()),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::ConnectionAborted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        // Closing the file is not enough while a process the app just started still has a copy.
        let _ = self.lock.unlock();
    }
}

impl Stop {
    pub fn stop(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Stream {
    pub fn connect(endpoint: &Endpoint, _: Instant) -> io::Result<Self> {
        let dir = directory(endpoint)?;
        check_private(&dir)?;
        Self::new(UnixStream::connect(dir.join("socket"))?)
    }

    fn new(socket: UnixStream) -> io::Result<Self> {
        if peer(&socket)? != user() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        socket.set_nonblocking(true)?;
        Ok(Self(socket))
    }

    pub fn read(&self, buf: &mut [u8], until: Instant) -> io::Result<usize> {
        self.when_ready(libc::POLLIN, until, |mut socket| socket.read(buf))
    }

    /// Never raises SIGPIPE, which would kill an app written in Swift or C. The standard library
    /// sees to that.
    pub fn write(&self, buf: &[u8], until: Instant) -> io::Result<usize> {
        self.when_ready(libc::POLLOUT, until, |mut socket| socket.write(buf))
    }

    fn when_ready(
        &self,
        events: libc::c_short,
        until: Instant,
        mut call: impl FnMut(&UnixStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            wait(&self.0, events, None, until)?;
            match call(&self.0) {
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                result => return result,
            }
        }
    }

    /// End the connection now, from any thread. Nothing can be written once this returns.
    pub fn cut(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// Wait for `socket`. Fails with `TimedOut` if time runs out or `stop` fires first.
fn wait(
    socket: &impl AsRawFd,
    events: libc::c_short,
    stop: Option<&UnixStream>,
    until: Instant,
) -> io::Result<()> {
    let poll = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let ms = left
            .as_micros()
            .div_ceil(1000)
            .try_into()
            .unwrap_or(i32::MAX);
        // A negative descriptor is skipped.
        let stop = stop.map_or(-1, |s| s.as_raw_fd());
        let mut fds = [poll(socket.as_raw_fd(), events), poll(stop, libc::POLLIN)];
        // SAFETY: `fds` holds two valid entries for the duration of the call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) };
        if ready < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(e);
            }
        } else if fds[1].revents != 0 || ready == 0 && left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        } else if fds[0].revents != 0 {
            return Ok(());
        }
    }
}

/// Refuse a directory that someone else made or can open.
fn check_private(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if meta.is_dir() && meta.uid() == user() && meta.mode() & 0o077 == 0 {
        Ok(())
    } else {
        Err(ErrorKind::PermissionDenied.into())
    }
}

fn user() -> libc::uid_t {
    // SAFETY: always succeeds and touches no memory.
    unsafe { libc::geteuid() }
}

fn directory(endpoint: &Endpoint) -> io::Result<PathBuf> {
    let base = private_files()?;
    check_private(&base)?;
    Ok(base.join(&endpoint.0))
}

/// Where the system keeps this user's private files. An environment variable could differ between
/// the app and a terminal, or be set by someone else.
#[cfg(target_os = "macos")]
fn private_files() -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `buf` is writable for the length passed.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n == 0 || n > buf.len() {
        return Err(ErrorKind::NotFound.into());
    }
    buf.truncate(n - 1);
    Ok(std::ffi::OsString::from_vec(buf).into())
}

#[cfg(target_os = "linux")]
fn private_files() -> io::Result<PathBuf> {
    Ok(format!("/run/user/{}", user()).into())
}

#[cfg(target_os = "macos")]
fn peer(socket: &UnixStream) -> io::Result<libc::uid_t> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both pointers are valid for the call.
    match unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) } {
        0 => Ok(uid),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(target_os = "linux")]
fn peer(socket: &UnixStream) -> io::Result<libc::uid_t> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of_val(&peer) as libc::socklen_t;
    // SAFETY: the option fills a ucred, and both pointers are valid for the call.
    let failed = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut len,
        )
    };
    if failed == 0 {
        Ok(peer.uid)
    } else {
        Err(io::Error::last_os_error())
    }
}
