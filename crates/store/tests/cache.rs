//! Security, recovery and partial provider messages, all synthetic.
use spoke_model::{Account, Message, Mutation, Page, SendingApp};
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
fn complete_revision_with_no_text_replaces_cached_content_and_search_hits() {
    for attachment_only in [false, true] {
        let (_dir, mut store) = fixture();
        let work = store.mailbox_mut("work").unwrap();
        let mut mail = message("q2");
        mail.revision = "first".into();
        mail.body_runs.push(spoke_model::BodyRun {
            start: 0,
            length: 2,
            style: 1,
        });
        work.apply(&page(mail.clone()), None).unwrap();
        assert_eq!(
            work.list(View::All, "correction", 0, 1, Arc::default())
                .unwrap()
                .len(),
            1
        );

        mail.revision = "second".into();
        mail.body.clear();
        mail.body_runs.clear();
        if attachment_only {
            mail.attachments[0].name = "replacement.txt".into();
            mail.attachments[0].data = "YWJj".into();
        } else {
            mail.attachments.clear();
        }
        work.apply(&page(mail.clone()), None).unwrap();
        for query in ["correction", "file:print"] {
            assert!(
                work.list(View::All, query, 0, 1, Arc::default())
                    .unwrap()
                    .is_empty(),
                "{query}, attachment_only={attachment_only}"
            );
        }
        let cached = work.message("q2").unwrap();
        assert!(cached.body.is_empty());
        assert!(cached.body_runs.is_empty());
        assert_eq!(work.next_recheck(0).unwrap(), None);
        if attachment_only {
            assert_eq!(work.attachment("q2", 0).unwrap(), mail.attachments[0]);
        } else {
            assert!(cached.attachments.is_empty());
            assert_eq!(work.attachment("q2", 0), Err(Error::Unavailable));
        }
    }
}

#[test]
fn repeated_placeholders_keep_empty_message_headers_until_uid_reuse() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    let mut original = message("q2");
    original.body.clear();
    original.body_runs.clear();
    original.attachments.clear();
    original.to = vec!["recipient@test.invalid".into()];
    work.apply(&page(original.clone()), None).unwrap();

    let mut metadata = original.clone();
    metadata.labels.push("spoke:body-unavailable".into());
    metadata.from.clear();
    metadata.to.clear();
    metadata.subject.clear();
    metadata.internet_id.clear();
    for revision in ["flags", "more-flags"] {
        metadata.revision = revision.into();
        metadata.starred = !metadata.starred;
        work.apply(&page(metadata.clone()), None).unwrap();
        let cached = work.message("q2").unwrap();
        assert_eq!(cached.from, original.from);
        assert_eq!(cached.to, original.to);
        assert_eq!(cached.subject, original.subject);
        assert_eq!(cached.internet_id, original.internet_id);
        assert_eq!(cached.starred, metadata.starred);
        assert_eq!(cached.revision, metadata.revision);
        assert!(cached.labels.iter().any(|l| l == "spoke:body-unavailable"));
    }

    // A different Message-ID invalidates the previous retention marker.
    metadata.internet_id = "replacement@test.invalid".into();
    for subject in ["replacement", "updated replacement"] {
        metadata.subject = subject.into();
        work.apply(&page(metadata.clone()), None).unwrap();
        let cached = work.message("q2").unwrap();
        assert_eq!(cached.internet_id, metadata.internet_id);
        assert_eq!(cached.subject, subject);
        assert!(cached.to.is_empty());
    }
}

#[test]
fn placeholders_keep_or_add_the_sending_app_until_complete_mail_arrives() {
    use SendingApp::{Claude, Outlook};
    for (cached, listed, expected) in [
        (Some(Claude), None, Some(Claude)),
        (None, Some(Outlook), Some(Outlook)),
        (None, None, None),
    ] {
        let (_dir, mut store) = fixture();
        let work = store.mailbox_mut("work").unwrap();
        let mut original = message("q2");
        original.sent_with = cached;
        work.apply(&page(original.clone()), None).unwrap();

        let mut partial = original.clone();
        partial.labels.push("spoke:body-unavailable".into());
        partial.body.clear();
        partial.sent_with = listed;
        for revision in ["flags", "more-flags"] {
            partial.revision = revision.into();
            work.apply(&page(partial.clone()), None).unwrap();
            let current = work.message("q2").unwrap();
            assert_eq!(current.sent_with, expected);
            assert_eq!(current.body, original.body);
            partial.sent_with = None;
        }

        // Another message under the same ID inherits nothing.
        let mut reused = partial.clone();
        reused.internet_id = "replacement@test.invalid".into();
        work.apply(&page(reused), None).unwrap();
        assert_eq!(work.message("q2").unwrap().sent_with, None);

        // Complete mail is read again in full, so its own headers decide.
        for app in [Some(Outlook), None] {
            original.sent_with = app;
            work.apply(&page(original.clone()), None).unwrap();
            assert_eq!(work.message("q2").unwrap().sent_with, app);
        }
    }
}

#[test]
fn complete_new_revision_can_replace_an_attachment_with_zero_bytes() {
    let (_dir, mut store) = fixture();
    let work = store.mailbox_mut("work").unwrap();
    let mut mail = message("q2");
    mail.body.clear();
    mail.body_runs.clear();
    mail.revision = "first".into();
    mail.attachments[0].data = "YWJj".into();
    work.apply(&page(mail.clone()), None).unwrap();
    let view = work.reader_thread("quote").unwrap();
    let selected = &view[0].attachment_info[0].as_ref().unwrap().version;

    mail.attachments[0].data.clear();
    let mut partial = mail.clone();
    partial.revision = "flags".into();
    partial.labels.push("spoke:body-unavailable".into());
    work.apply(&page(partial), None).unwrap();
    assert_eq!(
        work.selected_attachment("q2", 0, selected).unwrap().data,
        "YWJj"
    );

    mail.revision = "second".into();
    work.apply(&page(mail.clone()), None).unwrap();
    assert_eq!(work.attachment("q2", 0).unwrap(), mail.attachments[0]);
    assert_eq!(
        work.selected_attachment("q2", 0, selected),
        Err(Error::Conflict)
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
    metadata.revision = "flags".into();
    metadata.unread = !original.unread;
    metadata.starred = !original.starred;
    metadata.labels.push("spoke:body-unavailable".into());
    work.apply(&page(metadata), None).unwrap();
    let cached = work.message("q2").unwrap();
    assert_eq!(cached.body, original.body);
    assert_ne!(cached.unread, original.unread);
    assert_ne!(cached.starred, original.starred);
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
    let readers = store.inbox_readers().unwrap();
    let page = readers
        .pages()
        .unwrap()
        .list(
            Some("work"),
            View::Inbox,
            "patis",
            0,
            59..61,
            Arc::default(),
        )
        .unwrap();
    assert!(page.more);
    for (hit, thread) in page.rows.iter().zip(["thread-0059", "thread-0600"]) {
        let passage = hit.search_match.as_ref().unwrap();
        assert_eq!(passage.message_id, format!("{thread}-old"));
        assert!(passage.earlier && passage.text.contains("pâtisserie"));
    }
    assert_eq!(page.rows.len(), 2);
}

#[test]
fn search_context_applies_the_whole_filter_and_uses_the_newest_matching_message() {
    use spoke_store::MatchField::*;
    let (_dir, mut store) = fixture();
    let mut earlier = message("q1");
    earlier.at = 1_767_225_600;
    earlier.folder = "archive".into();
    earlier.to = vec!["warehouse@example.test".into()];
    earlier.labels = vec!["Proof".into()];
    let mut latest = message("q2");
    latest.at = earlier.at + 86_400;
    let m = store.mailbox_mut("work").unwrap();
    m.apply(&page(latest.clone()), None).unwrap();
    m.apply(&page(earlier.clone()), None).unwrap();
    let readers = store.inbox_readers().unwrap();
    let lookup = |query: &str| {
        let page = readers
            .pages()
            .unwrap()
            .list(None, View::Inbox, query, 0, 0..10, Arc::default())
            .unwrap();
        assert!(!page.more);
        assert_eq!(page.rows.len(), 1, "{query}");
        let row = &page.rows[0];
        assert_eq!(row.folder, "inbox");
        assert!(row.preview.contains("650"));
        row.search_match.clone().unwrap()
    };
    for query in [
        "label:proof",
        "in:archive",
        "date:2026-01-01",
        "before:2026-01-02",
    ] {
        let hit = lookup(query);
        assert!(hit.earlier);
        assert_eq!(hit.folder, "archive");
        assert_eq!(hit.message_id, "q1");
        assert!(hit.text.contains("800"));
        assert!(hit.highlights.is_empty());
    }
    for (query, field, id) in [
        ("quote label:proof", Subject, "q1"),
        ("to:warehouse in:archive", Recipients, "q1"),
        ("from:maya before:2026-01-02", Sender, "q1"),
        ("400 after:2026-01-02", Body, "q2"),
        ("file:print has:attachment", Filename, "q2"),
        ("subject:quote", Subject, "q2"),
    ] {
        let hit = lookup(query);
        assert_eq!(hit.message_id, id, "{query}");
        assert_eq!(hit.field, field, "{query}");
        assert!(!hit.highlights.is_empty(), "{query}");
        assert_eq!(hit.earlier, id == "q1");
    }
    // Arrival order and local row ids do not break a timestamp tie.
    earlier.at = latest.at;
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(earlier), None)
        .unwrap();
    assert_eq!(lookup("subject:quote").message_id, "q2");
    assert!(lookup("estimate").earlier);
}

#[test]
fn quote_attribution_survives_sentence_clipping_and_preserves_the_latest_preview() {
    let (_dir, mut store) = fixture();
    let mut note = message("q1");
    note.body = "🪷 The corrected price is USD 650.\r\n\r\n \t> Original offer. Price was USD 800.\n\nCost > 100 units.".into();
    note.subject = "> Estimate".into();
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(note.clone()), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let search = |q| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, q, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
    };
    let row = search("800");
    let hit = row.search_match.unwrap();
    assert!(row.preview.contains("650") && !row.preview.contains("800"));
    assert!(!hit.earlier && hit.quoted && hit.text.starts_with("Price was USD 800."));
    let range = hit.body_range.as_ref().unwrap();
    assert_eq!(
        range.start,
        note.body
            .split_once("800")
            .unwrap()
            .0
            .encode_utf16()
            .count()
    );
    assert_eq!(range.length, 3);
    assert_eq!(serde_json::to_value(&hit).unwrap()["quoted"], true);
    for term in ["650", "100", "subject:estimate"] {
        let hit = search(term).search_match.unwrap();
        assert!(!hit.quoted);
        assert!(serde_json::to_value(&hit).unwrap().get("quoted").is_none());
    }
}

#[test]
fn search_does_not_mix_corrected_text_with_a_quoted_price() {
    let (_dir, mut store) = fixture();
    let mut note = message("q1");
    let search = |store: &mut Store, term| {
        store
            .inbox_readers()
            .unwrap()
            .pages()
            .unwrap()
            .list(None, View::All, term, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
    };
    for (i, body) in [
        "USD 650 is correct.\nOn Tue, Dec 22, Maya wrote:\nThe quote is USD 800.",
        "USD 650 is correct.\r\n---- Original Message ----\r\nThe quote is USD 800.",
        "USD 650 is correct.\n\nFrom: Maya\nSent: Tuesday\nTo: Alex\nSubject: Quote\n\nThe quote is USD 800.",
        "USD 650 is correct.\r\nOn Tue, Dec 22, 2026 at 3:00 PM Maya <maya@example.test>\r\nwrote:\r\nThe quote is USD 800.",
        "-----Original Message-----\nFrom: Maya\n\n> The quote is USD 800.\n\nUse USD 650.",
        "From: Maya\nDate: 1 May\nSubject: Print estimate\n\n> USD 800\nUse USD 650.",
        "On Fri, May 1, Maya\n<maya@example.test>\nwrote:\n> USD 800\nUse USD 650.",
        "From: Maya\nSent: Tuesday\nTo: Alex\nSubject: Quote\nImportance: High\n\n> USD 800\nUse USD 650.",
        "From: Maya\r\nSent: Tuesday\r\nTo: Alex,\r\n   Morgan\r\nSubject: Quote\r\n\r\n> USD 800\r\nUse USD 650.",
        "> Price was USD 800?\nNo, the price is USD 650.",
        "On Fri, May 1, Maya wrote:\r\n> Price was USD 800?\r\nNo, use USD 650.",
        "🪷 USD 650 is correct.\nThe old price is USD 800.\nI'll call you.",
        "🪷 On May 1, Maya wrote:\nThe old price is USD 800.\nUse USD 650.",
    ]
    .into_iter()
    .enumerate()
    {
        note.revision = i.to_string();
        note.body = body.to_owned();
        note.body_runs.clear();
        if let Some(start) = body.find("The old price") {
            let units = body[..start].encode_utf16().count() as u32;
            note.body_runs = vec![
                spoke_model::BodyRun {
                    start: units,
                    length: 13,
                    style: 16,
                },
                spoke_model::BodyRun {
                    start: units + 14,
                    length: 11,
                    style: 17,
                },
            ];
        }
        store
            .mailbox_mut("work")
            .unwrap()
            .apply(&page(note.clone()), None)
            .unwrap();
        let row = search(&mut store, "800");
        let old = row.search_match.unwrap();
        assert!(
            row.preview.contains("650") && !row.preview.contains("800"),
            "preview {i}"
        );
        assert!(
            old.quoted && !old.earlier && old.text.contains("800") && !old.text.contains("650"),
            "old {i}"
        );
        assert_eq!(
            old.body_range.unwrap().start,
            body[..body.find("800").unwrap()].encode_utf16().count()
        );
        let current = search(&mut store, "650").search_match.unwrap();
        assert!(
            !current.quoted && current.text.contains("650") && !current.text.contains("800"),
            "current {i}"
        );
    }
}

#[test]
fn matching_passages_are_bounded_plain_text_with_utf16_offsets() {
    let (_dir, mut store) = fixture();
    let mut msg = message("q1");
    msg.body = format!(
        "{}💥<b>prix</b>\u{202e} ₿\tCafé\n\nand café {}",
        "!".repeat(1800),
        "🪷".repeat(500)
    );
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(msg.clone()), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let find = |q| {
        readers
            .pages()
            .unwrap()
            .list(None, View::Inbox, q, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
            .search_match
            .unwrap()
    };
    let hit = find("cafe");
    assert!(hit.text.contains("💥<b>prix</b> ₿ Café and café"));
    assert!(!hit.text.contains(['\u{202e}', '\n', '\t', '\u{1e}']));
    let utf16 = hit.text.encode_utf16().collect::<Vec<_>>();
    assert!(utf16.len() <= 180);
    let highlighted = hit
        .highlights
        .iter()
        .map(|span| String::from_utf16(&utf16[span.start..span.start + span.length]).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(highlighted, ["Café", "café"]);
    msg.body = format!("{} {}", "🪷".repeat(500), "alloy".repeat(600));
    msg.unread = true;
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(msg), None)
        .unwrap();
    let hit = find("alloy");
    assert!(hit.text.contains("alloy") && hit.text.ends_with('…'));
    assert_eq!(hit.highlights.len(), 1);
    assert!(hit.text.encode_utf16().count() <= 180);
    assert!(find("is:unread").text.encode_utf16().count() <= 180);
}

#[test]
fn merged_search_paginates_before_attaching_same_id_passages_from_different_accounts() {
    let (_dir, mut store) = fixture();
    for account in ["work", "personal"] {
        let mut msg = message("q1");
        msg.account_id = account.into();
        msg.body = format!("Only the {account} invoice.");
        store
            .mailbox_mut(account)
            .unwrap()
            .apply(&page(msg), None)
            .unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let find = |range, cancel| pages.list(None, View::Inbox, "invoice", 0, range, cancel);
    assert!(matches!(
        find(0..1, Arc::new(true.into())),
        Err(Error::Cancelled)
    ));
    for (index, account) in ["personal", "work"].iter().enumerate() {
        let page = find(index..index + 1, Arc::default()).unwrap();
        assert_eq!(page.more, index == 0);
        assert_eq!(page.rows.len(), 1);
        let row = &page.rows[0];
        assert_eq!(row.account_id, *account);
        assert_eq!(
            row.search_match.as_ref().unwrap().text,
            format!("Only the {account} invoice.")
        );
    }
    assert!(find(2..3, Arc::default()).unwrap().rows.is_empty());
    assert!(find(0..1, Arc::default()).unwrap().more);
}

#[test]
fn a_matching_provider_draft_does_not_replace_a_delivered_search_result() {
    let (_dir, mut store) = fixture();
    let mut first = message("q1");
    first.body = "Invoice for May".into();
    let mut draft = message("q2");
    draft.folder = "drafts".into();
    draft.body = "Invoice for May, private note".into();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(&page(first), None).unwrap();
    m.apply(&page(draft), None).unwrap();
    let readers = store.inbox_readers().unwrap();
    let search = |query| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, query, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
            .search_match
            .unwrap()
    };
    let hit = search("invoice");
    assert_eq!(hit.message_id, "q1");
    assert!(!hit.earlier && !hit.text.contains("private"));
    let hit = search("private");
    assert_eq!(hit.folder, "drafts");
    assert_eq!(hit.message_id, "q2");
    assert!(!hit.earlier);
}

#[test]
fn repetitive_mail_and_late_matches_never_require_scoring_every_occurrence() {
    let (_dir, mut store) = fixture();
    let mut note = message("q1");
    note.body = format!("{} distantresult", "a ".repeat(524_288));
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(note), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let search = |term| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, term, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
            .search_match
            .unwrap()
    };
    let hit = search("a");
    assert!(hit.highlights.len() > 1 && hit.text.encode_utf16().count() <= 180);
    let hit = search("distantresult");
    // Excerpt work is bounded. The FTS index still covers the entire message.
    assert_eq!(hit.message_id, "q1");
    assert!(hit.highlights.is_empty() && hit.text.encode_utf16().count() <= 180);
}

#[test]
fn phrase_highlights_follow_prefix_and_column_rules_even_when_terms_overlap() {
    let (_dir, mut store) = fixture();
    let mut msg = message("q1");
    msg.body = "order one. Fieldstone. Field notes, order two. Field NÓTES.".into();
    msg.subject = "Field notes at noon".into();
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(msg), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let find = |q| {
        readers
            .pages()
            .unwrap()
            .list(None, View::Inbox, q, 0, 0..1, Arc::default())
            .unwrap()
            .rows
            .remove(0)
            .search_match
            .unwrap()
    };
    let hit = find("\"field not\" notes");
    let units = hit.text.encode_utf16().collect::<Vec<_>>();
    let marked = hit
        .highlights
        .iter()
        .map(|span| String::from_utf16(&units[span.start..span.start + span.length]).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(marked, ["Field notes", "Field NÓTES"]);
    let subject = find("subject:\"field not\"");
    assert_eq!(subject.text, "Field notes at noon");
    assert_eq!(
        subject.highlights,
        [spoke_store::MatchRange {
            start: 0,
            length: 11
        }]
    );
}

#[test]
fn dense_bodies_share_the_page_budget_and_leave_room_for_subject_matches() {
    let (_dir, mut store) = fixture();
    let mut batch = Page::default();
    for index in 0..60 {
        let mut mail = message("q1");
        mail.at = 1_790_000_000 + index;
        mail.thread_id = format!("thread-{index:02}");
        mail.id = format!("note-{index}");
        mail.internet_id = format!("{}@example.test", mail.id);
        if index < 10 {
            mail.body = "b ".repeat(32768);
            mail.subject = "Invoice".into();
        } else {
            mail.body = "Your invoice is ready".into();
        }
        batch.messages.push(mail);
    }
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&batch, None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let page = readers
        .pages()
        .unwrap()
        .list(None, View::Inbox, "invoice", 0, 0..60, Arc::default())
        .unwrap();
    assert_eq!(page.rows.len(), 60);
    for (index, row) in page.rows.iter().enumerate() {
        let hit = row.search_match.as_ref().unwrap();
        let field = if index < 50 {
            spoke_store::MatchField::Body
        } else {
            spoke_store::MatchField::Subject
        };
        assert_eq!(hit.field, field, "result {index}");
        assert_eq!(hit.highlights.len(), 1);
    }
}

#[test]
fn passage_keeps_words_intact_and_handles_nulls_and_a_split_utf8_tail() {
    let (_dir, mut store) = fixture();
    let mut mail = message("q1");
    let head = "Hi Alex,\0The first estimate for 400 copies of Field Notes is USD 800.";
    mail.body = format!("{head}{}🔶", " ".repeat(65535 - head.len()));
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&page(mail), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let page = readers
        .pages()
        .unwrap()
        .list(None, View::All, "800", 0, 0..1, Arc::default())
        .unwrap();
    let hit = page.rows[0].search_match.as_ref().unwrap();
    assert!(!hit.text.contains('\0'));
    assert_eq!(
        hit.text,
        "The first estimate for 400 copies of Field Notes is USD 800."
    );
    assert_eq!(hit.highlights.len(), 1);
}
