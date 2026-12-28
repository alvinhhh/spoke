//! Durability and mailbox isolation with synthetic provider pages and a logical clock.
use spoke_model::{Account, Attachment, Draft, Message, Mutation, Page};
use spoke_store::{Delivery, Error, Mailbox, SendOutcome, Store, View};
use std::{path::Path, process, sync::Arc};

const KEY: [u8; 32] = [42; 32];

fn setup(path: &Path) -> Store {
    let mut store = Store::open(path, &KEY).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
    for mut account in accounts {
        // Exercise pending provider work locally. Sample accounts skip that queue.
        account.sample = false;
        store.register(account).unwrap();
    }
    store
}

fn fixture(id: &str) -> Message {
    serde_json::from_str::<Vec<Message>>(include_str!("../../../fixtures/messages.json"))
        .unwrap()
        .into_iter()
        .find(|m| m.id == id)
        .unwrap()
}

fn page(messages: Vec<Message>) -> Page {
    Page {
        messages,
        ..Page::default()
    }
}

fn draft() -> Draft {
    Draft {
        id: "edit".into(),
        account_id: "work".into(),
        thread_id: Some("quote".into()),
        to: "maya@paper.example".into(),
        subject: "Re: Revised quote".into(),
        body: "Can you hold the price — USD 650?".into(),
        attachments: vec![Attachment {
            name: "note.txt".into(),
            mime: "text/plain".into(),
            data: "YWJj".into(),
        }],
        revision: 2,
        send_at: Some(120),
        remind_at: Some(200),
        ..Draft::default()
    }
}

fn save(work: &Mailbox, d: &Draft) {
    work.origin(d, "studio@northwind.example", Some("q2@paper.example"), 100)
        .unwrap();
    work.save(d, 101).unwrap();
}

// Re-enter only this test in a subprocess. Exit while the connections are still
// live so no Rust destructors can close SQLite or checkpoint the WAL.
fn after_exit(write: impl FnOnce(&mut Mailbox)) -> (tempfile::TempDir, Store) {
    const CHILD: &str = "SPOKE_RECOVERY_CHILD_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        let mut store = setup(Path::new(&dir));
        write(store.mailbox_mut("work").unwrap());
        process::exit(73);
    }
    let dir = tempfile::tempdir().unwrap();
    let status = process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(
        status.code(),
        Some(73),
        "child did not reach the crash point"
    );
    let store = Store::open(dir.path(), &KEY).unwrap();
    (dir, store)
}

#[test]
fn offline_edit_survives_exit_and_rejects_stale_save_and_send() {
    let (_dir, mut store) = after_exit(|work| {
        work.set("offline", &true).unwrap();
        let mut earlier = draft();
        earlier.body = "Older edit".into();
        earlier.revision = 1;
        save(work, &earlier);
        work.save(&draft(), 102).unwrap();
    });
    assert_eq!(store.remove("work", false), Err(Error::Unsent));
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.status().unwrap(), (true, true));
    assert_eq!(work.drafts().unwrap(), [draft()]);
    for revision in [1, 2] {
        let stale = Draft {
            revision,
            body: "Late autosave".into(),
            ..draft()
        };
        assert_eq!(work.save(&stale, 103), Err(Error::Conflict));
        assert_eq!(work.queue(&stale, 104), Err(Error::Conflict));
    }
    assert!(work.outbox().unwrap().is_empty());
    assert_eq!(work.drafts().unwrap(), [draft()]);
}

#[test]
fn a_late_autosave_without_a_base_cannot_replace_a_checked_edit_after_exit() {
    let original = Draft {
        revision: 0,
        body: "Original".into(),
        attachments: Vec::new(),
        ..draft()
    };
    let winner = draft();
    let (_dir, mut store) = after_exit(|work| {
        save(work, &original);
        work.save_if_current(&winner, 102, Some(0), true).unwrap();
    });
    let work = store.mailbox_mut("work").unwrap();
    let late = Draft {
        revision: 21,
        body: "Other window, still without the file".into(),
        ..original
    };
    for base in [None, Some(0)] {
        assert_eq!(
            work.save_if_current(&late, 103, base, true),
            Err(Error::Conflict)
        );
    }
    assert!(matches!(work.queue(&late, 103), Err(Error::Conflict)));
    assert!(matches!(
        work.queue_and_done(&late, 103, None, false),
        Err(Error::Conflict)
    ));
    assert_eq!(work.discard(&winner.id), Err(Error::Conflict));
    let mut missing_file = winner.clone();
    missing_file.attachments.clear();
    assert_eq!(work.save(&missing_file, 104), Err(Error::Conflict));
    // A lost acknowledgement can still be retried with the exact payload.
    work.save_if_current(&winner, 105, Some(0), true).unwrap();
    work.save(&winner, 106).unwrap();
    assert_eq!(work.drafts().unwrap(), std::slice::from_ref(&winner));
    work.discard_if_current(&winner.id, Some(winner.revision))
        .unwrap();
    assert!(work.drafts().unwrap().is_empty());
}

fn claim(work: &mut Mailbox) -> Delivery {
    let d = draft();
    save(work, &d);
    let item = work.queue(&d, 102).unwrap();
    assert_eq!(item.due, 120);
    assert!(work.claim(119).unwrap().is_none());
    let delivery = work.claim(120).unwrap().unwrap();
    assert_eq!(delivery.sender, "studio@northwind.example");
    assert_eq!(delivery.parent.as_deref(), Some("q2@paper.example"));
    assert_eq!(delivery.draft, d);
    delivery
}

fn check_uncertain(store: &mut Store) -> String {
    assert_eq!(store.remove("work", false), Err(Error::Unsent));
    let work = store.mailbox_mut("work").unwrap();
    let (id, mid) = work.uncertain().unwrap().unwrap();
    assert_eq!(id, draft().id);
    assert!(!mid.is_empty());
    assert_eq!(work.draft(&id).unwrap(), Some(draft()));
    assert_eq!(work.cancel(&id), Err(Error::Uncertain));
    assert_eq!(work.discard(&id), Err(Error::Conflict));
    assert_eq!(work.queue(&draft(), 130), Err(Error::Conflict));
    assert!(work.claim(301).unwrap().is_none());
    let items = work.outbox().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "uncertain");
    assert_eq!(items[0].draft_id, id);
    mid
}

#[test]
fn exit_during_pickup_never_requeues_an_ambiguous_send() {
    let (dir, mut store) = after_exit(|work| {
        claim(work);
    });
    let mid = check_uncertain(&mut store);
    drop(store);
    assert_eq!(
        check_uncertain(&mut Store::open(dir.path(), &KEY).unwrap()),
        mid
    );
}

fn sent(mid: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: "remote-sent".into(),
        thread_id: "quote".into(),
        internet_id: mid.into(),
        from: "studio@northwind.example".into(),
        folder: "sent".into(),
        at: 120,
        ..Message::default()
    }
}

#[test]
fn timeout_survives_exit_until_matching_sent_copy_arrives() {
    let (_dir, mut store) = after_exit(|work| {
        let job = claim(work);
        work.settle(&job, SendOutcome::Unknown).unwrap();
    });
    let mid = check_uncertain(&mut store);
    let work = store.mailbox_mut("work").unwrap();
    work.apply(&page(vec![sent("unrelated@example.org")]), None)
        .unwrap();
    assert!(work.uncertain().unwrap().is_some());
    for _ in 0..2 {
        work.apply(&page(vec![sent(&mid)]), None).unwrap();
        assert!(work.uncertain().unwrap().is_none());
        assert!(work.outbox().unwrap().is_empty());
        assert!(work.draft("edit").unwrap().is_none());
        assert!(work.claim(400).unwrap().is_none());
        assert_eq!(work.reminders().unwrap().len(), 1);
    }
}

#[test]
fn pending_and_in_flight_changes_survive_exit_and_undo_once() {
    let (dir, mut store) = after_exit(|work| {
        work.apply(&page(vec![fixture("q1"), fixture("q2")]), None)
            .unwrap();
        assert_eq!(
            work.mutate(&["quote".into()], &Mutation::Archive, "move")
                .unwrap(),
            2
        );
        assert!(work.take_pending().unwrap().is_some());
    });
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.pending_counts().unwrap(), (2, 0));
    // Replaying a stale provider page cannot undo the user's local archive.
    work.apply(&page(vec![fixture("q1"), fixture("q2")]), None)
        .unwrap();
    assert!(
        work.thread("quote")
            .unwrap()
            .iter()
            .all(|m| m.folder == "archive")
    );
    let first = work.take_pending().unwrap().unwrap();
    assert_eq!(first.action, Mutation::Archive);
    work.complete_pending(first.seq, true, false).unwrap();
    assert_eq!(work.undo("move").unwrap(), ["quote"]);
    assert!(work.undo("move").unwrap().is_empty());
    assert_eq!(work.pending_counts().unwrap(), (1, 0));
    drop(store);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let work = store.mailbox_mut("work").unwrap();
    assert!(
        work.thread("quote")
            .unwrap()
            .iter()
            .all(|m| m.folder == "inbox")
    );
    let inverse = work.take_pending().unwrap().unwrap();
    assert_eq!(inverse.uid, first.uid);
    assert_eq!(
        inverse.action,
        Mutation::Move {
            folder: "inbox".into()
        }
    );
    work.complete_pending(inverse.seq, true, false).unwrap();
    assert!(work.take_pending().unwrap().is_none());
    assert_eq!(work.pending_counts().unwrap(), (0, 0));
}

#[test]
fn misrouted_page_rolls_back_messages_search_and_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let personal = store.mailbox_mut("personal").unwrap();
    personal
        .apply(&page(vec![fixture("p2")]), Some(("cursor", "1")))
        .unwrap();
    let mut mixed = page(vec![fixture("p1"), fixture("q2")]);
    mixed.removed.push("p2".into());
    assert_eq!(
        personal.apply(&mixed, Some(("cursor", "2"))),
        Err(Error::WrongAccount)
    );
    assert_eq!(personal.get::<i64>("cursor").unwrap(), Some(1));
    assert_eq!(personal.count().unwrap(), 1);
    assert_eq!(personal.thread("renewal").unwrap(), [fixture("p2")]);
    assert!(
        personal
            .list(View::All, "ceramics", 100, 5, Arc::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        personal
            .list(View::All, "renewal", 100, 5, Arc::default())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn draft_origin_binds_account_thread_and_sender_through_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let d = draft();
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(
        work.origin(&d, "alex@harbor.example", None, 100),
        Err(Error::WrongAccount)
    );
    save(work, &d);
    let mut forged = d.clone();
    forged.thread_id = Some("launch".into());
    assert_eq!(work.queue(&forged, 102), Err(Error::WrongAccount));
    work.queue(&d, 102).unwrap();
    let personal = store.mailbox_mut("personal").unwrap();
    assert_eq!(personal.save(&d, 103), Err(Error::WrongAccount));
    forged = d.clone();
    forged.account_id = "personal".into();
    assert_eq!(personal.queue(&forged, 103), Err(Error::WrongAccount));
    assert!(personal.cancel(&d.id).is_err());
    assert!(!personal.has_unsent().unwrap());
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.cancel(&d.id).unwrap(), d);
    drop(store);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let work = store.mailbox_mut("work").unwrap();
    assert!(work.claim(500).unwrap().is_none());
    assert_eq!(work.drafts().unwrap(), [d]);
}

#[test]
fn cancelled_search_does_not_hide_reclassified_or_archived_mail() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let personal = store.mailbox_mut("personal").unwrap();
    personal.set("offline", &true).unwrap();
    personal.apply(&page(vec![fixture("p2")]), None).unwrap();
    assert_eq!(personal.status().unwrap(), (true, true));
    let query = "filing renewal";
    assert_eq!(
        personal.list(View::Important, query, 100, 10, Arc::new(true.into())),
        Err(Error::Cancelled)
    );
    let rows = personal
        .list(View::Important, query, 100, 10, Arc::default())
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].category, "newsletters");
    personal.correct("renewal", Some("other")).unwrap();
    personal
        .mutate(&["renewal".into()], &Mutation::Archive, "archive")
        .unwrap();
    assert!(
        personal
            .list(View::Inbox, "", 100, 10, Arc::default())
            .unwrap()
            .is_empty()
    );
    let rows = personal
        .list(View::Inbox, query, 100, 10, Arc::default())
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].category, "other");
    assert_eq!(rows[0].thread_id, "renewal");
    assert_eq!(rows[0].account_id, "personal");
}

fn reply(mid: &str) -> Message {
    Message {
        id: "reply".into(),
        in_reply_to: mid.into(),
        at: 150,
        ..fixture("q1")
    }
}

#[test]
fn late_sync_clears_due_reminder_only_for_the_intended_reply() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = store.mailbox_mut("work").unwrap();
    let job = claim(work);
    let mid = job.internet_id.clone();
    work.settle(&job, SendOutcome::Submitted).unwrap();
    let mut unrelated = reply("different@example.org");
    unrelated.id = "other".into();
    let mut stranger = reply(&mid);
    stranger.id = "stranger".into();
    stranger.from = "other@example.org".into();
    work.apply(&page(vec![sent(&mid), unrelated, stranger]), None)
        .unwrap();
    assert!(
        work.list(View::Reminders, "", 199, 10, Arc::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        work.list(View::Reminders, "", 200, 10, Arc::default())
            .unwrap()
            .len(),
        1
    );
    work.apply(&page(vec![reply(&mid)]), None).unwrap();
    drop(store);
    let store = Store::open(dir.path(), &KEY).unwrap();
    let work = store.mailbox("work").unwrap();
    assert_eq!(work.reminders().unwrap()[0].state, "answered");
    assert!(
        work.list(View::Reminders, "", 300, 10, Arc::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reply_synced_before_timeout_reconciliation_prevents_a_false_reminder() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = store.mailbox_mut("work").unwrap();
    let job = claim(work);
    let mid = job.internet_id.clone();
    work.settle(&job, SendOutcome::Unknown).unwrap();
    work.apply(&page(vec![reply(&mid)]), None).unwrap();
    work.apply(&page(vec![sent(&mid)]), None).unwrap();
    assert!(work.uncertain().unwrap().is_none());
    assert!(
        work.list(View::Reminders, "", 300, 10, Arc::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sender_lookup_rejects_a_different_draft_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = setup(dir.path());
    let work = store.mailbox("work").unwrap();
    let mut d = draft();
    save(work, &d);
    d.account_id = "personal".into();
    assert_eq!(work.sender(&d), Err(Error::WrongAccount));
}

#[test]
fn late_draft_sync_cannot_mark_another_accounts_edit_synced() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = store.mailbox_mut("work").unwrap();
    save(work, &draft());
    let job = work.claim_draft(110).unwrap().unwrap();

    // Opaque IDs may coincide in different accounts.
    let personal = store.mailbox_mut("personal").unwrap();
    let mut d = draft();
    d.account_id = "personal".into();
    d.thread_id = Some("weekend".into());
    d.body = "See you on Saturday.".into();
    personal
        .origin(&d, "alex@harbor.example", None, 100)
        .unwrap();
    personal.save(&d, 101).unwrap();
    let own_job = personal.claim_draft(110).unwrap().unwrap();
    let misrouted = personal.finish_draft(&job, Some("work-remote"), false);
    personal
        .finish_draft(&own_job, Some("personal-remote"), false)
        .unwrap();
    d.revision += 1;
    personal.save(&d, 120).unwrap();
    let next = personal.claim_draft(130).unwrap().unwrap();
    assert_eq!(next.remote.as_deref(), Some("personal-remote"));
    assert_eq!(misrouted, Err(Error::WrongAccount));
}

#[test]
fn blocked_file_of_removed_mailbox_does_not_lock_out_the_other_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = store.mailbox("work").unwrap();
    save(work, &draft());
    let personal = store.mailbox("personal").unwrap();
    let old_account = personal.account.clone();
    let generation = personal.generation.clone();
    // A directory cannot be unlinked by remove_file, even as an administrator.
    // The WAL database itself remains open and usable until the removal.
    let leftover = dir.path().join(format!("{generation}.db-journal"));
    std::fs::create_dir(&leftover).unwrap();
    std::fs::write(leftover.join("keep"), b"untouched").unwrap();
    assert!(matches!(
        store.remove("personal", false),
        Err(Error::Storage)
    ));
    assert!(store.mailbox("personal").is_err());
    drop(store);

    let mut store = Store::open(dir.path(), &KEY).unwrap();
    assert!(store.mailbox("personal").is_err());
    assert_eq!(
        store
            .mailbox("work")
            .unwrap()
            .draft("edit")
            .unwrap()
            .unwrap()
            .body,
        draft().body
    );
    assert!(leftover.join("keep").exists());
    store.register(old_account).unwrap();
    assert_ne!(store.mailbox("personal").unwrap().generation, generation);
    store.remove("personal", false).unwrap();
    drop(store);

    // Retry the old generation, and forget it only after the file is gone.
    std::fs::remove_dir_all(&leftover).unwrap();
    std::fs::write(&leftover, b"released").unwrap();
    drop(Store::open(dir.path(), &KEY).unwrap());
    assert!(!leftover.exists());
    std::fs::write(&leftover, b"no longer owned").unwrap();
    drop(Store::open(dir.path(), &KEY).unwrap());
    assert!(leftover.exists());
}
