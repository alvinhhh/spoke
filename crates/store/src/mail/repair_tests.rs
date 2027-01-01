use super::*;

fn open(dir: &tempfile::TempDir) -> Store {
    let mut store = Store::open(dir.path(), &[71; 32]).unwrap();
    if store.accounts().is_empty() {
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../../fixtures/accounts.json")).unwrap();
        let mut account = accounts.into_iter().find(|a| a.id == "personal").unwrap();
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
    m.apply_sync(&copy("a", "3", None), "3", true).unwrap();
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
    assert!(m.gmail_rechecks(&["same"]).unwrap().is_empty());
    m.mark_gap(None).unwrap();
    let initial = m.gmail_rechecks(&ids).unwrap();
    assert_eq!(initial.len(), 4);
    let page = Page {
        gmail_revalidated: initial.into_values().collect(),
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
    let eligible = m.gmail_rechecks(&ids).unwrap();
    assert_eq!(eligible.len(), 2);
    assert_eq!(eligible["stale"].revision, "22");
    assert!(eligible.contains_key("same"));
    // An invalid checkpoint rolls back even the successful comparison.
    assert!(m.apply_sync(&page, "invalid", true).is_err());
    assert!(m.gmail_rechecks(&ids).unwrap().contains_key("same"));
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
