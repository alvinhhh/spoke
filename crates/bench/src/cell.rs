//! One measured cell: one layer under one load, in its own process and on its
//! own copy of the fixture. Every response is compared with the expected
//! results, outside the timed interval.
use crate::{
    client::{Ask, Backfilled, Changes, Client, Edited, KEY, Layer, ListPage, Timing},
    oracle::{DEEP_OFFSET, Entry, Expect, Opening, PAGE, Rng, State, fingerprint, ordinal},
    sys::{self, Conditions, Memory, Priority, Usage},
};
use serde::{Deserialize, Serialize};
use spoke_bench::fixture;
use spoke_model::{Mutation, ThreadKey};
use spoke_store::{Store, View};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    Idle,
    /// Older mail arrives through the same engine, page after page.
    Backfill,
}
impl Load {
    pub const ALL: [Self; 2] = [Self::Idle, Self::Backfill];
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Backfill => "backfill",
        }
    }
}

/// Pauses of the two threads, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pace {
    /// Mean of the exponential pause before each request.
    pub think: u64,
    /// Bounds of the uniform pause after each sync page.
    pub gap: (u64, u64),
}

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub layer: Layer,
    pub load: Load,
    pub round: u64,
    pub samples: usize,
    pub pace: Pace,
}

/// One operation. Entry `n` of every list belongs to its `n`th sample.
/// Nanoseconds, except `bytes`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Samples {
    /// Start of the request within the timed window.
    pub at: Vec<u64>,
    pub total: Vec<u64>,
    pub engine: Vec<u64>,
    pub encode: Vec<u64>,
    pub call: Vec<u64>,
    pub decode: Vec<u64>,
    pub free: Vec<u64>,
    pub bytes: Vec<u64>,
    /// Empty where threads have no usable clock.
    pub cpu: Vec<u64>,
}

/// Sync pages that ended inside the timed window. Nanoseconds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Pages {
    /// End of the page within the timed window.
    pub end: Vec<u64>,
    pub total: Vec<u64>,
    /// Waiting for the engine's lock.
    pub wait: Vec<u64>,
    /// Holding it.
    pub hold: Vec<u64>,
}

/// Memory of the measuring process, expected results and samples included.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stages {
    pub before_open: Memory,
    pub after_open: Memory,
    pub warm: Memory,
    pub end: Memory,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cell {
    pub layer: String,
    pub load: String,
    pub round: u64,
    /// Whether the two threads got the scheduling classes of the app.
    pub prioritized: bool,
    pub open_ns: u64,
    pub window_ns: u64,
    /// Responses that matched the expected results, warm-up included.
    pub checked: u64,
    pub ops: BTreeMap<String, Samples>,
    pub pages: Pages,
    /// Messages in each account at the end, counted after a reopen.
    pub messages: BTreeMap<String, u64>,
    pub memory: Stages,
    /// Counters of the process over the timed window.
    pub usage: Usage,
    pub before: Conditions,
    pub after: Conditions,
}

// ---------------------------------------------------------------- backfill

struct Landed {
    account: String,
    end: Instant,
    total: u64,
    page: Backfilled,
}
struct Backfill {
    stop: Arc<AtomicBool>,
    landed: Arc<AtomicUsize>,
    worker: JoinHandle<Vec<Landed>>,
}
impl Backfill {
    /// One sync thread that serves the accounts in turn, as the apps do.
    fn start(client: Client, gap: (u64, u64), seed: u64) -> Self {
        let (stop, landed) = (Arc::<AtomicBool>::default(), Arc::<AtomicUsize>::default());
        let (stopped, count) = (stop.clone(), landed.clone());
        let worker = std::thread::spawn(move || {
            sys::prioritize(Priority::Background);
            let mut rng = Rng(seed);
            let mut pages = vec![];
            for account in fixture::accounts().iter().cycle() {
                let ask = Ask::BenchmarkBackfill {
                    account_id: &account.id,
                };
                let (page, timing) = client.call::<Backfilled>(&ask);
                pages.push(Landed {
                    account: account.id.clone(),
                    end: Instant::now(),
                    total: timing.total,
                    page,
                });
                count.fetch_add(1, Ordering::Release);
                std::thread::sleep(Duration::from_millis(rng.range(gap)));
                if stopped.load(Ordering::Acquire) {
                    break;
                }
            }
            pages
        });
        let backfill = Self {
            stop,
            landed,
            worker,
        };
        // The window starts once both accounts have received a page.
        while backfill.landed.load(Ordering::Acquire) < 2 && !backfill.worker.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        backfill
    }
    fn finish(self) -> Vec<Landed> {
        self.stop.store(true, Ordering::Release);
        self.worker.join().expect("the backfill thread failed")
    }
}

// ---------------------------------------------------------------- workload

#[derive(Clone, Copy)]
enum Slot {
    Inbox,
    Deep,
    Canonical(usize),
    Recent,
    Random,
    /// An archive and its undo.
    Archive,
    /// Two samples: set and clear.
    Star,
    Read,
    Search(usize),
}

/// Every operation `samples` times, in one random order over the whole cell.
fn schedule(samples: usize, searches: usize, rng: &mut Rng) -> Vec<Slot> {
    let mut slots = vec![];
    let mut add = |slot, times| slots.extend(std::iter::repeat_n(slot, times));
    add(Slot::Inbox, samples);
    add(Slot::Deep, samples);
    for class in 0..fixture::CANONICAL_LENGTHS.len() {
        add(Slot::Canonical(class), samples);
    }
    add(Slot::Recent, samples);
    add(Slot::Random, samples);
    add(Slot::Archive, samples);
    add(Slot::Star, samples.div_ceil(2));
    add(Slot::Read, samples.div_ceil(2));
    for search in 0..searches {
        add(Slot::Search(search), samples);
    }
    rng.shuffle(&mut slots);
    slots
}

struct Work<'a> {
    client: &'a Client,
    expect: &'a Expect,
    backfill: bool,
    think: f64,
    rng: Rng,
    /// Start of the timed window. Nothing is recorded before it.
    window: Option<Instant>,
    ops: BTreeMap<String, Samples>,
    /// Engine version of the latest list.
    version: u64,
    /// Openings of each canonical size so far.
    turns: [usize; fixture::CANONICAL_LENGTHS.len()],
    checked: u64,
}

fn key(entry: &Entry) -> ThreadKey {
    ThreadKey {
        account_id: entry.account.clone(),
        thread_id: entry.thread.clone(),
    }
}

impl<'a> Work<'a> {
    fn pause(&mut self) {
        let pause = self.rng.exponential(self.think);
        std::thread::sleep(Duration::from_secs_f64(pause / 1e3));
    }
    fn record(&mut self, name: &str, timing: Timing) {
        let Some(window) = self.window else { return };
        if !self.ops.contains_key(name) {
            self.ops.insert(name.into(), Samples::default());
        }
        let samples = self.ops.get_mut(name).expect("just inserted");
        samples
            .at
            .push(timing.start.duration_since(window).as_nanos() as u64);
        samples.total.push(timing.total);
        samples.engine.push(timing.engine);
        samples.encode.push(timing.encode);
        samples.call.push(timing.call);
        samples.decode.push(timing.decode);
        samples.free.push(timing.free);
        samples.bytes.push(timing.bytes);
        samples.cpu.extend(timing.cpu);
    }

    fn rows(&mut self, what: &str, page: &ListPage, expected: &[Entry], more: bool) {
        let shown: Vec<Entry> = page
            .rows
            .iter()
            .map(|row| Entry {
                account: row.account_id.clone(),
                thread: row.thread_id.clone(),
                at: row.at,
                count: row.count,
            })
            .collect();
        let (first, extra) = shown.split_at(expected.len().min(shown.len()));
        assert_eq!(first, expected, "{what}: rows");
        // Backfill is older than the fixture. It can only fill up a page that
        // had room, which happens with a small prefix.
        let imported = |row: &Entry| {
            let mut accounts = self.expect.accounts.iter();
            let account = accounts.find(|account| account.id == row.account);
            account.is_some_and(|a| ordinal(&row.thread) >= fixture::thread_count(a))
        };
        assert!(
            extra.is_empty() || self.backfill && extra.iter().all(imported),
            "{what}: rows that do not belong there: {extra:?}"
        );
        assert!(
            page.more == more || self.backfill && page.more,
            "{what}: more is {}",
            page.more
        );
        assert_eq!(page.incomplete, self.backfill, "{what}: incomplete");
        assert!(!page.offline, "{what}: offline");
        self.version = page.version;
        self.checked += 1;
    }

    /// The first inbox page, without a conversation that was just archived.
    fn inbox(&mut self, without: Option<&Entry>) -> Timing {
        let expect = self.expect;
        let (page, timing) = self.client.list(None, "", PAGE, 0);
        let expected: Vec<Entry> = expect
            .inbox
            .iter()
            .filter(|entry| Some(*entry) != without)
            .take(PAGE)
            .cloned()
            .collect();
        let left = expect.inbox_threads - usize::from(without.is_some());
        self.rows("inbox", &page, &expected, left > PAGE);
        timing
    }

    fn open(&mut self, opening: &Opening) {
        self.pause();
        let entry = &opening.entry;
        let (messages, timing) = self.client.thread(&entry.account, &entry.thread);
        let name = &opening.name;
        assert_eq!(messages.len(), entry.count as usize, "{name}: messages");
        assert_eq!(messages[0].id, opening.first_id, "{name}: oldest");
        assert_eq!(
            messages[messages.len() - 1].id,
            opening.last_id,
            "{name}: newest"
        );
        let bytes: usize = messages.iter().map(|m| m.body.len()).sum();
        assert_eq!(bytes as u64, opening.body_bytes, "{name}: body bytes");
        self.checked += 1;
        self.record(name, timing);
    }

    /// The new first page, which an app shows after an action, and then the
    /// change feed, which it polls on its own schedule.
    fn feedback(&mut self, action: &str, first: Timing, target: &Entry, gone: bool) {
        let since = self.version;
        let list = self.inbox(gone.then_some(target));
        self.record(&format!("feedback.{action}"), first.then(list));

        let ask = Ask::Changes { since };
        let (changes, timing) = self.client.call::<Changes>(&ask);
        assert!(!changes.reset, "the change feed lost its place");
        assert!(changes.keys.contains(&key(target)), "change feed: {action}");
        assert!(changes.version >= self.version && self.version > since);
        self.checked += 1;
        self.record("changes", timing);
    }

    fn edit(&mut self, name: &str, target: &Entry, action: &Mutation) -> (Edited, Timing) {
        self.pause();
        let keys = [key(target)];
        let ask = Ask::Mutate {
            keys: &keys,
            action,
        };
        let (edited, timing) = self.client.call::<Edited>(&ask);
        assert_eq!(edited.changed, 1, "{name}: conversations changed");
        self.checked += 1;
        self.record(name, timing);
        (edited, timing)
    }

    fn run(&mut self, slot: Slot) {
        let expect: &'a Expect = self.expect;
        match slot {
            Slot::Inbox => {
                self.pause();
                let timing = self.inbox(None);
                self.record("list.inbox", timing);
            }
            Slot::Deep => {
                self.pause();
                let (page, timing) = self.client.list(None, "", PAGE, DEEP_OFFSET);
                self.rows("list.deep", &page, &expect.deep, expect.deep_more);
                self.record("list.deep", timing);
            }
            Slot::Canonical(class) => {
                // The two accounts take turns.
                let sizes = fixture::CANONICAL_LENGTHS.len();
                self.turns[class] += 1;
                let account = self.turns[class] % expect.accounts.len();
                self.open(&expect.canonical[account * sizes + class]);
            }
            Slot::Recent => {
                let opening = self.rng.pick(&expect.recent);
                self.open(opening);
            }
            Slot::Random => {
                let opening = self.rng.pick(&expect.random);
                self.open(opening);
            }
            Slot::Archive => {
                let target = self.rng.pick(&expect.archive);
                let (edited, timing) = self.edit("archive", target, &Mutation::Archive);
                self.feedback("archive", timing, target, true);

                self.pause();
                let ask = Ask::Undo {
                    receipt: &edited.receipt,
                };
                let ((), timing) = self.client.call(&ask);
                self.record("undo", timing);
                self.feedback("undo", timing, target, false);
            }
            Slot::Star => {
                let target = self.rng.pick(&expect.star);
                for value in [true, false] {
                    self.edit("star", target, &Mutation::Star { value });
                }
            }
            Slot::Read => {
                let target = self.rng.pick(&expect.read);
                for value in [false, true] {
                    self.edit("read", target, &Mutation::Read { value });
                }
            }
            Slot::Search(index) => {
                let search = &expect.searches[index];
                self.pause();
                let account = search.account.as_deref();
                let (page, timing) = self.client.list(account, &search.text, PAGE, 0);
                self.rows(&search.name, &page, &search.page, search.more);
                self.record(&search.name, timing);
            }
        }
    }
}

/// Reopens a closed store and compares the number of messages and the state
/// of every fixture conversation. Returns the messages in each account.
pub fn check_store(
    store: &Path,
    expect: &Expect,
    imported: &BTreeMap<String, u64>,
) -> BTreeMap<String, u64> {
    let store = Store::open(store, &KEY).expect("reopen the store");
    let mut found = BTreeMap::new();
    for account in &expect.accounts {
        let id = &account.id;
        let stats = &expect.stats[id];
        let mailbox = store.mailbox(id).expect("a fixture account");
        let count = mailbox.count().expect("count messages") as u64;
        let added = imported.get(id).copied().unwrap_or(0);
        assert_eq!(count, expect.per_account as u64 + added, "{id}: messages");
        // Backfill is older, so the first rows are the fixture's own.
        let now = fixture::ANCHOR;
        let rows = mailbox
            .list(View::All, "", now, stats.threads, Arc::default())
            .expect("list conversations");
        let state = fingerprint(rows.iter().map(|row| State {
            thread: &row.thread_id,
            at: row.at,
            count: row.count,
            unread: row.unread,
            starred: row.starred,
            files: row.has_attachments,
            folder: &row.folder,
        }));
        assert_eq!(state, stats.fingerprint, "{id}: state of conversations");
        found.insert(id.clone(), count);
    }
    found
}

pub fn run(store: &Path, expect: &Expect, plan: Plan) -> Cell {
    let before = sys::conditions();
    let prioritized = sys::prioritize(Priority::Person);
    let before_open = sys::memory();
    let (client, open_ns) = Client::open(plan.layer, store);
    let after_open = sys::memory();

    // Both layers and both loads of a round run the same schedule.
    let seed = 0x5eed ^ plan.round << 32;
    let mut work = Work {
        client: &client,
        expect,
        backfill: false,
        think: plan.pace.think as f64,
        rng: Rng(seed),
        window: None,
        ops: BTreeMap::new(),
        version: 0,
        turns: Default::default(),
        checked: 0,
    };
    let searches = expect.searches.len();
    for slot in schedule(plan.samples.min(5), searches, &mut Rng(seed ^ 1)) {
        work.run(slot);
    }
    let warm = sys::memory();

    let backfill = (plan.load == Load::Backfill)
        .then(|| Backfill::start(client.clone(), plan.pace.gap, seed ^ 2));
    work.backfill = backfill.is_some();
    let slots = schedule(plan.samples, searches, &mut Rng(seed ^ 3));
    let usage = sys::usage();
    let window = Instant::now();
    work.window = Some(window);
    for slot in slots {
        work.run(slot);
    }
    let end = Instant::now();
    let usage = sys::usage().since(usage);
    let memory = Stages {
        before_open,
        after_open,
        warm,
        end: sys::memory(),
    };
    let Work { ops, checked, .. } = work;

    let mut pages = Pages::default();
    let mut imported = BTreeMap::new();
    for landed in backfill.map(Backfill::finish).unwrap_or_default() {
        *imported.entry(landed.account).or_default() += landed.page.messages;
        if (window..=end).contains(&landed.end) {
            let at = landed.end.duration_since(window);
            pages.end.push(at.as_nanos() as u64);
            pages.total.push(landed.total);
            pages.wait.push(landed.page.wait_ns);
            pages.hold.push(landed.page.hold_ns);
        }
    }
    client.close();
    let messages = check_store(store, expect, &imported);

    Cell {
        layer: plan.layer.name().into(),
        load: plan.load.name().into(),
        round: plan.round,
        prioritized,
        open_ns,
        window_ns: end.duration_since(window).as_nanos() as u64,
        checked,
        ops,
        pages,
        messages,
        memory,
        usage,
        before,
        after: sys::conditions(),
    }
}
