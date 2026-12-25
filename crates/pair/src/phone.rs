//! The phone: pairs with one desktop and asks it for drafts.

use crate::{
    Error, Result,
    channel::Channel,
    desktop::{CEREMONY, SETUP},
    draft::{ApprovedRequest, MAX_APPROVAL, Proposal, Scope, check_draft},
    invite::Invitation,
    lock, net, opaque,
    store::{Journal, SecretStore},
    time::{Clock, Expiry, SystemClock, Wait},
    tls::{self, DRAFT, Identity, Key, PAIR},
    trust::{Device, Keeper, Peer, Side, is_tidy},
    wire::{Answer, Ask, Decision, FRAME, Join, Order, PAIRING_FRAME, Reply, RequestId, Welcome},
};
use rustls::{ClientConnection, pki_types::ServerName};
use serde::Serialize;
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// How far the phone's clock may run ahead before it calls a code expired. The
/// desktop has the final say.
const CLOCK_SKEW: i64 = 300;

/// The user's phone or tablet. It remembers one desktop.
pub struct Phone {
    shared: Arc<Shared>,
}
opaque!(Phone);

struct Shared {
    keeper: Keeper,
    /// Stops the request that is waiting for an answer when a newer one goes
    /// out.
    live: Mutex<Option<Arc<AtomicBool>>>,
    setup: Duration,
}

/// What a phone can say about its desktop right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// No desktop is paired.
    NotPaired,
    /// The desktop answered.
    Online,
    /// No answer. It may be asleep, on another network, or Spoke is closed.
    Offline,
    /// The desktop answered but no longer accepts this phone. Pair again.
    Refused,
    /// Something else answered at the desktop's address.
    WrongDevice,
}

impl Phone {
    /// Load this phone's key and its desktop, and finish removals that did not
    /// reach the secret store. `name` is what the desktop shows.
    ///
    /// An error means that a desktop the user removed could still be in the
    /// record. Try again later, or offer the user [`reset`](Self::reset).
    /// Opening writes nothing new. The key is stored with the paired desktop.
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
                keeper: Keeper::open(store, journal, Side::Phone, name, clock)?,
                live: Mutex::default(),
                setup: SETUP,
            }),
        })
    }

    /// Delete everything stored for pairing on this phone without reading it.
    /// This is the way out of a damaged record, and it finishes an
    /// [`erase`](Self::erase) that failed. An error means that something is
    /// left, so call it again. Do not call it while a `Phone` with the same
    /// store is in use.
    pub fn reset(store: &dyn SecretStore, journal: &dyn Journal) -> Result<()> {
        Keeper::reset(store, journal, Side::Phone)
    }

    #[cfg(test)]
    pub(crate) fn with_setup(mut self, setup: Duration) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.setup = setup;
        }
        self
    }

    /// The paired desktop.
    pub fn desktop(&self) -> Option<Device> {
        Some(self.shared.peer()?.device())
    }

    /// Use a scanned invitation. Returns once the desktop has proved that it
    /// made the code. Nothing is paired until both users approve.
    ///
    /// After [`Error::Invitation`] or [`Error::WrongDevice`] the desktop has to
    /// show a new code. After [`Error::Offline`] or [`Error::Cancelled`] this
    /// one may still work.
    pub fn pair(&self, invitation: Invitation, cancel: &AtomicBool) -> Result<PendingDesktop> {
        let shared = &self.shared;
        let keeper = &shared.keeper;
        let identity = keeper.identity()?;
        if keeper.clock.now() >= invitation.expires_at.saturating_add(CLOCK_SKEW) {
            return Err(Error::Invitation);
        }
        let wait = Wait::new(cancel).within(shared.setup);
        let (address, key) = (invitation.address, invitation.desktop);
        let joined = dial(&identity, address, key, PAIR, &wait).and_then(|mut channel| {
            let join = Join {
                secret: *invitation.secret,
                name: keeper.name.clone(),
            };
            channel.send(&join, &wait)?;
            let welcome: Welcome = channel.reply(PAIRING_FRAME, &wait)?;
            Ok((channel, welcome))
        });
        let (channel, welcome) = joined.map_err(|error| match error {
            // Without an open invitation the desktop lets nobody in.
            Error::NotPaired => Error::Invitation,
            error => error,
        })?;
        if !is_tidy(&welcome.name) {
            return Err(Error::Protocol);
        }
        Ok(PendingDesktop {
            code: channel.code()?,
            shared: Arc::clone(shared),
            channel,
            me: identity.public,
            peer: Peer::new(key, &welcome.name, keeper.clock.now(), Some(address)),
            expiry: Expiry::after(&keeper.clock, CEREMONY),
        })
    }

    /// Ask the desktop whether it is there. Blocks for at most ten seconds and
    /// sends nothing about the user's mail.
    ///
    /// [`Status::Refused`] also ends every draft and approval from before: the
    /// desktop's user removed this phone.
    pub fn status(&self, cancel: &AtomicBool) -> Result<Status> {
        let shared = &self.shared;
        let Some(peer) = shared.peer() else {
            return Ok(Status::NotPaired);
        };
        let wait = Wait::new(cancel).under(&peer.bond).within(shared.setup);
        let asked = shared.call(&peer, &wait).and_then(|mut channel| {
            channel.send(&Ask::Status, &wait)?;
            channel.reply::<()>(PAIRING_FRAME, &wait)
        });
        match asked {
            Ok(()) => {
                shared.keeper.meet(&peer.key);
                Ok(Status::Online)
            }
            Err(Error::NotPaired) if shared.keeper.lapse(&peer) => Ok(Status::Refused),
            Err(Error::NotPaired) => Ok(Status::NotPaired),
            Err(Error::WrongDevice) => Ok(Status::WrongDevice),
            Err(Error::Offline) => Ok(Status::Offline),
            Err(error) => Err(error),
        }
    }

    /// Send one approved request. Returns once the desktop has it and is asking
    /// its user. While offline this fails and nothing is kept for later.
    ///
    /// A newer request replaces one that is still waiting, but only once the
    /// desktop is there to take it. A request that was not approved does not
    /// compile:
    ///
    /// ```compile_fail,E0308
    /// use spoke_pair::{DraftRequest, Phone};
    /// use std::sync::atomic::AtomicBool;
    /// fn skip_consent(phone: &Phone, request: DraftRequest, cancel: &AtomicBool) {
    ///     let _ = phone.send(request, cancel);
    /// }
    /// ```
    pub fn send(&self, approved: ApprovedRequest, cancel: &AtomicBool) -> Result<Waiting> {
        let shared = &self.shared;
        let peer = shared.peer().ok_or(Error::NotPaired)?;
        // The approval names one pairing. Another one made since does not count,
        // not even with the same desktop.
        if peer.bond != approved.bond {
            return Err(if approved.bond.ended() {
                Error::NotPaired
            } else {
                Error::WrongDevice
            });
        }
        let (scope, brief) = approved.request.into_parts();
        let left = scope.expires_at.saturating_sub(shared.keeper.clock.now());
        let left = Duration::from_secs(u64::try_from(left).unwrap_or(0));
        if left.is_zero() {
            return Err(Error::Expired);
        }
        if left > MAX_APPROVAL {
            return Err(Error::Invalid);
        }
        let expiry = Expiry::after(&shared.keeper.clock, left);
        let stop = Arc::new(AtomicBool::new(false));
        let wait = Wait::new(cancel)
            .or(&stop)
            .under(&peer.bond)
            .until(&expiry)
            .within(shared.setup);
        let id = tls::random()?;
        let sent = shared.call(&peer, &wait).and_then(|mut channel| {
            let expires_in = expiry.left();
            if expires_in == 0 {
                return Err(Error::Expired);
            }
            // The desktop takes one request at a time, so the older one ends
            // here. Until now it could still be answered.
            if let Some(older) = lock(&shared.live).replace(Arc::clone(&stop)) {
                older.store(true, Ordering::Release);
            }
            let order = Order {
                id,
                expires_in,
                brief,
            };
            channel.send(&Ask::Draft(order), &wait)?;
            channel.reply::<()>(PAIRING_FRAME, &wait)?;
            Ok(channel)
        });
        let channel = sent.inspect_err(|error| {
            if *error == Error::NotPaired {
                shared.keeper.lapse(&peer);
            }
        })?;
        shared.keeper.meet(&peer.key);
        Ok(Waiting {
            desktop: peer.device(),
            channel,
            id,
            scope,
            expiry,
            stop,
        })
    }

    /// Note a new local address for the paired desktop, for example one found
    /// with Bonjour. The key does not change, so a wrong address cannot lead to
    /// a wrong desktop.
    pub fn set_address(&self, address: SocketAddr) -> Result<()> {
        self.shared.keeper.set_address(net::local(address)?)
    }

    /// Forget the desktop and delete this phone's key. From this moment every
    /// request, draft and approval from before is void, whatever this returns.
    /// Works offline. The desktop keeps an entry until its user removes it, but
    /// that entry is good for nothing: this phone pairs with a new key next
    /// time.
    ///
    /// `Ok` means that this lasts, as for
    /// [`Desktop::revoke`](crate::Desktop::revoke). It is also the answer when
    /// nothing was paired. An error means that a restart could bring the
    /// pairing back, so tell the user and call this again.
    pub fn forget(&self) -> Result<()> {
        match self.shared.keeper.remove(None) {
            Err(Error::NotPaired) => Ok(()),
            result => result,
        }
    }

    /// Turn pairing off. Does what [`forget`](Self::forget) does, and from then
    /// on the object refuses everything. Open a new one to start again.
    ///
    /// An error means that the record is still stored. Call this again, or
    /// [`reset`](Self::reset) after a restart.
    pub fn erase(&self) -> Result<()> {
        self.shared.keeper.erase()
    }
}

impl Shared {
    fn peer(&self) -> Option<Peer> {
        self.keeper.peers().pop()
    }

    /// Connect to the paired desktop.
    fn call(&self, peer: &Peer, wait: &Wait<'_>) -> Result<Channel> {
        let address = peer.address.ok_or(Error::Storage)?;
        let identity = self.keeper.identity()?;
        dial(&identity, address, peer.key, DRAFT, wait)
    }
}

/// Connect and make sure that `key` is at the other end before anything about
/// the user is sent.
fn dial(
    identity: &Identity,
    address: SocketAddr,
    key: Key,
    protocol: &[u8],
    wait: &Wait<'_>,
) -> Result<Channel> {
    let socket = net::connect(address, wait)?;
    let config = tls::client(identity, key, protocol)?;
    let name = ServerName::from(address.ip());
    let tls = ClientConnection::new(config, name).map_err(|_| Error::Internal)?;
    let mut channel = Channel::new(socket, tls);
    channel.handshake(protocol, wait)?;
    Ok(channel)
}

/// A desktop that proved it made the scanned code. Dropping it declines.
pub struct PendingDesktop {
    shared: Arc<Shared>,
    channel: Channel,
    /// The key this phone used.
    me: Key,
    peer: Peer,
    code: String,
    expiry: Expiry,
}
opaque!(PendingDesktop);

impl PendingDesktop {
    /// The name the desktop gave.
    pub fn name(&self) -> &str {
        &self.peer.name
    }

    /// Six digits for the user to type on the desktop.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The other desktop that this phone would forget. Name it in the prompt
    /// and pass it to [`approve`](Self::approve). `None` if no desktop is
    /// paired, or if this same one is and the pairing is only renewed.
    pub fn replaces(&self) -> Option<Device> {
        let old = self.shared.peer()?;
        (old.key != self.peer.key).then(|| old.device())
    }

    /// Whether the desktop is still waiting. Call about once a second and close
    /// the prompt on an error.
    pub fn check(&mut self) -> Result<()> {
        let state = self.state();
        self.channel.unless_over(state)
    }

    fn state(&mut self) -> Result<()> {
        self.shared.keeper.is_still(&self.me)?;
        if self.expiry.passed() {
            return Err(Error::Expired);
        }
        match self.channel.poll(PAIRING_FRAME)? {
            None => Ok(()),
            Some(Reply::Refused(reason)) => Err(reason.into()),
            Some(Reply::Ok(())) => Err(Error::Protocol),
        }
    }

    /// Pair with this desktop. Call it only when the user confirms, with the
    /// desktop that the prompt said would be forgotten. If that is not the one
    /// that would go, this fails with [`Error::Stale`] and nothing changes.
    ///
    /// Blocks until the code was typed on the desktop, at most two minutes, and
    /// saves the pairing before returning.
    pub fn approve(mut self, replaces: Option<&Device>, cancel: &AtomicBool) -> Result<Device> {
        self.check()?;
        let shared = Arc::clone(&self.shared);
        let keeper = &shared.keeper;
        let joining = match keeper.admit(self.peer.clone(), &self.me, replaces) {
            Ok(joining) => joining,
            Err(error) => {
                self.decline();
                return Err(error);
            }
        };
        let expiry = self.expiry.clone();
        let wait = Wait::new(cancel).under(&joining.peer.bond).until(&expiry);
        self.channel.send(&Decision::Approve, &wait)?;
        self.channel.reply::<()>(PAIRING_FRAME, &wait)?;
        let old = match joining.save() {
            Ok(old) => old,
            Err(error) => {
                self.decline();
                return Err(error);
            }
        };
        if let Err(error) = self.channel.send(&Decision::Saved, &wait) {
            // The desktop will not keep the pairing, so neither does the phone.
            keeper.undo(&joining.peer, old);
            return Err(error);
        }
        self.channel.close(cancel);
        let peer = keeper.meet(&self.peer.key).ok_or(Error::NotPaired)?;
        Ok(peer.device())
    }

    /// Say no.
    pub fn decline(mut self) {
        let cancel = AtomicBool::new(false);
        let wait = Wait::new(&cancel).within(Duration::from_secs(1));
        if self.channel.send(&Decision::Decline, &wait).is_ok() {
            self.channel.close(&cancel);
        }
    }
}

/// A request the desktop has received. Dropping it cancels the request on the
/// desktop as well.
pub struct Waiting {
    channel: Channel,
    desktop: Device,
    id: RequestId,
    scope: Scope,
    expiry: Expiry,
    stop: Arc<AtomicBool>,
}
opaque!(Waiting);

impl Waiting {
    /// The desktop that has the request.
    pub fn desktop(&self) -> &Device {
        &self.desktop
    }

    /// Wait for the draft until the approval runs out. Anything but one
    /// well-formed draft for this request is an error.
    pub fn wait(mut self, cancel: &AtomicBool) -> Result<Proposal> {
        let wait = Wait::new(cancel)
            .or(&self.stop)
            .under(&self.desktop.bond)
            .until(&self.expiry);
        let answer: Answer = self.channel.reply(FRAME, &wait)?;
        if answer.id != self.id {
            return Err(Error::Protocol);
        }
        check_draft(&answer.text)?;
        Ok(Proposal {
            scope: self.scope,
            text: answer.text,
            desktop: self.desktop,
            expiry: self.expiry,
        })
    }
}
