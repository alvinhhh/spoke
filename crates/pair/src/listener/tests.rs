use super::*;
use crate::{
    MAX_INVITATION, Status,
    common::{Memory, answer, both, desktop, eventually, go, phone, request},
};

fn listen(desktop: &Arc<Desktop>) -> Listener {
    Listener::start(desktop.clone(), ([127, 0, 0, 1], 0).into()).unwrap()
}

fn next(listener: &Listener) -> Incoming {
    let mut prompt = None;
    eventually("a prompt", || {
        prompt = listener.take();
        prompt.is_some()
    });
    prompt.unwrap()
}

#[test]
fn rejects_wildcards_and_public_addresses_before_binding() {
    let desktop = Arc::new(desktop(&Memory::new()));
    for address in ["0.0.0.0:0", "[::]:0", "192.0.2.1:1234", "[2001:db8::1]:0"] {
        assert_eq!(
            Listener::start(desktop.clone(), address.parse().unwrap()).unwrap_err(),
            Error::Address
        );
    }
    let listener = listen(&desktop);
    assert!(listener.address().ip().is_loopback());
    assert_ne!(listener.address().port(), 0);
    assert!(listener.is_running());
    let _guard = lock(&listener.state.prompts);
    assert!(listener.take().is_none());
}

#[test]
fn idle_and_broken_connections_do_not_block_pairing_or_drafts() {
    let desktop = Arc::new(desktop(&Memory::new()));
    let listener = listen(&desktop);
    let _idle = TcpStream::connect(listener.address()).unwrap();
    drop(TcpStream::connect(listener.address()).unwrap());

    let phone = phone(&Memory::new());
    let invitation = desktop.invite(listener.address(), MAX_INVITATION).unwrap();
    let pending = phone.pair(invitation, &go()).unwrap();
    let Incoming::Phone(mut prompt) = next(&listener) else {
        panic!("expected phone");
    };
    let code = pending.code().to_owned();
    let (paired, accepted) = both(
        || pending.approve(None, &go()),
        || prompt.approve(&code, &go()),
    );
    accepted.unwrap();
    let approved = request().approve(&paired.unwrap());
    assert_eq!(phone.status(&go()).unwrap(), Status::Online);
    let waiting = phone.send(approved, &go()).unwrap();
    let Incoming::Draft(draft) = next(&listener) else {
        panic!("expected draft");
    };
    answer(waiting, draft, "Thanks.");
    assert!(listener.take().is_none());
    listener.stop();
    assert!(!listener.is_running());
    assert!(lock(&listener.threads).is_empty());
    assert_eq!(Arc::strong_count(&listener.state), 1);
}

#[test]
fn stop_discards_prompts_and_does_not_cancel_a_later_invitation() {
    let desktop = Arc::new(desktop(&Memory::new()));
    let listener = listen(&desktop);
    let phone = phone(&Memory::new());
    let invitation = desktop.invite(listener.address(), MAX_INVITATION).unwrap();
    let mut pending = phone.pair(invitation, &go()).unwrap();
    eventually("queued phone", || !lock(&listener.state.prompts).is_empty());
    let mut stale = desktop.invite(listener.address(), MAX_INVITATION).unwrap();
    listener.stop();
    assert!(lock(&listener.state.prompts).is_empty());
    eventually("phone disconnected", || pending.check().is_err());

    let replacement = listen(&desktop);
    stale.address = replacement.address();
    assert_eq!(phone.pair(stale, &go()).unwrap_err(), Error::Invitation);
    let invitation = desktop
        .invite(replacement.address(), MAX_INVITATION)
        .unwrap();
    listener.stop();
    drop(listener);
    let _pending = phone.pair(invitation, &go()).unwrap();
    let state = Arc::downgrade(&replacement.state);
    drop(replacement);
    assert!(state.upgrade().is_none());
}
