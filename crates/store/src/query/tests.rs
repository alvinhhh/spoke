use super::*;
use spoke_model::{Attachment, Message, Page};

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
