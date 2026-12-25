//! The same requests through two layers.
//!
//! direct  `Engine::run` with a typed request. It returns a JSON value tree.
//! bridge  the C functions of `spoke.h`, used as an app uses them: encode the
//!         request, call, decode typed values, free. Rust's JSON code stands in
//!         for the decoder of Swift, Kotlin or C#.
use crate::sys;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use spoke_bench::fixture;
use spoke_core::{Engine, Request};
use spoke_model::{Message, Mutation, ThreadKey};
use spoke_store::{Row, View};
use std::{
    ffi::{CStr, CString, c_char},
    hint::black_box,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

/// Root key of every benchmark store. The mail in it is synthetic.
pub const KEY: [u8; 32] = [0x5b; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Direct,
    Bridge,
}
impl Layer {
    pub const ALL: [Self; 2] = [Self::Direct, Self::Bridge];
    pub fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Bridge => "bridge",
        }
    }
}

/// Nanoseconds one request took its caller.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub start: Instant,
    pub total: u64,
    /// `Engine::run`, including any wait for the engine's lock. The library
    /// reports it in a bridge response.
    pub engine: u64,
    /// Request to JSON text. Zero without the bridge, like all that follow
    /// except `cpu`.
    pub encode: u64,
    /// `spoke_call`: the engine and the JSON work on both sides of it.
    pub call: u64,
    /// JSON text to typed values.
    pub decode: u64,
    /// `spoke_free`, which wipes the text first.
    pub free: u64,
    /// Length of the response text.
    pub bytes: u64,
    /// CPU time of the calling thread.
    pub cpu: Option<u64>,
}
impl Timing {
    /// Both requests, one right after the other.
    pub fn then(self, next: Self) -> Self {
        Self {
            start: self.start,
            total: self.total + next.total,
            engine: self.engine + next.engine,
            encode: self.encode + next.encode,
            call: self.call + next.call,
            decode: self.decode + next.decode,
            free: self.free + next.free,
            bytes: self.bytes + next.bytes,
            cpu: self.cpu.zip(next.cpu).map(|(one, two)| one + two),
        }
    }
}

/// What a client sends. docs/bindings.md describes the fields.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ask<'a> {
    List {
        account_id: Option<&'a str>,
        view: View,
        query: &'a str,
        limit: usize,
        offset: usize,
    },
    Thread {
        account_id: &'a str,
        thread_id: &'a str,
    },
    Mutate {
        keys: &'a [ThreadKey],
        action: &'a Mutation,
    },
    Undo {
        receipt: &'a str,
    },
    Changes {
        since: u64,
    },
    /// Imports the fixture into an empty store. Needs the `benchmark` feature.
    BenchmarkSeed {
        per_account: usize,
    },
    /// Applies the next page of older mail as sync does. Needs the feature too.
    BenchmarkBackfill {
        account_id: &'a str,
    },
}
impl Ask<'_> {
    fn typed(&self) -> Request {
        let value = serde_json::to_value(self).expect("a request is JSON");
        serde_json::from_value(value).unwrap_or_else(|e| panic!("the engine refused {self:?}: {e}"))
    }
}

#[derive(Debug, Deserialize)]
pub struct ListPage {
    pub rows: Vec<Row>,
    pub more: bool,
    pub incomplete: bool,
    pub offline: bool,
    pub version: u64,
}
#[derive(Debug, Deserialize)]
pub struct Edited {
    pub receipt: String,
    pub changed: u64,
}
#[derive(Debug, Deserialize)]
pub struct Changes {
    pub version: u64,
    pub reset: bool,
    pub keys: Vec<ThreadKey>,
}
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backfilled {
    pub messages: u64,
    /// Waiting for the engine's lock.
    pub wait_ns: u64,
    /// Holding it, over all locked parts of the page.
    pub hold_ns: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply<T> {
    data: T,
    engine_ns: u64,
}

/// The C interface through pointers the optimizer cannot see through. A real
/// caller is another language, so nothing may be inlined across the boundary.
#[derive(Clone, Copy)]
struct Abi {
    open: unsafe extern "C" fn(*const c_char, *const c_char) -> u64,
    call: unsafe extern "C" fn(u64, u64, *const c_char) -> *mut c_char,
    close: extern "C" fn(u64),
    free: unsafe extern "C" fn(*mut c_char),
}

#[derive(Clone)]
enum Inner {
    Direct(Arc<Engine>),
    Bridge { handle: u64, abi: Abi },
}

/// An open mailbox. A clone is the same mailbox for another thread.
#[derive(Clone)]
pub struct Client {
    inner: Inner,
    /// Request identifiers, unique per handle.
    ids: Arc<AtomicU64>,
}

fn nanoseconds(from: Instant, to: Instant) -> u64 {
    to.duration_since(from).as_nanos() as u64
}
/// CPU time of this thread since `start`, itself a reading of the clock.
fn spent(start: Option<u64>) -> Option<u64> {
    Some(sys::thread_cpu()?.saturating_sub(start?))
}

impl Client {
    /// Opens the store in `directory` and says how long that took.
    pub fn open(layer: Layer, directory: &Path) -> (Self, u64) {
        let start = Instant::now();
        let inner = match layer {
            Layer::Direct => {
                let engine = Engine::open(directory, &KEY).expect("open the store");
                Inner::Direct(Arc::new(engine))
            }
            Layer::Bridge => {
                let abi = black_box(Abi {
                    open: spoke::spoke_open,
                    call: spoke::spoke_call,
                    close: spoke::spoke_close,
                    free: spoke::spoke_free,
                });
                let path = directory.to_str().expect("a UTF-8 path");
                let path = CString::new(path).expect("a path without NUL");
                let key = CString::new(fixture::base64(&KEY)).expect("base64");
                // SAFETY: two NUL-terminated strings that outlive the call.
                let handle = unsafe { (abi.open)(path.as_ptr(), key.as_ptr()) };
                assert_ne!(handle, 0, "spoke_open could not open the store");
                Inner::Bridge { handle, abi }
            }
        };
        let client = Self {
            inner,
            ids: Arc::new(AtomicU64::new(1)),
        };
        (client, nanoseconds(start, Instant::now()))
    }

    /// Closes the store. No other thread may still use it.
    pub fn close(self) {
        match self.inner {
            Inner::Direct(engine) => {
                Arc::into_inner(engine).expect("no other thread uses the engine");
            }
            Inner::Bridge { handle, abi } => (abi.close)(handle),
        }
    }

    /// Runs one request. A run cannot continue after a refused one.
    pub fn call<T: DeserializeOwned>(&self, ask: &Ask) -> (T, Timing) {
        match &self.inner {
            Inner::Direct(engine) => {
                let request = ask.typed();
                let cancel = Arc::default();
                let cpu = sys::thread_cpu();
                let start = Instant::now();
                let result = engine.run(request, cancel);
                let end = Instant::now();
                let cpu = spent(cpu);
                let value = result.unwrap_or_else(|e| panic!("{ask:?} failed: {e}"));
                let data = serde_json::from_value(value)
                    .unwrap_or_else(|e| panic!("{ask:?} returned something else: {e}"));
                let timing = Timing {
                    start,
                    total: nanoseconds(start, end),
                    engine: nanoseconds(start, end),
                    encode: 0,
                    call: 0,
                    decode: 0,
                    free: 0,
                    bytes: 0,
                    cpu,
                };
                (data, timing)
            }
            Inner::Bridge { handle, abi } => {
                let id = self.ids.fetch_add(1, Ordering::Relaxed);
                let cpu = sys::thread_cpu();
                let start = Instant::now();
                let mut request = serde_json::to_vec(ask).expect("a request is JSON");
                request.push(0);
                let encoded = Instant::now();
                // SAFETY: JSON text has no NUL of its own. This one ends it,
                // and the buffer outlives the call.
                let raw = unsafe { (abi.call)(*handle, id, request.as_ptr().cast()) };
                let returned = Instant::now();
                assert!(!raw.is_null(), "spoke_call returned null for {ask:?}");
                // SAFETY: a result is a NUL-terminated string that belongs to
                // this caller until it frees it.
                let text = unsafe { CStr::from_ptr(raw) }.to_bytes();
                let reply = serde_json::from_slice::<Reply<T>>(text);
                let decoded = Instant::now();
                let bytes = text.len() as u64;
                let refused = reply
                    .is_err()
                    .then(|| String::from_utf8_lossy(&text[..text.len().min(200)]).into_owned());
                let freeing = Instant::now();
                // SAFETY: freed once. `reply` owns its values, so nothing
                // refers to the text any more.
                unsafe { (abi.free)(raw) };
                let end = Instant::now();
                let cpu = spent(cpu);
                let reply = reply.unwrap_or_else(|e| {
                    panic!("{ask:?} failed: {e} in {}", refused.unwrap_or_default())
                });
                let timing = Timing {
                    start,
                    total: nanoseconds(start, end),
                    engine: reply.engine_ns,
                    encode: nanoseconds(start, encoded),
                    call: nanoseconds(encoded, returned),
                    decode: nanoseconds(returned, decoded),
                    free: nanoseconds(freeing, end),
                    bytes,
                    cpu,
                };
                (reply.data, timing)
            }
        }
    }

    /// One page of the inbox, or of the matches when there is a query.
    pub fn list(
        &self,
        account_id: Option<&str>,
        query: &str,
        limit: usize,
        offset: usize,
    ) -> (ListPage, Timing) {
        self.call(&Ask::List {
            account_id,
            view: View::Inbox,
            query,
            limit,
            offset,
        })
    }
    pub fn thread(&self, account_id: &str, thread_id: &str) -> (Vec<Message>, Timing) {
        self.call(&Ask::Thread {
            account_id,
            thread_id,
        })
    }
}
