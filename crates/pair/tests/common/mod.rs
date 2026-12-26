//! Loopback plumbing for the tests. Listeners exist only here.
#![allow(dead_code)] // Each test binary uses its own part of this file.

use spoke_pair::{
    Clock, Desktop, Device, DraftRequest, Error, Excerpt, Incoming, Invitation, Journal,
    PendingDraft, PendingPhone, Phone, Proposal, Result, Scope, SecretBytes, SecretStore,
    StoreError, Target, Waiting,
};
use std::{
    cell::Cell,
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Longer than any correct step takes, so a hang fails instead of blocking.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A cancel flag nobody sets.
pub fn go() -> AtomicBool {
    AtomicBool::new(false)
}

pub fn now() -> i64 {
    let past = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    past.as_secs() as i64
}

/// One place to keep things. Can be told to fail and can be interrupted.
#[derive(Default)]
pub struct Shelf {
    items: Mutex<HashMap<String, Vec<u8>>>,
    unreadable: Mutex<Option<StoreError>>,
    unwritable: Mutex<Option<StoreError>>,
    unsure: AtomicBool,
    during: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Shelf {
    /// Fail every call from now on, or none.
    pub fn fail(&self, fault: impl Into<Option<StoreError>>) {
        let fault = fault.into();
        *self.unreadable.lock().unwrap() = fault;
        *self.unwritable.lock().unwrap() = fault;
    }
    /// Reading still works, changing anything does not.
    pub fn freeze(&self, fault: StoreError) {
        self.fail(None);
        *self.unwritable.lock().unwrap() = Some(fault);
    }
    /// The next save happens and still reports an error.
    pub fn doubt_next_save(&self) {
        self.unsure.store(true, Ordering::SeqCst);
    }
    /// Run `act` in the middle of the next save, as another thread could.
    pub fn during_save(&self, act: impl FnOnce() + Send + 'static) {
        *self.during.lock().unwrap() = Some(Box::new(act));
    }
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.items.lock().unwrap().get(key).cloned()
    }
    pub fn put(&self, key: &str, bytes: &[u8]) {
        self.items.lock().unwrap().insert(key.into(), bytes.into());
    }
    pub fn is_empty(&self) -> bool {
        self.items.lock().unwrap().is_empty()
    }
    fn check(fault: &Mutex<Option<StoreError>>) -> Result<(), StoreError> {
        fault.lock().unwrap().map_or(Ok(()), Err)
    }
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Self::check(&self.unreadable)?;
        Ok(self.get(key))
    }
    fn save(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let during = self.during.lock().unwrap().take();
        if let Some(during) = during {
            during();
        }
        Self::check(&self.unwritable)?;
        self.put(key, bytes);
        if self.unsure.swap(false, Ordering::SeqCst) {
            return Err(StoreError::Failed);
        }
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        Self::check(&self.unwritable)?;
        self.items.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Stands in for a keychain and, apart from it, the app's own files.
#[derive(Default)]
pub struct Memory {
    pub secrets: Shelf,
    pub notes: Shelf,
}

impl Memory {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }
    /// What the disk holds at this moment, as an app finds it that was killed
    /// now and starts again.
    pub fn as_after_a_crash(&self) -> Arc<Self> {
        let copy = |shelf: &Shelf| Shelf {
            items: Mutex::new(shelf.items.lock().unwrap().clone()),
            ..Shelf::default()
        };
        Arc::new(Self {
            secrets: copy(&self.secrets),
            notes: copy(&self.notes),
        })
    }
}

impl SecretStore for Memory {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError> {
        Ok(self.secrets.load(key)?.map(SecretBytes::new))
    }
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError> {
        self.secrets.save(key, value.expose())
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.secrets.remove(key)
    }
}

impl Journal for Memory {
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.notes.load(key)
    }
    fn save(&self, key: &str, note: &[u8]) -> Result<(), StoreError> {
        self.notes.save(key, note)
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.notes.remove(key)
    }
}

/// Plain files, so that separate processes can prove durability. A real host
/// must use protected storage for the record.
pub struct Files {
    pub folder: PathBuf,
    /// The record can be read but not changed. Notes still can.
    pub locked: AtomicBool,
}

impl Files {
    fn read(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(self.folder.join(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(StoreError::Failed),
        }
    }
    fn write(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        let part = self.folder.join(format!("{key}.part"));
        let write = || {
            let mut file = fs::File::create(&part)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&part, self.folder.join(key))
        };
        write().map_err(|_| StoreError::Failed)
    }
    fn delete(&self, key: &str) -> Result<(), StoreError> {
        match fs::remove_file(self.folder.join(key)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(StoreError::Failed),
            _ => Ok(()),
        }
    }
    fn unlocked(&self) -> Result<(), StoreError> {
        if self.locked.load(Ordering::SeqCst) {
            Err(StoreError::Locked)
        } else {
            Ok(())
        }
    }
}

impl SecretStore for Files {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError> {
        Ok(self.read(key)?.map(SecretBytes::new))
    }
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError> {
        self.unlocked()?;
        self.write(key, value.expose())
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.unlocked()?;
        self.delete(key)
    }
}

impl Journal for Files {
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.read(key)
    }
    fn save(&self, key: &str, note: &[u8]) -> Result<(), StoreError> {
        self.write(key, note)
    }
    fn remove(&self, key: &str) -> Result<(), StoreError> {
        self.delete(key)
    }
}

/// Start near the peer's time, then advance only on request. A one-second
/// boundary during a handshake must not turn 119 simulated seconds into 120.
pub struct Shifted(AtomicI64);

impl Shifted {
    pub fn new(seconds: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(now() + seconds)))
    }
    pub fn advance(&self, seconds: i64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for Shifted {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// What a desktop app does around the crate: listen on loopback, hand every
/// connection to `accept` and pass on what arrives.
pub struct Host {
    pub desktop: Arc<Desktop>,
    pub address: SocketAddr,
    arrivals: Receiver<Result<Incoming>>,
    /// How many of them a test has looked at.
    taken: Cell<usize>,
    /// Everyone who connected, in order. Each leads to one arrival.
    visitors: Arc<Mutex<Vec<SocketAddr>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    pub fn start(desktop: Desktop) -> Self {
        Self::serve(Arc::new(desktop), "127.0.0.1:0".parse().unwrap())
    }

    pub fn serve(desktop: Arc<Desktop>, address: SocketAddr) -> Self {
        assert!(address.ip().is_loopback());
        let listener = TcpListener::bind(address).unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (sender, arrivals) = mpsc::channel();
        let visitors = Arc::<Mutex<Vec<_>>>::default();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (desktop, stop) = (Arc::clone(&desktop), Arc::clone(&stop));
            let visitors = Arc::clone(&visitors);
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let Ok((socket, from)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    };
                    visitors.lock().unwrap().push(from);
                    let (desktop, sender) = (Arc::clone(&desktop), sender.clone());
                    let stop = Arc::clone(&stop);
                    thread::spawn(move || drop(sender.send(desktop.accept(socket, &stop))));
                }
            })
        };
        Self {
            desktop,
            address,
            arrivals,
            taken: Cell::default(),
            visitors,
            stop,
            thread: Some(thread),
        }
    }

    /// The outcome of the next connection.
    pub fn next(&self) -> Result<Incoming> {
        let arrival = self.arrivals.recv_timeout(PATIENCE).expect("nobody came");
        self.taken.set(self.taken.get() + 1);
        arrival
    }
    pub fn phone(&self) -> PendingPhone {
        match self.next() {
            Ok(Incoming::Phone(phone)) => phone,
            other => panic!("expected a phone, got {other:?}"),
        }
    }
    pub fn draft(&self) -> PendingDraft {
        match self.next() {
            Ok(Incoming::Draft(draft)) => draft,
            other => panic!("expected a request, got {other:?}"),
        }
    }
    /// Whether nobody connected since the last look. Connections are taken in
    /// order, so one of our own shows whether there was another before it.
    pub fn is_quiet(&self) -> bool {
        let probe = TcpStream::connect(self.address).unwrap();
        let from = probe.local_addr().unwrap();
        let mut before = None;
        eventually("our own connection is taken", || {
            let visitors = self.visitors.lock().unwrap();
            before = visitors.iter().rposition(|visitor| *visitor == from);
            before.is_some()
        });
        drop(probe);
        let others = before.unwrap() - self.taken.get();
        for _ in 0..=others {
            let _ = self.next();
        }
        others == 0
    }
    pub fn invite(&self) -> Invitation {
        let lifetime = Duration::from_secs(60);
        let shown = self.desktop.invite(self.address, lifetime).unwrap();
        Invitation::parse(&shown.text()).unwrap()
    }
    /// Close the listener, as if the app was quit or the computer slept.
    pub fn stop(mut self) -> Arc<Desktop> {
        self.halt();
        Arc::clone(&self.desktop)
    }
    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.halt();
    }
}

pub fn open_desktop(store: &Arc<Memory>) -> Result<Desktop> {
    Desktop::open(store.clone(), store.clone(), "Studio Mac")
}

pub fn desktop(store: &Arc<Memory>) -> Desktop {
    open_desktop(store).unwrap()
}

pub fn open_phone(store: &Arc<Memory>) -> Result<Phone> {
    Phone::open(store.clone(), store.clone(), "Pixel")
}

pub fn phone(store: &Arc<Memory>) -> Phone {
    open_phone(store).unwrap()
}

/// Do something on the phone and on the desktop at the same time. One after the
/// other works as well, but then the first one waits a second for the other to
/// read its last message.
pub fn both<A: Send, B>(phone: impl FnOnce() -> A + Send, desktop: impl FnOnce() -> B) -> (A, B) {
    thread::scope(|scope| {
        let phone = scope.spawn(phone);
        let desktop = desktop();
        (phone.join().unwrap(), desktop)
    })
}

/// Both users approve. Returns what each side makes of it: the desktop as the
/// phone sees it and the phone as the desktop sees it.
pub fn try_pair(phone: &Phone, host: &Host) -> (Result<Device>, Result<Device>) {
    let pending = phone.pair(host.invite(), &go()).unwrap();
    let mut prompt = host.phone();
    let (code, old) = (pending.code().to_owned(), pending.replaces());
    both(
        || pending.approve(old.as_ref(), &go()),
        || prompt.approve(&code, &go()),
    )
}

pub fn pair(phone: &Phone, host: &Host) -> (Device, Device) {
    let (desktop, phone) = try_pair(phone, host);
    (desktop.unwrap(), phone.unwrap())
}

pub struct Pair {
    pub phone: Phone,
    pub host: Host,
    pub phone_store: Arc<Memory>,
    pub desktop_store: Arc<Memory>,
    /// The desktop as the phone knows it.
    pub to: Device,
    /// The phone as the desktop knows it.
    pub from: Device,
}

/// A phone and a desktop that are paired over loopback.
pub fn paired() -> Pair {
    let (phone_store, desktop_store) = (Memory::new(), Memory::new());
    let (phone, host) = (phone(&phone_store), Host::start(desktop(&desktop_store)));
    let (to, from) = pair(&phone, &host);
    Pair {
        phone,
        host,
        phone_store,
        desktop_store,
        to,
        from,
    }
}

pub fn target() -> Target {
    Target {
        account_id: "work".into(),
        thread_id: "quote".into(),
        revision: "7".into(),
    }
}

pub fn request() -> DraftRequest {
    request_at(now())
}

pub fn request_at(start: i64) -> DraftRequest {
    let scope = Scope {
        target: target(),
        expires_at: start + 120,
    };
    let excerpts = vec![
        excerpt(true, "How much is the venue?"),
        excerpt(false, "Correction: USD 650, not USD 700."),
    ];
    DraftRequest::new(scope, "Accept the corrected price", excerpts).unwrap()
}

pub fn excerpt(mine: bool, text: &str) -> Excerpt {
    let text = text.into();
    Excerpt { mine, text }
}

impl Pair {
    /// Send the standard request and take it on the desktop.
    pub fn ask(&self) -> (Waiting, PendingDraft) {
        let approved = request().approve(&self.to);
        let waiting = self.phone.send(approved, &go()).unwrap();
        (waiting, self.host.draft())
    }
}

/// The desktop's user approves and its model writes `text`.
pub fn answer(waiting: Waiting, draft: PendingDraft, text: &str) -> Proposal {
    let text = Some(text.to_owned());
    let (proposal, approved) = both(|| waiting.wait(&go()), || draft.approve(&go(), |_, _| text));
    approved.unwrap();
    proposal.unwrap()
}

/// Wait until something is true, without a fixed sleep.
pub fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < end, "never happened: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// A desktop's draft step that works until it is told to stop.
pub fn until_stopped(stop: &AtomicBool) -> Option<String> {
    eventually("the stop signal", || stop.load(Ordering::SeqCst));
    Some("too late".into())
}

/// Part of a TLS record: five bytes of header, then its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Kind,
    Major,
    Minor,
    Length,
    First,
    Middle,
    Last,
}

/// One byte to change on the way. Counts real records, so it hits what it is
/// meant to hit no matter how long they are.
#[derive(Clone, Copy, Debug)]
pub struct Change {
    pub to_desktop: bool,
    pub record: usize,
    pub part: Part,
}

/// TLS records in the order they were sent.
pub type Records = Vec<Vec<u8>>;

/// An attacker between the two devices. Copies all records and can change one
/// byte.
pub struct Wiretap {
    pub address: SocketAddr,
    from_phone: Arc<Mutex<Records>>,
    from_desktop: Arc<Mutex<Records>>,
    thread: JoinHandle<()>,
}

impl Wiretap {
    pub fn start(to: SocketAddr, change: Option<Change>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (from_phone, from_desktop) = (Arc::default(), Arc::default());
        let (up_log, down_log) = (Arc::clone(&from_phone), Arc::clone(&from_desktop));
        let up_change = change.filter(|change| change.to_desktop);
        let down_change = change.filter(|change| !change.to_desktop);
        let thread = thread::spawn(move || {
            let (phone, _) = listener.accept().unwrap();
            let desktop = TcpStream::connect(to).unwrap();
            let (phone_in, desktop_in) = (phone.try_clone().unwrap(), desktop.try_clone().unwrap());
            let up = thread::spawn(move || relay(phone_in, desktop, &up_log, up_change));
            relay(desktop_in, phone, &down_log, down_change);
            up.join().unwrap();
        });
        Self {
            address,
            from_phone,
            from_desktop,
            thread,
        }
    }

    /// Wait until both sides hung up. Returns what the phone sent and what the
    /// desktop sent, before any change.
    pub fn finish(self) -> (Records, Records) {
        self.thread.join().unwrap();
        let taken = |log: &Mutex<Records>| log.lock().unwrap().clone();
        (taken(&self.from_phone), taken(&self.from_desktop))
    }
}

fn relay(mut from: TcpStream, mut to: TcpStream, log: &Mutex<Records>, change: Option<Change>) {
    const HEADER: usize = 5;
    loop {
        let mut record = vec![0; HEADER];
        if from.read_exact(&mut record).is_err() {
            break;
        }
        let length = usize::from(u16::from_be_bytes([record[3], record[4]]));
        record.resize(HEADER + length, 0);
        if from.read_exact(&mut record[HEADER..]).is_err() {
            break;
        }
        let number = {
            let mut log = log.lock().unwrap();
            log.push(record.clone());
            log.len() - 1
        };
        if let Some(change) = change.filter(|change| change.record == number) {
            let at = match change.part {
                Part::Kind => 0,
                Part::Major => 1,
                Part::Minor => 2,
                Part::Length => 3,
                Part::First => HEADER,
                Part::Middle => HEADER + length / 2,
                Part::Last => HEADER + length - 1,
            };
            // The top bit, so a changed length is one that no record can have.
            // The receiver need not wait for more to see that it is wrong.
            record[at] ^= 0x80;
        }
        if to.write_all(&record).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack.windows(needle.len()).any(|part| part == needle)
}

/// Unwrap an error without needing the success type to print.
pub fn failure<T>(result: Result<T>) -> Error {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}
