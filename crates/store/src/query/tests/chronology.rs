use super::*;

#[test]
fn broad_search_keeps_tied_threads_beyond_the_recent_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let mail = |tid: &str, at, body: &str| {
        let id = format!("{tid}-{at}");
        Message {
            subject: "Update".into(),
            labels: vec![],
            body: body.into(),
            ..header("work", &id, tid, at)
        }
    };

    // The first 512 hits belong to just two threads. Their nonmatching
    // replies set the display order, opposite to their last matching dates.
    let mut messages = vec![mail("west", 3000, "Confirmed")];
    for at in 1..=512 {
        let tid = if at % 2 == 0 { "east" } else { "west" };
        messages.push(mail(tid, at, "Orchard invoice"));
    }
    // Two active threads and 509 misses put a, b and c at positions
    // 512–514. Insert the tied hits out of order, interleaved with newer mail.
    messages.push(mail("c", 1000, "Orchard invoice"));
    for i in 0..509 {
        messages.push(mail(&format!("other-{i}"), 1100 + i, "Unrelated"));
    }
    messages.extend([
        mail("b", 1000, "Orchard invoice"),
        mail("east", 2000, "Confirmed"),
        mail("a", 1000, "Orchard invoice"),
    ]);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(&missing_page(messages), None)
        .unwrap();

    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    for (range, expected, more) in [
        (0..2, &["west", "east"][..], true),
        (0..3, &["west", "east", "a"][..], true),
        (0..4, &["west", "east", "a", "b"][..], true),
        (3..5, &["b", "c"][..], false),
    ] {
        for query in ["orchard", "orchard invoice", "is:related orchard invoices"] {
            let page = pages
                .list(
                    Some("work"),
                    View::All,
                    query,
                    0,
                    range.clone(),
                    Arc::default(),
                )
                .unwrap();
            let ids: Vec<_> = page.rows.iter().map(|row| row.thread_id.as_str()).collect();
            assert_eq!(ids, expected, "{query}, {range:?}");
            assert_eq!(page.more, more, "{query}, {range:?}");
            assert!(
                page.rows
                    .iter()
                    .all(|r| r.related == query.starts_with("is:related"))
            );
        }
    }

    // A 100-row page must keep the extra hit that enables the next page.
    let page = pages
        .list(Some("work"), View::All, "update", 0, 0..100, Arc::default())
        .unwrap();
    assert_eq!(page.rows.len(), 100);
    assert!(page.more);
    assert_eq!(page.rows[0].thread_id, "west");
    assert_eq!(page.rows[1].thread_id, "east");
    assert_eq!(page.rows[99].thread_id, "other-411");
}
