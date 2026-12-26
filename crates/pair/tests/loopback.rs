//! Two peers over loopback TCP, through the public API only.
mod common;

use common::*;
use serde_json::Value;
use spoke_pair::*;
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn a_draft_crosses_and_the_pairing_survives_a_restart() {
    let pair = paired();
    assert_eq!(pair.to.name, "Studio Mac");
    assert_eq!(pair.from.name, "Pixel");
    let sent = request();
    let approved = sent.clone().approve(&pair.to);
    let waiting = pair.phone.send(approved, &go()).unwrap();
    let draft = pair.host.draft();
    assert_eq!(draft.brief(), sent.brief());
    assert_eq!(draft.device().id, pair.from.id);
    let model = |brief: &Brief, _: &AtomicBool| Some(format!("Re: {}", brief.instruction()));
    let (proposal, approved) = both(|| waiting.wait(&go()), || draft.approve(&go(), model));
    assert_eq!(approved, Ok(()));
    let proposal = proposal.unwrap();
    let text = "Re: Accept the corrected price";
    assert_eq!(proposal.text(&target()), Ok(text));
    assert_eq!(proposal.desktop().id, pair.to.id);

    // Both apps restart. Nobody scans or approves the devices again.
    let (phone_store, desktop_store) = (pair.phone_store.clone(), pair.desktop_store.clone());
    drop(pair);
    let (phone, host) = (phone(&phone_store), Host::start(desktop(&desktop_store)));
    phone.set_address(host.address).unwrap();
    assert_eq!(phone.status(&go()), Ok(Status::Online));
    assert_eq!(host.desktop.devices().len(), 1);
}

#[test]
fn the_qr_code_reads_back_as_the_invitation() {
    let desktop = desktop(&Memory::new());
    for address in [
        "127.0.0.1:49152",
        "192.168.100.200:65535",
        "[fd12:3456:789a:bcde:f012:3456:789a:bcde]:65535",
    ] {
        let address = address.parse().unwrap();
        let invitation = desktop.invite(address, MINUTE).unwrap();
        let qr = invitation.qr().unwrap();
        // As documented: dark on light with a border of four modules.
        let (scale, border) = (3, 4);
        let side = (qr.size() + 2 * border) * scale;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let module = |at: usize| (at / scale).checked_sub(border);
            match (module(x), module(y)) {
                (Some(x), Some(y)) if qr.is_dark(x, y) => 0,
                _ => 255,
            }
        });
        let grids = image.detect_grids();
        let (_, text) = grids[0].decode().unwrap();
        assert_eq!(text, *invitation.text());
        assert_eq!(Invitation::parse(&text).unwrap().address(), address);
    }
}

#[test]
fn an_invitation_works_once() {
    let host = Host::start(desktop(&Memory::new()));
    let text = host.invite().text();
    let scan = || Invitation::parse(&text).unwrap();
    let (first, copycat) = (phone(&Memory::new()), phone(&Memory::new()));
    let pending = first.pair(scan(), &go()).unwrap();
    let prompt = host.phone();
    // Someone photographed the code. The first phone tries again too.
    assert_eq!(failure(copycat.pair(scan(), &go())), Error::Invitation);
    assert_eq!(failure(first.pair(scan(), &go())), Error::Invitation);
    // Giving up does not make the code usable again.
    drop((pending, prompt));
    assert_eq!(failure(copycat.pair(scan(), &go())), Error::Invitation);
    assert!(host.desktop.devices().is_empty());
}

#[test]
fn only_one_of_several_simultaneous_phones_gets_in() {
    let host = Host::start(desktop(&Memory::new()));
    let text = host.invite().text();
    let results: Vec<_> = thread::scope(|scope| {
        let attempt = || {
            let invitation = Invitation::parse(&text).unwrap();
            phone(&Memory::new()).pair(invitation, &go()).map(drop)
        };
        let attempts: Vec<_> = (0..4).map(|_| scope.spawn(attempt)).collect();
        attempts.into_iter().map(|a| a.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let refused = |r: &&Result<()>| **r == Err(Error::Invitation);
    assert_eq!(results.iter().filter(refused).count(), 3);
}

#[test]
fn an_invitation_ends_when_replaced_cancelled_expired_or_after_a_restart() {
    let (store, clock) = (Memory::new(), Shifted::new(0));
    let open =
        || Desktop::open_with_clock(store.clone(), store.clone(), "Mac", clock.clone()).unwrap();
    let host = Host::start(open());
    pair(&phone(&Memory::new()), &host);
    let phone = phone(&Memory::new());
    let try_it = |invitation| failure(phone.pair(invitation, &go()));

    let replaced = host.invite();
    let cancelled = host.invite();
    assert_eq!(try_it(replaced), Error::Invitation);
    host.desktop.cancel_invitation();
    assert_eq!(try_it(cancelled), Error::Invitation);

    let expired = host.invite();
    clock.advance(60);
    assert_eq!(try_it(expired), Error::Invitation);

    let (forgotten, before) = (host.invite().text(), host.address);
    drop(host);
    let host = Host::start(open());
    let forgotten = forgotten.replace(&before.to_string(), &host.address.to_string());
    let forgotten = Invitation::parse(&forgotten).unwrap();
    assert_eq!(try_it(forgotten), Error::Invitation);

    // A code that is clearly old is not even dialled.
    let host = Host::start(open());
    let store = Memory::new();
    let late = Phone::open_with_clock(store.clone(), store, "Pixel", Shifted::new(3600)).unwrap();
    assert_eq!(failure(late.pair(host.invite(), &go())), Error::Invitation);
    assert!(host.is_quiet());
}

#[test]
fn invitations_are_short_lived_and_local() {
    let desktop = desktop(&Memory::new());
    let home = "192.168.1.20:4000".parse().unwrap();
    for lifetime in [Duration::ZERO, MAX_INVITATION + Duration::from_secs(1)] {
        assert_eq!(failure(desktop.invite(home, lifetime)), Error::Invalid);
    }
    for address in [
        "8.8.8.8:4000",
        "0.0.0.0:4000",
        "192.168.1.20:0",
        "[2606:4700::1111]:4000",
        "[::ffff:8.8.8.8]:4000",
        "[::]:4000",
    ] {
        let address = address.parse().unwrap();
        assert_eq!(failure(desktop.invite(address, MINUTE)), Error::Address);
    }
    // Nor can a code from elsewhere point a phone outside.
    let text = desktop.invite(home, MINUTE).unwrap().text();
    let outside = text.replace("192.168.1.20", "8.8.8.8");
    assert_eq!(failure(Invitation::parse(&outside)), Error::Address);
}

#[test]
fn nothing_is_paired_unless_both_users_agree() {
    let (phone_store, desktop_store) = (Memory::new(), Memory::new());
    let (phone, host) = (phone(&phone_store), Host::start(desktop(&desktop_store)));
    let start = || {
        let pending = phone.pair(host.invite(), &go()).unwrap();
        let prompt = host.phone();
        assert_eq!((pending.name(), prompt.name()), ("Studio Mac", "Pixel"));
        let code = pending.code().to_owned();
        (pending, prompt, code)
    };
    let nobody = || phone.desktop().is_none() && host.desktop.devices().is_empty();

    // The desktop's user declines after the phone's user agreed.
    let (pending, prompt, _) = start();
    let agree = || failure(pending.approve(None, &go()));
    let (told, ()) = both(agree, || prompt.decline());
    assert_eq!(told, Error::Declined);

    // The phone's user declines. The right code does not help.
    let (pending, mut prompt, code) = start();
    let ended = || prompt.check() == Err(Error::Declined);
    both(
        || pending.decline(),
        || eventually("the prompt ends", ended),
    );
    assert!(prompt.approve(&code, &go()).is_err());

    // Either side walks away.
    let (pending, mut prompt, code) = start();
    drop(pending);
    assert_eq!(failure(prompt.approve(&code, &go())), Error::Offline);
    let (pending, prompt, _) = start();
    drop(prompt);
    assert_eq!(failure(pending.approve(None, &go())), Error::Offline);

    // One user agreed and the other has not answered yet. Nothing is saved,
    // and whoever waits can stop.
    let (_pending, mut prompt, code) = start();
    let cancel = go();
    thread::scope(|scope| {
        let typed = scope.spawn(|| failure(prompt.approve(&code, &cancel)));
        thread::sleep(Duration::from_millis(150));
        assert!(nobody() && !typed.is_finished());
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(typed.join().unwrap(), Error::Cancelled);
    });
    let (pending, mut prompt, _) = start();
    let cancel = go();
    thread::scope(|scope| {
        let agreed = scope.spawn(|| failure(pending.approve(None, &cancel)));
        thread::sleep(Duration::from_millis(150));
        assert!(nobody() && !agreed.is_finished());
        assert_eq!(prompt.check(), Ok(()));
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(agreed.join().unwrap(), Error::Cancelled);
    });

    assert!(nobody());
    assert_eq!(phone.status(&go()), Ok(Status::NotPaired));
    assert!(desktop(&desktop_store).devices().is_empty());
    assert!(common::phone(&phone_store).desktop().is_none());
}

#[test]
fn the_code_has_to_come_from_the_phone_in_hand() {
    let host = Host::start(desktop(&Memory::new()));
    let phone = phone(&Memory::new());
    let pending = phone.pair(host.invite(), &go()).unwrap();
    let mut prompt = host.phone();
    let code = pending.code().to_owned();
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for left in [2, 1] {
        assert_eq!(failure(prompt.approve(wrong, &go())), Error::Code, "{left}");
    }
    let (on_phone, on_desktop) = both(
        || failure(pending.approve(None, &go())),
        || failure(prompt.approve(wrong, &go())),
    );
    assert_eq!((on_phone, on_desktop), (Error::Declined, Error::Declined));
    // Too late now.
    assert_eq!(failure(prompt.approve(&code, &go())), Error::Declined);
    assert!(phone.desktop().is_none() && host.desktop.devices().is_empty());
}

#[test]
fn a_slip_of_the_keyboard_is_not_a_guess() {
    let host = Host::start(desktop(&Memory::new()));
    let phone = phone(&Memory::new());
    let start = || {
        let pending = phone.pair(host.invite(), &go()).unwrap();
        let code = pending.code().to_owned();
        (pending, host.phone(), code)
    };
    // Far more slips than there are tries. The code still counts afterwards.
    let (pending, mut prompt, code) = start();
    for slip in ["", " ", "abc", "12345", "1234567", "12O456", &code[..5]] {
        assert_eq!(failure(prompt.approve(slip, &go())), Error::Invalid);
    }
    // Nor does one wrong guess end it.
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert_eq!(failure(prompt.approve(wrong, &go())), Error::Code);
    let accept = |pending: PendingDesktop, mut prompt: PendingPhone, typed: String| {
        let agree = || pending.approve(None, &go()).map(drop);
        let (agreed, paired) = both(agree, || prompt.approve(&typed, &go()));
        agreed.and(paired.map(drop))
    };
    // The way the phone may show it.
    let spaced = format!(" {} - {}\n", &code[..3], &code[3..]);
    assert_eq!(accept(pending, prompt, spaced), Ok(()));

    // Keyboards for other scripts type other digits.
    for zero in ['\u{660}', '\u{6f0}', '\u{966}', '\u{e50}', '\u{ff10}'] {
        let (pending, prompt, code) = start();
        let digit = |c: char| char::from_u32(u32::from(zero) + c.to_digit(10).unwrap());
        let typed = code.chars().map(|c| digit(c).unwrap()).collect();
        assert_eq!(accept(pending, prompt, typed), Ok(()), "{zero}");
    }
}

#[test]
fn both_users_have_two_minutes_to_agree() {
    let (phone_clock, desktop_clock) = (Shifted::new(0), Shifted::new(0));
    let store = Memory::new();
    let phone = Phone::open_with_clock(store.clone(), store, "Pixel", phone_clock.clone()).unwrap();
    let store = Memory::new();
    let desktop = Desktop::open_with_clock(store.clone(), store, "Mac", desktop_clock.clone());
    let host = Host::start(desktop.unwrap());
    let start = || {
        let pending = phone.pair(host.invite(), &go()).unwrap();
        let code = pending.code().to_owned();
        (pending, host.phone(), code)
    };
    // Each side stops by its own clock.
    let (_pending, mut prompt, code) = start();
    desktop_clock.advance(119);
    assert_eq!(prompt.check(), Ok(()));
    desktop_clock.advance(1);
    assert_eq!(prompt.check(), Err(Error::Expired));
    assert_eq!(failure(prompt.approve(&code, &go())), Error::Expired);
    let (mut pending, _prompt, _) = start();
    phone_clock.advance(120);
    assert_eq!(pending.check(), Err(Error::Expired));
    assert_eq!(failure(pending.approve(None, &go())), Error::Expired);

    // Also when one of them agreed in time and waits for the other.
    let (_pending, mut prompt, code) = start();
    thread::scope(|scope| {
        let typed = scope.spawn(|| failure(prompt.approve(&code, &go())));
        thread::sleep(Duration::from_millis(100));
        desktop_clock.advance(120);
        assert_eq!(typed.join().unwrap(), Error::Expired);
    });
    assert!(phone.desktop().is_none() && host.desktop.devices().is_empty());
}

#[test]
fn a_pairing_that_cannot_be_saved_is_undone_on_both_sides() {
    for desktop_fails in [true, false] {
        let (phone_store, desktop_store) = (Memory::new(), Memory::new());
        let (phone, host) = (phone(&phone_store), Host::start(desktop(&desktop_store)));
        let pending = phone.pair(host.invite(), &go()).unwrap();
        let mut prompt = host.phone();
        let code = pending.code().to_owned();
        let broken = if desktop_fails {
            &desktop_store
        } else {
            &phone_store
        };
        broken.secrets.fail(StoreError::Locked);
        let (on_phone, on_desktop) = both(
            || failure(pending.approve(None, &go())),
            || failure(prompt.approve(&code, &go())),
        );
        let expected = if desktop_fails {
            (Error::Failed, Error::Locked)
        } else {
            (Error::Locked, Error::Declined)
        };
        assert_eq!((on_phone, on_desktop), expected);
        assert!(phone.desktop().is_none() && host.desktop.devices().is_empty());
        broken.secrets.fail(None);
        assert!(desktop(&desktop_store).devices().is_empty());
        assert!(common::phone(&phone_store).desktop().is_none());
    }
}

#[test]
fn every_draft_needs_its_own_approval() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let (told, ()) = both(|| failure(waiting.wait(&go())), || draft.decline());
    assert_eq!(told, Error::Declined);
    // Approving one says nothing about the next, not even for the same thread.
    for _ in 0..2 {
        let (waiting, mut draft) = pair.ask();
        assert_eq!(draft.check(), Ok(()));
        answer(waiting, draft, "Yes");
    }
}

#[test]
fn a_desktop_that_cannot_draft_says_so() {
    let pair = paired();
    for (made, on_desktop) in [
        (None, Error::Failed),
        (Some(" \n".to_owned()), Error::Failed),
        (Some("x".repeat(MAX_TEXT + 1)), Error::TooLarge),
    ] {
        let (waiting, draft) = pair.ask();
        let (told, result) = both(
            || failure(waiting.wait(&go())),
            || draft.approve(&go(), |_, _| made),
        );
        assert_eq!((told, result), (Error::Failed, Err(on_desktop)));
    }
    // Terminal codes and other control characters never reach the phone.
    let (waiting, draft) = pair.ask();
    let proposal = answer(waiting, draft, "Hi\u{1b}[2J\0\r\n\tthere");
    assert_eq!(proposal.text(&target()), Ok("Hi[2J\r\n\tthere"));
}

#[test]
fn a_proposal_fits_only_the_state_it_was_approved_for() {
    // Keep the phone clock behind real time to catch mixed time sources.
    let (store, clock) = (Memory::new(), Shifted::new(-5));
    let phone = Phone::open_with_clock(store.clone(), store, "Pixel", clock.clone()).unwrap();
    let host = Host::start(desktop(&Memory::new()));
    let (to, _) = pair(&phone, &host);
    let waiting = phone
        .send(request_at(clock.now()).approve(&to), &go())
        .unwrap();
    let proposal = answer(waiting, host.draft(), "Yes");
    assert_eq!(proposal.text(&target()), Ok("Yes"));
    let changed = |change: fn(&mut Target)| {
        let mut current = target();
        change(&mut current);
        failure(proposal.text(&current))
    };
    assert_eq!(changed(|t| t.revision = "8".into()), Error::Stale);
    assert_eq!(changed(|t| t.thread_id = "other".into()), Error::Scope);
    assert_eq!(changed(|t| t.account_id = "home".into()), Error::Scope);
    clock.advance(119);
    assert_eq!(proposal.text(&target()), Ok("Yes"));
    clock.advance(1);
    assert_eq!(proposal.text(&target()), Err(Error::Expired));
}

#[test]
fn approvals_run_out_everywhere() {
    let (phone_clock, desktop_clock) = (Shifted::new(0), Shifted::new(0));
    let store = Memory::new();
    let phone = Phone::open_with_clock(store.clone(), store, "Pixel", phone_clock.clone()).unwrap();
    let store = Memory::new();
    let desktop = Desktop::open_with_clock(store.clone(), store, "Mac", desktop_clock.clone());
    let host = Host::start(desktop.unwrap());
    let (to, _) = pair(&phone, &host);
    let ask = || {
        let expires_at = phone_clock.now() + 120;
        let scope = Scope {
            target: target(),
            expires_at,
        };
        let request = DraftRequest::new(scope, "", vec![excerpt(false, "Hi")]).unwrap();
        request.approve(&to)
    };

    // Before it is sent, and when it asks for too long.
    let stale = ask();
    phone_clock.advance(120);
    assert_eq!(failure(phone.send(stale, &go())), Error::Expired);
    let early = ask();
    phone_clock.advance(-900);
    assert_eq!(failure(phone.send(early, &go())), Error::Invalid);
    assert!(host.is_quiet());

    // While the desktop's user thinks about it.
    let waiting = phone.send(ask(), &go()).unwrap();
    let mut draft = host.draft();
    desktop_clock.advance(120);
    assert_eq!(draft.check(), Err(Error::Expired));
    desktop_clock.advance(-120);
    assert_eq!(draft.check(), Err(Error::Expired));
    let result = draft.approve(&go(), |_, _| panic!("must not run"));
    assert_eq!(result, Err(Error::Expired));
    phone_clock.advance(120);
    assert!(waiting.wait(&go()).is_err());

    // While the draft is being written.
    let waiting = phone.send(ask(), &go()).unwrap();
    let result = host.draft().approve(&go(), |_, stop| {
        desktop_clock.advance(120);
        until_stopped(stop)
    });
    assert_eq!(result, Err(Error::Expired));
    phone_clock.advance(120);
    assert!(waiting.wait(&go()).is_err());
}

#[test]
fn offline_is_visible_and_nothing_is_kept_for_later() {
    let pair = paired();
    assert!(pair.phone.desktop().unwrap().last_seen.is_some());
    let desktop = pair.host.stop();
    assert_eq!(pair.phone.status(&go()), Ok(Status::Offline));
    let approved = request().approve(&pair.to);
    assert_eq!(failure(pair.phone.send(approved, &go())), Error::Offline);

    // The desktop comes back. The failed request does not.
    let host = Host::serve(desktop, "127.0.0.1:0".parse().unwrap());
    pair.phone.set_address(host.address).unwrap();
    assert!(host.is_quiet());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
    assert!(matches!(host.next(), Ok(Incoming::Status(_))));

    // It goes away while the phone waits.
    let waiting = pair.phone.send(request().approve(&pair.to), &go()).unwrap();
    drop(host.draft());
    assert_eq!(failure(waiting.wait(&go())), Error::Offline);
}

#[test]
fn only_the_two_paired_devices_can_talk() {
    let pair = paired();
    let impostor = Host::start(desktop(&Memory::new()));

    // Another desktop took over the address. It learns nothing.
    pair.phone.set_address(impostor.address).unwrap();
    assert_eq!(pair.phone.status(&go()), Ok(Status::WrongDevice));
    let approved = request().approve(&pair.to);
    assert_eq!(
        failure(pair.phone.send(approved, &go())),
        Error::WrongDevice
    );
    assert!(impostor.next().is_err() && impostor.next().is_err());
    pair.phone.set_address(pair.host.address).unwrap();

    // The same while pairing, whether or not the other desktop is inviting too.
    // The secret stays on the phone.
    let (real, fake) = (pair.host.address.to_string(), impostor.address.to_string());
    let newcomer_store = Memory::new();
    let newcomer = phone(&newcomer_store);
    for _ in 0..2 {
        let redirected = pair.host.invite().text().replace(&real, &fake);
        let redirected = Invitation::parse(&redirected).unwrap();
        assert_eq!(
            failure(newcomer.pair(redirected, &go())),
            Error::WrongDevice
        );
        assert!(impostor.next().is_err());
        let _open = impostor.invite();
    }
    pair.host.desktop.cancel_invitation();

    // An approval names one desktop. It is worthless with another.
    let (elsewhere, _) = common::pair(&newcomer, &impostor);
    let approved = request().approve(&elsewhere);
    assert_eq!(
        failure(pair.phone.send(approved, &go())),
        Error::WrongDevice
    );
    assert!(pair.host.is_quiet());

    // Knowing the desktop's address and public key is not enough.
    let read = |store: &Memory| -> Value {
        serde_json::from_slice(&store.secrets.get("pairing.phone").unwrap()).unwrap()
    };
    let mut record = read(&pair.phone_store);
    record["key"] = read(&newcomer_store)["key"].clone();
    let stranger = Memory::new();
    stranger
        .secrets
        .put("pairing.phone", record.to_string().as_bytes());
    let stranger = phone(&stranger);
    assert_eq!(stranger.status(&go()), Ok(Status::Refused));
    assert_eq!(failure(pair.host.next()), Error::NotPaired);
    let approved = request().approve(&stranger.desktop().unwrap());
    assert_eq!(failure(stranger.send(approved, &go())), Error::NotPaired);
    assert_eq!(failure(pair.host.next()), Error::NotPaired);
}

#[test]
fn revoking_cuts_a_phone_off_at_once_and_for_good() {
    let pair = paired();
    let desktop_side = &pair.host.desktop;
    let (waiting, mut draft) = pair.ask();
    desktop_side.revoke(&pair.from.id).unwrap();
    assert!(desktop_side.devices().is_empty());
    assert_eq!(draft.check(), Err(Error::NotPaired));
    let result = draft.approve(&go(), |_, _| panic!("must not run"));
    assert_eq!(result, Err(Error::NotPaired));
    assert!(waiting.wait(&go()).is_err());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
    let approved = request().approve(&pair.to);
    assert_eq!(failure(pair.phone.send(approved, &go())), Error::NotPaired);

    // Still refused after a restart.
    drop(pair.host.stop());
    let host = Host::start(desktop(&pair.desktop_store));
    pair.phone.set_address(host.address).unwrap();
    assert!(host.desktop.devices().is_empty());
    assert_eq!(pair.phone.status(&go()), Ok(Status::Refused));
    assert_eq!(failure(host.next()), Error::NotPaired);

    // The user can change their mind, with a new code and both approvals.
    let (_, again) = common::pair(&pair.phone, &host);
    assert_eq!(again.id, pair.from.id);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
}

#[test]
fn revoking_stops_a_draft_that_is_being_written() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let (started, begun) = mpsc::channel();
    thread::scope(|scope| {
        let work = scope.spawn(move || {
            draft.approve(&go(), |_, stop| {
                started.send(()).unwrap();
                until_stopped(stop)
            })
        });
        begun.recv_timeout(PATIENCE).unwrap();
        pair.host.desktop.revoke(&pair.from.id).unwrap();
        assert_eq!(work.join().unwrap(), Err(Error::NotPaired));
    });
    assert!(waiting.wait(&go()).is_err());
}

#[test]
fn the_phone_can_forget_its_desktop_at_any_time() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    thread::scope(|scope| {
        let waits = scope.spawn(|| failure(waiting.wait(&go())));
        pair.phone.forget().unwrap();
        assert_eq!(waits.join().unwrap(), Error::NotPaired);
    });
    drop(draft);
    assert_eq!(pair.phone.status(&go()), Ok(Status::NotPaired));
    let approved = request().approve(&pair.to);
    assert_eq!(failure(pair.phone.send(approved, &go())), Error::NotPaired);
    assert!(phone(&pair.phone_store).desktop().is_none());
}

#[test]
fn cancelling_on_the_phone_stops_the_work_on_the_desktop() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let (cancel, (started, begun)) = (go(), mpsc::channel());
    thread::scope(|scope| {
        let waits = scope.spawn(|| failure(waiting.wait(&cancel)));
        let works = scope.spawn(move || {
            draft.approve(&go(), |_, stop| {
                started.send(()).unwrap();
                until_stopped(stop)
            })
        });
        begun.recv_timeout(PATIENCE).unwrap();
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(waits.join().unwrap(), Error::Cancelled);
        assert_eq!(works.join().unwrap(), Err(Error::Offline));
    });
    // An open prompt notices too.
    let (waiting, mut draft) = pair.ask();
    drop(waiting);
    eventually("the prompt ends", || draft.check() == Err(Error::Offline));
}

/// An app may keep a prompt long after it is over, for example until its garbage
/// collector runs. The other user should not have to wait for that.
#[test]
fn a_prompt_that_is_over_lets_the_other_device_go() {
    let start = Instant::now();
    let pair = paired();
    let (waiting, mut draft) = pair.ask();
    pair.host.desktop.revoke(&pair.from.id).unwrap();
    assert_eq!(draft.check(), Err(Error::NotPaired));
    assert_eq!(failure(waiting.wait(&go())), Error::Offline);

    let phone = phone(&Memory::new());
    let pending = phone.pair(pair.host.invite(), &go()).unwrap();
    let mut given_up = pair.host.phone();
    let result = given_up.approve(pending.code(), &AtomicBool::new(true));
    assert_eq!(failure(result), Error::Cancelled);
    assert_eq!(failure(pending.approve(None, &go())), Error::Offline);

    let mut forgotten = phone.pair(pair.host.invite(), &go()).unwrap();
    let mut prompt = pair.host.phone();
    phone.forget().unwrap();
    assert_eq!(forgotten.check(), Err(Error::Cancelled));
    let result = prompt.approve(forgotten.code(), &go());
    assert_eq!(failure(result), Error::Offline);

    let pending = phone.pair(pair.host.invite(), &go()).unwrap();
    let mut turned_off = pair.host.phone();
    pair.host.desktop.erase().unwrap();
    assert_eq!(turned_off.check(), Err(Error::Cancelled));
    assert_eq!(failure(pending.approve(None, &go())), Error::Offline);

    // Each of these has at least two minutes otherwise.
    assert!(start.elapsed() < MINUTE);
    drop((draft, given_up, forgotten, turned_off));
}

#[test]
fn the_desktop_can_cancel_its_own_work() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let cancel = go();
    let result = draft.approve(&cancel, |_, stop| {
        cancel.store(true, Ordering::SeqCst);
        until_stopped(stop)
    });
    assert_eq!(result, Err(Error::Cancelled));
    assert_eq!(failure(waiting.wait(&go())), Error::Offline);
}

#[test]
fn a_crash_while_drafting_ends_only_that_request() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let crash = thread::spawn(move || draft.approve(&go(), |_, _| panic!("part of this test")));
    assert_eq!(failure(waiting.wait(&go())), Error::Offline);
    assert!(crash.join().is_err());
    let (waiting, draft) = pair.ask();
    answer(waiting, draft, "Yes");
}

#[test]
fn it_works_over_ipv6() {
    let address = "[::1]:0".parse().unwrap();
    if TcpListener::bind(address).is_err() {
        eprintln!("skipped: this computer has no IPv6 loopback");
        return;
    }
    let host = Host::serve(Arc::new(desktop(&Memory::new())), address);
    let phone = phone(&Memory::new());
    let (to, _) = pair(&phone, &host);
    let waiting = phone.send(request().approve(&to), &go()).unwrap();
    let proposal = answer(waiting, host.draft(), "Yes");
    assert_eq!(proposal.text(&target()), Ok("Yes"));
}

#[test]
fn a_newer_request_replaces_the_one_that_waits() {
    let pair = paired();
    let (older, mut older_draft) = pair.ask();
    let (newer, newer_draft) = pair.ask();
    assert_eq!(failure(older.wait(&go())), Error::Cancelled);
    assert_eq!(older_draft.check(), Err(Error::Cancelled));
    // Closing the old prompt does not touch the new one.
    drop(older_draft);
    let proposal = answer(newer, newer_draft, "Yes");
    assert_eq!(proposal.text(&target()), Ok("Yes"));
}

#[test]
fn a_newer_request_that_goes_nowhere_leaves_the_older_one_waiting() {
    let pair = paired();
    let (older, draft) = pair.ask();
    let gone = TcpListener::bind("127.0.0.1:0").unwrap();
    pair.phone.set_address(gone.local_addr().unwrap()).unwrap();
    drop(gone);
    let newer = request().approve(&pair.to);
    assert_eq!(failure(pair.phone.send(newer, &go())), Error::Offline);
    let proposal = answer(older, draft, "Yes");
    assert_eq!(proposal.text(&target()), Ok("Yes"));
}

#[test]
fn waiting_for_a_silent_device_can_be_cancelled() {
    let pair = paired();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = silent.local_addr().unwrap();
    pair.phone.set_address(address).unwrap();
    let real = pair.host.address.to_string();
    let invitation = pair
        .host
        .invite()
        .text()
        .replace(&real, &address.to_string());
    let soon = || {
        let cancel = Arc::new(go());
        let flag = Arc::clone(&cancel);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::SeqCst);
        });
        cancel
    };
    let start = Instant::now();
    assert_eq!(pair.phone.status(&soon()), Err(Error::Cancelled));
    let approved = request().approve(&pair.to);
    assert_eq!(
        failure(pair.phone.send(approved, &soon())),
        Error::Cancelled
    );
    let invitation = Invitation::parse(&invitation).unwrap();
    assert_eq!(
        failure(pair.phone.pair(invitation, &soon())),
        Error::Cancelled
    );
    // The desktop, with a client that says nothing.
    let _client = TcpStream::connect(address).unwrap();
    let mut accepted = silent.accept().unwrap().0;
    while accepted.peer_addr().unwrap() != _client.local_addr().unwrap() {
        accepted = silent.accept().unwrap().0;
    }
    assert_eq!(
        failure(pair.host.desktop.accept(accepted, &soon())),
        Error::Cancelled
    );
    // Far less than the ten seconds each of these may take.
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[test]
fn recorded_traffic_is_unreadable_and_useless() {
    let pair = paired();
    let tap = Wiretap::start(pair.host.address, None);
    pair.phone.set_address(tap.address).unwrap();
    let (waiting, draft) = pair.ask();
    let text = "We accept the corrected price";
    assert_eq!(answer(waiting, draft, text).text(&target()), Ok(text));

    let (sent, received) = tap.finish();
    let (sent, received) = (sent.concat(), received.concat());
    assert!(sent.len() > 500 && received.len() > 500);
    for private in ["USD 650", "venue", "quote", "work", "corrected", "Pixel"] {
        assert!(!contains(&sent, private) && !contains(&received, private));
    }
    // An observer can still tell that this is Spoke asking for a draft.
    assert!(contains(&sent, "spoke-draft/1"));

    // Send the phone's side again, byte for byte. It is turned away at once.
    let start = Instant::now();
    let mut replay = TcpStream::connect(pair.host.address).unwrap();
    replay.write_all(&sent).unwrap();
    assert_eq!(failure(pair.host.next()), Error::Protocol);
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(pair.host.is_quiet());
}

#[test]
fn nothing_private_is_printed() {
    let host = Host::start(desktop(&Memory::new()));
    let phone = phone(&Memory::new());
    let invitation = host.invite();
    let text = invitation.text();
    let mut printed = format!("{invitation:?} {:?} {:?}", invitation.qr(), request());
    printed += &format!("{phone:?} {:?} {:?}", host.desktop, excerpt(true, "venue"));
    printed += &format!("{:?}", SecretBytes::new(b"venue".to_vec()));
    printed += &format!(
        "{:?} {:?} {:?}",
        target(),
        request().scope(),
        request().brief()
    );
    let pending = phone.pair(invitation, &go()).unwrap();
    printed += &format!("{pending:?}");
    let code = pending.code().to_owned();
    drop((pending, host.phone()));

    let (to, from) = pair(&phone, &host);
    let approved = request().approve(&to);
    printed += &format!("{to:?} {from:?} {approved:?}");
    let waiting = phone.send(approved, &go()).unwrap();
    let arrived = host.next();
    printed += &format!("{waiting:?} {arrived:?}");
    let Ok(Incoming::Draft(draft)) = arrived else {
        panic!("expected a request");
    };
    printed += &format!("{:?}", answer(waiting, draft, "Yes"));
    phone.status(&go()).unwrap();
    printed += &format!("{:?}", host.next());

    let names = ["Studio", "Pixel", &to.id, &from.id];
    let mail = ["venue", "USD", "corrected", "work", "quote", "Yes"];
    let secrets = text.split(',').chain([code.as_str()]);
    for private in secrets.chain(names).chain(mail) {
        assert!(!printed.contains(private), "{private} in {printed}");
    }
}

/// The cancel flag of the C bridge fits as it is.
#[test]
fn the_bridge_cancel_flag_fits() {
    let flag: Arc<AtomicBool> = Arc::default();
    flag.store(true, Ordering::Release);
    let phone = phone(&Memory::new());
    assert_eq!(phone.status(&flag), Ok(Status::NotPaired));
}
