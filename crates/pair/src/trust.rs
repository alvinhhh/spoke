//! Who this device trusts, in memory and in storage.
//!
//! One lock decides who is trusted. A removal takes effect under that lock and
//! ends the bond of its pairing, so it also stops whatever is being saved or
//! sent at that moment.

use crate::{
    Error, Result, lock, opaque,
    store::{Journal, MAX_RECORD, SecretBytes, SecretStore},
    time::{Bond, Clock},
    tls::{self, Identity, Key},
    wire::b64,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    mem,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

/// Most phones one desktop remembers.
pub const MAX_DEVICES: usize = 8;
const MAX_NAME: usize = 64;
const VERSION: u8 = 1;

/// Which end of a pairing this device is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// Trusts several phones. Keeps its key when the last one is removed, so a
    /// removed phone can still tell that this is the desktop it knew.
    Desktop,
    /// Trusts one desktop. Without one it keeps nothing at all.
    Phone,
}

impl Side {
    fn record(self) -> &'static str {
        match self {
            Self::Desktop => "pairing.desktop",
            Self::Phone => "pairing.phone",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Self::Desktop => "pairing.desktop.removals",
            Self::Phone => "pairing.phone.removals",
        }
    }

    /// Put a device in the list. Returns the entry it takes the place of: its
    /// own earlier one or, on a phone, the desktop paired so far. The user has
    /// to have agreed to `replaces` before another device goes.
    fn put(
        self,
        peers: &mut Vec<Peer>,
        peer: &Peer,
        replaces: Option<&str>,
    ) -> Result<Option<Peer>> {
        let place = match self {
            Self::Desktop => peers.iter().position(|old| old.key == peer.key),
            Self::Phone => (!peers.is_empty()).then_some(0),
        };
        if let Some(old) = place.map(|at| &mut peers[at]) {
            if old.key != peer.key && replaces != Some(id(&old.key).as_str()) {
                return Err(Error::Stale);
            }
            return Ok(Some(mem::replace(old, peer.clone())));
        }
        if peers.len() >= MAX_DEVICES {
            return Err(Error::Busy);
        }
        peers.push(peer.clone());
        Ok(None)
    }
}

/// A paired device. Only this crate can make one.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// SHA-256 of its public key. Names can repeat, this cannot.
    pub id: String,
    /// The name it gave when pairing. Show it as plain text.
    pub name: String,
    /// When it was paired, in Unix seconds.
    pub paired_at: i64,
    /// Last contact since this app started, in Unix seconds.
    pub last_seen: Option<i64>,
    #[serde(skip)]
    pub(crate) bond: Bond,
}
opaque!(Device);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Peer {
    #[serde(with = "b64")]
    pub(crate) key: Key,
    pub(crate) name: String,
    pub(crate) paired_at: i64,
    /// Where the phone reaches its desktop. A desktop does not know this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) address: Option<SocketAddr>,
    #[serde(skip)]
    pub(crate) bond: Bond,
    #[serde(skip)]
    last_seen: Option<i64>,
}

impl Peer {
    pub(crate) fn new(key: Key, name: &str, paired_at: i64, address: Option<SocketAddr>) -> Self {
        Self {
            key,
            name: name.to_owned(),
            paired_at,
            address,
            bond: Bond::default(),
            last_seen: None,
        }
    }

    pub(crate) fn device(&self) -> Device {
        Device {
            id: id(&self.key),
            name: self.name.clone(),
            paired_at: self.paired_at,
            last_seen: self.last_seen,
            bond: self.bond.clone(),
        }
    }

    fn mark(&self) -> Mark {
        Mark {
            id: id(&self.key),
            paired_at: self.paired_at,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record<Text, Peers> {
    version: u8,
    key: Text,
    peers: Peers,
}

/// One exact pairing. Pairing again with the same device is another one, so an
/// old note cannot remove it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Mark {
    id: String,
    paired_at: i64,
}

/// Removals that the stored record may not show yet.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Note {
    version: u8,
    /// Pairing was turned off, so the whole record has to go.
    all: bool,
    removed: Vec<Mark>,
}

impl Note {
    fn write(&self, journal: &dyn Journal, side: Side) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Internal)?;
        Ok(journal.save(side.note(), &bytes)?)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    On,
    /// Turned off here. The record may still be stored.
    Ending,
    /// The record is gone too. Somebody may start over with the same storage, so
    /// this object leaves it alone from now on.
    Off,
}

#[derive(Default)]
struct State {
    phase: Phase,
    /// This device's key. Made when it is first needed and stored with the
    /// first pairing.
    identity: Option<Identity>,
    peers: Vec<Peer>,
    /// Approved here and not saved yet.
    joining: Vec<Peer>,
    /// Every pairing that the stored record may hold.
    stored: Vec<Mark>,
}

impl State {
    fn read(bytes: &SecretBytes, side: Side) -> Result<Self> {
        let record: Record<Zeroizing<String>, Vec<Peer>> = parse(bytes.expose())?;
        let most = match side {
            Side::Desktop => MAX_DEVICES,
            Side::Phone => 1,
        };
        if record.version != VERSION
            || record.peers.len() > most
            || record.peers.iter().any(|peer| !is_tidy(&peer.name))
        {
            return Err(Error::Storage);
        }
        Ok(Self {
            identity: Some(Identity::load(record.key)?),
            stored: marks(&record.peers),
            peers: record.peers,
            ..Self::default()
        })
    }

    /// Fails once pairing was turned off.
    fn check(&self) -> Result<()> {
        if self.phase == Phase::On {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }

    /// Fails once `me` is no longer this device's key.
    fn is_still(&self, me: &Key) -> Result<()> {
        self.check()?;
        if self.identity.as_ref().is_some_and(|now| now.public == *me) {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }

    /// End a device's pairing, or all of them, and approvals that are not saved
    /// yet. Returns whether there was anything to end.
    fn dismiss(&mut self, wanted: Option<&str>) -> bool {
        let mut found = false;
        for list in [&mut self.peers, &mut self.joining] {
            for peer in list.extract_if(.., |peer| is_wanted(wanted, &id(&peer.key))) {
                peer.bond.end();
                found = true;
            }
        }
        found
    }

    /// The record is about to be written with these pairings. It may hold them
    /// from now on, even if the save reports an error.
    fn will_store(&mut self, peers: &[Peer]) {
        for mark in marks(peers) {
            if !self.stored.contains(&mark) {
                self.stored.push(mark);
            }
        }
    }

    fn note(&self) -> Note {
        let all = self.phase == Phase::Ending;
        let trusted = [marks(&self.peers), marks(&self.joining)].concat();
        let mut removed = self.stored.clone();
        removed.retain(|mark| !all && !trusted.contains(mark));
        Note {
            version: VERSION,
            all,
            removed,
        }
    }
}

/// This device's key and paired devices.
///
/// The locks are taken in the order `writer`, `noted`, `state`. Native storage
/// is never called with `state` held, so a store that blocks delays neither a
/// removal nor its note.
pub(crate) struct Keeper {
    store: Arc<dyn SecretStore>,
    journal: Arc<dyn Journal>,
    side: Side,
    pub(crate) name: String,
    pub(crate) clock: Arc<dyn Clock>,
    /// Held while writing the record.
    writer: Mutex<()>,
    /// Held while writing the note. Tells whether there may be one.
    noted: Mutex<bool>,
    state: Mutex<State>,
}

impl Keeper {
    /// Load what is stored and finish noted removals. An error means that a
    /// removed device could still be in the record, so nothing is opened.
    /// Creates nothing: a device that was never paired has no record.
    pub(crate) fn open(
        store: Arc<dyn SecretStore>,
        journal: Arc<dyn Journal>,
        side: Side,
        name: &str,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let note = match journal.load(side.note())? {
            Some(bytes) => Some(parse::<Note>(&bytes)?),
            None => None,
        };
        if note.as_ref().is_some_and(|note| note.version != VERSION) {
            return Err(Error::Storage);
        }
        let mut state = State::default();
        if note.as_ref().is_some_and(|note| note.all) {
            store.remove(side.record())?;
        } else if let Some(bytes) = store.load(side.record())? {
            state = State::read(&bytes, side)?;
        }
        let fallback = match side {
            Side::Desktop => "Desktop",
            Side::Phone => "Phone",
        };
        let keeper = Self {
            store,
            journal,
            side,
            name: tidy(name, fallback),
            clock,
            writer: Mutex::default(),
            noted: Mutex::new(note.is_some()),
            state: Mutex::new(state),
        };
        if let Some(note) = note {
            {
                let state = &mut *lock(&keeper.state);
                let removed = |peer: &Peer| note.removed.contains(&peer.mark());
                state.peers.retain(|peer| !removed(peer));
                if side == Side::Phone && state.peers.is_empty() {
                    state.identity = None;
                }
            }
            keeper.flush()?;
            keeper.note()?;
        }
        Ok(keeper)
    }

    /// Delete the record without reading it. The intent is noted first, so if
    /// this fails, the next `open` finishes it.
    pub(crate) fn reset(store: &dyn SecretStore, journal: &dyn Journal, side: Side) -> Result<()> {
        let note = Note {
            version: VERSION,
            all: true,
            removed: Vec::new(),
        };
        let _ = note.write(journal, side);
        store.remove(side.record())?;
        Ok(journal.remove(side.note())?)
    }

    /// Whether something begun with the key `me` can still be finished. Turning
    /// pairing off or forgetting a desktop deletes the key.
    pub(crate) fn is_still(&self, me: &Key) -> Result<()> {
        lock(&self.state).is_still(me)
    }

    /// This device's key. A new one is not stored until a pairing is.
    pub(crate) fn identity(&self) -> Result<Identity> {
        let mut state = lock(&self.state);
        state.check()?;
        if let Some(identity) = &state.identity {
            return Ok(identity.clone());
        }
        let identity = Identity::generate()?;
        state.identity = Some(identity.clone());
        Ok(identity)
    }

    pub(crate) fn peers(&self) -> Vec<Peer> {
        lock(&self.state).peers.clone()
    }

    /// A trusted device that made contact just now.
    pub(crate) fn meet(&self, key: &Key) -> Option<Peer> {
        let now = self.clock.now();
        let mut state = lock(&self.state);
        let peer = state.peers.iter_mut().find(|peer| peer.key == *key)?;
        peer.last_seen = Some(now);
        Some(peer.clone())
    }

    /// Take the user's approval of a new pairing. The device is trusted once it
    /// is saved. Removing it before then ends the approval. `me` is the key
    /// that this device used with it.
    pub(crate) fn admit(
        &self,
        peer: Peer,
        me: &Key,
        replaces: Option<&Device>,
    ) -> Result<Joining<'_>> {
        let replaces = replaces.map(|device| device.id.clone());
        let mut state = lock(&self.state);
        state.is_still(me)?;
        self.side
            .put(&mut state.peers.clone(), &peer, replaces.as_deref())?;
        state.joining.push(peer.clone());
        Ok(Joining {
            keeper: self,
            peer,
            replaces,
        })
    }

    /// Save the list with `peer` in it, then trust it. Returns the entry whose
    /// place it took. A failed save trusts nobody new and nobody less.
    fn place(&self, peer: &Peer, replaces: Option<&str>) -> Result<Option<Peer>> {
        let placed = self.try_place(peer, replaces);
        // A save that reports an error may have changed the record all the same.
        let _ = match placed {
            Ok(_) => self.note(),
            Err(_) => self.persist(),
        };
        placed
    }

    fn try_place(&self, peer: &Peer, replaces: Option<&str>) -> Result<Option<Peer>> {
        let _writer = lock(&self.writer);
        let (identity, peers) = {
            let mut state = lock(&self.state);
            state.check()?;
            if peer.bond.ended() {
                return Err(Error::NotPaired);
            }
            let mut peers = state.peers.clone();
            self.side.put(&mut peers, peer, replaces)?;
            state.will_store(&peers);
            (state.identity.clone().ok_or(Error::Cancelled)?, peers)
        };
        let saved = self.write(&identity, &peers);
        let state = &mut *lock(&self.state);
        state.joining.retain(|other| other.bond != peer.bond);
        saved?;
        state.stored = marks(&peers);
        // Whoever turned pairing off or removed this device during the save is
        // waiting to write next.
        state.check()?;
        if peer.bond.ended() {
            return Err(Error::NotPaired);
        }
        let old = self.side.put(&mut state.peers, peer, replaces)?;
        if let Some(old) = old.as_ref().filter(|old| old.bond != peer.bond) {
            old.bond.end();
        }
        Ok(old)
    }

    /// Note a new address for the one paired device.
    pub(crate) fn set_address(&self, address: SocketAddr) -> Result<()> {
        let mut peer = {
            let state = lock(&self.state);
            state.check()?;
            state.peers.first().cloned().ok_or(Error::NotPaired)?
        };
        peer.address = Some(address);
        let own = id(&peer.key);
        self.place(&peer, Some(&own)).map(drop)
    }

    /// Take back a pairing that the other device did not confirm, and restore
    /// the entry it had replaced.
    pub(crate) fn undo(&self, peer: &Peer, old: Option<Peer>) {
        {
            let mut state = lock(&self.state);
            let mark = peer.mark();
            // Removed or replaced again in the meantime, so leave that alone.
            let Some(at) = state.peers.iter().position(|now| now.mark() == mark) else {
                return;
            };
            state.peers[at].bond.end();
            match old {
                Some(old) => {
                    let bond = Bond::default();
                    state.peers[at] = Peer { bond, ..old };
                }
                None => drop(state.peers.remove(at)),
            }
        }
        // The error to report is the one that broke the pairing.
        let _ = self.persist();
    }

    /// Stop trusting a device, or all of them, from this moment on. An error
    /// means that a restart could bring it back.
    pub(crate) fn remove(&self, wanted: Option<&str>) -> Result<()> {
        {
            let mut state = lock(&self.state);
            state.check()?;
            let found = state.dismiss(wanted);
            if self.side == Side::Phone && state.peers.is_empty() {
                state.identity = None;
            }
            // Asking again for one that is not saved yet is another attempt.
            let mut unsaved = state.note().removed.into_iter();
            if !found && !unsaved.any(|mark| is_wanted(wanted, &mark.id)) {
                return Err(Error::NotPaired);
            }
        }
        self.persist()
    }

    /// The other device removed this one. The entry stays, so that the user can
    /// see why nothing works, but nothing done under it counts any more.
    /// Returns false if there is no such entry.
    pub(crate) fn lapse(&self, peer: &Peer) -> bool {
        let mut state = lock(&self.state);
        let Some(now) = state.peers.iter_mut().find(|now| now.key == peer.key) else {
            return false;
        };
        if now.bond == peer.bond {
            mem::take(&mut now.bond).end();
        }
        true
    }

    /// Trust nobody from now on and delete the record with this device's key.
    /// Nothing is saved after that. An error means that it is still stored.
    pub(crate) fn erase(&self) -> Result<()> {
        {
            let mut state = lock(&self.state);
            state.dismiss(None);
            state.identity = None;
            if state.phase == Phase::On {
                state.phase = Phase::Ending;
            }
        }
        let _ = self.note();
        let _writer = lock(&self.writer);
        if lock(&self.state).phase == Phase::Off {
            return Ok(());
        }
        self.store.remove(self.side.record())?;
        // If the note stays, the next `open` finds nothing left to delete.
        let noted = lock(&self.noted);
        if *noted {
            let _ = self.journal.remove(self.side.note());
        }
        lock(&self.state).phase = Phase::Off;
        Ok(())
    }

    /// Make removals last. The note comes first, because the secret store may
    /// be locked or wait for something.
    fn persist(&self) -> Result<()> {
        let noted = self.note();
        match self.flush() {
            Ok(()) => {
                // If this fails, the note names a pairing that no longer exists.
                let _ = self.note();
                Ok(())
            }
            Err(_) if noted.is_ok() => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Bring the note in line with the state.
    fn note(&self) -> Result<()> {
        let mut noted = lock(&self.noted);
        let note = {
            let state = lock(&self.state);
            if state.phase == Phase::Off {
                return Ok(());
            }
            state.note()
        };
        if note.all || !note.removed.is_empty() {
            *noted = true;
            note.write(&*self.journal, self.side)?;
        } else if *noted {
            self.journal.remove(self.side.note())?;
            *noted = false;
        }
        Ok(())
    }

    /// Bring the record in line with the state.
    fn flush(&self) -> Result<()> {
        let _writer = lock(&self.writer);
        let (identity, peers) = {
            let mut state = lock(&self.state);
            // Once pairing is off, the record goes as a whole or not at all.
            state.check()?;
            let peers = state.peers.clone();
            let now = marks(&peers);
            if now.len() == state.stored.len() && now.iter().all(|mark| state.stored.contains(mark))
            {
                return Ok(());
            }
            state.will_store(&peers);
            (state.identity.clone(), peers)
        };
        match identity {
            Some(identity) if self.side == Side::Desktop || !peers.is_empty() => {
                self.write(&identity, &peers)?;
            }
            _ => self.store.remove(self.side.record())?,
        }
        lock(&self.state).stored = marks(&peers);
        Ok(())
    }

    fn write(&self, identity: &Identity, peers: &[Peer]) -> Result<()> {
        let record = Record {
            version: VERSION,
            key: identity.secret(),
            peers,
        };
        // Sized up front, so growing never leaves a copy of the key behind.
        let mut bytes = SecretBytes::new(Vec::with_capacity(MAX_RECORD));
        serde_json::to_writer(&mut *bytes.0, &record).map_err(|_| Error::Internal)?;
        if bytes.0.len() > MAX_RECORD {
            return Err(Error::TooLarge);
        }
        Ok(self.store.save(self.side.record(), &bytes)?)
    }
}

/// An approved pairing that is not saved yet. Dropping it takes the approval
/// back.
pub(crate) struct Joining<'a> {
    keeper: &'a Keeper,
    pub(crate) peer: Peer,
    replaces: Option<String>,
}

impl Joining<'_> {
    /// Save it and trust the device. Returns the entry whose place it took.
    pub(crate) fn save(&self) -> Result<Option<Peer>> {
        self.keeper.place(&self.peer, self.replaces.as_deref())
    }
}

impl Drop for Joining<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.keeper.state);
        state.joining.retain(|other| other.bond != self.peer.bond);
    }
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| Error::Storage)
}

fn marks(peers: &[Peer]) -> Vec<Mark> {
    peers.iter().map(Peer::mark).collect()
}

fn is_wanted(wanted: Option<&str>, id: &str) -> bool {
    wanted.is_none_or(|wanted| wanted == id)
}

fn id(key: &Key) -> String {
    URL_SAFE_NO_PAD.encode(tls::sha256(key))
}

/// Names appear in approval prompts, so nothing that hides or reorders text
/// gets through.
pub(crate) fn tidy(name: &str, fallback: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    let shown: String = name.chars().filter(|c| !hidden(*c)).collect();
    let shown = shown.trim();
    let ends = shown.char_indices().map(|(start, c)| start + c.len_utf8());
    let end = ends.take_while(|end| *end <= MAX_NAME).last().unwrap_or(0);
    match shown[..end].trim_end() {
        "" => fallback.to_owned(),
        name => name.to_owned(),
    }
}

pub(crate) fn is_tidy(name: &str) -> bool {
    !name.is_empty() && tidy(name, "") == name
}
