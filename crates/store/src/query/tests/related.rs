use super::*;

#[test]
fn empty_search_offers_a_second_try_only_for_expandable_words() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail("work", "shipping", "Your order has shipped", 1),
                mail("work", "password", "Password reset confirmation", 2),
                mail("work", "check-in", "Can we check in tomorrow?", 3),
            ]),
            None,
        )
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let search = |q: &str, offset| {
        pages
            .list(None, View::All, q, 0, offset..offset + 1, Arc::default())
            .unwrap()
    };
    assert!(search("package", 0).can_try_related);
    assert!(!search("package", 1).can_try_related);
    assert!(!search(&format!("package {}", "x".repeat(2040)), 0).can_try_related);
    let page = search("is:related package", 0);
    assert!(!page.can_try_related);
    assert_eq!(page.rows[0].thread_id, "shipping");
    assert!(page.rows[0].related && !page.more);
    assert!(search("is:related hotel", 0).rows.is_empty());
    assert!(search("is:related receipt", 0).rows.is_empty());
}

fn mail(account: &str, tid: &str, body: &str, at: i64) -> Message {
    Message {
        id: format!("{tid}-{at}"),
        internet_id: format!("{account}-{tid}-{at}@example.test"),
        body: body.into(),
        subject: "Confirmation".into(),
        labels: vec![],
        unread: true,
        ..header(account, tid, tid, at)
    }
}

#[test]
fn exact_results_win_globally_and_each_conversation_appears_once_across_pages() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let query = "is:related flight receipts";
    for (account, messages) in [
        (
            "work",
            vec![
                mail("work", "shared", "✈️ Your airline booking confirmation", 60),
                mail("work", "two", "Boarding pass and invoice", 40),
                mail("work", "two", "Here are the revised times.", 50),
                mail("work", "three", "Flight receipts", 10),
                mail("work", "three", "Airline invoice", 20),
                mail("work", "four", "Password reset confirmation", 90),
            ],
        ),
        (
            "personal",
            vec![
                mail("personal", "shared", "Flight receipts for March", 30),
                mail("personal", "five", "Your airfare invoice", 70),
            ],
        ),
    ] {
        store
            .mailbox_mut(account)
            .unwrap()
            .apply(&missing_page(messages), None)
            .unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let search = |account, text: &str, page| {
        pages
            .list(account, View::Inbox, text, 0, page, Arc::default())
            .unwrap()
    };
    let results = search(None, query, 0..10);
    assert!(!results.more);
    let rows = results.rows;
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (r.account_id.as_str(), r.thread_id.as_str(), r.related))
        .collect();
    assert_eq!(
        keys,
        [
            ("personal", "shared", false),
            ("work", "three", false),
            ("personal", "five", true),
            ("work", "shared", true),
            ("work", "two", true)
        ]
    );
    assert_eq!(search(None, "flight receipts", 0..10).rows, rows[..2]);
    for start in 0..=rows.len() {
        for size in 1..=4 {
            let page = search(None, query, start..start + size);
            assert_eq!(page.more, start + size < rows.len());
            assert_eq!(page.rows, rows[start..(start + size).min(rows.len())]);
        }
    }
    let hit = rows[4].search_match.as_ref().unwrap();
    assert!(hit.earlier);
    assert_eq!(hit.message_id, "two-40");
    assert_eq!(hit.text, "Boarding pass and invoice");
    assert_eq!(
        hit.body_range,
        Some(MatchRange {
            start: 0,
            length: 13
        })
    );
    assert_eq!(
        rows[1].search_match.as_ref().unwrap().message_id,
        "three-10"
    );
    let work = search(Some("work"), query, 0..10);
    assert_eq!(
        work.rows,
        [rows[1].clone(), rows[3].clone(), rows[4].clone()]
    );
    assert_eq!(
        store
            .mailbox("work")
            .unwrap()
            .list(View::Inbox, query, 0, 2, Arc::default())
            .unwrap()
            .iter()
            .map(|r| r.thread_id.as_str())
            .collect::<Vec<_>>(),
        ["three", "shared"]
    );
}

#[test]
fn expanded_terms_are_whole_content_words_and_filters_must_match_the_same_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let start = date("2026-01-02").unwrap();
    let note = |tid, text, after| mail("work", tid, text, start + after);
    let mut wrong = note("wrong", "Dental visit 380", 1);
    wrong.from = "kira@example.test".into();
    let mut split = note("split", "Dental visit 380", 1);
    split.unread = false;
    let mut name = note("name", "Visit 380", 2);
    name.from = "dental@example.test".into();
    let mut filename = note("file", "Visit 380", 3);
    filename.attachments = vec![Attachment {
        name: "dental.pdf".into(),
        mime: "application/pdf".into(),
        data: "MQ==".into(),
    }];
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                note("result", "🪥 Dental visit 380", 0),
                note("prefix", "Dentally visit 380", 1),
                note("date", "Dental visit 380", -1),
                note("id", "Dental visit 410", 2),
                note("split", "Visit 380", 2),
                wrong,
                split,
                name,
                filename,
            ]),
            None,
        )
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let find = |terms: &str| {
        pages
            .list(Some("work"), View::All, terms, 0, 0..20, Arc::default())
            .unwrap()
            .rows
    };
    let terms = r#"IS:RELATED from:"maya" date:2026-01-02 is:unread dentist "visit" 380"#;
    let rows = find(terms);
    assert_eq!(
        rows.iter()
            .map(|r| r.thread_id.as_str())
            .collect::<Vec<_>>(),
        ["file", "result"]
    );
    assert!(rows.iter().all(|r| r.related));
    assert_eq!(
        rows[0].search_match.as_ref().unwrap().field,
        MatchField::Filename
    );
    let hit = rows[1].search_match.as_ref().unwrap();
    assert_eq!(hit.field, MatchField::Body);
    assert_eq!(
        hit.highlights,
        [MatchRange {
            start: 3,
            length: 6
        }]
    );
    assert_eq!(
        hit.body_range,
        Some(MatchRange {
            start: 3,
            length: 6
        })
    );
    for query in [
        r#"is:related "dentist""#,
        "is:related subject:dentist",
        "is:related from:dentist",
        "is:related file:dentist",
        "is:related dentist from:dental",
        "is:related dentist 710",
        "is:related dentist in:inbox",
        "dentist",
        r#""is:related" dentist"#,
    ] {
        assert!(find(query).is_empty(), "{query}");
    }
    assert_eq!(find("is:related dentist has:attachment").len(), 1);
    assert_eq!(find("is:related dentist").len(), 6);
    assert_eq!(find("is:related"), find(""));
    assert!(matches!(
        pages.list(
            None,
            View::All,
            terms,
            0,
            0..20,
            Arc::new(AtomicBool::new(true))
        ),
        Err(Error::Cancelled)
    ));
}
