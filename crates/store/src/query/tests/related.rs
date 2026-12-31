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

#[test]
fn shorter_search_only_offers_a_real_local_hit_without_dropping_filters() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail("work", "credits", "Photo credit spelling", 1),
                mail("work", "credits", "Design revisions", 2),
                mail("work", "delivery", "Order shipped", 3),
                mail("work", "other", &format!("{} details", "a".repeat(41)), 4),
            ]),
            None,
        )
        .unwrap();
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let search = |id: Option<&str>, q: &str, offset| {
        pages
            .list(id, View::All, q, 0, offset..offset + 1, Arc::default())
            .unwrap()
    };
    for query in [
        "IS:RELATED Photo credit corrections",
        "Photo corrections credit is:related",
        "is:related corrections Photo credit",
    ] {
        let page = search(Some("work"), query, 0);
        assert!(page.rows.is_empty() && !page.more && !page.can_try_related);
        assert_eq!(page.shorter_query.as_deref(), Some("Photo credit"));
        assert!(search(Some("personal"), query, 0).shorter_query.is_none());
        assert!(search(None, query, 1).shorter_query.is_none());
        let hit = search(None, page.shorter_query.as_ref().unwrap(), 0);
        assert_eq!(hit.rows[0].thread_id, "credits");
    }
    for query in [
        "photo credit corrections",
        "is:related photo credit spelling",
        "is:related photo design corrections",
        "is:related photo credit 2026",
        "is:related photo credit from:someone",
        "is:related photo credit is:starred",
        "is:related photo credit corrections is:related",
        "is:related photo credit -copy",
        r#"is:related "photo" credit corrections"#,
        "is:related photo missing",
        "is:related photo credit spelling design revisions missing",
        &format!("is:related {} details more", "a".repeat(41)),
    ] {
        assert!(search(None, query, 0).shorter_query.is_none(), "{query}");
    }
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

fn related_ids(mailbox: &Mailbox, words: &str) -> Vec<String> {
    mailbox
        .list(
            View::All,
            &format!("is:related {words}"),
            0,
            20,
            Arc::default(),
        )
        .unwrap()
        .into_iter()
        .filter(|r| r.related)
        .map(|r| r.thread_id)
        .collect()
}

#[test]
fn mail_context_only_broadens_unquoted_words_in_the_same_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail("work", "hold", "Library: Your hold is ready for pickup", 8),
                mail("work", "overdue", "Library: an item is overdue", 7),
                mail("work", "orders", "Your order is ready for pickup", 6),
                mail("work", "travel", "Here are your train tickets", 5),
                mail("work", "help", "We opened a support ticket", 4),
                mail(
                    "work",
                    "filing",
                    "Your company's annual filing is due for renewal",
                    3,
                ),
                mail("work", "letter", "Read our annual report", 2),
                mail("work", "split", "Directions to the library", 1),
                mail("work", "split", "Your hold is ready", 2),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |words| related_ids(mailbox, words);
    assert_eq!(find("LIBRARY books"), ["hold", "overdue"]);
    assert_eq!(find("library loan"), ["hold", "overdue"]);
    assert_eq!(find("library due"), ["overdue"]);
    assert_eq!(find("booking Rail"), ["travel"]);
    assert_eq!(find("business registration"), ["filing"]);
    for query in [
        "book",
        r#""library" book"#,
        r#"library "book""#,
        "from:maya book",
        "booking",
        "booking help",
        "registration",
        "business",
        "business registration 2025",
    ] {
        assert!(find(query).is_empty(), "{query}");
    }
}

#[test]
fn pickups_and_appointments_require_evidence_for_each_search_word() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail(
                    "work",
                    "counter",
                    "Your order is ready to collect at the counter.",
                    11,
                ),
                mail("work", "dispatch", "We shipped your order today.", 10),
                mail(
                    "work",
                    "cart",
                    "Pick up where you left off and complete your order.",
                    15,
                ),
                mail("work", "curbside", "Your order is ready to pick up.", 14),
                mail(
                    "work",
                    "chat",
                    "Our team has moved to Slack. Meeting notes attached.",
                    13,
                ),
                mail(
                    "work",
                    "relocated",
                    "We've moved offices. Team meeting Friday.",
                    12,
                ),
                mail("work", "delivery", "Your bag is ready to collect.", 9),
                mail(
                    "work",
                    "service",
                    "Watch ready for collection. We replaced the battery.",
                    8,
                ),
                mail("work", "sale", "Your new watch is ready for pickup.", 7),
                mail(
                    "work",
                    "parts",
                    "The watch has a replacement battery for sale.",
                    6,
                ),
                mail(
                    "work",
                    "boiler",
                    "The boiler repair is booked for Friday morning.",
                    5,
                ),
                mail(
                    "work",
                    "boiler-ad",
                    "Our service department offers boiler repair.",
                    4,
                ),
                mail(
                    "work",
                    "calendar",
                    "We've moved the team meeting from two to three.",
                    3,
                ),
                mail(
                    "work",
                    "office",
                    "Our team moved desks. The meeting is still at two.",
                    2,
                ),
                mail("work", "split", "We replaced the battery in the watch.", 1),
                mail("work", "split", "Your watch is ready for pickup.", 2),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |words| related_ids(mailbox, words);
    assert_eq!(find("order pickup"), ["curbside", "counter"]);
    assert_eq!(find("watch repair pickup"), ["service"]);
    assert_eq!(find("boiler repair appointment"), ["boiler"]);
    assert_eq!(find("rescheduled team meeting"), ["calendar"]);
    for words in [
        "watch repair pickup London",
        "watch repair pickup 214",
        r#"watch "repair" pickup"#,
        r#"watch repair "pickup""#,
        "subject:watch repair pickup",
        "from:pickup watch repair",
        "watch repair",
    ] {
        assert!(find(words).is_empty(), "{words}");
    }
}

#[test]
fn related_results_keep_the_topic_when_looking_for_directions_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail("work", "access", "Please use the west entrance.", 7),
                mail("work", "fee", "The entrance fee has changed.", 6),
                mail("work", "parking", "Please use the parking garage.", 5),
                mail(
                    "work",
                    "design",
                    "Brochure for review https://print.example/proof",
                    4,
                ),
                mail(
                    "work",
                    "unrelated",
                    "Buy a brochure https://shop.example/sale",
                    3,
                ),
                mail("work", "preview", "Brochure preview attached.", 2),
                mail(
                    "work",
                    "minutes",
                    "Budget meeting minutes attached. Unsubscribe: https://news.example",
                    8,
                ),
                mail(
                    "work",
                    "event",
                    "Saturday clothing exchange at the town hall.",
                    1,
                ),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |words| related_ids(mailbox, words);
    assert_eq!(find("which entrance"), ["access"]);
    assert_eq!(find("brochure preview links"), ["design"]);
    assert_eq!(find("clothing swap"), ["event"]);
    assert!(find("budget meeting link").is_empty());
    assert!(find(r#""which" entrance"#).is_empty());
    assert!(find("which from:entrance").is_empty());
    assert!(find("links").is_empty());
}

#[test]
fn a_meal_invitation_needs_a_day_and_signs_of_participation() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail(
                    "work",
                    "potluck",
                    "Saturday supper at the lodge. I'll bring tea. Please RSVP.",
                    6,
                ),
                mail(
                    "work",
                    "friends",
                    "I’m bringing dessert to the Sunday supper.",
                    5,
                ),
                mail(
                    "work",
                    "menu",
                    "Sunday dinner recipes. Sign up for emails.",
                    4,
                ),
                mail(
                    "work",
                    "midweek",
                    "Can you bring fruit to Wednesday's supper?",
                    3,
                ),
                mail("work", "other", "Sunday yoga. Please RSVP.", 2),
                mail("work", "separate", "Sunday brunch specials.", 1),
                mail("work", "separate", "Please RSVP.", 0),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |q| related_ids(mailbox, q);
    assert_eq!(find("weekend dinner invite"), ["potluck", "friends"]);
    assert_eq!(find("saturday dinner invitation"), ["potluck"]);
    assert!(find("weekend brunch invite").is_empty());
    assert!(find(r#""weekend" dinner invite"#).is_empty());
    assert!(find("weekend yoga invite").is_empty());
    assert!(find("weekend").is_empty());
}

#[test]
fn guest_directions_and_parcel_pickups_require_the_right_context() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail(
                    "work",
                    "tour",
                    "Your guest badge for the press room. Please check in at reception.",
                    8,
                ),
                mail(
                    "work",
                    "studio",
                    "Report to the east lobby for a guest pass to the print room.",
                    7,
                ),
                mail(
                    "work",
                    "notice",
                    "Print room guest pass fees have increased.",
                    6,
                ),
                mail(
                    "work",
                    "parking",
                    "Guest pass for parking. Check in at the gate.",
                    5,
                ),
                mail(
                    "work",
                    "safety",
                    "The print room now requires staff to check in.",
                    4,
                ),
                mail(
                    "work",
                    "counter",
                    "Your parcel is ready to collect at the counter.",
                    3,
                ),
                mail("work", "door", "Your package is out for delivery.", 2),
                mail("work", "library", "The books are ready for collection.", 1),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |q| related_ids(mailbox, q);
    assert_eq!(find("pressroom visitor instructions"), ["tour", "studio"]);
    assert_eq!(find("parking visitor directions"), ["parking"]);
    assert!(find("pressroom").is_empty());
    assert!(find("directions").is_empty());
    assert!(find(r#"pressroom "visitor" instructions"#).is_empty());
    assert_eq!(find("package pickup"), ["counter"]);
    assert_eq!(find("parcel collection"), ["counter"]);
    assert!(find("pickup").is_empty());
}

#[test]
fn related_search_finds_boarding_passes_and_amended_invoices() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail("work", "pass", "Your boarding pass and ticket receipt", 3),
                mail("work", "amendment", "Amended invoice", 2),
                mail("work", "original", "Invoice", 1),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    assert_eq!(related_ids(mailbox, "flight ticket"), ["pass"]);
    assert_eq!(related_ids(mailbox, "corrected invoices"), ["amendment"]);
}

#[test]
fn related_search_requires_a_matching_subject_as_well_as_the_requested_task() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    store
        .mailbox_mut("work")
        .unwrap()
        .apply(
            &missing_page(vec![
                mail(
                    "work",
                    "registry",
                    "Registry notice: annual filing due soon",
                    15,
                ),
                mail("work", "gifts", "Wedding registry: register for gifts", 14),
                mail("work", "footer", "Contoso Ltd, a registered company", 13),
                mail(
                    "work",
                    "guide",
                    "Train new staff before closing this support ticket",
                    12,
                ),
                mail(
                    "work",
                    "support",
                    "We received your support ticket. Allow two business days.",
                    11,
                ),
                mail("work", "code", "Rails upgrade ticket", 10),
                mail("work", "class", "Training tickets are on sale", 9),
                mail("work", "party", "Wedding weekend itinerary", 8),
                mail(
                    "work",
                    "finance",
                    "Bankruptcy filing hits small business lenders",
                    7,
                ),
                mail("work", "tax", "Renew your plan. Tax filing tips inside.", 6),
                mail("work", "compliance", "Your LLC annual report is due", 5),
                mail("work", "transit", "Your bus tickets", 4),
                mail("work", "trip", "Rail reservations confirmed", 3),
                mail("work", "return", "Here is your train ticket", 2),
                mail("work", "offer", "Updated quote: USD 650", 1),
            ]),
            None,
        )
        .unwrap();
    let mailbox = store.mailbox("work").unwrap();
    let find = |words| related_ids(mailbox, words);
    assert_eq!(find("bus booking"), ["transit"]);
    assert_eq!(find("rail booking"), ["trip", "return"]);
    assert_eq!(find("railroad bookings"), ["trip", "return"]);
    assert_eq!(find("trains booking"), ["trip", "return"]);
    assert_eq!(find("train booking"), ["trip", "return"]);
    assert_eq!(find("train ticket"), ["trip"]);
    assert!(find("flight booking").is_empty());
    assert_eq!(find("business registration"), ["registry", "compliance"]);
    assert!(find("renew registration").is_empty());
    assert_eq!(find("revised price"), ["offer"]);
    assert!(find("bus ticket").is_empty());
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
