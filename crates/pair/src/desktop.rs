//! The desktop: invites phones, answers requests its user approves.

use crate::{
    Error, Result,
    channel::{self, Channel},
    draft::{Brief, MAX_APPROVAL, check_draft, plain},
    invite::{Invitation, MAX_INVITATION},
    lock, net, opaque,
    store::{Journal, SecretStore},
    time::{Clock, Expiry, Start, SystemClock, Wait},
    tls::{self, DRAFT, Key, PAIR},
    trust::{Device, Keeper, MAX_DEVICES, Peer, Side, is_tidy},
    wire::{
        Answer, Ask, Decision, FRAME, Join, Order, PAIRING_FRAME, Reason, Reply, RequestId, Secret,
        Welcome,
    },
};
use std::{
    collections::HashMap,
    mem,
    net::{IpAddr, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Time to connect, prove who you are and say what you want.
pub(crate) const SETUP: Duration = Duration::from_secs(10);
/// Time for both people to approve a pairing.
pub(crate) const CEREMONY: Duration = Duration::from_secs(120);
/// Connections that may be in their setup phase at once, in all and from one
/// address.
const MAX_SETUPS: usize = 8;
const MAX_SETUPS_EACH: usize = 4;
/// Request ids remembered at once for each phone.
const MAX_SEEN: usize = 64;
const CODE_LENGTH: usize = 6;
const CODE_TRIES: u8 = 3;

/// The user's desktop. Open it only after the user turned pairing on.
pub struct Desktop {
    shared: Arc<Shared>,
}
opaque!(Desktop);

pub(crate) struct Shared {
    keeper: Keeper,
    invitation: Mutex<Invitations>,
    /// Stops each phone's latest request when a newer one arrives.
    live: Mutex<HashMap<Key, Arc<AtomicBool>>>,
    /// Requests already received, kept while their approval could still last.
    seen: Mutex<Vec<Seen>>,
    /// Where the connections in their setup phase come from.
    setups: Mutex<Vec<IpAddr>>,
    pub(crate) setup: Duration,
}

#[derive(Default)]
struct Invitations {
    open: Option<Open>,
    // The last phone may have scanned the old code but still be in the
    // listener queue. Retire it even if nobody has seen the prompt yet.
    pending: Option<Arc<AtomicBool>>,
}
impl Invitations {
    fn replace(&mut self, next: Option<Open>) {
        if let Some(stop) = self.pending.take() {
            stop.store(true, Ordering::Release);
        }
        self.open = next;
    }
}

struct Open {
    secret: Zeroizing<Secret>,
    expiry: Expiry,
}

struct Seen {
    phone: Key,
    id: RequestId,
    expiry: Expiry,
}

/// What a phone wants. Nothing has been approved yet.
#[derive(Debug)]
pub enum Incoming {
    /// A phone used the open invitation. Ask the user.
    Phone(PendingPhone),
    /// A paired phone asks for one draft. Ask the user.
    Draft(PendingDraft),
    /// A paired phone checked whether this desktop is reachable. It has been
    /// answered.
    Status(Device),
}

impl Desktop {
    /// Load this desktop's key and paired phones, and finish removals that did
    /// not reach the secret store. `name` is what phones show.
    ///
    /// An error means that a removed phone could still be in the record. There
    /// is nothing to listen with then: try again later, or offer the user
    /// [`reset`](Self::reset). Opening writes nothing new. The key is stored
    /// with the first paired phone.
    pub fn open(
        store: Arc<dyn SecretStore>,
        journal: Arc<dyn Journal>,
        name: &str,
    ) -> Result<Self> {
        Self::open_with_clock(store, journal, name, Arc::new(SystemClock))
    }

    /// Like [`open`](Self::open), with a clock that tests can move.
    pub fn open_with_clock(
        store: Arc<dyn SecretStore>,
        journal: Arc<dyn Journal>,
        name: &str,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        Ok(Self {
            shared: Arc::new(Shared {
                keeper: Keeper::open(store, journal, Side::Desktop, name, clock)?,
                invitation: Mutex::default(),
                live: Mutex::default(),
                seen: Mutex::default(),
                setups: Mutex::default(),
                setup: SETUP,
            }),
        })
    }

    /// Delete everything stored for pairing on this desktop without reading it.
    /// This is the way out of a damaged record, and it finishes an
    /// [`erase`](Self::erase) that failed. Every phone has to pair again. An
    /// error means that something is left, so call it again. Do not call it
    /// while a `Desktop` with the same store is in use.
    pub fn reset(store: &dyn SecretStore, journal: &dyn Journal) -> Result<()> {
        Keeper::reset(store, journal, Side::Desktop)
    }

    #[cfg(test)]
    pub(crate) fn with_setup(mut self, setup: Duration) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.setup = setup;
        }
        self
    }

    /// Open pairing to one phone for at most [`MAX_INVITATION`]. `address` is
    /// where the host's listener can be reached. A new invitation replaces the
    /// last one, and restarting the app ends it.
    pub fn invite(&self, address: SocketAddr, lifetime: Duration) -> Result<Invitation> {
        if lifetime.as_secs() == 0 || lifetime > MAX_INVITATION {
            return Err(Error::Invalid);
        }
        let keeper = &self.shared.keeper;
        let secret = Zeroizing::new(tls::random()?);
        let expiry = Expiry::after(&keeper.clock, lifetime);
        let invitation = Invitation {
            address: net::local(address)?,
            desktop: keeper.identity()?.public,
            secret: secret.clone(),
            expires_at: expiry.deadline(),
        };
        lock(&self.shared.invitation).replace(Some(Open { secret, expiry }));
        Ok(invitation)
    }

    /// Close pairing again, for example when the user leaves the QR screen.
    pub fn cancel_invitation(&self) {
        lock(&self.shared.invitation).replace(None);
    }

    /// Handle one connection from the host's listener. Returns once the phone has
    /// proved who it is and said what it wants. That takes at most ten seconds,
    /// and two more if the phone is told why it was refused. An error concerns
    /// this connection only, so keep accepting.
    pub fn accept(&self, mut socket: TcpStream, cancel: &AtomicBool) -> Result<Incoming> {
        let shared = &self.shared;
        let from = socket.peer_addr().map_err(|_| Error::Offline)?;
        let from = from.ip().to_canonical();
        if !net::is_local(from) {
            return Err(Error::Address);
        }
        let _slot = Slot::take(&shared.setups, from)?;
        let identity = shared.keeper.identity()?;
        net::prepare(&socket)?;
        let wait = Wait::new(cancel).within(shared.setup);
        let hello = channel::hello(&mut socket, &wait)?;
        let pairing = hello
            .client_hello()
            .alpn()
            .is_some_and(|mut names| names.any(|name| name == PAIR));
        let (keys, protocol) = if !pairing {
            let peers = shared.keeper.peers();
            (Some(peers.iter().map(|peer| peer.key).collect()), DRAFT)
        } else if shared.is_inviting() {
            // Unknown keys get past the handshake only while an invitation is
            // open, and only to present its secret.
            (None, PAIR)
        } else {
            // Nobody gets in, but the phone learns it from the real desktop.
            (Some(Vec::new()), PAIR)
        };
        let config = tls::server(&identity, keys, protocol)?;
        let tls = match hello.into_connection(config) {
            Ok(tls) => tls,
            Err((_, alert)) => {
                channel::farewell(&mut socket, alert, &wait);
                return Err(Error::Protocol);
            }
        };
        // The phone computes the time left after its handshake. Start
        // counting here so a slow request cannot give the desktop extra time.
        let started = Start::now(&shared.keeper.clock);
        let mut channel = Channel::new(socket, tls);
        if let Err(error) = channel.handshake(protocol, &wait) {
            channel.close(cancel);
            return Err(error);
        }
        let key = channel.peer()?;
        if pairing {
            Shared::join(shared, channel, key, identity.public, cancel, &wait)
        } else {
            Shared::serve(shared, channel, key, started, cancel, &wait)
        }
    }

    /// Phones that can ask for drafts.
    pub fn devices(&self) -> Vec<Device> {
        let peers = self.shared.keeper.peers();
        peers.iter().map(Peer::device).collect()
    }

    /// Stop trusting a phone. From this moment its running request ends and new
    /// connections are refused, whatever this returns.
    ///
    /// `Ok` means that this lasts. The phone is gone from the record, or its
    /// removal is noted in the journal and the next [`open`](Self::open)
    /// finishes it. [`Error::NotPaired`] means that there is no such phone, and
    /// [`Error::Cancelled`] that pairing was turned off, so the result of
    /// [`erase`](Self::erase) counts. Any other error means that neither could
    /// be written, so a restart could bring the phone back. Tell the user and
    /// call this again.
    pub fn revoke(&self, device_id: &str) -> Result<()> {
        self.shared.keeper.remove(Some(device_id))
    }

    /// Turn pairing off. Forgets every phone and deletes this desktop's key.
    /// From this moment the object refuses everything, whatever this returns.
    /// Open a new one to start again.
    ///
    /// An error means that the record is still stored. Call this again, or
    /// [`reset`](Self::reset) after a restart.
    pub fn erase(&self) -> Result<()> {
        self.cancel_invitation();
        self.shared.keeper.erase()
    }
}

impl Shared {
    fn is_inviting(&self) -> bool {
        let mut invitation = lock(&self.invitation);
        if invitation
            .open
            .as_ref()
            .is_some_and(|open| open.expiry.passed())
        {
            invitation.open = None;
        }
        invitation.open.is_some()
    }

    /// Check and use up the invitation in one step, so it admits one phone even
    /// if several arrive together.
    fn redeem(&self, secret: &Secret) -> Option<Arc<AtomicBool>> {
        let mut invitation = lock(&self.invitation);
        let valid = invitation
            .open
            .as_ref()
            .is_some_and(|open| bool::from(open.secret.ct_eq(secret)) && !open.expiry.passed());
        if !valid {
            return None;
        }
        invitation.open = None;
        let stopped = Arc::new(AtomicBool::new(false));
        invitation.pending = Some(stopped.clone());
        Some(stopped)
    }

    fn join(
        this: &Arc<Self>,
        mut channel: Channel,
        key: Key,
        me: Key,
        cancel: &AtomicBool,
        wait: &Wait<'_>,
    ) -> Result<Incoming> {
        let mut join: Join = channel.recv(PAIRING_FRAME, wait)?;
        let Some(stopped) = this.redeem(&join.secret) else {
            return Err(channel.refuse(Reason::Invitation, cancel));
        };
        if !is_tidy(&join.name) {
            return Err(channel.refuse(Reason::Invalid, cancel));
        }
        let peers = this.keeper.peers();
        if peers.len() >= MAX_DEVICES && peers.iter().all(|peer| peer.key != key) {
            return Err(channel.refuse(Reason::Busy, cancel));
        }
        let name = this.keeper.name.clone();
        channel.send(&Reply::Ok(Welcome { name }), wait)?;
        Ok(Incoming::Phone(PendingPhone {
            stopped,
            code: channel.code()?,
            channel,
            key,
            me,
            name: mem::take(&mut join.name),
            expiry: Expiry::after(&this.keeper.clock, CEREMONY),
            tries: CODE_TRIES,
            agreed: false,
            shared: Arc::clone(this),
        }))
    }

    fn serve(
        this: &Arc<Self>,
        mut channel: Channel,
        key: Key,
        started: Start,
        cancel: &AtomicBool,
        wait: &Wait<'_>,
    ) -> Result<Incoming> {
        // Everything below holds this pairing's bond, so removing the phone
        // stops it at any point.
        let peer = this.keeper.meet(&key).ok_or(Error::NotPaired)?;
        let wait = &wait.under(&peer.bond);
        let order: Order = match channel.recv(FRAME, wait) {
            Ok(Ask::Draft(order)) => order,
            Ok(Ask::Status) => {
                channel.send(&Reply::Ok(()), wait)?;
                channel.close(cancel);
                return Ok(Incoming::Status(peer.device()));
            }
            Err(error @ (Error::Protocol | Error::TooLarge)) => {
                channel.refuse(Reason::Invalid, cancel);
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        if let Err(error) = order.brief.check() {
            channel.refuse(Reason::Invalid, cancel);
            return Err(error);
        }
        let left = Duration::from_secs(order.expires_in);
        if left.is_zero() || left > MAX_APPROVAL {
            return Err(channel.refuse(Reason::Expired, cancel));
        }
        let expiry = started.after(left);
        if expiry.passed() {
            return Err(channel.refuse(Reason::Expired, cancel));
        }
        if let Err(reason) = this.remember(key, order.id, &expiry) {
            return Err(channel.refuse(reason, cancel));
        }
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(older) = lock(&this.live).insert(key, Arc::clone(&stop)) {
            older.store(true, Ordering::Release);
        }
        let mut pending = PendingDraft {
            shared: Arc::clone(this),
            channel,
            key,
            device: peer.device(),
            id: order.id,
            brief: order.brief,
            expiry,
            stop,
        };
        pending
            .channel
            .send(&Reply::Ok(()), &wait.until(&pending.expiry))?;
        Ok(Incoming::Draft(pending))
    }

    /// Accept each request id once. One phone's requests never crowd out
    /// another's.
    fn remember(&self, phone: Key, id: RequestId, expiry: &Expiry) -> Result<(), Reason> {
        let mut seen = lock(&self.seen);
        seen.retain(|other| !other.expiry.passed());
        if seen.iter().any(|other| other.id == id) {
            return Err(Reason::Replayed);
        }
        if seen.iter().filter(|other| other.phone == phone).count() >= MAX_SEEN {
            return Err(Reason::Busy);
        }
        let expiry = expiry.clone();
        seen.push(Seen { phone, id, expiry });
        Ok(())
    }
}

/// A place for one connection in setup. There are only so many, so strangers
/// cannot tie up every worker, and one address gets only some of them.
struct Slot<'a> {
    taken: &'a Mutex<Vec<IpAddr>>,
    from: IpAddr,
}

impl<'a> Slot<'a> {
    fn take(taken: &'a Mutex<Vec<IpAddr>>, from: IpAddr) -> Result<Self> {
        let mut places = lock(taken);
        let own = places.iter().filter(|other| **other == from).count();
        if places.len() >= MAX_SETUPS || own >= MAX_SETUPS_EACH {
            return Err(Error::Busy);
        }
        places.push(from);
        Ok(Self { taken, from })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut places = lock(self.taken);
        if let Some(at) = places.iter().position(|other| *other == self.from) {
            places.swap_remove(at);
        }
    }
}

/// The zeros of the digits that keyboards produce. In Unicode the other nine
/// follow each of them.
const ZEROS: [char; 18] = [
    '0',        // ASCII
    '\u{660}',  // Arabic
    '\u{6f0}',  // Persian and Urdu
    '\u{966}',  // Devanagari
    '\u{9e6}',  // Bengali
    '\u{a66}',  // Gurmukhi
    '\u{ae6}',  // Gujarati
    '\u{b66}',  // Odia
    '\u{be6}',  // Tamil
    '\u{c66}',  // Telugu
    '\u{ce6}',  // Kannada
    '\u{d66}',  // Malayalam
    '\u{e50}',  // Thai
    '\u{ed0}',  // Lao
    '\u{f20}',  // Tibetan
    '\u{1040}', // Burmese
    '\u{17e0}', // Khmer
    '\u{ff10}', // Full width
];

/// The digits of a typed code, without spaces and dashes. `None` unless there
/// are exactly six. Anything else is a slip and not a guess.
fn digits(typed: &str) -> Option<String> {
    let digit = |c: char| {
        let from = |zero: &char| u32::from(c).checked_sub(u32::from(*zero));
        ZEROS
            .iter()
            .filter_map(from)
            .find_map(|value| char::from_digit(value, 10))
    };
    let digits: String = typed.chars().filter_map(digit).collect();
    (digits.len() == CODE_LENGTH).then_some(digits)
}

/// A phone that used the invitation and waits for the user. Dropping it
/// declines.
pub struct PendingPhone {
    stopped: Arc<AtomicBool>,
    shared: Arc<Shared>,
    channel: Channel,
    key: Key,
    /// The key this desktop used.
    me: Key,
    name: String,
    code: String,
    expiry: Expiry,
    tries: u8,
    agreed: bool,
}
opaque!(PendingPhone);

impl PendingPhone {
    /// The name the phone gave. Anyone can choose any name, so the prompt must
    /// ask for the code as well.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The entry this same phone already has here, if it is pairing again.
    /// Approving renews that entry. No other phone is affected.
    pub fn replaces(&self) -> Option<Device> {
        let peers = self.shared.keeper.peers();
        let old = peers.iter().find(|peer| peer.key == self.key)?;
        Some(old.device())
    }

    /// Whether the phone is still waiting. Call about once a second and close
    /// the prompt on an error.
    pub fn check(&mut self) -> Result<()> {
        let state = self.state();
        self.channel.unless_over(state)
    }

    fn state(&mut self) -> Result<()> {
        self.shared.keeper.is_still(&self.me)?;
        if self.stopped.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if self.tries == 0 {
            return Err(Error::Declined);
        }
        if self.expiry.passed() {
            return Err(Error::Expired);
        }
        match self.channel.poll(PAIRING_FRAME)? {
            None => Ok(()),
            Some(decision) => self.heard(decision),
        }
    }

    fn heard(&mut self, decision: Decision) -> Result<()> {
        match decision {
            Decision::Approve if !self.agreed => {
                self.agreed = true;
                Ok(())
            }
            Decision::Decline => Err(Error::Declined),
            _ => Err(Error::Protocol),
        }
    }

    /// Pair with this phone. `code` is what the user read on the phone and
    /// typed here. Never show or prefill it: typing it is what proves that this
    /// is the phone in the user's hand.
    ///
    /// Blocks until the phone's user agrees too, at most two minutes. After
    /// [`Error::Code`] the user may try again, three times in all.
    /// [`Error::Invalid`] means that the text did not have six digits. That is
    /// not a guess and costs no try. Any other error ends this pairing on both
    /// devices.
    pub fn approve(&mut self, code: &str, cancel: &AtomicBool) -> Result<Device> {
        match self.finish(code, cancel) {
            Err(error @ (Error::Code | Error::Invalid)) => Err(error),
            result => self.channel.unless_over(result),
        }
    }

    fn finish(&mut self, code: &str, cancel: &AtomicBool) -> Result<Device> {
        self.state()?;
        let typed = digits(code).ok_or(Error::Invalid)?;
        if typed != self.code {
            self.tries -= 1;
            if self.tries > 0 {
                return Err(Error::Code);
            }
            return Err(self.channel.refuse(Reason::Declined, cancel));
        }
        // One use only, whatever happens next.
        self.tries = 0;
        let shared = Arc::clone(&self.shared);
        let keeper = &shared.keeper;
        let peer = Peer::new(self.key, &self.name, keeper.clock.now(), None);
        let joining = match keeper.admit(peer, &self.me, None) {
            Ok(joining) => joining,
            Err(error) => {
                self.channel.refuse(Reason::Failed, cancel);
                return Err(error);
            }
        };
        let expiry = self.expiry.clone();
        let stopped = self.stopped.clone();
        let wait = Wait::new(cancel)
            .or(&stopped)
            .under(&joining.peer.bond)
            .until(&expiry);
        while !self.agreed {
            let decision = self.channel.recv(PAIRING_FRAME, &wait)?;
            self.heard(decision)?;
        }
        wait.check()?;
        let old = match joining.save() {
            Ok(old) => old,
            Err(error) => {
                self.channel.refuse(Reason::Failed, cancel);
                return Err(error);
            }
        };
        if let Err(error) = self.settle(&wait) {
            // The phone did not keep the pairing, so neither does this side.
            keeper.undo(&joining.peer, old);
            return Err(error);
        }
        self.channel.close(cancel);
        let peer = keeper.meet(&self.key).ok_or(Error::NotPaired)?;
        Ok(peer.device())
    }

    /// Tell the phone and wait until it has saved the pairing.
    fn settle(&mut self, wait: &Wait<'_>) -> Result<()> {
        let wait = wait.within(self.shared.setup);
        self.channel.send(&Reply::Ok(()), &wait)?;
        match self.channel.recv(PAIRING_FRAME, &wait)? {
            Decision::Saved => Ok(()),
            _ => Err(Error::Declined),
        }
    }

    /// Turn the phone away.
    pub fn decline(mut self) {
        self.channel
            .refuse(Reason::Declined, &AtomicBool::new(false));
    }
}

/// One request for one draft, waiting for the desktop's user. Dropping it hangs
/// up without an answer.
pub struct PendingDraft {
    shared: Arc<Shared>,
    channel: Channel,
    key: Key,
    device: Device,
    id: RequestId,
    brief: Brief,
    expiry: Expiry,
    stop: Arc<AtomicBool>,
}
opaque!(PendingDraft);

impl PendingDraft {
    /// The phone that asks.
    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Everything the phone sent. Show it before approving.
    pub fn brief(&self) -> &Brief {
        &self.brief
    }

    /// Whether the phone is still waiting and still paired. Call about once a
    /// second and close the prompt on an error.
    pub fn check(&mut self) -> Result<()> {
        let wait = Wait::new(&self.stop)
            .under(&self.device.bond)
            .until(&self.expiry);
        let state = wait.check().and_then(|()| self.channel.quiet());
        self.channel.unless_over(state)
    }

    /// Approve this one request, run `draft` on this thread and return its text
    /// to the phone.
    ///
    /// `draft` gets text and returns text. Give it a model on this computer and
    /// nothing else: no tools, no mailbox, nothing that sends, and nothing
    /// looked up from this desktop's own accounts. The brief quotes email that
    /// anyone could have written.
    ///
    /// Its second argument turns true when the phone hangs up or is removed,
    /// the approval runs out, or `cancel` is set. Stop work then. A late result
    /// is thrown away. `None` tells the phone that no draft could be made. This
    /// crate never calls a model or a service itself.
    pub fn approve(
        mut self,
        cancel: &AtomicBool,
        draft: impl FnOnce(&Brief, &AtomicBool) -> Option<String>,
    ) -> Result<()> {
        self.check()?;
        let (stop, expiry) = (Arc::clone(&self.stop), self.expiry.clone());
        let bond = self.device.bond.clone();
        let wait = Wait::new(cancel).or(&stop).under(&bond).until(&expiry);
        let halt = AtomicBool::new(false);
        let (channel, brief) = (&mut self.channel, &self.brief);
        let (working, done) = mpsc::channel::<()>();
        let (text, watched) = thread::scope(|scope| {
            let halt = &halt;
            let watcher = thread::Builder::new()
                .name("spoke-pair-watch".into())
                .spawn_scoped(scope, move || {
                    let result = channel.watch(&done, &wait);
                    halt.store(result.is_err(), Ordering::Release);
                    result
                })
                .map_err(|_| Error::Internal)?;
            let text = {
                // Hangs up when `draft` returns or panics, which ends the watch.
                let _working = working;
                draft(brief, halt)
            };
            let watched = watcher.join().unwrap_or(Err(Error::Internal));
            Ok::<_, Error>((text, watched))
        })?;
        watched.and_then(|()| wait.check())?;
        let text = plain(&text.unwrap_or_default());
        if let Err(error) = check_draft(&text) {
            self.channel.refuse(Reason::Failed, cancel);
            return Err(match error {
                Error::TooLarge => error,
                _ => Error::Failed,
            });
        }
        let answer = Answer { id: self.id, text };
        self.channel.send(&Reply::Ok(answer), &wait)?;
        self.channel.close(cancel);
        Ok(())
    }

    /// Say no to this request. The phone stays paired.
    pub fn decline(mut self) {
        self.channel
            .refuse(Reason::Declined, &AtomicBool::new(false));
    }
}

impl Drop for PendingDraft {
    fn drop(&mut self) {
        let mut live = lock(&self.shared.live);
        if live
            .get(&self.key)
            .is_some_and(|stop| Arc::ptr_eq(stop, &self.stop))
        {
            live.remove(&self.key);
        }
    }
}
