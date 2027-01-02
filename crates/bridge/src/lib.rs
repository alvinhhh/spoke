//! Small C and JNI entry points. Handle IDs are never dereferenced as pointers.
//! An in-flight operation retains the engine until both execution and cleanup finish.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use spoke_core::{
    Cancel, Error,
    open_diagnostic::{self, Step},
};
#[cfg(not(feature = "callback-probe"))]
use spoke_core::{Engine, Request};
#[cfg(feature = "callback-probe")]
mod probe;
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use zeroize::{Zeroize, Zeroizing};

#[cfg(target_os = "android")]
mod android;
mod updates;

// Static storage lets each client check the linked ABI before providing a
// directory or encryption key. Never hand a live mailbox to test code.
const BUILD: &CStr = if cfg!(feature = "callback-probe") {
    c"spoke.v1.callback"
} else if cfg!(feature = "benchmark") {
    c"spoke.v1.benchmark"
} else {
    c"spoke.v1.mail"
};

/// Borrowed for the lifetime of the loaded library. Do not free.
#[unsafe(no_mangle)]
pub extern "C" fn spoke_build() -> *const c_char {
    BUILD.as_ptr()
}

struct Instance {
    #[cfg(not(feature = "callback-probe"))]
    engine: Engine,
    #[cfg(feature = "callback-probe")]
    probe: probe::Session,
    closed: AtomicBool,
    active: Mutex<HashMap<u64, Cancel>>,
}
static REGISTRY: LazyLock<Mutex<HashMap<u64, Arc<Instance>>>> = LazyLock::new(Mutex::default);
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
enum Mailboxes {
    /// Every mailbox in the profile, including samples.
    All,
    /// Real mailboxes only. Samples stay on disk, unopened.
    Connected,
}

fn open(path: &str, base64: &str, mailboxes: Mailboxes) -> Option<u64> {
    if !Path::new(path).is_absolute() || base64.len() != 44 {
        return None;
    }
    let mut key = Zeroizing::new([0u8; 32]);
    if STANDARD.decode_slice(base64, &mut key[..]).ok()? != 32 {
        return None;
    }
    #[cfg(not(feature = "callback-probe"))]
    let engine = match mailboxes {
        Mailboxes::All => Engine::open(Path::new(path), &key),
        Mailboxes::Connected => Engine::open_connected(Path::new(path), &key),
    }
    .ok()?;
    // The callback check never opens mail.
    #[cfg(feature = "callback-probe")]
    let _ = mailboxes;
    open_diagnostic::at(Step::Internal);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if id == 0 {
        return None;
    }
    let instance = Arc::new(Instance {
        #[cfg(not(feature = "callback-probe"))]
        engine,
        #[cfg(feature = "callback-probe")]
        probe: probe::Session::default(),
        closed: false.into(),
        active: Mutex::default(),
    });
    REGISTRY.lock().ok()?.insert(id, instance);
    Some(id)
}
fn get(id: u64) -> Option<Arc<Instance>> {
    REGISTRY.lock().ok()?.get(&id).cloned()
}
struct Guard(Arc<Instance>, u64);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut a) = self.0.active.lock() {
            a.remove(&self.1);
        }
    }
}
fn call(handle: u64, id: u64, payload: &str) -> Result<String, Error> {
    if id == 0 || payload.len() > 48 * 1024 * 1024 {
        return Err(Error::Invalid);
    }
    let app = get(handle).ok_or(Error::Unavailable)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut active = app.active.lock().map_err(|_| Error::Internal)?;
        if app.closed.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if active.contains_key(&id) {
            return Err(Error::Conflict);
        }
        if active.len() >= 64 {
            return Err(Error::RateLimited);
        }
        active.insert(id, cancelled.clone());
    }
    let guard = Guard(app, id);
    #[cfg(not(feature = "callback-probe"))]
    let request: Request = serde_json::from_str(payload)?;
    #[cfg(feature = "benchmark")]
    let started = std::time::Instant::now();
    #[cfg(not(any(feature = "callback-probe", feature = "benchmark")))]
    let result = guard.0.engine.run(request, cancelled)?;
    #[cfg(all(feature = "benchmark", not(feature = "callback-probe")))]
    let (result, command_wait) = guard.0.engine.run_profiled(request, cancelled)?;
    #[cfg(all(feature = "benchmark", feature = "callback-probe"))]
    let command_wait: Option<u64> = None;
    #[cfg(feature = "callback-probe")]
    let result = guard.0.probe.run(payload, &cancelled)?;
    #[cfg(feature = "benchmark")]
    let engine_ns = started.elapsed().as_nanos() as u64;
    if guard.0.closed.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    // Move the engine's JSON tree into the envelope. Interpolating it into
    // json! would allocate a second copy of every message and attachment.
    #[cfg(feature = "benchmark")]
    let mut reply =
        json!({"ok":true,"data":null,"engineNs":engine_ns,"commandWaitNs":command_wait});
    #[cfg(not(feature = "benchmark"))]
    let mut reply = json!({"ok":true,"data":null});
    reply["data"] = result;
    Ok(serde_json::to_string(&reply)?)
}
fn boundary(f: impl FnOnce() -> Result<String, Error>) -> String {
    match catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(Error::Internal)) {
        Ok(v) => v,
        Err(e) => json!({"ok":false,"error":e.to_string()}).to_string(),
    }
}

/// # Safety
/// Both pointers must be null or refer to readable, NUL-terminated strings for this call.
unsafe fn open_strings(
    directory: *const c_char,
    key: *const c_char,
    mailboxes: Mailboxes,
) -> Option<u64> {
    if directory.is_null() || key.is_null() {
        return None;
    }
    // SAFETY: checked non-null and the caller guarantees valid strings.
    let path = unsafe { CStr::from_ptr(directory) }.to_str().ok()?;
    let secret = unsafe { CStr::from_ptr(key) }.to_str().ok()?;
    open(path, secret, mailboxes)
}

/// A successful open has a nonzero handle and zero diagnostic fields.
/// Failure only reports numeric categories, never native error strings.
#[derive(Debug, Default)]
#[repr(C)]
pub struct OpenStatus {
    pub handle: u64,
    pub step: u32,
    pub sqlite_code: i32,
}

/// As spoke_open_connected for include_samples=0, or spoke_open for 1.
/// # Safety
/// Both pointers must be null or refer to readable, NUL-terminated strings for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_open_with_status(
    directory: *const c_char,
    key: *const c_char,
    include_samples: u8,
) -> OpenStatus {
    let attempt = catch_unwind(|| {
        open_diagnostic::capture(|| {
            let mailboxes = match include_samples {
                0 => Mailboxes::Connected,
                1 => Mailboxes::All,
                _ => return None,
            };
            // SAFETY: the caller upholds the same contract.
            unsafe { open_strings(directory, key, mailboxes) }
        })
    });
    match attempt {
        Ok(Ok(handle)) => OpenStatus {
            handle,
            ..OpenStatus::default()
        },
        Ok(Err(failure)) => OpenStatus {
            handle: 0,
            step: failure.step as u32,
            sqlite_code: failure.sqlite_code,
        },
        Err(_) => OpenStatus {
            step: Step::Internal as u32,
            ..OpenStatus::default()
        },
    }
}

/// Opens every mailbox, including samples. For isolated checks and explicit sample databases.
/// # Safety
/// Both pointers must be null or refer to readable, NUL-terminated strings for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_open(directory: *const c_char, key: *const c_char) -> u64 {
    // SAFETY: the caller upholds the same contract.
    unsafe { spoke_open_with_status(directory, key, 1) }.handle
}
/// Opens real mailboxes only. Samples in an older profile stay on disk, unopened and unchanged.
/// # Safety
/// Both pointers must be null or refer to readable, NUL-terminated strings for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_open_connected(directory: *const c_char, key: *const c_char) -> u64 {
    // SAFETY: the caller upholds the same contract.
    unsafe { spoke_open_with_status(directory, key, 0) }.handle
}
/// # Safety
/// payload must be null or a valid NUL-terminated byte string. The caller
/// owns the returned string and releases it exactly once with spoke_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_call(handle: u64, id: u64, payload: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        let response = boundary(|| {
            if payload.is_null() {
                return Err(Error::Invalid);
            }
            // SAFETY: the pointer is non-null and valid for the duration of this call.
            let input = unsafe { CStr::from_ptr(payload) }
                .to_str()
                .map_err(|_| Error::Invalid)?;
            call(handle, id, input)
        });
        CString::new(response)
            .map(CString::into_raw)
            .unwrap_or_default()
    })
    .unwrap_or_default()
}
#[unsafe(no_mangle)]
pub extern "C" fn spoke_cancel(handle: u64, id: u64) {
    let _ = catch_unwind(|| {
        if let Some(a) = get(handle)
            && let Ok(active) = a.active.lock()
            && let Some(c) = active.get(&id)
        {
            c.store(true, Ordering::Release)
        }
    });
}
/// A final, nonblocking decision for a desktop app about to exit. Never
/// cancel a delivery to make it return sooner.
#[unsafe(no_mangle)]
pub extern "C" fn spoke_try_stop_delivery(handle: u64) -> u8 {
    catch_unwind(|| {
        #[cfg(not(feature = "callback-probe"))]
        {
            // This runs on the window thread. Even the handle lookup can wait
            // until the next quit check if another window is opening or closing.
            let Ok(instances) = REGISTRY.try_lock() else {
                return 0;
            };
            if let Some(app) = instances.get(&handle) {
                return u8::from(app.engine.try_stop_delivery());
            }
        }
        #[cfg(feature = "callback-probe")]
        let _ = handle;
        1
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn spoke_close(handle: u64) {
    let _ = catch_unwind(|| {
        let app = REGISTRY.lock().ok().and_then(|mut r| r.remove(&handle));
        if let Some(a) = app {
            a.closed.store(true, Ordering::Release);
            if let Ok(active) = a.active.lock() {
                for c in active.values() {
                    c.store(true, Ordering::Release)
                }
            }
        }
    });
}
/// # Safety
/// result must be null or an unmodified, still-owned return from spoke_call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_free(result: *mut c_char) {
    if !result.is_null() {
        let _ = catch_unwind(|| {
            // SAFETY: only a pointer from CString::into_raw is accepted.
            let mut bytes = unsafe { CString::from_raw(result) }.into_bytes_with_nul();
            bytes.zeroize();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn library_kind_matches_the_available_commands() {
        // SAFETY: spoke_build returns a constant, NUL-terminated string.
        let first = unsafe { CStr::from_ptr(spoke_build()) };
        #[cfg(feature = "callback-probe")]
        assert_eq!(first, c"spoke.v1.callback");
        #[cfg(all(not(feature = "callback-probe"), feature = "benchmark"))]
        assert_eq!(first, c"spoke.v1.benchmark");
        #[cfg(not(any(feature = "callback-probe", feature = "benchmark")))]
        assert_eq!(first, c"spoke.v1.mail");
        assert_eq!(first.as_ptr(), spoke_build());
    }

    fn send(h: u64, id: u64, v: Value) -> Value {
        let input = CString::new(v.to_string()).unwrap();
        unsafe {
            let output = spoke_call(h, id, input.as_ptr());
            assert!(!output.is_null());
            let value = serde_json::from_slice(CStr::from_ptr(output).to_bytes()).unwrap();
            spoke_free(output);
            value
        }
    }
    #[cfg(all(feature = "benchmark", not(feature = "callback-probe")))]
    #[test]
    fn local_call_reports_only_its_own_wait_time() {
        let dir = tempfile::tempdir().unwrap();
        let h = open(
            dir.path().to_str().unwrap(),
            &STANDARD.encode([4; 32]),
            Mailboxes::All,
        )
        .unwrap();
        assert_eq!(
            send(h, 1, json!({"op":"benchmarkSeed","perAccount":12}))["ok"],
            true
        );
        let page = send(h, 2, json!({"op":"list","limit":2}));
        let wait = page["commandWaitNs"].as_u64().unwrap();
        assert_eq!(page["data"]["storeWaitNs"], wait);
        let row = &page["data"]["rows"][0];
        let open = send(
            h,
            3,
            json!({"op":"thread","accountId":row["accountId"],"threadId":row["threadId"]}),
        );
        assert!(open["data"].is_array());
        let archive = send(
            h,
            4,
            json!({"op":"mutate","keys":[{"accountId":row["accountId"],"threadId":row["threadId"]}],"action":{"kind":"archive"}}),
        );
        let undo = send(
            h,
            5,
            json!({"op":"undo","receipt":archive["data"]["receipt"]}),
        );
        for call in [&page, &open, &archive, &undo] {
            assert_eq!(call["ok"], true);
            assert!(call["commandWaitNs"].as_u64().unwrap() <= call["engineNs"].as_u64().unwrap());
        }
        let fill = send(h, 6, json!({"op":"benchmarkBackfill","accountId":"work"}));
        assert_eq!(fill["ok"], true);
        assert!(fill["commandWaitNs"].is_null());
        assert!(fill["data"]["waitNs"].is_u64());
        spoke_close(h);
    }

    #[cfg(not(feature = "callback-probe"))]
    #[test]
    fn opening_reports_only_the_failing_step_and_sqlite_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().to_str().unwrap()).unwrap();
        let key = CString::new(STANDARD.encode([31; 32])).unwrap();
        let wrong = CString::new(STANDARD.encode([54; 32])).unwrap();
        let attempt = |key: &CStr, samples| unsafe {
            spoke_open_with_status(path.as_ptr(), key.as_ptr(), samples)
        };
        let bad = attempt(&key, 2);
        assert_eq!((bad.handle, bad.step, bad.sqlite_code), (0, 1, 0));
        let opened = attempt(&key, 1);
        assert_ne!(opened.handle, 0);
        assert_eq!((opened.step, opened.sqlite_code), (0, 0));
        let busy = attempt(&key, 0);
        assert_eq!((busy.handle, busy.step, busy.sqlite_code), (0, 4, 0));
        spoke_close(opened.handle);
        let mismatch = attempt(&wrong, 0);
        assert_eq!((mismatch.handle, mismatch.step), (0, 5));
        assert_ne!(mismatch.sqlite_code, 0);
        let bad = unsafe { spoke_open_with_status(std::ptr::null(), key.as_ptr(), 0) };
        assert_eq!((bad.handle, bad.step, bad.sqlite_code), (0, 1, 0));
        let retry = attempt(&key, 0);
        assert_ne!(retry.handle, 0);
        assert_eq!((retry.step, retry.sqlite_code), (0, 0));
        spoke_close(retry.handle);
    }

    #[cfg(not(feature = "callback-probe"))]
    #[test]
    fn api_handles_pages_and_stale_handles() {
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().to_str().unwrap()).unwrap();
        let key = CString::new(STANDARD.encode([77; 32])).unwrap();
        let h = unsafe { spoke_open(path.as_ptr(), key.as_ptr()) };
        assert_ne!(h, 0);
        assert_eq!(send(h, 1, json!({"op":"sample"}))["ok"], true);
        let first = send(h, 2, json!({"op":"list","limit":2}));
        assert_eq!(first["data"]["rows"].as_array().unwrap().len(), 2);
        let receipt = send(
            h,
            3,
            json!({"op":"mutate","keys":[{"accountId":"work","threadId":"quote"}],"action":{"kind":"archive"}}),
        );
        assert_eq!(
            send(
                h,
                4,
                json!({"op":"undo","receipt":receipt["data"]["receipt"]})
            )["ok"],
            true
        );
        assert_eq!(
            send(h, 5, json!({"op":"unknown","secret":"private"})),
            json!({"ok":false,"error":"invalid"})
        );
        spoke_cancel(h, 1);
        let instances = REGISTRY.lock().unwrap();
        let busy = spoke_try_stop_delivery(h);
        drop(instances);
        assert_eq!(busy, 0);
        let stop = || {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while spoke_try_stop_delivery(h) == 0 {
                assert!(std::time::Instant::now() < until);
                std::thread::yield_now();
            }
        };
        stop();
        stop();
        spoke_close(h);
        stop();
        spoke_close(h);
        assert_eq!(send(h, 6, json!({"op":"accounts"}))["ok"], false);
    }
    #[cfg(not(feature = "callback-probe"))]
    #[test]
    fn connected_handles_hide_samples_that_the_ordinary_open_still_shows() {
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().to_str().unwrap()).unwrap();
        let key = CString::new(STANDARD.encode([78; 32])).unwrap();
        let connect = || unsafe { spoke_open_connected(path.as_ptr(), key.as_ptr()) };
        let accounts = |h| {
            send(h, 9, json!({"op":"accounts"}))["data"]
                .as_array()
                .unwrap()
                .len()
        };
        let refused = |h| {
            assert_ne!(h, 0);
            assert_eq!(accounts(h), 0);
            assert_eq!(
                send(h, 1, json!({"op":"sample"})),
                json!({"ok":false,"error":"unavailable"})
            );
            let page = send(h, 2, json!({"op":"list"}));
            assert_eq!(page["data"]["rows"], json!([]));
            assert_eq!(
                send(
                    h,
                    3,
                    json!({"op":"thread","accountId":"work","threadId":"quote"})
                ),
                json!({"ok":false,"error":"wrongAccount"})
            );
            spoke_close(h);
        };
        refused(connect());
        let h = unsafe { spoke_open(path.as_ptr(), key.as_ptr()) };
        assert_eq!(send(h, 1, json!({"op":"sample"}))["ok"], true);
        spoke_close(h);
        refused(connect());
        let h = unsafe { spoke_open(path.as_ptr(), key.as_ptr()) };
        assert_eq!(accounts(h), 2);
        spoke_close(h);
    }
    #[cfg(feature = "callback-probe")]
    #[test]
    fn probe_cannot_open_mail_or_run_mail_commands() {
        let dir = tempfile::tempdir().unwrap();
        let key = STANDARD.encode([13; 32]);
        let h = open(dir.path().to_str().unwrap(), &key, Mailboxes::All).unwrap();
        let invoke = |action| send(h, 1, json!({"op":"callbackProbe", "action":action}));
        assert_eq!(invoke("status")["data"]["status"], "idle");
        let first = invoke("start");
        assert_eq!(first["data"]["status"], "waiting");
        assert!(
            first["data"]["url"]
                .as_str()
                .unwrap()
                .starts_with("http://127.0.0.1:")
        );
        assert_eq!(invoke("start")["error"], "conflict");
        for op in ["list", "sample", "connect", "queue", "benchmarkSeed"] {
            assert_eq!(send(h, 2, json!({"op":op}))["error"], "invalid");
        }
        assert_eq!(invoke("cancel")["data"]["status"], "idle");
        assert!(invoke("status")["data"].get("url").is_none());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        spoke_close(h);
        assert_eq!(invoke("status")["error"], "unavailable");
    }
    #[test]
    fn no_unwind_or_sensitive_response() {
        let s = boundary(|| panic!("synthetic"));
        assert_eq!(
            serde_json::from_str::<Value>(&s).unwrap(),
            json!({"ok":false,"error":"internal"})
        );
        unsafe {
            assert_eq!(spoke_open(std::ptr::null(), std::ptr::null()), 0);
            assert_eq!(spoke_open_connected(std::ptr::null(), std::ptr::null()), 0);
            spoke_free(std::ptr::null_mut());
        }
    }
}
