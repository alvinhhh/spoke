use super::*;

fn open(dir: &tempfile::TempDir) -> Store {
    open_account(dir, "personal")
}

fn open_account(dir: &tempfile::TempDir, id: &str) -> Store {
    let mut store = Store::open(dir.path(), &[71; 32]).unwrap();
    if store.accounts().is_empty() {
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../../fixtures/accounts.json")).unwrap();
        let mut account = accounts.into_iter().find(|a| a.id == id).unwrap();
        account.sample = false;
        store.register(account).unwrap();
    }
    store
}

fn deferred(id: &str) -> Page {
    Page {
        deferred: vec![id.into()],
        ..Default::default()
    }
}

fn copy(id: &str, revision: &str, body: Option<&str>) -> Page {
    let mut mail = Message {
        id: id.into(),
        account_id: "personal".into(),
        thread_id: id.into(),
        from: "sender@example.test".into(),
        folder: "inbox".into(),
        revision: revision.into(),
        body: body.unwrap_or_default().into(),
        ..Default::default()
    };
    if body.is_none() {
        mail.labels.push("spoke:body-unavailable".into());
    }
    Page {
        messages: vec![mail],
        ..Default::default()
    }
}

#[test]
fn failed_checkpoint_rolls_back_ids_and_inbox_advance_persists_them_without_mail() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    m.apply_sync(&Page::default(), "1", true).unwrap();
    m.db.execute_batch(
        "CREATE TEMP TRIGGER interrupt BEFORE UPDATE ON settings WHEN NEW.k='incomplete'
         BEGIN SELECT RAISE(ABORT, 'stop'); END;",
    )
    .unwrap();
    assert!(m.apply_sync(&deferred("broken"), "2", false).is_err());
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.get::<i64>("sync").unwrap(), Some(1));
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.status().unwrap(), (false, false));
    let changes = m
        .apply_inbox_changes(&deferred("broken"), "2", true, &|_| true)
        .unwrap();
    assert!(changes.threads.is_empty() && changes.arrivals.is_empty());
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.get::<i64>("sync").unwrap(), Some(2));
    assert_eq!(m.count().unwrap(), 0);
    assert_eq!(m.message("broken"), Err(Error::Unavailable));
    assert_eq!(m.status().unwrap(), (true, false));
    m.apply_sync(&Page::default(), "3", true).unwrap();
    assert_eq!(m.next_recheck(0).unwrap().as_deref(), Some("broken"));
    m.apply(
        &Page {
            removed: vec!["broken".into()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    m.postpone_recheck("broken", 10).unwrap();
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.status().unwrap(), (false, false));
}

#[test]
fn stale_repair_does_not_replace_or_release_a_good_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    m.apply_sync(&copy("known", "20", Some("keep me")), "1", true)
        .unwrap();
    let before = m.message("known").unwrap();
    assert!(m.inbox_revisions(&["known"]).unwrap().contains_key("known"));
    m.apply_sync(&deferred("known"), "2", true).unwrap();
    m.apply(&copy("known", "19", Some("stale")), None).unwrap();
    assert_eq!(m.message("known").unwrap(), before);
    assert!(m.inbox_revisions(&["known"]).unwrap().is_empty());
    assert_eq!(m.next_recheck(0).unwrap().as_deref(), Some("known"));
    m.postpone_recheck("known", 1).unwrap();
    m.apply_sync(&deferred("known"), "3", true).unwrap();
    assert_eq!(m.next_recheck(3600).unwrap(), None);
    m.apply(&copy("known", "21", Some("updated")), None)
        .unwrap();
    assert_eq!(m.message("known").unwrap().body, "updated");
    assert_eq!(m.status().unwrap(), (false, false));
    m.apply_sync(&deferred("known"), "4", true).unwrap();
    m.apply(
        &Page {
            removed: vec!["known".into()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(m.count().unwrap(), 0);
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
}

#[test]
fn retries_share_one_order_and_survive_metadata_replays_until_a_direct_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    let mut mixed = copy("b", "1", None);
    mixed.deferred = vec!["a".into(), "a".into(), "c".into()];
    m.apply_sync(&mixed, "1", true).unwrap();
    assert_eq!(m.next_recheck(0).unwrap().as_deref(), Some("a"));
    m.postpone_recheck("a", 10).unwrap();
    assert_eq!(m.next_recheck(10).unwrap().as_deref(), Some("b"));
    assert_eq!(m.next_deferred_arrival(10).unwrap(), None);
    m.defer_recheck("b", 50).unwrap();
    assert_eq!(m.next_recheck(10).unwrap().as_deref(), Some("c"));
    m.defer_recheck("c", 40).unwrap();
    assert_eq!(m.next_recheck(50).unwrap().as_deref(), Some("c"));
    m.apply(&copy("c", "2", Some("read")), None).unwrap();
    assert_eq!(m.next_recheck(50).unwrap().as_deref(), Some("b"));
    m.apply(&copy("b", "2", Some("read")), None).unwrap();
    m.apply_sync(&deferred("a"), "2", true).unwrap();
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.next_recheck(3609).unwrap(), None);
    assert_eq!(m.next_deferred_arrival(3610).unwrap(), None);
    m.apply_sync(&copy("a", "3", None), "3", true).unwrap();
    assert_eq!(m.next_deferred_arrival(i64::MAX).unwrap(), None);
    assert_eq!(m.next_recheck(3609).unwrap(), None);
    assert_eq!(m.next_recheck(3610).unwrap().as_deref(), Some("a"));
    m.apply(&copy("a", "3", None), None).unwrap();
    m.postpone_recheck("a", 3610).unwrap();
    m.apply_sync(&copy("a", "4", None), "4", true).unwrap();
    m.postpone_recheck("a", 3611).unwrap();
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.next_recheck(10809).unwrap(), None);
    assert_eq!(m.next_recheck(10810).unwrap().as_deref(), Some("a"));
    m.postpone_recheck("a", 10810).unwrap();
    m.apply(&copy("a", "4", Some("read now")), None).unwrap();
    assert_eq!(m.message("a").unwrap().body, "read now");
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.status().unwrap(), (false, false));
}

#[test]
fn delayed_arrival_survives_a_timeout_replay_and_restart_without_promoting_old_mail() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    let mut batch = deferred("new");
    batch.deferred.push("earlier".into());
    batch.gmail_added.insert("new".into());
    m.apply_sync(&batch, "1", false).unwrap();
    assert_eq!(m.next_deferred_arrival(10).unwrap().as_deref(), Some("new"));
    assert_eq!(m.start_import_retry("new", 10).unwrap(), Some(1));
    assert_eq!(m.start_import_retry("new", 10).unwrap(), None);
    m.apply_sync(&batch, "2", false).unwrap();
    drop(store);
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.next_deferred_arrival(69).unwrap(), None);
    assert_eq!(m.next_deferred_arrival(70).unwrap().as_deref(), Some("new"));
    assert_eq!(m.start_import_retry("new", 70).unwrap(), Some(2));
    assert_eq!(m.next_deferred_arrival(369).unwrap(), None);
    assert!(
        m.apply_repair(&copy("earlier", "3", Some("old")))
            .unwrap()
            .arrivals
            .is_empty()
    );
    let found = copy("new", "4", Some("new"));
    let recovered = m.apply_repair(&found).unwrap();
    assert_eq!(recovered.arrivals.len(), 1);
    assert_eq!(recovered.arrivals[0].id, "new");
    assert!(m.apply_repair(&found).unwrap().arrivals.is_empty());
    assert_eq!(m.next_deferred_arrival(i64::MAX).unwrap(), None);
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.get::<i64>("sync").unwrap(), Some(2));
}

#[test]
fn short_import_attempts_never_consume_a_full_recheck_backoff_step() {
    for headers in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(&dir);
        let m = store.mailbox_mut("personal").unwrap();
        let mut added = deferred("new");
        added.gmail_added.insert("new".into());
        m.apply_sync(&added, "1", false).unwrap();
        let mut due = 10;
        for (attempt, delay) in (1..).zip([60, 300, 900, 3600, 3600]) {
            assert_eq!(m.start_import_retry("new", due).unwrap(), Some(attempt));
            assert_eq!(m.next_recheck(due + delay - 1).unwrap(), None);
            due += delay;
            assert_eq!(m.next_recheck(due).unwrap().as_deref(), Some("new"));
        }
        if headers {
            // A metadata response moves a missing body into the cached queue.
            m.apply_repair(&copy("new", "2", None)).unwrap();
        }
        drop(store);
        let store = open(&dir);
        let m = store.mailbox("personal").unwrap();
        for delay in [3600, 7200] {
            m.postpone_recheck("new", due).unwrap();
            assert_eq!(m.next_recheck(due + delay - 1).unwrap(), None);
            due += delay;
            assert_eq!(m.next_recheck(due).unwrap().as_deref(), Some("new"));
        }
    }
}

#[test]
fn upgrading_deferred_reads_preserves_retry_order_and_only_flags_new_arrivals() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    m.apply_sync(&copy("cached", "1", Some("keep me")), "1", true)
        .unwrap();
    let mut history = deferred("a");
    history.deferred.extend(["cached", "z"].map(String::from));
    m.apply_sync(&history, "2", true).unwrap();
    m.postpone_recheck("z", 10).unwrap();
    m.defer_recheck("cached", 3620).unwrap();
    m.defer_recheck("a", 3630).unwrap();
    m.db.execute_batch(
        "DROP INDEX deferred_arrivals_due;
         ALTER TABLE deferred_reads DROP COLUMN import_attempts;
         ALTER TABLE deferred_reads DROP COLUMN arrival;",
    )
    .unwrap();
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert!(
        m.db.query_row(
            "SELECT partial FROM pragma_index_list('deferred_reads')
             WHERE name='deferred_arrivals_due'",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    );
    assert_eq!(m.next_deferred_arrival(i64::MAX).unwrap(), None);
    assert_eq!(m.next_recheck(3609).unwrap(), None);
    assert_eq!(m.next_recheck(3610).unwrap().as_deref(), Some("z"));
    let mut added = deferred("new");
    added.gmail_added.insert("new".into());
    let changes = m.apply_inbox_changes(&added, "3", true, &|_| true).unwrap();
    assert!(changes.arrivals.is_empty());
    assert_eq!(
        m.next_deferred_arrival(3600).unwrap().as_deref(),
        Some("new")
    );
    assert_eq!(m.start_import_retry("new", 3600).unwrap(), Some(1));
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.message("cached").unwrap().body, "keep me");
    assert_eq!(m.next_deferred_arrival(3659).unwrap(), None);
    assert_eq!(
        m.next_deferred_arrival(3660).unwrap().as_deref(),
        Some("new")
    );
    assert_eq!(m.next_recheck(3609).unwrap(), None);
    assert_eq!(m.next_recheck(3660).unwrap().as_deref(), Some("z"));
    // The pre-upgrade failure makes the second delay two hours.
    m.postpone_recheck("z", 3610).unwrap();
    for (id, due) in [("cached", 3620), ("a", 3630), ("new", 3660), ("z", 10810)] {
        assert_eq!(m.next_recheck(due - 1).unwrap(), None);
        assert_eq!(m.next_recheck(due).unwrap().as_deref(), Some(id));
        let changes = m.apply_repair(&copy(id, "4", Some("read"))).unwrap();
        if id == "new" {
            assert_eq!(changes.arrivals.len(), 1);
            assert_eq!(changes.arrivals[0].id, "new");
        } else {
            assert!(changes.arrivals.is_empty());
        }
    }
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
}

#[test]
fn legacy_placeholders_keep_their_deadline_and_back_off_to_one_week() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    m.apply_sync(&copy("old", "1", None), "1", true).unwrap();
    m.defer_recheck("old", 100).unwrap();
    m.db.execute_batch(
        "ALTER TABLE recheck DROP COLUMN failures;
         DROP TABLE deferred_reads;",
    )
    .unwrap();
    drop(store);

    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    assert_eq!(m.next_recheck(99).unwrap(), None);
    let mut due = 100;
    for hours in [1, 2, 4, 8, 16, 32, 64, 128, 168, 168] {
        assert_eq!(m.next_recheck(due).unwrap().as_deref(), Some("old"));
        m.postpone_recheck("old", due).unwrap();
        m.apply_sync(&copy("old", "1", None), "2", true).unwrap();
        due += hours * 3600;
        assert_eq!(m.next_recheck(due - 1).unwrap(), None);
    }
    drop(store);
    let store = open(&dir);
    let m = store.mailbox("personal").unwrap();
    assert_eq!(m.next_recheck(due).unwrap().as_deref(), Some("old"));
    m.postpone_recheck("old", due).unwrap();
    assert_eq!(m.next_recheck(due + 604799).unwrap(), None);
    assert_eq!(
        m.next_recheck(due + 604800).unwrap().as_deref(),
        Some("old")
    );
}

#[test]
fn gmail_relist_rechecks_cache_eligibility_inside_the_cursor_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(&dir);
    let m = store.mailbox_mut("personal").unwrap();
    let ids = [
        "same", "stale", "pending", "missing", "draft", "partial", "invalid",
    ];
    for id in ids {
        let mut page = copy(id, "21", (id != "partial").then_some("Complete"));
        let mail = &mut page.messages[0];
        mail.at = 1234;
        mail.labels.push("INBOX".into());
        match id {
            "missing" => mail.attachments.push(Attachment {
                name: "report".into(),
                mime: "application/octet-stream".into(),
                data: "AQI=".into(),
            }),
            "draft" => mail.labels.push("DRAFT".into()),
            "invalid" => mail.revision = "0".into(),
            _ => {}
        }
        m.apply(&page, None).unwrap();
    }
    assert!(m.listing_rechecks(&["same"]).unwrap().is_empty());
    m.mark_gap(None).unwrap();
    let initial = m.listing_rechecks(&ids).unwrap();
    assert_eq!(initial.len(), 4);
    let page = Page {
        revalidated: initial.into_values().collect(),
        ..Default::default()
    };
    // Changes made while the provider GETs were in flight.
    m.db.execute("DELETE FROM files WHERE uid='missing'", [])
        .unwrap();
    m.mutate(
        &["pending".into()],
        &spoke_model::Mutation::Star { value: true },
        "star",
    )
    .unwrap();
    let mut updated = m.message("stale").unwrap();
    updated.revision = "22".into();
    m.apply(
        &Page {
            messages: vec![updated],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    m.mark_gap(None).unwrap();
    let eligible = m.listing_rechecks(&ids).unwrap();
    assert_eq!(eligible.len(), 2);
    assert_eq!(eligible["stale"].revision, "22");
    assert!(eligible.contains_key("same"));
    // An invalid checkpoint rolls back even the successful comparison.
    assert!(m.apply_sync(&page, "invalid", true).is_err());
    assert!(m.listing_rechecks(&ids).unwrap().contains_key("same"));
    assert!(m.apply_sync(&page, "42", true).unwrap().is_empty());
    for id in ids {
        let queued =
            m.db.prepare("SELECT 1 FROM recheck WHERE uid=?1")
                .unwrap()
                .exists([id])
                .unwrap();
        assert_eq!(queued, id != "same", "{id}");
    }
    assert_eq!(m.message("stale").unwrap().revision, "22");
    assert!(m.message("pending").unwrap().starred);
    assert!(m.status().unwrap().0);
}

fn graph_copy(id: &str) -> Message {
    Message {
        id: id.into(),
        account_id: "work".into(),
        thread_id: format!("thread-{id}"),
        from: "sender@example.test".into(),
        folder: "inbox".into(),
        revision: "AQ+/z==".into(),
        at: 1234,
        unread: true,
        labels: vec!["Zulu".into(), "Alpha".into()],
        body: "Complete".into(),
        html_version: Some(spoke_model::READER_HTML_VERSION),
        ..Default::default()
    }
}

#[test]
fn graph_relist_requires_current_complete_mail_without_local_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_account(&dir, "work");
    let m = store.mailbox_mut("work").unwrap();
    let ids = [
        "good", "legacy", "future", "deferred", "bcc", "draft", "unsent", "partial", "empty",
        "pending", "applying", "checking", "failed", "lost",
    ];
    let mut page = Page::default();
    for id in ids {
        let mut mail = graph_copy(id);
        match id {
            "legacy" => mail.html_version = None,
            "future" => mail.html_version = Some(spoke_model::READER_HTML_VERSION + 1),
            "deferred" => mail.html_deferred = true,
            "bcc" => mail.bcc.push("blind@example.test".into()),
            "draft" => mail.folder = "drafts".into(),
            "unsent" => mail.folder = "Outbox".into(),
            "partial" => mail.labels.push("spoke:body-unavailable".into()),
            "empty" => mail.revision.clear(),
            _ => {}
        }
        page.messages.push(mail);
    }
    m.apply(&page, None).unwrap();
    for status in ["pending", "applying", "checking", "failed", "lost"] {
        m.db.execute(
            "INSERT INTO changes(receipt,tid,uid,inverse,status)
             SELECT uid,tid,uid,'{}',?1 FROM messages WHERE uid=?1",
            [status],
        )
        .unwrap();
    }
    let inbox = m.inbox_revisions(&["good"]).unwrap();
    let good = &inbox["good"];
    assert_eq!(good.account_id, "work");
    assert_eq!(good.id, "good");
    assert_eq!(good.thread_id, "thread-good");
    assert_eq!(good.folder, "inbox");
    assert_eq!(good.labels, ["Alpha", "Zulu"]);
    assert_eq!(good.revision, "AQ+/z==");
    assert!(m.listing_rechecks(&ids).unwrap().is_empty());
    m.mark_gap(None).unwrap();
    assert!(m.inbox_revisions(&ids).unwrap().is_empty());
    assert_eq!(m.listing_rechecks(&ids).unwrap(), inbox);
}

#[test]
fn graph_relist_can_verify_complete_messages_from_the_previous_reader() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_account(&dir, "work");
    let m = store.mailbox_mut("work").unwrap();
    let mut old = graph_copy("old");
    old.html_version = Some(1);
    old.body = "Receipt <https://shop.example.org/receipt>".into();
    assert!(!old.needs_html_refresh());
    old.reader_html = Some("<p>Receipt</p>".into());
    assert!(old.needs_html_refresh());
    let mut partial = graph_copy("partial");
    partial.html_version = Some(1);
    partial.html_deferred = true;
    let mut legacy = graph_copy("legacy");
    legacy.html_version = Some(0);
    m.apply(
        &Page {
            messages: vec![old, partial, legacy],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    m.mark_gap(None).unwrap();
    let eligible = m.listing_rechecks(&["old", "partial", "legacy"]).unwrap();
    assert_eq!(eligible.len(), 1);
    assert!(eligible.contains_key("old"));
}

#[test]
fn graph_relist_rechecks_state_account_and_files_before_clearing_a_gap() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open_account(&dir, "work");
    let m = store.mailbox_mut("work").unwrap();
    let ids = [
        "same", "changed", "key", "account", "file", "body", "html", "foreign",
    ];
    let mut page = Page::default();
    for id in ids {
        let mut mail = graph_copy(id);
        mail.attachments.push(Attachment {
            name: "file".into(),
            mime: "application/octet-stream".into(),
            data: "AQI=".into(),
        });
        page.messages.push(mail);
    }
    m.apply(&page, None).unwrap();
    m.mark_gap(Some("inbox")).unwrap();
    let mut verified = m.listing_rechecks(&ids).unwrap();
    assert_eq!(verified.len(), ids.len());
    verified.get_mut("foreign").unwrap().account_id = "other".into();
    let proof = Page {
        revalidated: verified.into_values().collect(),
        ..Default::default()
    };
    // An import cannot certify even the matching row.
    m.apply(&proof, None).unwrap();
    assert_eq!(m.listing_rechecks(&ids).unwrap().len(), ids.len());
    m.db.execute_batch(
        "UPDATE messages SET unread=0,payload=json_set(payload,'$.unread',json('false')) WHERE uid='changed';
         UPDATE messages SET payload=json_set(payload,'$.revision','new-key') WHERE uid='key';
         UPDATE messages SET payload=json_set(payload,'$.accountId','other') WHERE uid='account';
         UPDATE messages SET payload=json_remove(payload,'$.body') WHERE uid='body';
         UPDATE messages SET payload=json_set(payload,'$.htmlDeferred',json('true')) WHERE uid='html';
         DELETE FROM files WHERE uid='file';",
    )
    .unwrap();
    let current = m.listing_rechecks(&ids).unwrap();
    assert_eq!(current.len(), 4);
    assert!(!current["changed"].unread);
    assert_eq!(current["key"].revision, "new-key");
    let changes = m
        .apply_inbox_changes(&proof, "42", true, &|_| true)
        .unwrap();
    assert!(changes.threads.is_empty() && changes.arrivals.is_empty());
    assert_eq!(m.get::<i64>("sync").unwrap(), Some(42));
    assert!(m.status().unwrap().0);
    let mut queued = m.db.prepare("SELECT 1 FROM recheck WHERE uid=?1").unwrap();
    for id in ids {
        assert_eq!(queued.exists([id]).unwrap(), id != "same", "{id}");
    }
    assert_eq!(m.attachment("same", 0).unwrap().data, "AQI=");
}
