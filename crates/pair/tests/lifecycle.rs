//! How a pairing ends, and what a crash, a restart or broken storage makes of
//! it. Through the public API only.
mod common;

use common::*;
use spoke_pair::*;
use std::{
    sync::{Arc, atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

const DESKTOP: &str = "pairing.desktop";
const DESKTOP_NOTE: &str = "pairing.desktop.removals";
const PHONE: &str = "pairing.phone";
const PHONE_NOTE: &str = "pairing.phone.removals";

fn is_blank(store: &Memory) -> bool {
    store.secrets.is_empty() && store.notes.is_empty()
}

/// Both apps restart with what they stored. The desktop gets a new address.
fn restart(phone_store: &Arc<Memory>, desktop_store: &Arc<Memory>) -> (Phone, Host) {
    let (phone, host) = (phone(phone_store), Host::start(desktop(desktop_store)));
    if phone.desktop().is_some() {
        phone.set_address(host.address).unwrap();
    }
    (phone, host)
}

/// A draft that was written and has arrived on the phone.
fn proposal(phone: &Phone, host: &Host) -> Proposal {
    let approved = request().approve(&phone.desktop().unwrap());
    let waiting = phone.send(approved, &go()).unwrap();
    let proposal = answer(waiting, host.draft(), "Yes");
    assert_eq!(proposal.text(&target()), Ok("Yes"));
    proposal
}

#[test]
fn nothing_is_stored_before_something_is_paired() {
    let (phone_store, desktop_store) = (Memory::new(), Memory::new());
    let (phone, host) = (phone(&phone_store), Host::start(desktop(&desktop_store)));
    let blank = || is_blank(&phone_store) && is_blank(&desktop_store);
    assert!(phone.desktop().is_none() && host.desktop.devices().is_empty());
    assert_eq!(phone.status(&go()), Ok(Status::NotPaired));
    assert_eq!(phone.forget(), Ok(()));
    assert!(blank());
    // Not even by a code on screen, or by a phone that was turned away.
    let pending = phone.pair(host.invite(), &go()).unwrap();
    let mut prompt = host.phone();
    assert!(blank());
    both(
        || pending.decline(),
        || eventually("the prompt ends", || prompt.check().is_err()),
    );
    assert!(blank());

    pair(&phone, &host);
    assert!(phone_store.secrets.get(PHONE).is_some());
    assert!(desktop_store.secrets.get(DESKTOP).is_some());
    assert!(phone_store.notes.is_empty() && desktop_store.notes.is_empty());
}

#[test]
fn a_removal_lasts_even_if_the_secret_store_fails() {
    // On the desktop.
    let pair = paired();
    let store = pair.desktop_store.clone();
    store.secrets.fail(StoreError::Locked);
    assert_eq!(pair.host.desktop.revoke(&pair.from.id), Ok(()));
    assert!(pair.host.desktop.devices().is_empty());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
    drop(pair.host);
    // The record still has the phone. Until that can be changed, there is no
    // desktop to listen with, whether or not the record can be read.
    assert_eq!(failure(open_desktop(&store)), Error::Locked);
    store.secrets.freeze(StoreError::Failed);
    assert_eq!(failure(open_desktop(&store)), Error::Storage);
    store.secrets.fail(None);
    let host = Host::start(desktop(&store));
    assert!(host.desktop.devices().is_empty() && store.notes.is_empty());
    pair.phone.set_address(host.address).unwrap();
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));

    // On the phone. Its key goes too.
    let pair = paired();
    let store = pair.phone_store.clone();
    store.secrets.fail(StoreError::Locked);
    assert_eq!(pair.phone.forget(), Ok(()));
    assert!(pair.phone.desktop().is_none());
    drop(pair.phone);
    assert_eq!(failure(open_phone(&store)), Error::Locked);
    store.secrets.freeze(StoreError::Failed);
    assert_eq!(failure(open_phone(&store)), Error::Storage);
    store.secrets.fail(None);
    assert!(phone(&store).desktop().is_none());
    assert!(is_blank(&store));
}

#[test]
fn a_removal_survives_a_crash_at_any_point() {
    let crash = |store: &Arc<Memory>, shelf: fn(&Memory) -> &Shelf| {
        let (sender, left) = mpsc::channel();
        let disk = Arc::clone(store);
        shelf(store).during_save(move || sender.send(disk.as_after_a_crash()).unwrap());
        left
    };
    // Killed while the secret store takes its time. The note is there already.
    let pair = paired();
    let store = &pair.desktop_store;
    let before = store.secrets.get(DESKTOP);
    let left = crash(store, |store| &store.secrets);
    pair.host.desktop.revoke(&pair.from.id).unwrap();
    let left = left.recv().unwrap();
    assert_eq!(left.secrets.get(DESKTOP), before);
    assert!(desktop(&left).devices().is_empty());
    assert!(left.notes.is_empty() && left.secrets.get(DESKTOP) != before);

    // Killed after the record was saved and before the note was cleared.
    let pair = paired();
    let store = &pair.desktop_store;
    store.secrets.fail(StoreError::Failed);
    pair.host.desktop.revoke(&pair.from.id).unwrap();
    let note = store.notes.get(DESKTOP_NOTE).unwrap();
    store.secrets.fail(None);
    drop(desktop(store));
    assert!(store.notes.is_empty());
    store.notes.put(DESKTOP_NOTE, &note);
    assert!(desktop(store).devices().is_empty() && store.notes.is_empty());
}

#[test]
fn a_removal_that_nothing_can_store_says_so() {
    let pair = paired();
    let store = &pair.desktop_store;
    for shelf in [&store.secrets, &store.notes] {
        shelf.fail(StoreError::Failed);
    }
    let desktop_side = &pair.host.desktop;
    assert_eq!(desktop_side.revoke(&pair.from.id), Err(Error::Storage));
    // It holds until the app quits.
    assert!(desktop_side.devices().is_empty());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
    // As documented, asking again makes it last. The phone is not in the list
    // any more, but it is known that it is still stored.
    for shelf in [&store.secrets, &store.notes] {
        shelf.fail(None);
    }
    assert_eq!(desktop_side.revoke(&pair.from.id), Ok(()));
    assert!(desktop(store).devices().is_empty());
    assert_eq!(desktop_side.revoke(&pair.from.id), Err(Error::NotPaired));

    let pair = paired();
    pair.phone_store.secrets.fail(StoreError::Failed);
    pair.phone_store.notes.fail(StoreError::Failed);
    assert_eq!(pair.phone.forget(), Err(Error::Storage));
    assert!(pair.phone.desktop().is_none());
    pair.phone_store.secrets.fail(None);
    assert_eq!(pair.phone.forget(), Ok(()));
    pair.phone_store.notes.fail(None);
    assert!(phone(&pair.phone_store).desktop().is_none());
}

/// Turning pairing off covers every removal before it, so one that overlaps with
/// it lasts only if the whole record is sure to go.
#[test]
fn a_revoke_during_an_erase_that_fails_says_so() {
    let pair = paired();
    let store = &pair.desktop_store;
    let (desktop_side, address) = (Arc::clone(&pair.host.desktop), pair.host.address);
    let (sender, erasing) = mpsc::channel();
    store.notes.during_save(move || {
        let other = Arc::clone(&desktop_side);
        sender.send(thread::spawn(move || other.erase())).unwrap();
        let lifetime = Duration::from_secs(60);
        eventually("pairing is off", || {
            desktop_side.invite(address, lifetime).is_err()
        });
    });
    store.secrets.freeze(StoreError::Failed);
    store.notes.freeze(StoreError::Failed);
    let revoked = pair.host.desktop.revoke(&pair.from.id);
    assert_eq!(revoked, Err(Error::Cancelled));
    let erasing = erasing.recv_timeout(PATIENCE).unwrap();
    assert_eq!(erasing.join().unwrap(), Err(Error::Storage));
}

#[test]
fn an_unknown_phone_cannot_be_removed() {
    let pair = paired();
    let desktop_side = &pair.host.desktop;
    let before = pair.desktop_store.secrets.get(DESKTOP);
    for unknown in ["", "nobody", &pair.to.id, &pair.from.id.to_lowercase()] {
        assert_eq!(desktop_side.revoke(unknown), Err(Error::NotPaired));
    }
    assert_eq!(desktop_side.devices().len(), 1);
    assert_eq!(pair.desktop_store.secrets.get(DESKTOP), before);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
}

#[test]
fn an_old_note_cannot_remove_a_new_pairing() {
    let (store, clock) = (Memory::new(), Shifted::new(0));
    let open =
        || Desktop::open_with_clock(store.clone(), store.clone(), "Mac", clock.clone()).unwrap();
    let phone_store = Memory::new();
    let (phone, host) = (phone(&phone_store), Host::start(open()));
    let (_, first) = pair(&phone, &host);
    store.secrets.fail(StoreError::Failed);
    host.desktop.revoke(&first.id).unwrap();
    let old_note = store.notes.get(DESKTOP_NOTE).unwrap();
    store.secrets.fail(None);

    // The same phone pairs again. That save covers the removal as well.
    clock.advance(1);
    let (_, second) = pair(&phone, &host);
    assert_eq!(first.id, second.id);
    assert!(store.notes.is_empty());
    // Even if the note had stayed, it means the first pairing only.
    store.notes.put(DESKTOP_NOTE, &old_note);
    drop(host);
    let host = Host::start(open());
    assert_eq!(host.desktop.devices().len(), 1);
    phone.set_address(host.address).unwrap();
    assert_eq!(phone.status(&go()), Ok(Status::Online));
}

/// A store can report an error although it saved. The note of a later removal has
/// to cover what such a save put there.
#[test]
fn a_removal_covers_an_entry_that_was_put_back() {
    let (store, clock) = (Memory::new(), Shifted::new(0));
    let open =
        || Desktop::open_with_clock(store.clone(), store.clone(), "Mac", clock.clone()).unwrap();
    let phone_store = Memory::new();
    let (phone, host) = (phone(&phone_store), Host::start(open()));
    let (_, first) = pair(&phone, &host);

    // The phone pairs again and cannot save. The desktop has renewed its entry by
    // then and puts the earlier one back, with the second of its two saves.
    clock.advance(1);
    phone_store.secrets.freeze(StoreError::Failed);
    let disk = Arc::clone(&store);
    store.secrets.during_save(move || {
        let second = Arc::clone(&disk);
        let doubt = move || second.secrets.doubt_next_save();
        disk.secrets.during_save(doubt);
    });
    let (on_phone, on_desktop) = try_pair(&phone, &host);
    assert_eq!(failure(on_phone), Error::Storage);
    assert_eq!(failure(on_desktop), Error::Declined);
    assert_eq!(host.desktop.devices()[0].paired_at, first.paired_at);

    // Now the user removes the phone, and the store fails for good.
    store.secrets.freeze(StoreError::Failed);
    assert_eq!(host.desktop.revoke(&first.id), Ok(()));
    store.secrets.fail(None);
    assert!(open().devices().is_empty());
}

/// Do something that saves, while `end` runs on another thread in the middle of
/// that save, after it was noted.
fn meanwhile<T>(
    store: &Arc<Memory>,
    note: &'static str,
    end: impl FnOnce() -> Result<()> + Send + 'static,
    act: impl FnOnce() -> T,
) -> T {
    let (sender, ended) = mpsc::channel();
    let disk = Arc::clone(store);
    store.secrets.during_save(move || {
        let work = thread::spawn(end);
        eventually("it is noted", || disk.notes.get(note).is_some());
        // The rest has to wait for the save.
        assert!(!work.is_finished());
        sender.send(work).unwrap();
    });
    let result = act();
    let work = ended.recv_timeout(PATIENCE).unwrap();
    assert_eq!(work.join().unwrap(), Ok(()));
    result
}

#[test]
fn turning_pairing_off_beats_a_pairing_that_is_being_saved() {
    // On the desktop. The phone is told, so it keeps nothing either.
    let (phone_store, desktop_store) = (Memory::new(), Memory::new());
    let (phone_side, host) = restart(&phone_store, &desktop_store);
    let desktop_side = Arc::clone(&host.desktop);
    let end = move || desktop_side.erase();
    let (on_phone, on_desktop) = meanwhile(&desktop_store, DESKTOP_NOTE, end, || {
        try_pair(&phone_side, &host)
    });
    assert_eq!(failure(on_desktop), Error::Cancelled);
    assert_eq!(failure(on_phone), Error::Failed);
    assert!(host.desktop.devices().is_empty() && phone_side.desktop().is_none());
    assert!(is_blank(&desktop_store) && is_blank(&phone_store));

    // On the phone, whether it stops for good or only forgets.
    for erase in [true, false] {
        let (phone_store, desktop_store) = (Memory::new(), Memory::new());
        let (phone_side, host) = restart(&phone_store, &desktop_store);
        let phone_side = Arc::new(phone_side);
        let other = Arc::clone(&phone_side);
        let end = move || if erase { other.erase() } else { other.forget() };
        let (on_phone, on_desktop) = meanwhile(&phone_store, PHONE_NOTE, end, || {
            try_pair(&phone_side, &host)
        });
        let expected = if erase {
            Error::Cancelled
        } else {
            Error::NotPaired
        };
        assert_eq!(failure(on_phone), expected);
        assert_eq!(failure(on_desktop), Error::Declined);
        assert!(host.desktop.devices().is_empty() && phone_side.desktop().is_none());
        assert!(is_blank(&phone_store));
        assert!(desktop(&desktop_store).devices().is_empty());
    }
}

#[test]
fn an_approval_that_still_waits_for_the_other_user_ends_too() {
    // Each user in turn agrees first and then turns pairing off instead of
    // waiting. The other one agrees too late and learns it at once.
    let start = Instant::now();
    for on_phone in [true, false] {
        let (phone_store, desktop_store) = (Memory::new(), Memory::new());
        let (phone, host) = restart(&phone_store, &desktop_store);
        let pending = phone.pair(host.invite(), &go()).unwrap();
        let mut prompt = host.phone();
        let code = pending.code().to_owned();
        // Long enough for the first one to be waiting.
        let soon = || thread::sleep(Duration::from_millis(100));
        let (first, second) = if on_phone {
            let agree = || failure(pending.approve(None, &go()));
            let (first, erased) = both(agree, || {
                soon();
                phone.erase()
            });
            erased.unwrap();
            (first, failure(prompt.approve(&code, &go())))
        } else {
            let erase = || {
                soon();
                host.desktop.erase()
            };
            let (erased, first) = both(erase, || failure(prompt.approve(&code, &go())));
            erased.unwrap();
            (first, failure(pending.approve(None, &go())))
        };
        // The other answer if it was not waiting yet after all.
        assert!(matches!(first, Error::NotPaired | Error::Cancelled));
        assert_eq!(second, Error::Offline);
        assert!(host.desktop.devices().is_empty() && phone.desktop().is_none());
        // A desktop that had not heard of it yet may have saved the pairing and
        // taken it back. Its key stays then.
        assert!(is_blank(&phone_store) && (on_phone || is_blank(&desktop_store)));
        assert!(desktop(&desktop_store).devices().is_empty());
    }
    // Neither of them sat out the two minutes that they had.
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn removing_a_phone_beats_its_pairing_that_is_being_saved() {
    let pair = paired();
    let (desktop_side, id) = (Arc::clone(&pair.host.desktop), pair.from.id.clone());
    let end = move || desktop_side.revoke(&id);
    let store = &pair.desktop_store;
    let (on_phone, on_desktop) = meanwhile(store, DESKTOP_NOTE, end, || {
        try_pair(&pair.phone, &pair.host)
    });
    assert_eq!(failure(on_desktop), Error::NotPaired);
    assert!(on_phone.is_err() && pair.host.desktop.devices().is_empty());
    assert!(store.notes.is_empty());
    assert!(desktop(store).devices().is_empty());
}

#[test]
fn a_new_address_does_not_bring_a_removed_desktop_back() {
    for (erase, expected) in [(true, Error::Cancelled), (false, Error::NotPaired)] {
        let pair = paired();
        let (phone_side, store) = (Arc::new(pair.phone), &pair.phone_store);
        let other = Arc::clone(&phone_side);
        let end = move || if erase { other.erase() } else { other.forget() };
        let moved = meanwhile(store, PHONE_NOTE, end, || {
            phone_side.set_address(pair.host.address)
        });
        assert_eq!(moved, Err(expected));
        assert!(phone_side.desktop().is_none() && is_blank(store));
        // Nor afterwards.
        assert_eq!(phone_side.set_address(pair.host.address), Err(expected));
        assert!(phone(store).desktop().is_none() && is_blank(store));
    }
}

#[test]
fn a_removal_during_another_save_is_not_undone() {
    let pair = paired();
    let (desktop_side, id) = (Arc::clone(&pair.host.desktop), pair.from.id.clone());
    let end = move || desktop_side.revoke(&id);
    let store = &pair.desktop_store;
    let tablet = Phone::open(Memory::new(), Memory::new(), "Tablet").unwrap();
    let (on_phone, on_desktop) =
        meanwhile(store, DESKTOP_NOTE, end, || try_pair(&tablet, &pair.host));
    let names = |desktop: &Desktop| {
        let devices = desktop.devices().into_iter();
        devices.map(|device| device.name).collect::<Vec<_>>()
    };
    assert!(on_phone.is_ok() && on_desktop.is_ok());
    assert_eq!(names(&pair.host.desktop), ["Tablet"]);
    assert_eq!(names(&desktop(store)), ["Tablet"]);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
}

#[test]
fn turning_pairing_off_leaves_nothing_behind() {
    let pair = paired();
    let store = pair.desktop_store.clone();
    let (waiting, mut draft) = pair.ask();
    let newcomer = phone(&Memory::new());
    let _pending = newcomer.pair(pair.host.invite(), &go()).unwrap();
    let mut prompt = pair.host.phone();
    let _open = pair.host.invite();
    store.secrets.freeze(StoreError::Failed);
    assert_eq!(pair.host.desktop.erase(), Err(Error::Storage));
    // Off at once, even though the record is still there.
    assert_eq!(draft.check(), Err(Error::NotPaired));
    assert_eq!(prompt.check(), Err(Error::Cancelled));
    assert!(pair.host.desktop.devices().is_empty());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Offline));
    assert_eq!(failure(pair.host.next()), Error::Cancelled);
    drop((waiting, draft, prompt));
    // Nobody can go on with that record, in this run or the next.
    assert!(store.secrets.get(DESKTOP).is_some());
    assert_eq!(failure(open_desktop(&store)), Error::Storage);
    let (left, nothing) = (store.as_after_a_crash(), Error::Cancelled);
    // Nor with the note in place. It would delete the next pairing as well.
    left.notes.freeze(StoreError::Failed);
    assert_eq!(failure(open_desktop(&left)), Error::Storage);
    left.notes.fail(None);
    assert!(desktop(&left).devices().is_empty() && is_blank(&left));

    // Trying again deletes it. The object stays off.
    store.secrets.fail(None);
    assert_eq!(pair.host.desktop.erase(), Ok(()));
    assert!(is_blank(&store));
    let lifetime = Duration::from_secs(60);
    let again = pair.host.desktop.invite(pair.host.address, lifetime);
    assert_eq!(failure(again), nothing);
    assert_eq!(pair.host.desktop.revoke(&pair.from.id), Err(nothing));

    // The same on the phone.
    pair.phone_store.secrets.freeze(StoreError::Failed);
    assert_eq!(pair.phone.erase(), Err(Error::Storage));
    assert!(pair.phone.desktop().is_none());
    assert_eq!(failure(open_phone(&pair.phone_store)), Error::Storage);
    let left = pair.phone_store.as_after_a_crash();
    assert!(phone(&left).desktop().is_none() && is_blank(&left));
    pair.phone_store.secrets.fail(None);
    assert_eq!(pair.phone.erase(), Ok(()));
    assert!(is_blank(&pair.phone_store));
    assert_eq!(pair.phone.forget(), Err(nothing));

    // Turning it on again starts from a new key. The old object, asked once
    // more, does not touch it.
    let (fresh, host) = restart(&pair.phone_store, &store);
    let (to, from) = common::pair(&fresh, &host);
    assert!(to.id != pair.to.id && from.id != pair.from.id);
    assert_eq!(pair.host.desktop.erase(), Ok(()));
    assert_eq!(pair.phone.erase(), Ok(()));
    assert!(store.notes.is_empty() && pair.phone_store.notes.is_empty());
    drop((fresh, host));
    let (fresh, _host) = restart(&pair.phone_store, &store);
    assert_eq!(fresh.status(&go()), Ok(Status::Online));
}

#[test]
fn damaged_storage_stops_everything_until_it_is_reset() {
    type Open = fn(&Arc<Memory>) -> Result<()>;
    type Reset = fn(&dyn SecretStore, &dyn Journal) -> Result<()>;
    let pair = paired();
    let sides: [(_, _, _, Open, Reset); 2] = [
        (
            pair.desktop_store.clone(),
            DESKTOP,
            DESKTOP_NOTE,
            |store| open_desktop(store).map(drop),
            Desktop::reset,
        ),
        (
            pair.phone_store.clone(),
            PHONE,
            PHONE_NOTE,
            |store| open_phone(store).map(drop),
            Phone::reset,
        ),
    ];
    drop((pair.phone, pair.host));
    for (store, record, note, open, reset) in sides {
        for shelf in [&store.secrets, &store.notes] {
            shelf.fail(StoreError::Locked);
            assert_eq!(open(&store), Err(Error::Locked));
            shelf.fail(None);
        }
        let good = store.secrets.get(record).unwrap();
        let text = String::from_utf8(good.clone()).unwrap();
        for bad in [
            text[..text.len() / 2].to_owned(),
            text.replace("\"version\":1", "\"version\":2"),
            text.replace("\"peers\"", "\"more\":1,\"peers\""),
            text.replace("\"key\":\"", "\"key\":\"AAAA"),
            String::new(),
        ] {
            store.secrets.put(record, bad.as_bytes());
            assert_eq!(open(&store), Err(Error::Storage));
            assert_eq!(store.secrets.get(record).unwrap(), bad.as_bytes());
        }
        // A note that cannot be read may be about any device.
        store.secrets.put(record, &good);
        for bad in ["", "{}", r#"{"version":2,"all":false,"removed":[]}"#] {
            store.notes.put(note, bad.as_bytes());
            assert_eq!(open(&store), Err(Error::Storage));
            assert_eq!(store.notes.get(note).unwrap(), bad.as_bytes());
            assert_eq!(store.secrets.get(record).unwrap(), good);
        }

        // The way out. If it fails, the next start finishes it.
        store.secrets.freeze(StoreError::Failed);
        assert_eq!(reset(&*store, &*store), Err(Error::Storage));
        assert_eq!(open(&store), Err(Error::Storage));
        let left = store.as_after_a_crash();
        assert!(open(&left) == Ok(()) && is_blank(&left));
        store.secrets.fail(None);
        store.notes.freeze(StoreError::Failed);
        assert_eq!(reset(&*store, &*store), Err(Error::Storage));
        store.notes.fail(None);
        assert_eq!(reset(&*store, &*store), Ok(()));
        assert!(is_blank(&store));
        assert_eq!(open(&store), Ok(()));
        // Harmless when there is nothing to delete.
        assert_eq!(reset(&*store, &*store), Ok(()));
    }
}

#[test]
fn a_pairing_that_failed_does_not_come_back() {
    // The save reported an error but took place. The phone was told no.
    let (phone_store, desktop_store) = (Memory::new(), Memory::new());
    let (phone_side, host) = restart(&phone_store, &desktop_store);
    desktop_store.secrets.doubt_next_save();
    let (on_phone, on_desktop) = try_pair(&phone_side, &host);
    assert_eq!(failure(on_desktop), Error::Storage);
    assert_eq!(failure(on_phone), Error::Failed);
    assert!(desktop_store.secrets.get(DESKTOP).is_some());
    drop((phone_side, host));
    assert!(desktop(&desktop_store).devices().is_empty());

    // The phone could not save it, and then the desktop could not take it back.
    // The answer is still why the pairing failed.
    let (phone_side, host) = restart(&phone_store, &desktop_store);
    let other = desktop_store.clone();
    phone_store
        .secrets
        .during_save(move || other.secrets.freeze(StoreError::Failed));
    phone_store.secrets.freeze(StoreError::Locked);
    let (on_phone, on_desktop) = try_pair(&phone_side, &host);
    assert_eq!(failure(on_phone), Error::Locked);
    assert_eq!(failure(on_desktop), Error::Declined);
    assert!(host.desktop.devices().is_empty());
    desktop_store.secrets.fail(None);
    phone_store.secrets.fail(None);
    let (phone_side, host) = restart(&phone_store, &desktop_store);
    assert!(phone_side.desktop().is_none() && host.desktop.devices().is_empty());
}

#[test]
fn a_failed_attempt_leaves_the_earlier_pairing_alone() {
    // A paired phone pairs again and cannot save. The desktop had renewed its
    // entry by then and puts the old one back.
    let pair = paired();
    let before = pair.desktop_store.secrets.get(DESKTOP);
    pair.phone_store.secrets.freeze(StoreError::Failed);
    let (on_phone, on_desktop) = try_pair(&pair.phone, &pair.host);
    assert_eq!(failure(on_phone), Error::Storage);
    assert_eq!(failure(on_desktop), Error::Declined);
    pair.phone_store.secrets.fail(None);
    assert_eq!(pair.desktop_store.secrets.get(DESKTOP), before);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
    assert!(matches!(pair.host.next(), Ok(Incoming::Status(_))));

    // A phone switches desktops, and its store reports an error although it
    // replaced the record. The desktop it had is still the one after a restart.
    let other_store = Memory::new();
    let other = Host::start(desktop(&other_store));
    let before = pair.phone_store.secrets.get(PHONE);
    pair.phone_store.secrets.doubt_next_save();
    let (on_phone, on_desktop) = try_pair(&pair.phone, &other);
    assert_eq!(failure(on_phone), Error::Storage);
    assert_eq!(failure(on_desktop), Error::Declined);
    assert_eq!(pair.phone_store.secrets.get(PHONE), before);
    assert!(pair.phone_store.notes.is_empty());

    // One of the two users gives up when their own side has saved the new
    // pairing. The other side must not keep it either.
    for on_phone in [true, false] {
        let pending = pair.phone.pair(other.invite(), &go()).unwrap();
        let mut prompt = other.phone();
        let (code, old) = (pending.code().to_owned(), pending.replaces());
        let cancel = Arc::new(go());
        let flag = Arc::clone(&cancel);
        let store = if on_phone {
            &pair.phone_store
        } else {
            &other_store
        };
        store
            .secrets
            .during_save(move || flag.store(true, Ordering::SeqCst));
        let (phone_flag, desktop_flag, expected) = if on_phone {
            let expected = (Error::Cancelled, Error::Offline);
            (cancel, Arc::default(), expected)
        } else {
            let expected = (Error::Offline, Error::Cancelled);
            (Arc::default(), cancel, expected)
        };
        let results = both(
            || failure(pending.approve(old.as_ref(), &phone_flag)),
            || failure(prompt.approve(&code, &desktop_flag)),
        );
        assert_eq!(results, expected);
        assert!(other.desktop.devices().is_empty());
        assert!(desktop(&other_store).devices().is_empty());
    }
    assert_eq!(pair.phone.desktop().unwrap().id, pair.to.id);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
    let again = phone(&pair.phone_store);
    assert_eq!(again.desktop().unwrap().id, pair.to.id);
    assert!(pair.phone_store.notes.is_empty());
}

#[test]
fn a_phone_replaces_its_desktop_only_with_consent() {
    let pair = paired();
    let named = |name| Host::start(Desktop::open(Memory::new(), Memory::new(), name).unwrap());
    let other = named("Office PC");
    let refused = |pending: PendingDesktop, mut prompt: PendingPhone, old: Option<Device>| {
        let declined = || prompt.check() == Err(Error::Declined);
        let (error, ()) = both(
            || failure(pending.approve(old.as_ref(), &go())),
            || eventually("the desktop learns it", declined),
        );
        error == Error::Stale
    };
    // The app did not say what would be lost.
    let pending = pair.phone.pair(other.invite(), &go()).unwrap();
    assert_eq!(
        pending.replaces().map(|old| old.id),
        Some(pair.to.id.clone())
    );
    assert!(refused(pending, other.phone(), None));
    assert_eq!(pair.phone.desktop().unwrap().id, pair.to.id);

    // It said so, but by then another desktop had taken its place.
    let pending = pair.phone.pair(other.invite(), &go()).unwrap();
    let (old, prompt) = (pending.replaces(), other.phone());
    common::pair(&pair.phone, &named("Den"));
    assert!(refused(pending, prompt, old));
    assert_eq!(pair.phone.desktop().unwrap().name, "Den");

    // With the right one it works, and the old desktop is gone.
    let (to, _) = common::pair(&pair.phone, &other);
    assert_eq!(pair.phone.desktop().unwrap().id, to.id);
    assert_eq!(
        phone(&pair.phone_store).desktop().unwrap().name,
        "Office PC"
    );
    // Pairing again with the same desktop loses nothing, so it needs no consent.
    let pending = pair.phone.pair(other.invite(), &go()).unwrap();
    let mut prompt = other.phone();
    assert!(pending.replaces().is_none());
    assert_eq!(prompt.replaces().unwrap().name, "Pixel");
    let code = pending.code().to_owned();
    let (on_phone, on_desktop) = both(
        || pending.approve(None, &go()),
        || prompt.approve(&code, &go()),
    );
    assert!(on_phone.is_ok() && on_desktop.is_ok());
    assert_eq!(other.desktop.devices().len(), 1);
}

#[test]
fn drafts_and_approvals_end_with_the_pairing() {
    type End = fn(&Pair);
    let ends: [(&str, End); 6] = [
        ("forget", |pair| pair.phone.forget().unwrap()),
        ("erase", |pair| pair.phone.erase().unwrap()),
        ("pair again", |pair| {
            drop(common::pair(&pair.phone, &pair.host))
        }),
        ("switch", |pair| {
            let other = Host::start(desktop(&Memory::new()));
            common::pair(&pair.phone, &other);
        }),
        ("revoked, seen by a check", |pair| {
            pair.host.desktop.revoke(&pair.from.id).unwrap();
            assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
        }),
        ("revoked, seen by a request", |pair| {
            pair.host.desktop.revoke(&pair.from.id).unwrap();
            let next = request().approve(&pair.to);
            assert_eq!(failure(pair.phone.send(next, &go())), Error::NotPaired);
        }),
    ];
    for (how, end) in ends {
        let pair = paired();
        let proposal = proposal(&pair.phone, &pair.host);
        let unsent = request().approve(&pair.to);
        end(&pair);
        assert_eq!(proposal.text(&target()), Err(Error::NotPaired), "{how}");
        pair.host.is_quiet();
        assert_eq!(failure(pair.phone.send(unsent, &go())), Error::NotPaired);
        assert!(pair.host.is_quiet(), "{how}: nothing is even dialled");
    }
}

#[test]
fn a_phone_that_forgets_starts_over_with_a_new_key() {
    let pair = paired();
    // A prompt from before is worthless too. It used the key that is gone.
    let mut pending = pair.phone.pair(pair.host.invite(), &go()).unwrap();
    let mut prompt = pair.host.phone();
    assert_eq!(pending.check(), Ok(()));
    pair.phone.forget().unwrap();
    assert_eq!(pending.check(), Err(Error::Cancelled));
    assert_eq!(failure(pending.approve(None, &go())), Error::Cancelled);
    eventually("the prompt ends", || prompt.check().is_err());
    assert!(is_blank(&pair.phone_store) && pair.phone.desktop().is_none());

    // The desktop cannot link the two pairings by key. Its old entry stays
    // until its user removes it, and does nothing.
    let (_, again) = common::pair(&pair.phone, &pair.host);
    assert_ne!(again.id, pair.from.id);
    assert_eq!(pair.host.desktop.devices().len(), 2);
    pair.host.desktop.revoke(&pair.from.id).unwrap();
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
}

#[test]
fn closing_or_replacing_a_scanned_code_invalidates_the_waiting_phone() {
    for replace in [false, true] {
        let host = Host::start(desktop(&Memory::new()));
        let phone = phone(&Memory::new());
        let pending = phone.pair(host.invite(), &go()).unwrap();
        if replace {
            let _ = host.invite();
        } else {
            host.desktop.cancel_invitation();
        }
        let mut stale = host.phone();
        assert_eq!(failure(stale.check()), Error::Cancelled);
        assert_eq!(
            failure(stale.approve(pending.code(), &go())),
            Error::Cancelled
        );
        assert!(host.desktop.devices().is_empty());
        assert!(phone.desktop().is_none());
    }
}
