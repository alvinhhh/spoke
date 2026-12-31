use super::*;
use spoke_model::{Attachment, Message, Page};

mod archive;
mod chronology;
mod related;

#[test]
fn quoted_operators_are_literal_search_phrases() {
    for phrase in [
        "from:Maya Chen",
        "recipient:Sales Team",
        "is:unread",
        "is:related",
        "has:attachment",
        "date:later",
        "label:Project Atlas",
    ] {
        let filter = Filter::parse(&format!("\"{phrase}\"")).unwrap();
        assert_eq!(filter.plain_search(), Some(format!("\"{phrase}\"*")));
    }
    let mixed = Filter::parse(r#"sender:"Maya Chen" recipient:"Sales Team" "is:unread""#).unwrap();
    assert!(!mixed.unread);
    assert_eq!(
        mixed.expression(),
        r#"sender:"Maya Chen"* AND recipients:"Sales Team"* AND "is:unread"*"#
    );
    assert!(Filter::parse("date:later").is_err());
    assert!(Filter::parse("from:\"\"").is_err());
}

#[test]
fn quoted_phrases_and_filters_select_the_same_message_across_views() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let guide = Message {
        account_id: "work".into(),
        thread_id: "tips".into(),
        id: "guide".into(),
        internet_id: "guide@example.test".into(),
        from: "maya@example.test".into(),
        sender_name: "Maya Chen".into(),
        to: vec!["sales@example.test".into()],
        folder: "archive".into(),
        body: "Try is:unread and has:attachment together.".into(),
        at: 1,
        ..Default::default()
    };
    let reply = Message {
        id: "reply".into(),
        internet_id: "reply@example.test".into(),
        folder: "inbox".into(),
        body: "Here is the file.".into(),
        unread: true,
        starred: true,
        attachments: vec![Attachment {
            name: "tips.txt".into(),
            mime: "text/plain".into(),
            data: "MQ==".into(),
        }],
        at: 2,
        ..guide.clone()
    };
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&missing_page(vec![guide, reply]), None)
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    for view in [View::Inbox, View::UnreadInbox, View::Archive, View::All] {
        let search = |query: &str| {
            pages
                .list(None, view, query, 0, 0..10, Arc::default())
                .unwrap()
                .rows
        };
        for (query, expected) in [
            (r#""is:unread" "has:attachment""#, "guide"),
            (
                r#"from:"Maya Chen" to:sales is:unread has:attachment"#,
                "reply",
            ),
            (
                r#"sender:"Maya Chen" recipient:"sales@example.test" IS:Unread HAS:Attachments is:STARRED"#,
                "reply",
            ),
        ] {
            let rows = search(query);
            assert_eq!(rows.len(), 1, "{view:?} {query}");
            let hit = rows[0].search_match.as_ref().unwrap();
            assert_eq!(hit.message_id, expected, "{view:?} {query}");
        }
        // The older message mentions the operator. Only the reply has a file.
        assert!(search(r#""is:unread" has:attachment"#).is_empty());
    }
}

#[test]
fn repeated_date_bounds_keep_the_tightest_interval() {
    let start = date("2026-01-02").unwrap();
    let end = date("2026-01-03").unwrap();
    for query in [
        "since:2026-01-02 after:2026-01-01 before:2026-01-03 before:2026-01-04",
        "before:2026-01-04 before:2026-01-03 after:2026-01-01 since:2026-01-02",
        "date:2026-01-02 date:2026-01-02",
    ] {
        let filter = Filter::parse(query).unwrap();
        assert_eq!(filter.after, Some(start), "{query}");
        assert_eq!(filter.before, Some(end), "{query}");
    }
}

#[test]
fn combined_dates_constrain_results_and_excerpts_across_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &[13; 32]).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../../fixtures/accounts.json")).unwrap();
    let start = date("2026-01-02").unwrap();
    for account in accounts {
        let id = account.id.clone();
        store.register(account).unwrap();
        // Both accounts reuse the thread and message IDs. Only work has
        // an attachment on the requested day.
        let mail = |uid: &str, at| Message {
            account_id: id.clone(),
            thread_id: "quote".into(),
            id: uid.into(),
            internet_id: format!("{uid}@example.test"),
            from: "maya@example.test".into(),
            to: vec!["warehouse@example.test".into()],
            folder: "inbox".into(),
            at,
            attachments: vec![Attachment {
                name: "quote.txt".into(),
                mime: "text/plain".into(),
                data: "MQ==".into(),
            }],
            ..Default::default()
        };
        let mut target = mail("target", start);
        if id != "work" {
            target.attachments.clear();
        }
        let mut other = mail("other", start);
        other.thread_id = "other".into();
        other.to = vec!["sales@example.test".into()];
        let page = Page {
            messages: vec![
                mail("early", start - 1),
                target,
                other,
                mail("late", start + 86_400),
            ],
            ..Default::default()
        };
        store.mailbox_mut(&id).unwrap().apply(&page, None).unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let search = |dates: &str| {
        let query = format!("from:maya to:warehouse has:attachment {dates}");
        pages
            .list(None, View::All, &query, 0, 0..10, Arc::default())
            .unwrap()
            .rows
    };
    let both = search("date:2026-01-03");
    assert_eq!(both.len(), 2);
    assert!(both.iter().all(|row| row.thread_id == "quote"));
    for dates in [
        "date:2026-01-02 before:2026-01-04",
        "date:2026-01-02 after:2026-01-01",
        "since:2026-01-01 before:2026-01-04 date:2026-01-02",
    ] {
        let rows = search(dates);
        assert_eq!(rows.len(), 1, "{dates}");
        assert_eq!(rows[0].account_id, "work");
        let hit = rows[0].search_match.as_ref().unwrap();
        assert!(hit.earlier);
        assert_eq!(hit.message_id, "target", "{dates}");
    }
    for dates in [
        "date:2026-01-02 date:2026-01-03",
        "before:2026-01-02 date:2026-01-02",
        "after:2026-01-03 date:2026-01-02",
    ] {
        assert!(search(dates).is_empty(), "{dates}");
    }
}

fn live_boxes(dir: &tempfile::TempDir) -> Store {
    let mut store = Store::open(dir.path(), &[91; 32]).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../../fixtures/accounts.json")).unwrap();
    for mut account in accounts {
        account.sample = false;
        store.register(account).unwrap();
    }
    store
}

fn header(account: &str, uid: &str, tid: &str, at: i64) -> Message {
    Message {
        account_id: account.into(),
        id: uid.into(),
        thread_id: tid.into(),
        internet_id: format!("{uid}@example.test"),
        at,
        revision: "17".into(),
        from: "maya@example.test".into(),
        to: vec!["sales@example.test".into()],
        folder: "archive".into(),
        subject: "Filing reminder".into(),
        labels: vec!["spoke:body-unavailable".into(), "Accounts".into()],
        ..Default::default()
    }
}

fn missing_page(messages: Vec<Message>) -> Page {
    Page {
        messages,
        ..Default::default()
    }
}

fn checkpoint(query: &str) -> String {
    serde_json::json!({"query":query, "limited":true,"next":null, "hits":1}).to_string()
}

#[test]
fn partial_sync_finds_older_renewals_in_all_with_mailbox_local_labels() {
    use crate::rules::{Rule, RulesCommand};

    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let rule = Rule {
        label: "Billing".into(),
        enabled: true,
        subject: Some("Filing".into()),
        ..Default::default()
    };
    store
        .mailbox("work")
        .unwrap()
        .rules(RulesCommand::Save { rule }, 0)
        .unwrap();

    // Both mailboxes reuse the same IDs. Inbox replies arrive before backfill.
    for id in ["work", "personal"] {
        let mailbox = store.mailbox_mut(id).unwrap();
        let mut replies = Vec::new();
        let mut notices = Vec::new();
        for folder in ["archive", "spam"] {
            let mut reply = header(id, &format!("reply-{folder}"), folder, 20);
            reply.labels.clear();
            reply.folder = "inbox".into();
            reply.subject = "Confirmed".into();
            replies.push(reply);
            let mut notice = header(id, &format!("notice-{folder}"), folder, 10);
            notice.labels.clear();
            notice.folder = folder.into();
            notice.body = format!("Renewal for {id}");
            notices.push(notice);
        }
        mailbox
            .apply_sync(&missing_page(replies), "1", false)
            .unwrap();
        mailbox
            .apply_sync(&missing_page(notices), "2", false)
            .unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let search = |account: Option<&str>, query: &str| {
        let result = pages
            .list(account, View::All, query, 0, 0..10, Arc::default())
            .unwrap();
        assert!(result.incomplete);
        result.rows
    };
    let all = search(None, "renewal");
    assert_eq!(all.len(), 4);
    for row in all {
        let hit = row.search_match.unwrap();
        assert!(hit.earlier);
        assert_eq!(hit.folder, row.thread_id);
        assert_eq!(hit.text, format!("Renewal for {}", row.account_id));
    }
    let labeled = "renewal label:billing";
    assert!(search(Some("personal"), labeled).is_empty());
    assert!(search(None, "confirmed label:billing").is_empty());
    assert_eq!(search(None, labeled).len(), 2);
    for folder in ["archive", "spam"] {
        let rows = search(None, &format!("{labeled} in:{folder}"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "work");
        let hit = rows[0].search_match.as_ref().unwrap();
        assert_eq!(hit.message_id, format!("notice-{folder}"));
    }
}

#[test]
fn legacy_previews_follow_the_newest_message_and_the_matching_message_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let m = store.mailbox_mut("work").unwrap();
    let mut older = header("work", "older", "print", 10);
    older.labels.clear();
    older.starred = true;
    let quote = "The old estimate was $800.";
    older.body = format!("{quote}\nThe revised estimate is $650.");
    older.body_runs.push(spoke_model::BodyRun {
        start: 0,
        length: quote.encode_utf16().count() as u32,
        style: 16,
    });
    let mut latest = header("work", "latest", "print", 20);
    latest.labels.clear();
    latest.folder = "inbox".into();
    latest.body = "Hi Alex,\n\nThe order is confirmed.".into();
    m.apply(&missing_page(vec![older, latest]), None).unwrap();
    let before = [m.message("older").unwrap(), m.message("latest").unwrap()];
    let cached = |m: &Mailbox, uid: &str| -> (String, i64) {
        m.db.query_row(
            "SELECT preview,preview_version FROM messages WHERE uid=?1",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(cached(m, "latest"), ("The order is confirmed.".into(), 1));
    m.db.execute_batch(
        "DROP TRIGGER invalidate_preview;
         ALTER TABLE messages DROP COLUMN preview_version;
         UPDATE messages SET preview='Outdated';",
    )
    .unwrap();
    drop(store);

    for _ in 0..2 {
        let mut store = Store::open(dir.path(), &[91; 32]).unwrap();
        let readers = store.inbox_readers().unwrap();
        let pages = readers.pages().unwrap();
        let run = |query: &str| {
            let mut rows = pages
                .list(Some("work"), View::Inbox, query, 100, 0..10, Arc::default())
                .unwrap()
                .rows;
            assert_eq!(rows.len(), 1);
            let row = rows.pop().unwrap();
            assert_eq!(row.preview, "The order is confirmed.");
            row.search_match
        };
        assert!(run("").is_none());
        let hit = run("is:starred").unwrap();
        assert_eq!(hit.message_id, "older");
        assert!(hit.earlier && hit.highlights.is_empty());
        assert_eq!(hit.text, "The revised estimate is $650.");
        let hit = run("revised").unwrap();
        assert_eq!(hit.message_id, "older");
        assert!(!hit.highlights.is_empty());
        let m = store.mailbox("work").unwrap();
        for message in &before {
            assert_eq!(cached(m, &message.id), ("Outdated".into(), 0));
            assert_eq!(m.message(&message.id).unwrap(), *message);
        }
    }

    let mut store = Store::open(dir.path(), &[91; 32]).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(&missing_page(vec![before[1].clone()]), None)
        .unwrap();
    assert_eq!(cached(m, "latest"), ("The order is confirmed.".into(), 1));
    assert_eq!(cached(m, "older"), ("Outdated".into(), 0));
    // An earlier binary can update the same row without knowing about
    // preview_version. On return, don't trust the leftover stamp.
    m.db.execute(
        "UPDATE messages SET preview='Outdated again' WHERE uid='latest'",
        [],
    )
    .unwrap();
    assert_eq!(cached(m, "latest").1, 0);
    drop(store);
    let mut store = Store::open(dir.path(), &[91; 32]).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let rows = m.list(View::Inbox, "", 100, 1, Arc::default()).unwrap();
    assert_eq!(rows[0].preview, "The order is confirmed.");
    // Updating an existing row must set its stamp even for an empty preview.
    let mut empty = before[1].clone();
    empty.revision.push('2');
    empty.body.clear();
    m.apply(&missing_page(vec![empty]), None).unwrap();
    assert_eq!(cached(m, "latest"), ("".into(), 1));
    let rows = m.list(View::Inbox, "", 100, 1, Arc::default()).unwrap();
    assert_eq!(rows[0].preview, "");
}

#[test]
fn a_provider_match_cannot_relax_local_filters_or_cross_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let readers = store.inbox_readers().unwrap();
    let run = |query: &str| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, query, 0, 0..20, Arc::default())
            .unwrap()
            .rows
    };
    let at = date("2026-01-02").unwrap();
    let query = "from:maya to:sales filing renewal label:Accounts in:archive date:2026-01-02";
    for (id, q) in [("work", query), ("personal", "membership")] {
        store
            .mailbox_mut(id)
            .unwrap()
            .apply_search(
                &missing_page(vec![header(id, "same", "filing", at)]),
                &checkpoint(q),
                false,
            )
            .unwrap();
    }
    let rows = run(query);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].account_id, "work");
    assert_eq!(
        rows[0].search_match.as_ref().unwrap().text,
        "Outlook match · Message text unavailable"
    );
    assert_eq!(run("membership")[0].account_id, "personal");
    assert!(run("renewal").is_empty());
    for q in [
        "from:sam renewal",
        "to:finance renewal",
        "subject:wrong renewal",
        "renewal is:starred",
        "renewal is:unread",
        "from:sam has:attachment renewal",
        "renewal label:Expenses",
        "date:2026-01-03 renewal",
        "renewal in:sent",
        r"renewal literal\skipped",
        "subject:renewal",
        "filename:renewal.pdf to:finance",
        "filename:renewal.pdf label:Expenses",
        "filename:renewal.pdf in:sent",
        r"filename:renewal\skipped.pdf",
        "filename:renewal.pdf subject:wrong",
        "filename:renewal.pdf date:2026-01-03",
    ] {
        store
            .mailbox_mut("work")
            .unwrap()
            .apply_search(
                &missing_page(vec![header("work", "same", "filing", at)]),
                &checkpoint(q),
                false,
            )
            .unwrap();
        assert!(run(q).is_empty(), "{q}");
    }
    assert_eq!(run("membership")[0].account_id, "personal");
}

#[test]
fn missing_attachment_details_are_provisional_only_for_the_current_provider_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let readers = store.inbox_readers().unwrap();
    let run = |query: &str| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, query, 0, 0..20, Arc::default())
            .unwrap()
    };
    let work = store.mailbox_mut("work").unwrap();
    let at = date("2026-01-02").unwrap();
    let message = header("work", "notice", "filing", at);
    for query in [
        "has:attachment",
        "has:attachment renewal",
        "filename:renewal.pdf",
        "from:maya filename:renewal.pdf label:Accounts in:archive date:2026-01-02",
    ] {
        work.apply_search(
            &missing_page(vec![message.clone()]),
            &checkpoint(query),
            false,
        )
        .unwrap();
        let results = run(query);
        assert!(results.incomplete);
        assert_eq!(results.rows.len(), 1, "{query}");
        let row = &results.rows[0];
        assert_eq!(row.account_id, "work");
        assert_eq!(row.thread_id, "filing");
        let hit = row.search_match.as_ref().unwrap();
        assert_eq!(hit.field, MatchField::Provider);
        assert_eq!(hit.text, "Outlook match · Attachment details unavailable");
        assert!(hit.highlights.is_empty());
        assert!(run("filename:other.pdf").rows.is_empty());
    }
    // A fully loaded message rules out this provider-only match.
    let mut complete = message.clone();
    complete.labels.clear();
    complete.body = "See the updated dates below.".into();
    work.apply(&missing_page(vec![complete]), None).unwrap();
    assert!(
        run("from:maya filename:renewal.pdf label:Accounts in:archive date:2026-01-02")
            .rows
            .is_empty()
    );
    let mut next = message;
    next.revision = "22".into();
    work.apply_search(
        &missing_page(vec![next]),
        &checkpoint("has:attachment"),
        false,
    )
    .unwrap();
    assert!(run("has:attachment").rows.is_empty());
}

#[test]
fn provider_hits_page_once_per_thread_and_retire_on_revision_or_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let readers = store.inbox_readers().unwrap();
    let run = |range| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, "renewal", 0, range, Arc::default())
            .unwrap()
    };
    let m = store.mailbox_mut("work").unwrap();
    let page = missing_page;
    let mut confirmed = header("work", "local", "third", 15);
    confirmed.body = "Renewal on Friday".into();
    confirmed.labels.clear();
    let mut newer = header("work", "new", "first", 50);
    newer.labels.clear();
    newer.body = "I will check.".into();
    m.apply(&page(vec![confirmed, newer]), None).unwrap();
    let cursor = checkpoint("renewal");
    let mut old = header("work", "old", "first", 10);
    m.apply_search(
        &page(vec![old.clone(), header("work", "a", "third", 20)]),
        &cursor,
        false,
    )
    .unwrap();
    let second = header("work", "second", "second", 30);
    m.apply_search(
        &page(vec![second.clone(), header("work", "b", "second", 25)]),
        &cursor,
        true,
    )
    .unwrap();
    m.db.execute(
        "UPDATE messages SET preview='Outdated',preview_version=0 WHERE uid='new'",
        [],
    )
    .unwrap();
    let first = run(0..1);
    assert!(first.more);
    assert_eq!(first.rows[0].preview, "I will check.");
    let hit = first.rows[0].search_match.as_ref().unwrap();
    assert_eq!(hit.message_id, "old");
    assert!(hit.earlier);
    let tail = run(1..3);
    assert!(!tail.more);
    assert_eq!(tail.rows.len(), 2);
    assert_eq!(
        tail.rows[0].search_match.as_ref().unwrap().message_id,
        "second"
    );
    assert_eq!(
        tail.rows[1].search_match.as_ref().unwrap().message_id,
        "local"
    );
    assert_eq!(
        tail.rows[1].search_match.as_ref().unwrap().field,
        MatchField::Body
    );
    let invalid = header("personal", "collision", "other", 80);
    assert!(
        m.apply_search(&page(vec![invalid]), &cursor, false)
            .is_err()
    );
    assert_eq!(run(0..10).rows.len(), 3);
    old.revision = "18".into();
    old.starred = true;
    m.apply(&page(vec![old.clone()]), None).unwrap();
    assert_eq!(run(0..10).rows.len(), 3);
    old.revision = "19".into();
    old.internet_id = "replacement@example.test".into();
    m.apply(&page(vec![old]), None).unwrap();
    assert_eq!(run(0..10).rows.len(), 2);
    let mut resolved = second.clone();
    resolved.labels.clear();
    resolved.body = "No other references".into();
    m.apply(
        &Page {
            messages: vec![resolved],
            removed: vec!["b".into()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(run(0..10).rows.len(), 1);
    // Falling back to headers later must not restore the old provider hit.
    m.apply(&page(vec![second.clone()]), None).unwrap();
    assert_eq!(run(0..10).rows.len(), 1);
    // A header-only search refresh can preserve a full cached body. It
    // cannot turn that nonmatching body into an unavailable passage.
    m.apply_search(&page(vec![second]), &cursor, false).unwrap();
    assert_eq!(run(0..10).rows.len(), 1);
}

#[test]
fn provider_matches_do_not_replace_an_empty_body_or_erase_cached_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let readers = store.inbox_readers().unwrap();
    let run = |query: &str| {
        readers
            .pages()
            .unwrap()
            .list(None, View::All, query, 0, 0..20, Arc::default())
            .unwrap()
            .rows
    };
    let work = store.mailbox_mut("work").unwrap();
    let attachment = Attachment {
        name: "renewal.pdf".into(),
        mime: "application/pdf".into(),
        data: "YWJj".into(),
    };
    let file = header("work", "file", "with-file", 14);
    let blank = header("work", "empty", "blank", 13);
    let mut full = vec![file.clone(), blank.clone()];
    for v in &mut full {
        v.labels.clear();
    }
    full[0].attachments.push(attachment.clone());
    work.apply(&missing_page(full), None).unwrap();
    for rev in ["18", "19"] {
        let mut pending = vec![file.clone(), blank.clone()];
        for v in &mut pending {
            v.revision = rev.into();
        }
        work.apply_search(&missing_page(pending), &checkpoint("paperwork"), false)
            .unwrap();
        assert_eq!(work.attachment("file", 0).unwrap(), attachment);
        assert!(run("paperwork").is_empty());
        let named = run("filename:renewal");
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].thread_id, "with-file");
    }
    // A changed identity must forget both the previous file and the fact
    // that Spoke once had complete content under this ID.
    let mut other = file;
    other.internet_id = "different@example.test".into();
    other.revision = "20".into();
    work.apply_search(&missing_page(vec![other]), &checkpoint("paperwork"), false)
        .unwrap();
    assert!(run("filename:renewal").is_empty());
    assert_eq!(
        run("paperwork")[0].search_match.as_ref().unwrap().field,
        MatchField::Provider
    );
}
