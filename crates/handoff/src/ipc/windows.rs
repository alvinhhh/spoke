//! A named pipe that only this user can open.
use super::Endpoint;
use std::{
    io::{self, ErrorKind},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::Arc,
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA,
            ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
            GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
            },
            EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
            PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
            WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
            },
            Threading::{
                CreateEventW, GetCurrentProcess, OpenProcessToken, SetEvent, WaitForMultipleObjects,
            },
        },
    },
    core::BOOL,
};

const BUFFER: u32 = 64 * 1024;

pub struct Listener {
    pipe: Arc<OwnedHandle>,
    stopped: Arc<OwnedHandle>,
}

/// Wakes the listener, for good.
pub struct Stop(Arc<OwnedHandle>);

pub struct Stream {
    pipe: Arc<OwnedHandle>,
    /// The listener reuses its one pipe, so its end has to be freed for the next connection.
    accepted: bool,
}

/// `ResourceBusy` means another app of this user is listening.
pub fn listen(endpoint: &Endpoint) -> io::Result<(Listener, Stop)> {
    let user = User::current()?;
    let sid = user.text()?;
    // Owned by and open to this user only. Programs in a low-integrity sandbox stay out.
    let rules = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})S:(ML;;NWNR;;;ME)"));
    let mut descriptor = null_mut();
    // SAFETY: `rules` ends with a zero, and `descriptor` receives memory freed below.
    succeed(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: every pointer outlives the call. The pipe keeps its own copy of the descriptor.
    let pipe = unsafe {
        CreateNamedPipeW(
            name(endpoint, &sid).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            &security,
        )
    };
    let pipe = owned(pipe);
    // SAFETY: allocated by the conversion above and not used again.
    unsafe { LocalFree(descriptor) };
    let pipe = pipe.map_err(|e| match code(&e) {
        ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY => ErrorKind::ResourceBusy.into(),
        _ => e,
    })?;
    let stopped = Arc::new(event()?);
    let listener = Listener {
        pipe: Arc::new(pipe),
        stopped: Arc::clone(&stopped),
    };
    Ok((listener, Stop(stopped)))
}

impl Listener {
    /// The next connection from this user, or `None` when stopped or out of time.
    pub fn accept(&self, until: Instant) -> io::Result<Option<Stream>> {
        let connected = overlapped(&self.pipe, Some(&self.stopped), until, |pipe, op| {
            // SAFETY: `overlapped` keeps `op` alive until the call is over.
            unsafe { ConnectNamedPipe(pipe, op) }
        });
        let stream = || Stream {
            pipe: Arc::clone(&self.pipe),
            accepted: true,
        };
        match connected {
            Ok(_) => Ok(Some(stream())),
            Err(e) => match code(&e) {
                // It connected before we asked.
                ERROR_PIPE_CONNECTED => Ok(Some(stream())),
                // It has already left. Dropping the stream frees the pipe for the next one.
                ERROR_NO_DATA => {
                    drop(stream());
                    Ok(None)
                }
                ERROR_OPERATION_ABORTED => Ok(None),
                _ => Err(e),
            },
        }
    }
}

impl Stop {
    pub fn stop(&self) {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

impl Stream {
    pub fn connect(endpoint: &Endpoint, until: Instant) -> io::Result<Self> {
        let user = User::current()?;
        let name = name(endpoint, &user.text()?);
        let pipe = loop {
            // SAFETY: `name` ends with a zero. The flags stop the other side from acting as us.
            let pipe = owned(unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            });
            let left = millis(until);
            match pipe {
                Ok(pipe) => break pipe,
                // The app is answering another session.
                Err(e) if code(&e) == ERROR_PIPE_BUSY && left > 0 => {
                    // SAFETY: as above.
                    unsafe { WaitNamedPipeW(name.as_ptr(), left) };
                }
                Err(e) => return Err(e),
            }
        };
        // Another user could have taken the name first, but can't make us its owner.
        if !user.owns(&pipe)? {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            pipe: Arc::new(pipe),
            accepted: false,
        })
    }

    pub fn read(&self, buf: &mut [u8], until: Instant) -> io::Result<usize> {
        let read = overlapped(&self.pipe, None, until, |pipe, op| {
            // SAFETY: `overlapped` returns only once the system is done with `buf` and `op`.
            unsafe { ReadFile(pipe, buf.as_mut_ptr(), length(buf), null_mut(), op) }
        });
        match read {
            Err(e) if code(&e) == ERROR_BROKEN_PIPE => Ok(0),
            result => result,
        }
    }

    pub fn write(&self, buf: &[u8], until: Instant) -> io::Result<usize> {
        overlapped(&self.pipe, None, until, |pipe, op| {
            // SAFETY: `overlapped` returns only once the system is done with `buf` and `op`.
            unsafe { WriteFile(pipe, buf.as_ptr(), length(buf), null_mut(), op) }
        })
    }

    /// End the connection now, from any thread. It fails a call in progress, and drops whatever
    /// the other side has not read yet.
    pub fn cut(&self) {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.accepted {
            self.cut();
        }
    }
}

/// Run one overlapped call and wait for its end. If time runs out or `stop` fires, take the call
/// back and fail with `ERROR_OPERATION_ABORTED`.
fn overlapped(
    pipe: &OwnedHandle,
    stop: Option<&OwnedHandle>,
    until: Instant,
    start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> BOOL,
) -> io::Result<usize> {
    let done = event()?;
    let pipe = pipe.as_raw_handle();
    let mut op = OVERLAPPED {
        hEvent: done.as_raw_handle(),
        ..Default::default()
    };
    if start(pipe, &mut op) == 0 {
        let e = io::Error::last_os_error();
        if code(&e) != ERROR_IO_PENDING {
            return Err(e);
        }
        let events = [op.hEvent, stop.map_or(null_mut(), |s| s.as_raw_handle())];
        let count = 1 + u32::from(stop.is_some());
        // SAFETY: the first `count` handles are open, and `op` is still in place.
        unsafe {
            if WaitForMultipleObjects(count, events.as_ptr(), 0, millis(until)) != WAIT_OBJECT_0 {
                CancelIoEx(pipe, &op);
            }
        }
    }
    let mut count = 0;
    // Always wait here, also for a call taken back. Until then the system may still write to `op`
    // and the caller's buffer.
    // SAFETY: `op` belongs to a call that was started on this handle.
    succeed(unsafe { GetOverlappedResult(pipe, &op, &mut count, 1) })?;
    Ok(count as usize)
}

/// The OS user this process runs as. The system's answer points into itself, so it must never
/// move. The box keeps it in place, aligned, with room for the longest SID.
struct User(Box<[u64; 16]>);

impl User {
    fn current() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: `token` receives a handle that `owned` closes.
        succeed(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
        let token = owned(token)?;
        let mut user = Self(Box::new([0; 16]));
        let mut used = 0;
        // SAFETY: the buffer is writable for the size passed.
        succeed(unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.0.as_mut_ptr().cast(),
                size_of_val(&*user.0) as u32,
                &mut used,
            )
        })?;
        Ok(user)
    }

    /// Valid for as long as `self` lives.
    fn sid(&self) -> PSID {
        // SAFETY: `current` filled the buffer with a TOKEN_USER.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn text(&self) -> io::Result<String> {
        let mut text = null_mut();
        // SAFETY: `text` receives a zero-terminated string, copied and then freed.
        unsafe {
            succeed(ConvertSidToStringSidW(self.sid(), &mut text))?;
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    fn owns(&self, pipe: &OwnedHandle) -> io::Result<bool> {
        let (mut owner, mut descriptor) = (null_mut(), null_mut());
        // SAFETY: `owner` points into `descriptor`, which is freed after the comparison.
        unsafe {
            let failed = GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            );
            if failed != 0 {
                return Err(io::Error::from_raw_os_error(failed as i32));
            }
            let same = EqualSid(owner, self.sid()) != 0;
            LocalFree(descriptor);
            Ok(same)
        }
    }
}

fn name(endpoint: &Endpoint, sid: &str) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\{}.{sid}", endpoint.0))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: no pointers are passed. Manual reset, so it stays set.
    owned(unsafe { CreateEventW(null(), 1, 0, null()) })
}

/// Take ownership of a handle the system just returned, or report why it failed.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is open and nothing else closes it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn succeed(result: BOOL) -> io::Result<()> {
    match result {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn code(e: &io::Error) -> u32 {
    e.raw_os_error().unwrap_or(0) as u32
}

fn length(buf: &[u8]) -> u32 {
    buf.len().try_into().unwrap_or(u32::MAX)
}

/// Time left, rounded up so a short wait does not spin.
fn millis(until: Instant) -> u32 {
    let left = until.saturating_duration_since(Instant::now());
    left.as_micros()
        .div_ceil(1000)
        .try_into()
        .unwrap_or(u32::MAX - 1)
}
