//! Peers that hold a genuine key but break the rules, and rules that the public
//! interface cannot reach.
use crate::{
    channel::Channel,
    common::*,
    net,
    time::Wait,
    tls::{self, DRAFT, Identity, PAIR},
    trust::{Keeper, Peer, Side, is_tidy, tidy},
    wire::{Answer, Ask, Decision, FRAME, Join, Order, PAIRING_FRAME, Reason, Reply, Welcome},
    *,
};
use rustls::{ClientConnection, ServerConnection, pki_types::ServerName};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const PHONE: &str = "pairing.phone";
const DESKTOP: &str = "pairing.desktop";

fn keeper(store: &Arc<Memory>, side: Side) -> Keeper {
    let clock = Arc::new(SystemClock);
    Keeper::open(store.clone(), store.clone(), side, "Rogue", clock).unwrap()
}

fn framed(body: impl AsRef<[u8]>) -> Vec<u8> {
    let body = body.as_ref();
    [&(body.len() as u32).to_be_bytes(), body].concat()
}

/// A TLS client with the paired phone's key.
fn client(pair: &Pair, store: &Arc<Memory>, protocol: &[u8]) -> ClientConnection {
    let keeper = keeper(store, Side::Phone);
    let identity = keeper.identity().unwrap();
    let config = tls::client(&identity, keeper.peers()[0].key, protocol).unwrap();
    ClientConnection::new(config, ServerName::from(pair.host.address.ip())).unwrap()
}

/// The paired phone's key in the hands of other code.
fn rogue_phone(pair: &Pair, protocol: &[u8]) -> Channel {
    rogue_from(pair, &pair.phone_store, protocol)
}

fn rogue_from(pair: &Pair, store: &Arc<Memory>, protocol: &[u8]) -> Channel {
    let socket = TcpStream::connect(pair.host.address).unwrap();
    net::prepare(&socket).unwrap();
    let mut channel = Channel::new(socket, client(pair, store, protocol));
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    channel.handshake(protocol, &wait).unwrap();
    channel
}

/// The paired desktop's key in the hands of other code. Takes one request and
/// answers with whatever `act` makes of it.
fn rogue_desktop(pair: &Pair, act: impl FnOnce(&Order) -> Vec<u8> + Send + 'static) {
    rogue_service(pair, move |channel, order, _| {
        let cancel = go();
        let wait = Wait::new(&cancel).within(PATIENCE);
        // The phone may hang up early, so sending can fail.
        let _ = channel.put(&act(order), &wait);
        channel.close(&cancel);
    });
}

/// The same, with the socket below the encryption within reach.
fn rogue_service(
    pair: &Pair,
    act: impl FnOnce(&mut Channel, &Order, &mut TcpStream) + Send + 'static,
) {
    let keeper = keeper(&pair.desktop_store, Side::Desktop);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    pair.phone
        .set_address(listener.local_addr().unwrap())
        .unwrap();
    thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        net::prepare(&socket).unwrap();
        let mut below = socket.try_clone().unwrap();
        let keys = keeper.peers().iter().map(|peer| peer.key).collect();
        let config = tls::server(&keeper.identity().unwrap(), Some(keys), DRAFT).unwrap();
        let mut channel = Channel::new(socket, ServerConnection::new(config).unwrap());
        let cancel = go();
        let wait = Wait::new(&cancel).within(PATIENCE);
        channel.handshake(DRAFT, &wait).unwrap();
        let Ok(Ask::Draft(order)) = channel.recv(FRAME, &wait) else {
            panic!("expected a request");
        };
        channel.send(&Reply::Ok(()), &wait).unwrap();
        act(&mut channel, &order, &mut below);
    });
}

/// What the phone makes of a raw answer to a proper request.
fn answered(act: impl FnOnce(&Order) -> Vec<u8> + Send + 'static) -> Result<String> {
    let pair = paired();
    rogue_desktop(&pair, act);
    let approved = request().approve(&pair.to);
    let waiting = pair.phone.send(approved, &go())?;
    let proposal = waiting.wait(&go())?;
    proposal.text(&target()).map(str::to_owned)
}

/// A correct answer as JSON, changed by `change`.
fn altered(change: impl FnOnce(&mut Value) + Send + 'static) -> Result<String> {
    answered(|order| {
        let mut answer = serde_json::to_value(Reply::Ok(yes(order))).unwrap();
        change(&mut answer["ok"]);
        framed(answer.to_string())
    })
}

fn yes(order: &Order) -> Answer {
    Answer {
        id: order.id,
        text: "Yes".into(),
    }
}

/// A correct request with a new id.
fn order() -> Order {
    Order {
        id: tls::random().unwrap(),
        expires_in: 120,
        brief: request().brief().clone(),
    }
}

#[test]
fn the_phone_takes_only_a_well_formed_draft() {
    // The same path with a correct answer works, so the failures below are real.
    assert_eq!(altered(|_| ()), Ok("Yes".into()));
    let raw = |bytes: Vec<u8>| answered(move |_| bytes);
    for body in [
        "",
        "{}",
        "null",
        "not json",
        r#"{"ok":null}"#,
        r#"{"ok":{}}"#,
        r#"{"refused":"because"}"#,
        r#"{"send":{"to":"someone@example.test"}}"#,
        r#"{"ok":null} {"ok":null}"#,
        &"[".repeat(40_000),
    ] {
        assert_eq!(raw(framed(body)), Err(Error::Protocol), "{body:.40}");
    }
    assert_eq!(raw(framed(b"{\"refused\":\"\xff\"}")), Err(Error::Protocol));
    // Cut off, then closed.
    assert_eq!(raw(framed("{}")[..5].to_vec()), Err(Error::Offline));
    assert_eq!(raw(vec![0, 0]), Err(Error::Offline));
    assert_eq!(raw(vec![]), Err(Error::Offline));
}

#[test]
fn the_phone_takes_only_the_answer_to_its_request() {
    let changes: [fn(&mut Value); 9] = [
        |a| a["id"] = "AAAAAAAAAAAAAAAAAAAAAA".into(),
        |a| a["id"] = "AAAA".into(),
        |a| a["send"] = true.into(),
        |a| a["to"] = "someone@example.test".into(),
        // A desktop has no say in where a draft goes or how long it lasts.
        |a| a["threadId"] = "other".into(),
        |a| a["expiresAt"] = (now() + 600).into(),
        |a| a["text"] = 7.into(),
        |a| a["text"] = " \n ".into(),
        |a| a["text"] = "a\u{1b}[2J".into(),
    ];
    for change in changes {
        assert_eq!(altered(change), Err(Error::Protocol));
    }
}

#[test]
fn nothing_about_the_thread_leaves_the_phone() {
    let (sender, seen) = mpsc::channel();
    let answer = answered(move |order| {
        let sent = serde_json::to_string(order).unwrap();
        sender.send(sent).unwrap();
        framed(json!(Reply::Ok(yes(order))).to_string())
    });
    assert_eq!(answer, Ok("Yes".into()));
    let sent = seen.recv().unwrap();
    let Target {
        account_id,
        thread_id,
        revision,
    } = target();
    let quoted = |id: &str| format!("\"{id}\"");
    for private in [account_id, thread_id, revision].map(|id| quoted(&id)) {
        assert!(!sent.contains(&private), "{private} in {sent}");
    }
    assert!(sent.contains("USD 650"), "the approved text does cross");
}

#[test]
fn oversized_messages_stop_before_they_are_stored() {
    let too_long = |a: &mut Value| a["text"] = "x".repeat(MAX_TEXT + 1).into();
    assert_eq!(altered(too_long), Err(Error::TooLarge));
    for length in [FRAME as u32 + 1, u32::MAX] {
        // The claimed length alone ends it. No body is needed.
        let prefix = length.to_be_bytes().to_vec();
        assert_eq!(answered(move |_| prefix), Err(Error::TooLarge));
    }

    // The desktop, from a paired phone and from a stranger while pairing.
    let pair = paired();
    let _open = pair.host.invite();
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    for (protocol, limit) in [(DRAFT, FRAME), (PAIR, PAIRING_FRAME)] {
        let mut rogue = rogue_phone(&pair, protocol);
        let prefix = (limit as u32 + 1).to_be_bytes();
        rogue.put(&prefix, &wait).unwrap();
        assert_eq!(failure(pair.host.next()), Error::TooLarge);
    }
}

#[test]
fn a_desktop_that_never_stops_sending_is_cut_off() {
    let pair = paired();
    rogue_desktop(&pair, |_| {
        // A valid prefix followed by far more than it announced.
        let mut flood = vec![b' '; 2 * 1024 * 1024];
        flood[..4].copy_from_slice(&(FRAME as u32).to_be_bytes());
        flood
    });
    let waiting = pair.phone.send(request().approve(&pair.to), &go()).unwrap();
    assert_eq!(failure(waiting.wait(&go())), Error::Protocol);
}

#[test]
fn the_desktop_acts_only_on_a_well_formed_request() {
    let pair = paired();
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    let order = |change: &dyn Fn(&mut Value)| {
        let mut ask = serde_json::to_value(Ask::Draft(order())).unwrap();
        change(&mut ask["draft"]);
        ask.to_string()
    };
    // A correct request arrives as a prompt.
    let mut genuine = rogue_phone(&pair, DRAFT);
    genuine.put(&framed(order(&|_| ())), &wait).unwrap();
    genuine.reply::<()>(PAIRING_FRAME, &wait).unwrap();
    drop((genuine, pair.host.draft()));

    let long = "x".repeat(MAX_TEXT + 1);
    let many = vec![json!({"mine": true, "text": "x"}); MAX_EXCERPTS + 1];
    let malformed = [
        "{}".to_owned(),
        "not json".to_owned(),
        // None of these exist.
        r#""mailbox""#.to_owned(),
        r#"{"shell":"id"}"#.to_owned(),
        r#"{"search":{"query":"invoice"}}"#.to_owned(),
        r#"{"send":{"to":"a@example.test"}}"#.to_owned(),
        r#"{"approve":null}"#.to_owned(),
        // Unknown details, such as an attachment, a credential or a tool.
        order(&|o| o["token"] = "secret".into()),
        order(&|o| o["brief"]["attachments"] = json!([])),
        order(&|o| o["brief"]["tools"] = json!(["shell"])),
        order(&|o| o["brief"]["threadId"] = "quote".into()),
        order(&|o| o["expiresIn"] = (-1).into()),
        order(&|o| o["expiresIn"] = 1.5.into()),
    ];
    let limits = [
        (
            Error::Invalid,
            order(&|o| o["brief"]["excerpts"] = json!([])),
        ),
        (
            Error::Invalid,
            order(&|o| o["brief"]["excerpts"][0]["text"] = " ".into()),
        ),
        (
            Error::Invalid,
            order(&|o| o["brief"]["instruction"] = "a\0b".into()),
        ),
        (
            Error::TooLarge,
            order(&|o| o["brief"]["excerpts"][0]["text"] = long.clone().into()),
        ),
        (
            Error::TooLarge,
            order(&|o| o["brief"]["excerpts"] = many.clone().into()),
        ),
        (
            Error::TooLarge,
            order(&|o| o["brief"]["instruction"] = long[..MAX_INSTRUCTION + 1].into()),
        ),
        // Approvals that ran out or last too long.
        (Error::Expired, order(&|o| o["expiresIn"] = 0.into())),
        (Error::Expired, order(&|o| o["expiresIn"] = 901.into())),
        (Error::Expired, order(&|o| o["expiresIn"] = u64::MAX.into())),
    ];
    let malformed = malformed.map(|body| (Error::Protocol, body));
    for (expected, body) in malformed.into_iter().chain(limits) {
        let wait = Wait::new(&cancel).within(PATIENCE);
        let mut rogue = rogue_phone(&pair, DRAFT);
        rogue.put(&framed(&body), &wait).unwrap();
        let answer = failure(rogue.reply::<()>(PAIRING_FRAME, &wait));
        drop(rogue);
        let told = if expected == Error::Expired {
            expected
        } else {
            Error::Protocol
        };
        assert_eq!(answer, told, "{body:.80}");
        assert_eq!(failure(pair.host.next()), expected, "{body:.80}");
    }
}

#[test]
fn a_request_id_counts_once() {
    let pair = paired();
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    let id = tls::random().unwrap();
    let send = || {
        let mut channel = rogue_phone(&pair, DRAFT);
        let order = Order { id, ..order() };
        channel.send(&Ask::Draft(order), &wait).unwrap();
        channel.reply::<()>(PAIRING_FRAME, &wait)
    };
    assert_eq!(send(), Ok(()));
    drop(pair.host.draft());
    assert_eq!(send(), Err(Error::Replayed));
    assert_eq!(failure(pair.host.next()), Error::Replayed);
}

#[test]
fn one_phone_cannot_use_up_what_the_others_need() {
    let pair = paired();
    let tablet_store = Memory::new();
    let tablet = phone(&tablet_store);
    let (to, _) = common::pair(&tablet, &pair.host);
    let cancel = go();
    let wait = Wait::new(&cancel).within(3 * PATIENCE);
    let send = || {
        let mut channel = rogue_phone(&pair, DRAFT);
        channel.send(&Ask::Draft(order()), &wait).unwrap();
        let answer = channel.reply::<()>(PAIRING_FRAME, &wait);
        drop(channel);
        (answer, pair.host.next().map(drop))
    };
    // As many requests as a phone may have open approvals for.
    for _ in 0..64 {
        assert_eq!(send(), (Ok(()), Ok(())));
    }
    assert_eq!(send(), (Err(Error::Busy), Err(Error::Busy)));
    let waiting = tablet.send(request().approve(&to), &go()).unwrap();
    answer(waiting, pair.host.draft(), "Yes");
}

#[test]
fn pairing_and_drafts_do_not_mix() {
    let pair = paired();
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    let join = |secret| Join {
        secret,
        name: "Pixel".into(),
    };

    // A paired phone cannot ask for a draft on a pairing connection.
    let _open = pair.host.invite();
    let mut channel = rogue_phone(&pair, PAIR);
    channel.send(&Ask::Draft(order()), &wait).unwrap();
    assert_eq!(failure(pair.host.next()), Error::Protocol);

    // A guessed secret does not use up the invitation.
    let invitation = pair.host.invite();
    let mut channel = rogue_phone(&pair, PAIR);
    channel.send(&join([7; 16]), &wait).unwrap();
    let answer = failure(channel.reply::<Welcome>(PAIRING_FRAME, &wait));
    drop(channel);
    assert_eq!(
        (answer, failure(pair.host.next())),
        (Error::Invitation, Error::Invitation)
    );
    let secret = *invitation.secret;
    let mut channel = rogue_phone(&pair, PAIR);
    channel.send(&join(secret), &wait).unwrap();
    channel.reply::<Welcome>(PAIRING_FRAME, &wait).unwrap();
    let mut prompt = pair.host.phone();
    assert_eq!(
        prompt.replaces().map(|old| old.id),
        Some(pair.from.id.clone())
    );

    // Claiming to have saved the pairing before anyone approved it ends it.
    channel.send(&Decision::Saved, &wait).unwrap();
    eventually("the prompt ends", || prompt.check() == Err(Error::Protocol));

    // Without an open invitation nobody gets as far as naming a secret, not
    // even a paired phone. The refusal comes from the real desktop.
    let mut channel = rogue_phone(&pair, PAIR);
    let _ = channel.send(&join(secret), &wait);
    let answer = failure(channel.reply::<Welcome>(PAIRING_FRAME, &wait));
    assert_eq!(answer, Error::NotPaired);
    assert_eq!(failure(pair.host.next()), Error::NotPaired);
}

#[test]
fn rejection_received_before_a_status_write_is_still_a_refusal() {
    let pair = paired();
    pair.host.desktop.revoke(&pair.from.id).unwrap();
    let mut channel = rogue_phone(&pair, DRAFT);
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);

    // The final handshake write can also read the desktop's alert. Drive the
    // read first so the status write always encounters that same condition.
    let answer = channel.reply::<()>(PAIRING_FRAME, &wait);
    assert_eq!(answer, Err(Error::NotPaired));
    assert_eq!(channel.send(&Ask::Status, &wait), Err(Error::NotPaired));
    drop(channel);
    assert_eq!(failure(pair.host.next()), Error::NotPaired);
}

/// Anyone at the desktop's address can say that a protocol is unknown or that
/// access is denied. That must not read as word from the desktop.
#[test]
fn an_unproven_refusal_is_not_taken_for_the_desktops() {
    let pair = paired();
    let (waiting, draft) = pair.ask();
    let proposal = answer(waiting, draft, "Yes");
    const ACCESS_DENIED: u8 = 49;
    const NO_APPLICATION_PROTOCOL: u8 = 120;
    for (alert, expected) in [
        (NO_APPLICATION_PROTOCOL, Error::Unsupported),
        (ACCESS_DENIED, Error::WrongDevice),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let impostor = thread::spawn(move || {
            for _ in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut hello = [0; 5];
                socket.read_exact(&mut hello).unwrap();
                socket.write_all(&[21, 3, 3, 0, 2, 2, alert]).unwrap();
                let _ = socket.read_to_end(&mut Vec::new());
            }
        });
        let real = pair.host.address.to_string();
        let text = pair.host.invite().text();
        let text = text.replace(&real, &address.to_string());
        let invitation = Invitation::parse(&text).unwrap();
        assert_eq!(failure(pair.phone.pair(invitation, &go())), expected);
        pair.phone.set_address(address).unwrap();
        let status = match pair.phone.status(&go()) {
            Ok(Status::WrongDevice) => Error::WrongDevice,
            other => failure(other),
        };
        assert_eq!(status, expected);
        let approved = request().approve(&pair.to);
        assert_eq!(failure(pair.phone.send(approved, &go())), expected);
        impostor.join().unwrap();
        // So the phone still counts on its desktop.
        assert_eq!(proposal.text(&target()), Ok("Yes"));
    }
}

#[test]
fn a_name_that_could_mislead_is_refused() {
    let pair = paired();
    let cancel = go();
    let wait = Wait::new(&cancel).within(PATIENCE);
    for name in ["", " Mac", "a\nb", "Mac\u{202e}cam", &"x".repeat(65)] {
        let secret = *pair.host.invite().secret;
        let mut channel = rogue_phone(&pair, PAIR);
        let join = Join {
            secret,
            name: name.into(),
        };
        channel.send(&join, &wait).unwrap();
        let told = failure(channel.reply::<Welcome>(PAIRING_FRAME, &wait));
        drop(channel);
        let expected = (Error::Protocol, Error::Protocol);
        assert_eq!((told, failure(pair.host.next())), expected);
    }
    // This device's own name is cleaned up instead.
    assert_eq!(
        tidy(" Sam\u{2019}s\n Mac\u{202e} ", "Desktop"),
        "Sam\u{2019}s Mac"
    );
    assert_eq!(tidy("\u{200b}\t", "Phone"), "Phone");
    assert_eq!(tidy("👩\u{200d}💻 Mac", "Desktop"), "👩\u{200d}💻 Mac");
    let long = tidy(&"é".repeat(40), "Phone");
    assert!(long == "é".repeat(32) && is_tidy(&long));
}

#[test]
fn a_silent_or_slow_peer_runs_into_the_time_limit() {
    let limit = Duration::from_millis(400);
    let host = Host::start(desktop(&Memory::new()).with_setup(limit));
    // Says nothing.
    let start = Instant::now();
    let _silent = TcpStream::connect(host.address).unwrap();
    assert_eq!(failure(host.next()), Error::Offline);
    // Keeps the connection busy one byte at a time.
    let mut slow = TcpStream::connect(host.address).unwrap();
    let hello = [&[22, 3, 1, 2, 0, 1, 0, 1, 252, 3, 3][..], &[7; 300]].concat();
    for byte in hello {
        if start.elapsed() > 3 * limit || slow.write_all(&[byte]).is_err() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(failure(host.next()), Error::Offline);

    // A phone whose desktop accepts the connection and then hangs.
    let pair = paired();
    drop(pair.phone);
    let phone = phone(&pair.phone_store).with_setup(limit);
    let hung = TcpListener::bind("127.0.0.1:0").unwrap();
    phone.set_address(hung.local_addr().unwrap()).unwrap();
    assert_eq!(phone.status(&go()), Ok(Status::Offline));
    let approved = request().approve(&phone.desktop().unwrap());
    assert_eq!(failure(phone.send(approved, &go())), Error::Offline);
}

#[test]
fn strangers_cannot_tie_up_the_desktop() {
    let pair = paired();
    let fill = |host: &Host| {
        let mut idle = Vec::new();
        eventually("its places are taken", || {
            idle.push(TcpStream::connect(host.address).unwrap());
            idle.len() > 4 && failure(host.next()) == Error::Busy
        });
        idle
    };
    // One address gets four of the eight places.
    let idle = fill(&pair.host);
    assert_eq!(pair.phone.status(&go()), Ok(Status::Offline));
    if TcpListener::bind("[::1]:0").is_ok() {
        // From another address there is room, until those are taken as well.
        let desktop = Arc::clone(&pair.host.desktop);
        let host = Host::serve(desktop, "[::1]:0".parse().unwrap());
        pair.phone.set_address(host.address).unwrap();
        assert_eq!(pair.phone.status(&go()), Ok(Status::Online));
        assert!(matches!(host.next(), Ok(Incoming::Status(_))));
        let more = fill(&host);
        assert_eq!(pair.phone.status(&go()), Ok(Status::Offline));
        pair.phone.set_address(pair.host.address).unwrap();
        drop(more);
    }
    drop(idle);
    eventually("there is room again", || {
        pair.phone.status(&go()) == Ok(Status::Online)
    });
}

#[test]
fn the_two_clocks_need_not_agree() {
    for skew in [-86_400, 86_400] {
        let (store, clock) = (Memory::new(), Shifted::new(0));
        let phone = Phone::open_with_clock(store.clone(), store, "Pixel", clock.clone()).unwrap();
        let host = Host::start(desktop(&Memory::new()));
        let (to, _) = pair(&phone, &host);
        clock.advance(skew);
        let scope = Scope {
            target: target(),
            expires_at: clock.now() + 60,
        };
        let request = DraftRequest::new(scope, "", vec![excerpt(false, "Hi")]).unwrap();
        let waiting = phone.send(request.approve(&to), &go()).unwrap();
        let mut draft = host.draft();
        assert_eq!(draft.check(), Ok(()));
        let proposal = answer(waiting, draft, "Yes");
        assert_eq!(proposal.text(&target()), Ok("Yes"));
    }
}

#[test]
fn the_largest_valid_messages_fit() {
    // A quote is the worst case: JSON doubles it.
    let most = |length: usize| "\"".repeat(length);
    let excerpt = most(MAX_TEXT / MAX_EXCERPTS);
    let excerpts = vec![
        Excerpt {
            mine: false,
            text: excerpt
        };
        MAX_EXCERPTS
    ];
    let scope = Scope {
        target: target(),
        expires_at: now() + 900,
    };
    let request = DraftRequest::new(scope, &most(MAX_INSTRUCTION), excerpts).unwrap();
    let pair = paired();
    let waiting = pair.phone.send(request.approve(&pair.to), &go()).unwrap();
    let made = most(MAX_TEXT);
    let proposal = answer(waiting, pair.host.draft(), &made);
    assert_eq!(proposal.text(&target()), Ok(made.as_str()));
}

/// One request and its answer through a wiretap.
struct Trip {
    /// What the phone got.
    answer: Result<String>,
    /// What reached the desktop's user.
    arrived: Option<Brief>,
    from_phone: Records,
    from_desktop: Records,
}

fn tapped(pair: &Pair, change: Option<Change>) -> Trip {
    let tap = Wiretap::start(pair.host.address, change);
    let store = Memory::new();
    let record = pair.phone_store.secrets.get(PHONE).unwrap();
    store.secrets.put(PHONE, &record);
    let phone = phone(&store);
    phone.set_address(tap.address).unwrap();
    let approved = request().approve(&phone.desktop().unwrap());
    let asked = thread::spawn(move || {
        let proposal = phone.send(approved, &go())?.wait(&go())?;
        proposal.text(&target()).map(str::to_owned)
    });
    let arrived = match pair.host.next() {
        Ok(Incoming::Draft(draft)) => {
            let brief = draft.brief().clone();
            let _ = draft.approve(&go(), |_, _| Some("Yes".into()));
            Some(brief)
        }
        Ok(other) => panic!("expected a request, got {other:?}"),
        Err(_) => None,
    };
    let answer = asked.join().unwrap();
    let (from_phone, from_desktop) = tap.finish();
    Trip {
        answer,
        arrived,
        from_phone,
        from_desktop,
    }
}

/// A record that only says goodbye: the alert, its type and the proof.
fn is_goodbye(record: &[u8]) -> bool {
    record.len() == 5 + 2 + 1 + 16
}

/// Both directions, every record, at its header and in its content. Positions
/// come from the records themselves, so each round hits what it means to hit.
fn every_changed_byte_is_noticed(to_desktop: bool) {
    let pair = paired();
    let trip = tapped(&pair, None);
    assert_eq!(trip.answer, Ok("Yes".into()));
    assert_eq!(trip.arrived.as_ref(), Some(request().brief()));
    let records = if to_desktop {
        trip.from_phone
    } else {
        trip.from_desktop
    };
    assert!(records.iter().filter(|r| !is_goodbye(r)).count() >= 4);
    for (record, bytes) in records.iter().enumerate() {
        for part in [
            Part::Kind,
            Part::Major,
            Part::Length,
            Part::First,
            Part::Middle,
            Part::Last,
        ] {
            let change = Change {
                to_desktop,
                record,
                part,
            };
            let Trip {
                answer, arrived, ..
            } = tapped(&pair, Some(change));
            if is_goodbye(bytes) {
                // By then the answer is complete and proven.
                assert_eq!(answer, Ok("Yes".into()), "{change:?}");
                continue;
            }
            assert!(answer.is_err(), "{change:?} went unnoticed");
            // The desktop's user never sees a request that is not genuine.
            if let Some(brief) = arrived {
                assert!(!to_desktop, "{change:?} arrived");
                assert_eq!(&brief, request().brief());
            }
        }
        // TLS 1.3 gives this one no meaning, and it changes nothing here.
        let part = Part::Minor;
        let change = Change {
            to_desktop,
            record,
            part,
        };
        let trip = tapped(&pair, Some(change));
        assert_eq!(trip.answer, Ok("Yes".into()), "{change:?}");
    }
}

#[test]
fn every_changed_byte_to_the_desktop_is_noticed() {
    every_changed_byte_is_noticed(true);
}

#[test]
fn every_changed_byte_to_the_phone_is_noticed() {
    every_changed_byte_is_noticed(false);
}

/// Records arrive in whatever pieces the network makes. What counts must not
/// depend on that.
#[test]
fn what_came_before_a_damaged_record_counts() {
    // A record that looks right and cannot be decrypted.
    let damaged = [&[23, 3, 3, 0, 32][..], &[0; 32]].concat();
    for complete in [true, false] {
        let pair = paired();
        let (sender, sent) = mpsc::channel();
        let damaged = damaged.clone();
        rogue_service(&pair, move |channel, order, below| {
            let cancel = go();
            let wait = Wait::new(&cancel).within(PATIENCE);
            let answer = framed(json!(Reply::Ok(yes(order))).to_string());
            let length = answer.len() - usize::from(!complete);
            channel.put(&answer[..length], &wait).unwrap();
            below.write_all(&damaged).unwrap();
            sender.send(()).unwrap();
            // Stay until the phone has looked at it.
            while channel.poll::<Value>(FRAME).is_ok() {
                thread::sleep(Duration::from_millis(1));
            }
        });
        let approved = request().approve(&pair.to);
        let waiting = pair.phone.send(approved, &go()).unwrap();
        // Both records are there before the phone reads either.
        sent.recv_timeout(PATIENCE).unwrap();
        let answer = waiting.wait(&go());
        if complete {
            assert_eq!(answer.unwrap().text(&target()), Ok("Yes"));
        } else {
            assert_eq!(failure(answer), Error::Protocol);
        }
    }
}

#[test]
fn sessions_are_never_resumed() {
    let config = tls::server(&Identity::generate().unwrap(), None, PAIR).unwrap();
    assert_eq!(
        (config.send_tls13_tickets, config.max_early_data_size),
        (0, 0)
    );
    assert!(!config.session_storage.can_cache() && !config.ticketer.enabled());
}

#[test]
fn only_local_addresses_are_used() {
    let local = |ip: &str| net::is_local(ip.parse().unwrap());
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.0.9",
        "169.254.7.7",
        "::1",
        "fd00::1",
        "::ffff:192.168.0.9",
    ] {
        assert!(local(ip), "{ip}");
    }
    for ip in [
        "8.8.8.8",
        "172.32.0.1",
        "100.64.0.1",
        "0.0.0.0",
        "255.255.255.255",
        "224.0.0.251",
        "::",
        "2606:4700::1111",
        "fe80::1",
        "ff02::fb",
        "::ffff:8.8.8.8",
    ] {
        assert!(!local(ip), "{ip}");
    }
}

/// `0.0.0.0` is not on the list and leads back to this computer, so a phone
/// that dialled it would show up here.
#[test]
fn a_stored_address_is_checked_before_it_is_dialled() {
    let pair = paired();
    let record = String::from_utf8(pair.phone_store.secrets.get(PHONE).unwrap()).unwrap();
    let elsewhere = record.replace("127.0.0.1", "0.0.0.0");
    assert_ne!(elsewhere, record);
    pair.phone_store.secrets.put(PHONE, elsewhere.as_bytes());
    let phone = phone(&pair.phone_store);
    assert_eq!(phone.status(&go()), Err(Error::Address));
    let approved = request().approve(&phone.desktop().unwrap());
    assert_eq!(failure(phone.send(approved, &go())), Error::Address);
    assert!(pair.host.is_quiet());
    // The way out, as documented.
    phone.set_address(pair.host.address).unwrap();
    assert_eq!(phone.status(&go()), Ok(Status::Online));
}

#[test]
fn a_full_record_fits_every_secret_store() {
    let store = Memory::new();
    let full = keeper(&store, Side::Desktop);
    let me = full.identity().unwrap().public;
    let longest = "[fd12:3456:789a:bcde:f012:3456:789a:bcde]:65535";
    let peer = |number: u8| {
        let address = longest.parse().unwrap();
        let name = "\"".repeat(64);
        Peer::new([number; 44], &name, i64::from(u32::MAX), Some(address))
    };
    for number in 0..MAX_DEVICES as u8 {
        full.admit(peer(number), &me, None).unwrap().save().unwrap();
    }
    assert!(store.secrets.get(DESKTOP).unwrap().len() <= MAX_RECORD);
    assert_eq!(desktop(&store).devices().len(), MAX_DEVICES);
    let ninth = full.admit(peer(MAX_DEVICES as u8), &me, None);
    assert_eq!(failure(ninth), Error::Busy);
    // The ninth phone is turned away and told why.
    let host = Host::start(desktop(&store));
    let late = phone(&Memory::new());
    assert_eq!(failure(late.pair(host.invite(), &go())), Error::Busy);
}

/// What an earlier version stored or showed has to stay readable. The private
/// key is the public example from RFC 8032, section 7.1.
#[test]
fn stored_and_shown_formats_do_not_change() {
    const KEY: &str = "MC4CAQAwBQYDK2VwBCIEIJ1hsZ3v_VpguoRK9JLsLMREScVpezJpGXA7rAMcrn9g";
    const PEER: &str = "MCowBQYDK2VwAyEAPUAXw-hDiVqStwqnTRt-vJyYLM8uxJaMwM1V8Sr0Zgw";
    const ID: &str = "3rLe053Cb84OYIW2_DS_a1lBkTu_4uphQRPP-eAEwXA";
    let store = Memory::new();
    let record = |peers: &str| format!(r#"{{"version":1,"key":"{KEY}","peers":[{peers}]}}"#);
    let peer = format!(r#"{{"key":"{PEER}","name":"Pixel","pairedAt":1700000000}}"#);
    store.secrets.put(DESKTOP, record(&peer).as_bytes());
    let desktop = desktop(&store);
    let device = &desktop.devices()[0];
    let shown = (device.id.as_str(), device.name.as_str(), device.paired_at);
    assert_eq!(shown, (ID, "Pixel", 1_700_000_000));

    let invitation = desktop.invite("192.168.1.20:4000".parse().unwrap(), MAX_INVITATION);
    let text = invitation.unwrap().text();
    let own = "MCowBQYDK2VwAyEA11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";
    assert!(text.starts_with(&format!("spoke-pair-1,192.168.1.20:4000,{own},")));
    let scanned = format!("spoke-pair-1,[::1]:9,{own},AAECAwQFBgcICQoLDA0ODw,1700000000");
    assert_eq!(*Invitation::parse(&scanned).unwrap().text(), scanned);

    store.secrets.fail(StoreError::Failed);
    desktop.revoke(ID).unwrap();
    let note = store.notes.get("pairing.desktop.removals").unwrap();
    let expected =
        format!(r#"{{"version":1,"all":false,"removed":[{{"id":"{ID}","pairedAt":1700000000}}]}}"#);
    assert_eq!(String::from_utf8(note).unwrap(), expected);
    store.secrets.fail(None);
    assert!(common::desktop(&store).devices().is_empty());
    assert_eq!(store.secrets.get(DESKTOP).unwrap(), record("").as_bytes());

    let address = r#""address":"192.168.1.20:4000""#;
    let peer = format!(r#"{{"key":"{PEER}","name":"Mac","pairedAt":1700000000,{address}}}"#);
    store.secrets.put(PHONE, record(&peer).as_bytes());
    let phone = phone(&store);
    phone.set_address("127.0.0.1:9".parse().unwrap()).unwrap();
    let moved = record(&peer).replace("192.168.1.20:4000", "127.0.0.1:9");
    assert_eq!(store.secrets.get(PHONE).unwrap(), moved.as_bytes());
}

/// Every name that can appear on the wire. A new one has to be added here, with
/// a reason why it is not a credential, a command or a way to send mail.
#[test]
fn the_vocabulary_is_closed() {
    fn names(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (name, value) in map {
                    found.insert(name.clone());
                    names(value, found);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| names(item, found)),
            _ => {}
        }
    }
    let answer = yes(&order());
    let mut found = BTreeSet::new();
    for message in [
        json!(Join {
            secret: [0; 16],
            name: "Pixel".into()
        }),
        json!(Reply::Ok(Welcome { name: "Mac".into() })),
        json!(Ask::Draft(order())),
        json!(Reply::Ok(answer)),
        json!(Reply::<()>::Refused(Reason::Declined)),
    ] {
        names(&message, &mut found);
    }
    let expected = [
        "brief",
        "draft",
        "excerpts",
        "expiresIn",
        "id",
        "instruction",
        "mine",
        "name",
        "ok",
        "refused",
        "secret",
        "text",
    ];
    assert_eq!(found, expected.map(String::from).into());
    let words = [
        json!(Ask::Status),
        json!(Decision::Approve),
        json!(Decision::Decline),
        json!(Decision::Saved),
    ];
    assert_eq!(
        json!(words),
        json!(["status", "approve", "decline", "saved"])
    );
}

#[test]
fn damaged_input_never_panics() {
    let text = desktop(&Memory::new())
        .invite(
            "192.168.1.20:4000".parse().unwrap(),
            Duration::from_secs(60),
        )
        .unwrap()
        .text();
    let mut seed = 1_u64;
    let mut next = |limit: usize| {
        // SplitMix64, so a failure can be repeated.
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % limit as u64) as usize
    };
    for _ in 0..20_000 {
        let mut bytes = text.as_bytes().to_vec();
        for _ in 0..=next(3) {
            let at = next(bytes.len());
            match next(3) {
                0 => bytes[at] = next(128) as u8,
                1 => drop(bytes.remove(at)),
                _ => bytes.insert(at, b",:[]%0-\n"[next(8)]),
            }
        }
        if let Ok(invitation) = Invitation::parse(&String::from_utf8(bytes).unwrap()) {
            assert!(net::is_local(invitation.address().ip()));
        }
    }
    assert_eq!(
        failure(Invitation::parse(&"x".repeat(300))),
        Error::TooLarge
    );
    assert_eq!(
        failure(Invitation::parse("https://example.test")),
        Error::Invalid
    );
}

/// A client may send more right behind its first message. That has to be looked
/// at right away, not when the next bytes happen to arrive.
#[test]
fn bytes_that_come_with_the_first_message_are_not_left_waiting() {
    let pair = paired();
    let mut client = client(&pair, &pair.phone_store, DRAFT);
    let mut burst = Vec::new();
    client.write_tls(&mut burst).unwrap();
    // A record that cannot be decrypted.
    burst.extend([23, 3, 3, 0, 32]);
    burst.extend([0; 32]);
    let start = Instant::now();
    let mut socket = TcpStream::connect(pair.host.address).unwrap();
    socket.write_all(&burst).unwrap();
    assert_eq!(failure(pair.host.next()), Error::Protocol);
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// A connection that never speaks TLS gets no answer that depends on this app.
#[test]
fn other_protocols_get_nothing() {
    let host = Host::start(desktop(&Memory::new()));
    let mut browser = TcpStream::connect(host.address).unwrap();
    browser
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut answer = Vec::new();
    let _ = browser.read_to_end(&mut answer);
    drop(browser);
    assert!(answer.len() <= 7, "only a TLS alert at most");
    assert_eq!(failure(host.next()), Error::Protocol);
}
