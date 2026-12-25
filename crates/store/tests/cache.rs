//! Security, recovery and partial provider messages, all synthetic.
use spoke_model::{Account, Message, Mutation, Page};
use spoke_store::{Error, Store, View};
use std::{fs, sync::Arc};

const KEY: [u8; 32] = [67; 32];

fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    for mut a in
        serde_json::from_str::<Vec<Account>>(include_str!("../../../fixtures/accounts.json"))
            .unwrap()
    {
        a.sample = false;
        store.register(a).unwrap();
    }
    (dir, store)
}
fn message(id: &str) -> Message {
    let mut mail =
        serde_json::from_str::<Vec<Message>>(include_str!("../../../fixtures/messages.json"))
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap();
    mail.internet_id = format!("{id}@test.invalid");
    mail
}
fn page(m: Message) -> Page {
    Page {
        messages: vec![m],
        ..Page::default()
    }
}

#[test]
fn one_owner_and_a_wrong_key_cannot_initialize_or_recover_a_live_store() {
    let (dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    work.apply(&page(message("q2")), None).unwrap();
    work.mutate(&["quote".into()], &Mutation::Archive, "test")
        .unwrap();
    assert!(work.take_pending().unwrap().is_some());
    assert!(matches!(
        Store::open(dir.path(), &KEY),
        Err(Error::Conflict)
    ));
    assert_eq!(store.remove("work", false), Err(Error::Unsent));
    drop(store);
    assert!(matches!(
        Store::open(dir.path(), &[1; 32]),
        Err(Error::Storage)
    ));
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    assert!(
        store
            .mailbox_mut("work")
            .unwrap()
            .take_pending()
            .unwrap()
            .is_some()
    );
}

#[test]
fn catalog_index_attachment_wal_and_profile_are_encrypted_and_removal_is_scoped() {
    let (dir, mut store) = fixture();
    let secret = "spokecachecanary19F7";
    let alias = "alias@northwind.example";
    let mut mail = message("q2");
    mail.subject = "privatefixture29852".into();
    mail.to = vec![alias.into()];
    mail.body = secret.repeat(128);
    store
        .set_signature("work", "sensitive-signature-13579")
        .unwrap();
    let work = store.mailbox_mut("work").unwrap();
    work.apply(&page(mail), None).unwrap();
    assert_eq!(
        work.list(View::All, secret, 0, 1, Arc::default())
            .unwrap()
            .len(),
        1
    );
    let generation = work.generation.clone();
    for entry in fs::read_dir(dir.path()).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        for marker in [
            secret,
            alias,
            "alex@northwind.example",
            "privatefixture29852",
            "400 copies",
            "USD 650",
            "sensitive-signature-13579",
            "SQLite format 3",
        ] {
            assert!(!bytes.windows(marker.len()).any(|v| v == marker.as_bytes()));
        }
    }
    store.remove("work", true).unwrap();
    assert!(!fs::read_dir(dir.path()).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(&generation)
    }));
    drop(store);
    let reopened = Store::open(dir.path(), &KEY).unwrap();
    assert!(reopened.mailbox("work").is_err());
    assert_eq!(
        reopened.mailbox("personal").unwrap().account.email,
        "alex@harbor.example"
    );
}

#[cfg(unix)]
#[test]
fn linked_database_or_lock_never_touches_an_unrelated_file() {
    use std::os::unix::fs::symlink;
    for name in [
        "mail.lock",
        "accounts.db",
        "accounts.db-wal",
        "accounts.db-shm",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::NamedTempFile::new().unwrap();
        fs::write(other.path(), b"unrelated").unwrap();
        symlink(other.path(), dir.path().join(name)).unwrap();
        assert!(matches!(Store::open(dir.path(), &KEY), Err(Error::Storage)));
        assert_eq!(fs::read(other.path()).unwrap(), b"unrelated");
    }
}

#[test]
fn lower_gmail_history_id_cannot_revert_folder_or_content() {
    let (_dir, mut store) = fixture();
    let personal = store.mailbox_mut("personal").unwrap();
    let mut current = message("p2");
    current.revision = "101".into();
    current.folder = "archive".into();
    personal.apply(&page(current.clone()), None).unwrap();
    let mut older = message("p2");
    older.revision = "99".into();
    older.subject = "stale".into();
    assert!(personal.apply(&page(older), None).unwrap().is_empty());
    assert_eq!(personal.message("p2").unwrap(), current);
}

#[test]
fn only_a_new_incoming_message_wakes_snoozed_mail() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    let mut first = message("q1");
    first.at = 40;
    work.apply(&page(first.clone()), None).unwrap();
    work.snooze(&["quote".into()], 1000, "later").unwrap();
    let mut history = first.clone();
    history.id = "prior".into();
    history.at = 23;
    for m in [history, first] {
        work.apply(&page(m), None).unwrap();
        assert!(
            work.list(View::Inbox, "", 100, 10, Arc::default())
                .unwrap()
                .is_empty()
        );
    }
    let mut next = message("q2");
    next.at = 80;
    work.apply(&page(next), None).unwrap();
    assert_eq!(
        work.list(View::Inbox, "", 100, 10, Arc::default())
            .unwrap()
            .len(),
        1
    );
    assert!(work.check_undo("later").unwrap().is_empty());
}

#[test]
fn save_checks_the_selected_file_even_if_the_name_length_and_message_id_match() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    let mut original = message("q2");
    original.attachments[0].data = "YWJj".into();
    original.attachments.push(original.attachments[0].clone());
    work.apply(&page(original.clone()), None).unwrap();
    let view = work.reader_thread("quote").unwrap();
    let files = &view[0].attachment_info;
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].as_ref().unwrap().bytes, 3);
    assert_ne!(
        files[0].as_ref().unwrap().version,
        files[1].as_ref().unwrap().version
    );
    assert!(
        view[0]
            .message
            .attachments
            .iter()
            .all(|file| file.data.is_empty())
    );
    let selected = &files[0].as_ref().unwrap().version;
    assert_eq!(
        work.selected_attachment("q2", 1, selected),
        Err(Error::Conflict)
    );
    let mut partial = original.clone();
    partial.unread = !partial.unread;
    partial.attachments[0].data.clear();
    work.apply(&page(partial), None).unwrap();
    assert_eq!(
        work.selected_attachment("q2", 0, selected).unwrap(),
        original.attachments[0]
    );

    let mut replacement = original.clone();
    replacement.attachments[0].data = "ZGVm".into();
    work.apply(&page(replacement.clone()), None).unwrap();
    assert_eq!(
        work.selected_attachment("q2", 0, selected),
        Err(Error::Conflict)
    );
    let latest = work.reader_thread("quote").unwrap();
    let next = &latest[0].attachment_info[0].as_ref().unwrap().version;
    assert_ne!(selected, next);
    assert_eq!(
        work.selected_attachment("q2", 0, next).unwrap().data,
        "ZGVm"
    );
    replacement.attachments[0].name = "another-name.txt".into();
    work.apply(&page(replacement), None).unwrap();
    assert_eq!(
        work.selected_attachment("q2", 0, next),
        Err(Error::Conflict)
    );
    assert_eq!(
        work.selected_attachment("q2", 1, &files[1].as_ref().unwrap().version)
            .unwrap(),
        original.attachments[1]
    );
}

#[test]
fn partial_fetch_is_visible_and_preserves_full_body_and_attachment() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    work.set("incomplete", &false).unwrap();
    let original = message("q2");
    work.apply(&page(original.clone()), None).unwrap();
    let mut metadata = original.clone();
    metadata.attachments[0].data.clear();
    work.apply(&page(metadata.clone()), None).unwrap();
    assert_eq!(work.attachment("q2", 0).unwrap(), original.attachments[0]);
    metadata.attachments.clear();
    metadata.body.clear();
    metadata.labels.push("spoke:body-unavailable".into());
    work.apply(&page(metadata), None).unwrap();
    assert_eq!(
        work.list(View::All, "correction", 0, 1, Arc::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(work.attachment("q2", 0).unwrap(), original.attachments[0]);
    assert!(work.status().unwrap().0);
    work.apply(&page(original), None).unwrap();
    assert!(!work.status().unwrap().0);
}

#[test]
fn checkpoint_cannot_overwrite_settings_or_partially_commit_a_batch() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    work.apply(&Page::default(), Some(("cursor", "opaque-token")))
        .unwrap();
    assert_eq!(
        work.get::<String>("cursor").unwrap().as_deref(),
        Some("opaque-token")
    );
    assert_eq!(
        work.apply(&page(message("q1")), Some(("offline", "true"))),
        Err(Error::Invalid)
    );
    assert!(!work.contains("quote").unwrap());
    assert!(!work.status().unwrap().1);
}

#[test]
fn indexed_filters_share_one_message_and_paginate_by_latest_delivered_date() {
    let (dir, mut store) = fixture();
    let m = store.mailbox_mut("work").unwrap();
    let mut batch = Page::default();
    for i in 0..150 {
        let tid = format!("press-{i:03}");
        for (j, mut msg) in [message("q1"), message("q2")].into_iter().enumerate() {
            msg.id = format!("{tid}-{j}");
            msg.internet_id = format!("{}@example.test", msg.id);
            msg.thread_id = tid.clone();
            msg.at = 1_780_000_000 + i / 3 + j as i64;
            msg.unread = j == 1;
            msg.starred = j == 0;
            msg.labels = vec![if j == 0 {
                "proof".into()
            } else {
                "price".into()
            }];
            batch.messages.push(msg);
        }
    }
    m.apply(&batch, None).unwrap();
    drop(store);
    let store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox("work").unwrap();
    let search = |query, count| {
        m.list(View::Inbox, query, 1_800_000_000, count, Arc::default())
            .unwrap()
    };
    let all = search("quote", 200);
    assert_eq!(all.len(), 150);
    assert_eq!(all[0].thread_id, "press-147");
    assert_eq!(all[3].thread_id, "press-144");
    assert!(all.iter().all(|r| r.count == 2));
    for query in [
        "has:attachment",
        "subject:quote",
        "is:unread 650",
        "800 label:proof",
        "from:maya",
    ] {
        assert_eq!(search(query, 61), all[..61], "{query}");
    }
    for query in [
        "800 has:attachment",
        "650 label:proof",
        "is:unread is:starred",
        "before:1970-01-01",
    ] {
        assert!(search(query, 61).is_empty(), "{query}");
    }
    assert_eq!(
        m.list(View::All, "quote", 1_800_000_000, 61, Arc::new(true.into())),
        Err(Error::Cancelled)
    );
    assert_eq!(search("quote", 60), all[..60]);
}

#[test]
fn full_text_search_tracks_replacements_and_applies_filters_to_one_message() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    let mut old = message("q1");
    let mut latest = message("q2");
    old.subject = "Quarterly forecast".into();
    old.body = "Café order".into();
    old.labels = vec!["proof".into()];
    old.unread = false;
    latest.subject = "Revised figures".into();
    latest.body = "Approved artwork".into();
    latest.labels = vec!["print".into()];
    latest.unread = true;
    latest.at = old.at + 1;
    work.apply(
        &Page {
            messages: vec![old.clone(), latest.clone()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let list = |q| work.list(View::All, q, 0, 61, Arc::default()).unwrap();
    for filter in [
        "cafe subject:quar label:proof",
        "\"quarterly fore\" from:maya",
        "artwork label:print is:unread has:attachment",
    ] {
        let hit = list(filter);
        assert_eq!(hit.len(), 1, "{filter}");
        assert_eq!(hit[0].subject, latest.subject);
        assert_eq!(hit[0].count, 2);
    }
    for filter in [
        "cafe label:print",
        "fore has:attachment",
        "artwork forecast",
        "forecast is:unread",
    ] {
        assert!(list(filter).is_empty(), "{filter}");
    }
    old.body = "Orchard pricing".into();
    work.apply(&page(old), None).unwrap();
    assert!(
        work.list(View::All, "cafe", 0, 61, Arc::default())
            .unwrap()
            .is_empty()
    );
    let hit = work
        .list(View::All, "orchard label:proof", 0, 61, Arc::default())
        .unwrap();
    assert_eq!(hit.len(), 1);
    assert_eq!(hit[0].subject, latest.subject);
}

#[test]
fn prefix_search_keeps_whole_threads_and_finds_older_matches_outside_the_first_page() {
    let (_dir, mut store) = fixture();
    let m = store.mailbox_mut("work").unwrap();
    let original = message("q1");
    // Insert newest messages first. All the matches are in older messages,
    // backfilled in the opposite order, some outside the first 512 threads.
    let mut page = Page::default();
    for i in 0..1200 {
        let tid = format!("thread-{i:04}");
        let mut current = original.clone();
        current.id = format!("{tid}-now");
        current.internet_id = format!("{}@example.test", current.id);
        current.thread_id = tid.clone();
        current.subject = format!("Revision {i}");
        current.body = "Updated copy".into();
        current.at = 1_790_000_000 - i / 80;
        current.unread = true;
        page.messages.push(current);
    }
    m.apply(&page, None).unwrap();
    let previous = page
        .messages
        .into_iter()
        .rev()
        .enumerate()
        .map(|(offset, mut msg)| {
            msg.at -= 1000 + offset as i64;
            msg.id = format!("{}-old", msg.thread_id);
            msg.internet_id = format!("{}@example.test", msg.id);
            msg.unread = false;
            msg.body = "Cover proof".into();
            // Exactly 60 recent hits plus 600 older ones. The extra row requested
            // by pagination must come from outside the recent window.
            if !(600..1140).contains(&offset) {
                msg.body.push_str(" pâtisserie");
            }
            if offset == 3 || offset == 605 {
                msg.body.push_str(" zephyr");
            }
            msg
        })
        .collect();
    m.apply(
        &Page {
            messages: previous,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let search = |query, count| {
        m.list(View::Inbox, query, 0, count, Arc::default())
            .unwrap()
    };
    for (query, count) in [
        ("cov", 1200),
        ("\"cover proof\"", 1200),
        ("patis", 660),
        ("zeph", 2),
        ("neverfound", 0),
    ] {
        let all = search(query, 1300);
        assert_eq!(all.len(), count, "{query}");
        for limit in [1, 51, 60, 61, 100, 101, 512, 601] {
            assert_eq!(
                search(query, limit),
                all[..limit.min(count)],
                "{query} at {limit}"
            );
        }
    }
    let rows = search("patis", 61);
    assert_eq!(rows[59].thread_id, "thread-0059");
    assert_eq!(rows[60].thread_id, "thread-0600");
    assert_eq!(rows[60].preview, "Updated copy");
    assert_eq!(rows[60].count, 2);
    assert!(search("patis is:unread", 61).is_empty());
    assert!(search("patis after:2028-01-01", 61).is_empty());
    assert!(search("subject:patis", 61).is_empty());
    assert_eq!(search("cov zeph", 61), search("zeph", 61));
    assert_eq!(search("patis", 0).len(), 0);
}
