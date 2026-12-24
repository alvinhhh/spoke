//! A connection belongs to one Spoke account, ChatGPT account, and workspace.

use crate::fixture::*;
use spoke_plan::*;

const OTHER_WORKSPACE: &str = "oaiapp_workspace_two_BBBB";

#[test]
fn a_swapped_workspace_in_the_callback_is_refused() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    let (pending, callback) = world.begin(SignIn::again(sample(), id.clone()));
    let swapped = with_param(&callback, "client_id", Some(OTHER_WORKSPACE));
    let error = world.finish(pending, &[swapped]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AccountMismatch);
    assert_eq!(world.api.requests("/oauth/token").len(), 1, "no exchange");
    assert_eq!(world.store.record(&id), before);
}

#[test]
fn another_chatgpt_account_cannot_replace_the_saved_one() {
    let world = World::new();
    let id = world.sign_in();
    let before = world.store.record(&id);
    // Same email address, different person or workspace identity.
    world.api.server().subject = "user-two".into();
    let error = world
        .try_sign_in(SignIn::again(sample(), id.clone()))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AccountMismatch);
    assert_eq!(error.reason(), Some("subject"));
    assert_eq!(world.store.record(&id), before);
    // The original session still works.
    assert!(world.session(&id).models(&never()).is_ok());
}

#[test]
fn an_access_token_for_another_registration_is_refused() {
    let world = World::new();
    world.api.server().access_client = Some(OTHER_WORKSPACE.into());
    let error = world.try_sign_in(SignIn::new(sample())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AccountMismatch);
    assert_eq!(error.reason(), Some("access_token"));
    assert!(hold(&world.store.items).is_empty());
}

#[test]
fn two_workspaces_with_one_email_stay_separate() {
    let world = World::new();
    let first = world.sign_in();
    world.api.server().next_client = OTHER_WORKSPACE.into();
    let second = world.sign_in();
    let (one, two) = (world.session(&first).info(), world.session(&second).info());
    assert_eq!(one.email, two.email);
    assert_ne!(one.tag, two.tag);

    // Signing out of one leaves the other alone.
    world.client.sign_out(&sample(), &first, &never()).unwrap();
    assert_eq!(
        world.session(&first).info().status,
        ConnectionStatus::SignedOut
    );
    assert!(world.session(&second).models(&never()).is_ok());
}

#[test]
fn credentials_open_only_for_their_own_account() {
    let world = World::new();
    let id = world.sign_in();
    let real = LocalAccount::real("sample-inbox").unwrap();
    let other = LocalAccount::sample("another-inbox").unwrap();
    // Both while loaded, and when read fresh after a restart.
    for client in [world.client.clone(), world.restart()] {
        for wrong in [&real, &other] {
            let error = client.session(wrong, &id).map(|_| ()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BindingMismatch);
            assert!(client.sign_out(wrong, &id, &never()).is_err());
            assert!(
                client
                    .begin_sign_in(SignIn::again(wrong.clone(), id.clone()), &never())
                    .is_err()
            );
        }
    }
    assert!(world.api.server().revoked.is_empty());
}

#[test]
fn swapped_store_entries_are_detected() {
    let world = World::new();
    let first = world.sign_in();
    world.api.server().next_client = OTHER_WORKSPACE.into();
    let second = world.sign_in();
    {
        let mut items = hold(&world.store.items);
        let moved = items[second.as_str()].clone();
        items.insert(first.as_str().into(), moved);
    }
    let error = world.restart().connection(&sample(), &first).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::BindingMismatch);

    for damaged in [&b"{}"[..], b"\xff\x00", br#"{"version":2}"#] {
        hold(&world.store.items).insert(first.as_str().into(), damaged.to_vec());
        let error = world.restart().connection(&sample(), &first).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::SecretStore);
        // It is reported, not replaced.
        assert_eq!(hold(&world.store.items)[first.as_str()], damaged);
    }
}

#[test]
fn a_record_copied_to_another_device_keeps_only_the_registration() {
    let world = World::new();
    let id = world.sign_in();
    let moved = world.on_host("urn:uuid:11111111-2222-4333-8444-555555555555");
    let info = moved.connection(&sample(), &id).unwrap();
    assert_eq!(info.status, ConnectionStatus::SignedOut);
    let session = moved.session(&sample(), &id).unwrap();
    assert_eq!(
        session.models(&never()).unwrap_err().kind(),
        ErrorKind::SignInRequired
    );
    // The original device still owns a working session.
    assert!(world.session(&id).models(&never()).is_ok());
}

#[test]
fn unknown_connections_and_locked_stores_are_different_errors() {
    let world = World::new();
    let missing = ConnectionId::parse(&format!("plan_{}", "0".repeat(32))).unwrap();
    let find = || world.client.connection(&sample(), &missing).unwrap_err();
    assert_eq!(find().kind(), ErrorKind::UnknownConnection);
    *hold(&world.store.locked) = true;
    assert_eq!(find().kind(), ErrorKind::SecretStore);
    assert_eq!(find().recovery(), Recovery::Retry);
}
