use super::*;

const SUBJECT: &str = "google-subject-1";
const OLD: &str = "original@work.example";
const NEW: &str = "renamed@work.example";

fn verify(engine: &Engine, subject: &str, email: &str, expected: Option<&str>) -> Result<Value> {
    let profile = spoke_sync::Profile {
        id: subject.into(),
        email: email.into(),
        name: email.into(),
    };
    engine.accept_profile(
        Provider::Gmail,
        profile,
        expected.map(String::from),
        &Arc::default(),
    )
}

fn offer(engine: &Engine, id: &str) -> Value {
    engine
        .execute(Request::Status {
            account_id: id.into(),
        })
        .unwrap()["addressChange"]
        .clone()
}

fn approve(engine: &Engine, mut change: Value) -> Result<Value> {
    change["op"] = json!("confirmAddress");
    engine.execute(serde_json::from_value(change)?)
}

fn save(engine: &Engine, id: &str, queue: bool) -> Draft {
    let mut state = engine.lock().unwrap();
    let m = state.store.mailbox_mut(id).unwrap();
    let mut d = compose::compose(m, None, Mode::New, None, now() - 200).unwrap();
    d.to = "synthetic@recipient.example".into();
    d.subject = "Conservation".into();
    d.body = "Can we review the revised quote?".into();
    d.revision = 1;
    m.save(&d, now() - 180).unwrap();
    if queue {
        m.queue(&d, now() - 160).unwrap();
    }
    d
}

#[test]
fn changed_primary_needs_review_and_never_sends_on_the_old_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[72; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    let draft = save(&engine, &id, false);
    let queued = save(&engine, &id, true);
    engine
        .lock()
        .unwrap()
        .store
        .set_signature(&id, "Maya")
        .unwrap();

    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    let change = offer(&engine, &id);
    assert_eq!(change["previousAddress"], OLD);
    assert_eq!(change["newAddress"], NEW);
    assert_eq!(change["accountId"], id);
    assert!(change["expiresAt"].as_i64().unwrap() > now());
    assert_eq!(
        engine
            .lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .account
            .email,
        OLD
    );
    for field in ["challenge", "previousAddress", "newAddress"] {
        let mut forged = change.clone();
        forged[field] = json!("different@work.example");
        assert_eq!(approve(&engine, forged), Err(Error::Conflict));
    }
    engine.busy.lock().unwrap().insert(id.clone());
    assert_eq!(approve(&engine, change.clone()), Err(Error::SyncBusy));
    engine.busy.lock().unwrap().remove(&id);
    let new = approve(&engine, change.clone()).unwrap();
    assert_eq!(new["email"], NEW);
    assert_eq!(new["id"], id);
    assert_eq!(new["signature"], "Maya");
    assert_eq!(new["name"], NEW);
    assert!(offer(&engine, &id).is_null());
    assert_eq!(approve(&engine, change), Err(Error::Conflict));
    drop(engine);

    let engine = Engine::open(dir.path(), &[72; 32]).unwrap();
    assert_eq!(
        verify(&engine, "successor", OLD, Some(&id)),
        Err(Error::WrongAccount)
    );
    let separate = verify(&engine, "successor", OLD, None).unwrap();
    assert_ne!(separate["id"], id);
    assert_eq!(
        verify(&engine, "successor", NEW, Some(&id)),
        Err(Error::WrongAccount)
    );
    verify(&engine, SUBJECT, NEW, Some(&id)).unwrap();
    let account = {
        let mut state = engine.lock().unwrap();
        let m = state.store.mailbox_mut(&id).unwrap();
        assert_eq!(m.draft(&draft.id).unwrap().unwrap().body, draft.body);
        assert_eq!(m.sender(&draft).unwrap(), NEW);
        assert_eq!(m.outbox().unwrap()[0].state, "failed");
        assert!(m.claim(now() + 86_400).unwrap().is_none());
        let cancelled = m.cancel(&queued.id).unwrap();
        assert_eq!(m.sender(&cancelled).unwrap(), NEW);
        m.account.clone()
    };
    let wire = Wire::new();
    wire.expect([get("profile", json!({"emailAddress":NEW}))]);
    assert!(Client::with_transport_bound(account, TransportFixture(wire), SUBJECT).is_ok());
}

#[test]
fn uncertain_delivery_stays_uncertain_across_approval() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[72; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    save(&engine, &id, true);
    {
        let mut state = engine.lock().unwrap();
        let m = state.store.mailbox_mut(&id).unwrap();
        let job = m.claim(now()).unwrap().unwrap();
        m.settle(&job, spoke_store::SendOutcome::Unknown).unwrap();
    }
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    approve(&engine, offer(&engine, &id)).unwrap();
    let mut state = engine.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    assert_eq!(m.outbox().unwrap()[0].state, "uncertain");
    assert!(m.claim(now() + 86_400).unwrap().is_none());
}

#[test]
fn superseded_expired_and_reassigned_offers_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[73; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    assert_eq!(
        verify(&engine, "successor", OLD, None),
        Err(Error::WrongAccount)
    );
    assert!(offer(&engine, &id).is_null());
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    let first = offer(&engine, &id);
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    assert_eq!(approve(&engine, first), Err(Error::Conflict));
    let next = offer(&engine, &id);
    let mut expired = next.clone();
    expired["expiresAt"] = json!(now() - 1);
    engine
        .lock()
        .unwrap()
        .store
        .mailbox(&id)
        .unwrap()
        .set("addressChange", &expired)
        .unwrap();
    assert!(offer(&engine, &id).is_null());
    assert_eq!(approve(&engine, next), Err(Error::Conflict));
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    let stale = offer(&engine, &id);
    verify(&engine, SUBJECT, OLD, Some(&id)).unwrap();
    assert_eq!(approve(&engine, stale), Err(Error::Conflict));
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    let pending = offer(&engine, &id);
    verify(&engine, "other", NEW, None).unwrap();
    assert_eq!(
        approve(&engine, pending),
        Err(Error::Store(spoke_store::Error::WrongAccount))
    );
    assert_eq!(
        engine
            .lock()
            .unwrap()
            .store
            .mailbox(&id)
            .unwrap()
            .account
            .email,
        OLD
    );
}

#[test]
fn composer_must_confirm_the_current_sender_after_a_rename() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[41; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    let draft = save(&engine, &id, false);
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    approve(&engine, offer(&engine, &id)).unwrap();

    for sender in [None, Some(OLD), Some("other@studio.example")] {
        assert_eq!(
            engine.execute(Request::Queue {
                undo_seconds: None,
                acknowledge_group: false,
                acknowledge_missing: false,
                draft: draft.clone(),
                sender: sender.map(str::to_owned),
                expected_revision: Some(draft.revision),
            }),
            Err(Error::WrongAccount)
        );
    }
    {
        let state = engine.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert!(m.outbox().unwrap().is_empty());
        assert_eq!(m.draft(&draft.id).unwrap().as_ref(), Some(&draft));
    }
    let queued = engine
        .execute(Request::Queue {
            undo_seconds: None,
            acknowledge_group: false,
            acknowledge_missing: false,
            draft: draft.clone(),
            sender: Some(NEW.into()),
            expected_revision: Some(draft.revision),
        })
        .unwrap();
    assert_eq!(queued["draftId"], draft.id);
}

#[test]
fn former_addresses_are_not_permanent_aliases() {
    use spoke_model::{Message, Page};

    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[31; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    approve(&engine, offer(&engine, &id)).unwrap();
    let mut state = engine.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    assert!(m.account.aliases.is_empty());
    let contact = "carol@studio.example";
    let clock = now();
    for (tid, at, folder, from, to, mode, reply, cc) in [
        (
            "successor",
            clock + 60,
            "inbox",
            OLD,
            vec![NEW, contact],
            Mode::Reply,
            OLD,
            "",
        ),
        (
            "everyone",
            clock + 60,
            "inbox",
            contact,
            vec![NEW, OLD],
            Mode::ReplyAll,
            contact,
            OLD,
        ),
        (
            "old-delivery",
            clock - 60,
            "inbox",
            contact,
            vec![OLD],
            Mode::ReplyAll,
            contact,
            "",
        ),
        (
            "old-submission",
            clock - 60,
            "sent",
            OLD,
            vec![contact],
            Mode::Reply,
            contact,
            "",
        ),
        (
            "inbox-copy",
            clock - 60,
            "inbox",
            OLD,
            vec![OLD, contact],
            Mode::ReplyAll,
            contact,
            "",
        ),
        (
            "clock-skew",
            clock + 60,
            "sent",
            OLD,
            vec![OLD, contact],
            Mode::ReplyAll,
            contact,
            "",
        ),
        (
            "reused-id",
            clock - 60,
            "inbox",
            OLD,
            vec![OLD, contact],
            Mode::ReplyAll,
            "",
            "",
        ),
        (
            "ambiguous-copy",
            clock - 60,
            "inbox",
            OLD,
            vec![OLD, contact],
            Mode::Reply,
            "",
            "",
        ),
        (
            "predecessor",
            clock - 60,
            "inbox",
            NEW,
            vec![OLD, contact],
            Mode::Reply,
            NEW,
            "",
        ),
        (
            "dated-by-sender",
            clock - 60,
            "inbox",
            OLD,
            vec![NEW, contact],
            Mode::Reply,
            OLD,
            "",
        ),
    ] {
        let received = Message {
            account_id: id.clone(),
            id: tid.into(),
            thread_id: tid.into(),
            internet_id: format!("{tid}@work.example"),
            folder: folder.into(),
            from: from.into(),
            to: to.into_iter().map(String::from).collect(),
            body: "Please check the final date.".into(),
            at,
            ..Default::default()
        };
        let mut messages = vec![received.clone()];
        if matches!(tid, "inbox-copy" | "reused-id") {
            let mut sent = received;
            sent.at -= 1;
            sent.folder = "sent".into();
            sent.id.push_str("-sent");
            if tid == "reused-id" {
                sent.to = vec!["someone@else.example".into()];
            }
            messages.push(sent);
        }
        m.apply(
            &Page {
                messages,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let start = |sender| compose::compose(m, Some(tid.into()), mode, sender, clock + 120);
        let draft = if matches!(tid, "successor" | "everyone" | "dated-by-sender") {
            start(None).unwrap()
        } else {
            // Neither a delivery to a former address nor an older
            // submission grants permission to switch From silently.
            assert!(matches!(start(None), Err(Error::ChooseSender)), "{tid}");
            assert!(
                matches!(start(Some(OLD)), Err(Error::WrongAccount)),
                "{tid}"
            );
            start(Some(NEW)).unwrap()
        };
        assert_eq!(m.sender(&draft).unwrap(), NEW, "{tid}");
        assert_eq!(draft.to, reply, "{tid}");
        assert_eq!(draft.cc, cc, "{tid}");
    }
}

#[test]
fn an_abandoned_send_lease_is_held_for_review_after_renaming() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[46; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    save(&engine, &id, true);
    let interrupted = engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut(&id)
        .unwrap()
        .claim(now())
        .unwrap()
        .unwrap();
    assert_eq!(
        verify(&engine, SUBJECT, NEW, Some(&id)),
        Err(Error::AddressChanged)
    );
    approve(&engine, offer(&engine, &id)).unwrap();
    let mut state = engine.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    assert!(
        m.settle(&interrupted, spoke_store::SendOutcome::Retry { at: now() })
            .is_err()
    );
    assert_eq!(m.outbox().unwrap()[0].state, "uncertain");
    assert!(m.claim(now() + 86_400).unwrap().is_none());
}

#[test]
fn late_refresh_only_withdraws_the_offer_it_observed() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), &[51; 32]).unwrap();
    let id = identity(Provider::Gmail, SUBJECT);
    verify(&engine, SUBJECT, OLD, None).unwrap();
    let challenge = || {
        assert_eq!(
            verify(&engine, SUBJECT, NEW, Some(&id)),
            Err(Error::AddressChanged)
        );
        offer(&engine, &id)["challenge"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let stale = challenge();
    let current = challenge();
    assert_ne!(stale, current);
    let state = engine.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    use crate::online::address as changes;
    changes::clear_matching(m, &stale).unwrap();
    assert_eq!(
        changes::address_offer(m).unwrap().unwrap().challenge,
        current
    );
    changes::clear_matching(m, &current).unwrap();
    assert!(changes::address_offer(m).unwrap().is_none());
}
