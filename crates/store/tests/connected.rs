//! Opening an older profile without its sample mailboxes. Synthetic mail only.
use spoke_model::{Account, Message, Page, Provider};
use spoke_store::{Error, Store};
use std::{collections::BTreeMap, path::Path, time::SystemTime};

const KEY: [u8; 32] = [61; 32];

fn samples() -> Vec<Account> {
    serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap()
}

fn real(id: &str) -> Account {
    Account {
        id: id.into(),
        provider: Provider::Gmail,
        email: "robin@studio.example".into(),
        name: "Robin".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    }
}

fn mail(store: &mut Store, id: &str) {
    let message = Message {
        account_id: id.into(),
        id: format!("{id}-1"),
        thread_id: format!("{id}-thread"),
        internet_id: format!("{id}-1@mail.example"),
        from: "maya@paper.example".into(),
        to: vec!["robin@studio.example".into()],
        subject: "Proofs".into(),
        body: "The proofs are ready.".into(),
        at: 100,
        unread: true,
        folder: "inbox".into(),
        revision: "1".into(),
        ..Message::default()
    };
    let page = Page {
        messages: vec![message],
        ..Page::default()
    };
    store
        .mailbox_mut(id)
        .unwrap()
        .apply(&page, Some(("seeded", "true")))
        .unwrap();
}

/// Two samples, plus a real mailbox when `mixed`. Returns the sample generations.
fn profile(dir: &Path, mixed: bool) -> Vec<String> {
    let mut store = Store::open(dir, &KEY).unwrap();
    let mut generations = vec![];
    for account in samples() {
        let id = account.id.clone();
        store.register(account).unwrap();
        mail(&mut store, &id);
        generations.push(store.mailbox(&id).unwrap().generation.clone());
    }
    if mixed {
        store.register(real("real")).unwrap();
        mail(&mut store, "real");
    }
    generations
}

type Files = BTreeMap<String, (Vec<u8>, SystemTime)>;
fn files(dir: &Path, generations: &[String]) -> Files {
    dir.read_dir()
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            generations.iter().any(|g| name.starts_with(g)).then(|| {
                let changed = entry.metadata().unwrap().modified().unwrap();
                (name, (std::fs::read(entry.path()).unwrap(), changed))
            })
        })
        .collect()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = dir
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_mixed_profile_opens_only_its_real_mailbox_and_keeps_every_sample() {
    let dir = tempfile::tempdir().unwrap();
    let generations = profile(dir.path(), true);
    let before = files(dir.path(), &generations);
    assert!(before.len() >= 2);
    for _ in 0..2 {
        let mut store = Store::open_connected(dir.path(), &KEY).unwrap();
        assert_eq!(store.accounts(), [real("real")]);
        assert_eq!(store.iter().count(), 1);
        assert_eq!(store.iter_mut().count(), 1);
        assert_eq!(store.mailbox("real").unwrap().count().unwrap(), 1);
        let readers = store.inbox_readers().unwrap();
        for id in ["work", "personal"] {
            assert!(matches!(store.mailbox(id), Err(Error::WrongAccount)));
            assert!(matches!(store.mailbox_mut(id), Err(Error::WrongAccount)));
            assert_eq!(store.set_signature(id, "Hi"), Err(Error::WrongAccount));
            assert_eq!(store.remove(id, true), Err(Error::WrongAccount));
            assert_eq!(store.pairing_permission(id), Err(Error::WrongAccount));
            assert_eq!(
                store.set_pairing_permission(id, true),
                Err(Error::WrongAccount)
            );
            let thread = readers
                .threads()
                .unwrap()
                .thread(id, &format!("{id}-thread"));
            assert!(matches!(thread, Err(Error::WrongAccount)));
        }
        drop((readers, store));
        assert_eq!(files(dir.path(), &generations), before);
    }
    let store = Store::open(dir.path(), &KEY).unwrap();
    assert_eq!(store.accounts().len(), 3);
    for account in samples() {
        let m = store.mailbox(&account.id).unwrap();
        assert_eq!(m.account, account);
        assert_eq!(m.count().unwrap(), 1);
    }
}

#[test]
fn connected_mode_refuses_samples_and_ids_they_still_own() {
    let dir = tempfile::tempdir().unwrap();
    profile(dir.path(), false);
    let mut store = Store::open_connected(dir.path(), &KEY).unwrap();
    assert!(store.accounts().is_empty());
    let before = names(dir.path());
    let mut fresh = real("fresh");
    fresh.sample = true;
    for account in samples().into_iter().chain([fresh]) {
        assert_eq!(store.register(account), Err(Error::Unavailable));
    }
    assert_eq!(store.register(real("work")), Err(Error::WrongAccount));
    assert_eq!(names(dir.path()), before);

    // A real mailbox can join, even at an address that only a sample uses.
    let mut account = real("fresh");
    account.email = samples()[0].email.clone();
    store.register(account.clone()).unwrap();
    store.register(account.clone()).unwrap();
    mail(&mut store, "fresh");
    drop(store);
    let store = Store::open_connected(dir.path(), &KEY).unwrap();
    assert_eq!(store.accounts(), [account]);
    drop(store);
    assert_eq!(Store::open(dir.path(), &KEY).unwrap().accounts().len(), 3);
}

#[test]
fn damaged_or_missing_sample_files_never_block_real_mail() {
    let dir = tempfile::tempdir().unwrap();
    let generations = profile(dir.path(), true);
    let path = |i: usize| dir.path().join(format!("{}.db", generations[i]));
    std::fs::write(path(0), b"damaged").unwrap();
    std::fs::remove_file(path(1)).unwrap();
    assert!(Store::open(dir.path(), &KEY).is_err());
    let store = Store::open_connected(dir.path(), &KEY).unwrap();
    assert_eq!(store.accounts(), [real("real")]);
    assert_eq!(std::fs::read(path(0)).unwrap(), b"damaged");
    assert!(!path(1).exists());
}

#[test]
fn connected_mode_still_requires_real_files_and_the_right_key() {
    let dir = tempfile::tempdir().unwrap();
    profile(dir.path(), true);
    assert!(Store::open_connected(dir.path(), &[62; 32]).is_err());
    let store = Store::open_connected(dir.path(), &KEY).unwrap();
    assert!(matches!(
        Store::open_connected(dir.path(), &KEY),
        Err(Error::Conflict)
    ));
    let real = format!("{}.db", store.mailbox("real").unwrap().generation);
    drop(store);
    std::fs::remove_file(dir.path().join(real)).unwrap();
    assert!(Store::open_connected(dir.path(), &KEY).is_err());
}
