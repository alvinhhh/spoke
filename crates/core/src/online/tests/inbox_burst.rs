//! New Outlook mail arriving during an unfinished Inbox import.
use super::*;

// A next link with a cached last row may still lead to messages sharing
// its timestamp. Only a strictly older row proves we reached history.
fn history_row() -> Value {
    let mut old = mail("outside", DESK, "History", "From last month.");
    old.at = "2026-11-01T08:00:00Z";
    old.state()
}

#[test]
fn resumes_after_one_history_page_and_restart() {
    let known = mail("known", DESK, "Earlier note", "Yesterday.");
    let mut f = Fixture::new(&[INBOX], &[&known]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history")),
    )]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|sync| {
        sync.last_inbox_check = earlier;
        sync.inbox_checked_at = Some(earlier);
    });

    let mut items = Vec::new();
    for i in 0..20 {
        let name = format!("arrival{i:02}");
        let message = mail(&name, DESK, &name, "Today.");
        f.know(&message);
        let mut item = message.state();
        item["receivedDateTime"] = json!(format!("2026-12-02T08:{:02}:00Z", 59 - i));
        items.push(item);
    }
    items.push(known.state());
    items.push(history_row());
    let front = || get(listing(INBOX), partial(&items, skip(INBOX, "unrelated")));
    let history = |f: &Fixture| {
        f.mailbox(|m| {
            let sync = m.get::<SyncState>("sync").unwrap().unwrap();
            sync.streams[0].next.clone()
        })
    };

    f.expect([front()]);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.done();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    assert_eq!(history(&f), Some(skip(INBOX, "history")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 13);
    for i in 0..12 {
        assert_eq!(f.places(&format!("arrival{i:02}")), ["inbox"]);
    }

    f.expect([get(
        skip(INBOX, "history"),
        partial(&[], skip(INBOX, "older")),
    )]);
    f.sync().unwrap();
    f.done();
    f.restart();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    assert_eq!(
        f.server()
            .calls
            .iter()
            .filter(|c| c.path() == "mailFolders")
            .count(),
        1
    );
    // A due folder list still gets a turn between Inbox batches.
    f.tune(|sync| {
        let poll = Poll::Foreground(now());
        assert!(sync.check_head(poll));
        sync.discovered -= 7200;
        assert!(sync.discover_before(poll));
        assert!(!sync.check_head(poll));
        sync.discovered += 7200;
    });
    let start = f.server().calls.len();
    let before = now();
    f.expect([front()]);
    f.sync().unwrap();
    f.done();
    assert!((before..=now()).contains(&f.status()["inboxCheckedAt"].as_i64().unwrap()));
    assert_eq!(history(&f), Some(skip(INBOX, "older")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 21);
    let server = f.server();
    let fetched = server.calls[start..]
        .iter()
        .filter(|c| c.path().ends_with("/$value"))
        .count();
    assert_eq!(fetched, 8);
    for message in server.mail.values() {
        let body = format!("{}/$value", message.path());
        let requests = server.calls.iter().filter(|c| c.path() == body).count();
        assert_eq!(requests, 1, "{body}");
    }
}

#[test]
fn follows_its_own_next_link_without_moving_history() {
    let known = mail("known", DESK, "Before sleep", "Yesterday.");
    let mut f = Fixture::new(&[INBOX], &[&known]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "original")),
    )]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|sync| {
        sync.last_inbox_check = earlier;
        sync.inbox_checked_at = Some(earlier);
    });
    let arrivals: Vec<_> = (0..40)
        .map(|i| {
            let name = format!("wake{i:02}");
            let m = mail(&name, DESK, &name, "Today.");
            f.know(&m);
            m
        })
        .collect();
    let first: Vec<_> = arrivals[..32].iter().map(Mail::state).collect();
    let mut next: Vec<_> = arrivals[32..].iter().map(Mail::state).collect();
    next.push(known.state());
    next.push(history_row());
    for (i, count) in [12, 24, 32].into_iter().enumerate() {
        f.expect([get(listing(INBOX), partial(&first, skip(INBOX, "recent")))]);
        f.sync().unwrap();
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), count + 1);
        assert_eq!(f.status()["inboxCheckedAt"], earlier);
        let old = if i == 0 {
            "original".to_string()
        } else {
            format!("past{i}")
        };
        f.expect([get(
            skip(INBOX, &old),
            partial(&[], skip(INBOX, &format!("past{}", i + 1))),
        )]);
        f.sync().unwrap();
        f.done();
    }

    f.restart();
    // A continuation may describe a message before it was moved.
    f.expect(
        std::iter::once(get(
            skip(INBOX, "recent"),
            partial(&next, skip(INBOX, "ignore")),
        ))
        .chain(arrivals[32..].iter().map(|m| get(m.path(), m.state()))),
    );
    f.sync().unwrap();
    f.done();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 41);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    f.tune(|sync| {
        assert_eq!(sync.streams[0].next, Some(skip(INBOX, "past3")));
        assert!(sync.inbox_scan.is_none());
        assert_eq!(sync.inbox_head.first(), Some(&arrivals[0].id));
    });
}

fn arrival_rows(f: &Fixture) -> Vec<Value> {
    f.engine()
        .execute(Request::List {
            account_id: None,
            view: Some(View::Inbox),
            query: None,
            limit: None,
            offset: None,
        })
        .unwrap()["rows"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn tied_inbox_search_can_find_new_outlook_mail_before_the_delta() {
    let known = mail("known", DESK, "Already here", "Earlier.");
    let tied = mail("tied", DESK, "Filing renewal", "Just delivered.");
    let f = Fixture::new(&[INBOX], &[&known, &tied]);
    f.expect([
        holds(INBOX, &[&known]),
        get("messages", json!({"value":[tied.state()]})),
        news(INBOX, "1", &[tied.state()], "2"),
    ]);
    f.sync().unwrap();
    f.search("filing renewal").unwrap();
    let before = arrival_rows(&f);
    assert_eq!(before.len(), 2);
    assert_eq!(before[0]["at"], before[1]["at"]);
    f.sync().unwrap();
    f.done();
    let after = arrival_rows(&f);
    let found = |rows: &[Value]| {
        rows.iter()
            .find(|row| row["threadId"] == tied.thread)
            .unwrap()["inboxArrival"]
            .as_u64()
    };
    assert!(found(&before).is_some());
    assert_eq!(found(&before), found(&after));
}

#[test]
fn tied_inbox_search_during_the_first_outlook_import_is_history() {
    let known = mail("known", DESK, "Already listed", "Here.");
    let tied = mail("tied", DESK, "Filing renewal", "Still importing.");
    let f = Fixture::new(&[INBOX], &[&known, &tied]);
    f.expect([
        get(listing(INBOX), partial(&[known.state()], skip(INBOX, "a"))),
        get("messages", json!({"value":[tied.state()]})),
    ]);
    f.sync().unwrap();
    f.search("filing renewal").unwrap();
    f.done();
    let rows = arrival_rows(&f);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.get("inboxArrival").is_none()));
}

#[test]
fn tied_inbox_search_above_the_outlook_import_boundary_is_live() {
    let first = mail("first", DESK, "Already listed", "New.");
    let mut older = mail("older", DESK, "Older", "Boundary.");
    older.at = "2026-03-02T09:30:00Z";
    let tied = mail("tied", DESK, "Filing renewal", "Just delivered.");
    let f = Fixture::new(&[INBOX], &[&first, &older, &tied]);
    f.expect([
        get(
            listing(INBOX),
            partial(&[first.state(), older.state()], skip(INBOX, "a")),
        ),
        get("messages", json!({"value":[tied.state()]})),
    ]);
    f.sync().unwrap();
    f.search("filing renewal").unwrap();
    f.done();
    let rows = arrival_rows(&f);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["at"], rows[1]["at"]);
    assert!(rows[1]["at"].as_i64() > rows[2]["at"].as_i64());
    for row in rows {
        assert_eq!(
            row.get("inboxArrival").is_some(),
            row["threadId"] == tied.thread
        );
    }
}

#[test]
fn tied_inbox_recovery_does_not_hide_a_distinct_new_outlook_message() {
    let restored = mail("restored", DESK, "Recovered", "Older.");
    let delivered = mail("delivered", DESK, "New", "Same second.");
    let f = Fixture::new(&[INBOX], &[&restored, &delivered]);
    f.expect([
        holds(INBOX, &[&restored]),
        news(INBOX, "1", &[restored.gone()], "2"),
        step(
            Method::GET,
            restored.path(),
            error(404, "ErrorItemNotFound"),
        ),
        news(INBOX, "2", &[restored.state(), delivered.state()], "3"),
    ]);
    f.sync().unwrap();
    assert_eq!(arrival_rows(&f).len(), 1);
    f.sync().unwrap();
    assert!(arrival_rows(&f).is_empty());
    f.sync().unwrap();
    f.done();
    let rows = arrival_rows(&f);
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            row.get("inboxArrival").is_some(),
            row["threadId"] == delivered.thread
        );
    }
}

#[test]
fn tied_inbox_deliveries_on_an_established_outlook_feed() {
    let known = mail("known", DESK, "Already here", "Earlier.");
    let tied = mail("tied", DESK, "Just delivered", "Same second.");
    let f = Fixture::new(&[INBOX], &[&known, &tied]);
    f.expect([
        holds(INBOX, &[&known]),
        news(INBOX, "1", &[tied.state()], "2"),
        news(INBOX, "2", &[tied.state()], "3"),
    ]);
    f.sync().unwrap();
    assert!(arrival_rows(&f)[0].get("inboxArrival").is_none());
    f.sync().unwrap();
    let rows = arrival_rows(&f);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["at"], rows[1]["at"]);
    let delivered = rows
        .iter()
        .find(|row| row["threadId"] == tied.thread)
        .unwrap();
    assert!(delivered["inboxArrival"].as_u64().is_some_and(|v| v > 0));
    assert!(
        rows.iter()
            .filter(|r| r["threadId"] != tied.thread)
            .all(|row| row.get("inboxArrival").is_none())
    );
    f.sync().unwrap();
    f.done();
    assert_eq!(arrival_rows(&f), rows);
}

#[test]
fn a_cached_message_at_the_page_break_does_not_hide_a_tied_arrival() {
    let known = mail("cached", DESK, "Already here", "Yesterday.");
    let tied = mail("tied", DESK, "Tied arrival", "Today.");
    let mut f = Fixture::new(&[INBOX], &[&known, &tied]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history0")),
    )]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|sync| {
        sync.last_inbox_check = earlier;
        sync.inbox_checked_at = Some(earlier);
    });
    let mut first = Vec::new();
    for i in 0..31 {
        let name = format!("new{i:02}");
        let mut next = mail(&name, DESK, &name, "Today.");
        next.at = "2026-12-02T08:00:00Z";
        f.know(&next);
        first.push(next.state());
    }
    first.push(known.state());
    for i in 0..3 {
        f.expect([get(listing(INBOX), partial(&first, skip(INBOX, "ties")))]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.status()["inboxCheckedAt"], earlier);
        f.expect([get(
            skip(INBOX, &format!("history{i}")),
            partial(&[], skip(INBOX, &format!("history{}", i + 1))),
        )]);
        f.sync().unwrap();
        f.done();
    }
    f.restart();
    let mut older = mail("past", DESK, "Prior day", "Yesterday.");
    older.at = "2026-11-30T08:00:00Z";
    f.expect([
        get(
            skip(INBOX, "ties"),
            partial(&[tied.state(), older.state()], skip(INBOX, "unrelated")),
        ),
        get(tied.path(), tied.state()),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("tied"), ["inbox"]);
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 33);
    // During import even a genuinely new message at the last cached
    // second is indistinguishable from the rest of that page.
    assert!(
        arrival_rows(&f)
            .iter()
            .all(|row| row.get("inboxArrival").is_none())
    );
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    f.tune(|sync| {
        assert!(sync.inbox_scan.is_none());
        assert_eq!(sync.streams[0].next, Some(skip(INBOX, "history3")));
    });
}

#[test]
fn one_page_wakes_alternate_the_inbox_and_history_without_extra_probes() {
    let known = mail("only", DESK, "Seen", "Already here.");
    let f = Fixture::new(&[INBOX], &[&known]);
    let first = [known.state()];
    f.expect([get(listing(INBOX), partial(&first, skip(INBOX, "older")))]);
    f.sync().unwrap();
    let client =
        Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT).unwrap();
    for (i, url) in [listing(INBOX), skip(INBOX, "older"), listing(INBOX)]
        .into_iter()
        .enumerate()
    {
        let before = now() - 900;
        f.tune(|s| {
            s.last_inbox_check = before;
            s.inbox_checked_at = Some(before);
        });
        let rows = if i == 1 { &[][..] } else { &first[..] };
        f.expect([get(url, partial(rows, skip(INBOX, &format!("next-{i}"))))]);
        f.engine()
            .pull_page(&f.account, &client, None, &Arc::default(), Poll::Wake)
            .unwrap();
        f.done();
        f.tune(|s| {
            assert!(s.inbox_scan.is_none());
            assert_eq!(s.inbox_checked_at.unwrap() > before, i != 1);
        });
    }
}

#[test]
fn an_arrival_pushing_the_old_edge_onto_the_next_page_keeps_the_tied_row_reachable() {
    for cooldown in [false, true] {
        let late = mail("below-edge", DESK, "Itinerary", "Airport pickup.");
        let edge = mail("edge", DESK, "Arrivals", "At the same time.");
        let mut first = mail("newest", DESK, "Today", "One more incoming.");
        first.at = "2026-12-01T08:00:03Z";
        let mut f = Fixture::new(&[INBOX], &[&late, &edge, &first]);
        let mut top: Vec<_> = (0..31)
            .map(|i| {
                let mut row = mail(&format!("seen-{i}"), DESK, "Seen", "Already saved.");
                row.at = if i == 0 {
                    "2026-12-01T08:00:02Z"
                } else {
                    "2026-12-01T08:00:01Z"
                };
                f.know(&row);
                row.state()
            })
            .collect();
        top.push(edge.state());
        f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "history")))]);
        f.sync().unwrap();
        f.done();
        top.pop();
        top.insert(0, first.state());
        f.tune(|s| {
            s.last_inbox_check = now() - 20;
            s.inbox_ties_checked = cooldown.then(now);
        });
        f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "edge")))]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.places("today"), ["inbox"]);
        if cooldown {
            // A check inside the cooldown can show the newest mail right away.
            // It must not forget the group we still have to visit.
            f.tune(|s| {
                assert!(s.inbox_scan.is_none());
                s.last_inbox_check = now() - 65;
                s.inbox_ties_checked = Some(now() - 65);
                s.resume_import = false;
            });
            f.restart();
            f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "edge")))]);
            f.sync().unwrap();
            f.done();
        }
        f.expect([get(
            skip(INBOX, "history"),
            partial(&[], skip(INBOX, "history2")),
        )]);
        f.sync().unwrap();
        f.restart();
        f.expect([
            get(
                skip(INBOX, "edge"),
                partial(
                    &[edge.state(), late.state(), history_row()],
                    skip(INBOX, "old"),
                ),
            ),
            get(late.path(), late.state()),
        ]);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.places("itinerary"), ["inbox"]);
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 34);
    }
}

#[test]
fn an_unchanged_front_can_hide_an_arrival_with_the_same_receive_time() {
    stationary_front(0, 0);
}

#[test]
fn a_burst_straddling_two_seconds_still_checks_the_group_at_the_page_break() {
    stationary_front(5, 0);
}

#[test]
fn a_large_tied_group_does_not_repeat_bodies_for_cached_ids() {
    stationary_front(0, 160);
}

fn stationary_front(newer: usize, extra: usize) {
    let late = mail("same-second", DESK, "Handover", "At the same time.");
    let mut f = Fixture::new(&[INBOX], &[&late]);
    let top: Vec<_> = (0..32)
        .map(|i| {
            let mut row = mail(&format!("already-{i}"), DESK, "Known", "Already saved.");
            if i < newer {
                row.at = "2026-12-01T08:00:01Z";
            }
            f.know(&row);
            row.state()
        })
        .collect();
    f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "history")))]);
    f.sync().unwrap();
    f.done();
    let before = now() - 120;
    f.tune(|sync| {
        assert_eq!(sync.inbox_head.len(), 32);
        sync.last_inbox_check = before;
        sync.inbox_checked_at = Some(before);
    });
    f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "same-time")))]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.status()["inboxCheckedAt"], before);
    f.expect([get(
        skip(INBOX, "history"),
        partial(&[], skip(INBOX, "older")),
    )]);
    f.sync().unwrap();
    f.restart();
    f.expect([
        get(
            skip(INBOX, "same-time"),
            partial(&[late.state(), history_row()], skip(INBOX, "past")),
        ),
        get(late.path(), late.state()),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("handover"), ["inbox"]);
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 33);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > before);
    f.tune(|sync| {
        assert!(sync.inbox_scan.is_none());
        assert_eq!(sync.streams[0].next, Some(skip(INBOX, "older")));
        sync.last_inbox_check = now() - 16;
        sync.resume_import = false;
    });
    // The very next tick checks the front without walking the group all over again.
    f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "repeat")))]);
    f.sync().unwrap();
    f.done();
    f.tune(|sync| {
        assert!(sync.inbox_scan.is_none());
        sync.last_inbox_check = now() - 65;
        assert!(sync.inbox_ties_checked.is_some());
        sync.inbox_ties_checked = Some(now() - 65);
    });
    let latest = mail(
        "next-late",
        DESK,
        "Agenda",
        "Another message with the same timestamp.",
    );
    f.know(&latest);
    if extra > 0 {
        // Most of the burst is now in the local Inbox, outside the next page.
        f.mailbox(|m| {
            let original = m.message(&late.id).unwrap();
            let messages = (0..extra)
                .map(|i| {
                    let mut copy = original.clone();
                    copy.id = format!("zz-{i}");
                    copy.thread_id = copy.id.clone();
                    copy.subject = "Already saved".to_owned();
                    copy
                })
                .collect();
            m.apply(
                &spoke_model::Page {
                    messages,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        });
    }
    // After a minute, an identical first page can still have a new entry below it.
    // Skip the body of the message we already fetched before the restart.
    for (i, link) in ["older", "history2"].into_iter().enumerate() {
        f.expect([get(
            skip(INBOX, link),
            partial(&[], skip(INBOX, &format!("history{}", i + 2))),
        )]);
        f.sync().unwrap();
        if i == 0 {
            f.expect([get(listing(INBOX), partial(&top, skip(INBOX, "later")))]);
            f.sync().unwrap();
            f.restart();
        }
    }
    f.expect([
        get(
            skip(INBOX, "later"),
            partial(
                &[late.state(), latest.state(), history_row()],
                skip(INBOX, "past"),
            ),
        ),
        get(latest.path(), latest.state()),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("agenda"), ["inbox"]);
    assert_eq!(f.mailbox(|m| m.count()).unwrap() as usize, 34 + extra);
    f.tune(|sync| assert_eq!(sync.streams[0].next, Some(skip(INBOX, "history3"))));
}

#[test]
fn expired_link_keeps_the_import_and_last_check() {
    let known = mail("before", DESK, "Yesterday", "Yesterday.");
    let new = mail("arrival", DESK, "New arrival", "Today.");
    let mut f = Fixture::new(&[INBOX], &[&known, &new]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "past")),
    )]);
    f.sync().unwrap();
    let earlier = now() - 180;
    f.tune(|sync| {
        sync.last_inbox_check = earlier;
        sync.inbox_checked_at = Some(earlier);
    });
    f.expect([
        get(
            listing(INBOX),
            partial(&[new.state()], skip(INBOX, "recent")),
        ),
        get(skip(INBOX, "past"), partial(&[], skip(INBOX, "older"))),
        step(
            Method::GET,
            skip(INBOX, "recent"),
            error(410, "SyncStateNotFound"),
        ),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.restart();
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.done();
    assert_eq!(f.places("arrival"), ["inbox"]);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.tune(|sync| {
        assert_eq!(sync.streams[0].next, Some(skip(INBOX, "older")));
        assert!(sync.inbox_scan.as_ref().unwrap().1.at_front());
        assert_eq!(sync.inbox_head, std::slice::from_ref(&known.id));
    });
}

#[test]
fn a_looping_inbox_gap_restarts_without_losing_history_or_the_last_check() {
    let known = mail("known", DESK, "Yesterday", "Already here.");
    let mut fresh = mail("fresh", DESK, "Fresh arrival", "This morning.");
    fresh.at = "2026-12-02T08:00:00Z";
    let missed = mail("missed", DESK, "Missed arrival", "Inside the gap.");
    let mut f = Fixture::new(&[INBOX], &[&known, &fresh, &missed]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "past0")),
    )]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|s| s.inbox_checked_at = Some(earlier));
    check_and_advance(
        &f,
        0,
        get(listing(INBOX), partial(&[fresh.state()], skip(INBOX, "a"))),
        true,
    );
    f.restart();
    assert_eq!(f.places("fresh"), ["inbox"]);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    check_and_advance(
        &f,
        1,
        get(skip(INBOX, "a"), partial(&[], skip(INBOX, "b"))),
        false,
    );

    // Neither empty page proves that the walk reached yesterday's mail.
    for attempt in 1..=3 {
        f.restart();
        if attempt > 1 {
            f.tune(|s| s.last_inbox_check -= 60);
        }
        let past = skip(INBOX, &format!("past{}", attempt + 2));
        f.expect([
            get(skip(INBOX, "b"), partial(&[], skip(INBOX, "a"))),
            get(
                skip(INBOX, &format!("past{}", attempt + 1)),
                partial(&[], past.clone()),
            ),
        ]);
        assert_eq!(f.sync().unwrap()["partial"], true);
        f.sync().unwrap();
        f.done();
        assert_eq!(f.status()["inboxCheckedAt"], earlier);
        f.tune(|s| {
            assert_eq!(s.head_failures, attempt);
            assert_eq!(s.inbox_scan.as_ref().unwrap().1.at_front(), attempt == 3);
            assert_eq!(s.streams[0].next, Some(past));
        });
    }

    f.restart();
    f.expect([get(
        listing(INBOX),
        partial(
            &[fresh.state(), missed.state(), known.state(), history_row()],
            skip(INBOX, "unused"),
        ),
    )]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("missed"), ["inbox"]);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    f.tune(|s| {
        assert!(s.inbox_scan.is_none());
        assert_eq!(s.head_failures, 0);
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "past5")));
    });
}

#[test]
fn stops_at_older_mail_when_the_last_front_was_archived() {
    let mut known = mail("filed", DESK, "Filed", "Yesterday.");
    known.at = "2026-12-02T08:00:00Z";
    let earlier = mail("early", DESK, "Earlier", "Before that.");
    let mut new = mail("new", DESK, "Arrived", "Today.");
    new.at = "2026-12-03T08:00:00Z";
    let f = Fixture::new(&[INBOX], &[&known, &earlier, &new]);
    f.expect([
        get(
            listing(INBOX),
            partial(&[known.state()], skip(INBOX, "first")),
        ),
        get(
            skip(INBOX, "first"),
            partial(&[earlier.state()], skip(INBOX, "history")),
        ),
        get(earlier.path(), earlier.state()),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    let last = now() - 60;
    f.tune(|sync| {
        sync.last_inbox_check = last;
        sync.inbox_checked_at = Some(last);
    });
    f.expect([get(
        listing(INBOX),
        partial(&[new.state(), earlier.state()], skip(INBOX, "stale")),
    )]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("arrived"), ["inbox"]);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > last);
    assert_eq!(
        f.server()
            .calls
            .iter()
            .filter(|c| c.path() == format!("{}/$value", earlier.path()))
            .count(),
        1
    );
    f.tune(|s| assert_eq!(s.streams[0].next, Some(skip(INBOX, "history"))));
}

#[test]
fn archived_burst_leaves_older_arrivals_to_the_original_gap() {
    let known = mail("old", DESK, "Before sleep", "Yesterday.");
    let mut late = mail("late", DESK, "Late", "Today.");
    late.at = "2026-12-02T09:00:00Z";
    let mut second = mail("second", DESK, "Second", "Today.");
    second.at = "2026-12-02T10:00:00Z";
    let mut f = Fixture::new(&[INBOX], &[&known, &late, &second]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history0")),
    )]);
    f.sync().unwrap();
    f.tune(|s| s.last_inbox_check -= 60);

    let messages: Vec<_> = (0..64)
        .map(|i| {
            let name = format!("a{i:02}");
            mail(&name, DESK, &name, "Today.")
        })
        .collect();
    let mut arrivals = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        f.know(message);
        let mut item = message.state();
        let t = 63 - i;
        item["receivedDateTime"] = json!(format!("2026-12-02T08:{:02}:{:02}Z", t / 60, t % 60));
        arrivals.push(item);
    }
    let history = |i: usize| {
        get(
            skip(INBOX, &format!("history{i}")),
            partial(&[], skip(INBOX, &format!("history{}", i + 1))),
        )
    };
    for (i, count) in [12, 24, 32].into_iter().enumerate() {
        f.expect([
            get(
                listing(INBOX),
                partial(&arrivals[..32], skip(INBOX, "gap0")),
            ),
            history(i),
        ]);
        f.sync().unwrap();
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), count + 1);
        f.sync().unwrap();
    }

    // The rows exposed by archiving the first page belong to gap0.
    for message in &messages[..32] {
        f.know(&message.moved(ARCHIVE));
    }
    let mut front = vec![late.state()];
    front.extend_from_slice(&arrivals[32..63]);
    f.tune(|s| s.last_inbox_check -= 60);
    f.expect([get(listing(INBOX), partial(&front, skip(INBOX, "rest")))]);
    let start = f.server().calls.len();
    f.sync().unwrap();
    assert_eq!(
        f.server().calls[start..]
            .iter()
            .map(Call::path)
            .filter(|path| path.ends_with("/$value"))
            .collect::<Vec<_>>(),
        [format!("{}/$value", late.path())]
    );

    f.expect([
        history(3),
        get(
            skip(INBOX, "gap0"),
            partial(&arrivals[32..33], skip(INBOX, "gap1")),
        ),
        get(messages[32].path(), arrivals[32].clone()),
        history(4),
    ]);
    for _ in 0..3 {
        f.sync().unwrap();
    }
    f.done();
    assert_eq!(f.places("a32"), ["inbox"]);

    f.restart();
    f.tune(|s| s.last_inbox_check -= 60);
    // Restoring an earlier arrival keeps its received date. A short
    // check above the archived page must not have raised the cutoff.
    f.know(&messages[5]);
    front.insert(1, arrivals[5].clone());
    front.insert(0, second.state());
    f.expect([get(
        listing(INBOX),
        partial(&front[..32], skip(INBOX, "rest2")),
    )]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("second"), ["inbox"]);
    assert!(
        f.server().calls[start..]
            .iter()
            .any(|c| c.path() == format!("{}/$value", messages[5].path()))
    );
}

#[test]
fn does_not_hide_fresh_arrivals_behind_a_slow_or_broken_link() {
    let known = mail("old", DESK, "Yesterday", "Yesterday.");
    let recent = mail("morning", DESK, "Morning", "Morning.");
    let later = mail("afternoon", DESK, "Afternoon", "Afternoon.");
    let f = Fixture::new(&[INBOX], &[&known, &recent, &later]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "a")),
    )]);
    f.sync().unwrap();
    let last = now() - 60;
    f.tune(|s| {
        s.last_inbox_check = last;
        s.inbox_checked_at = Some(last);
    });
    f.expect([
        get(
            listing(INBOX),
            partial(&[recent.state()], skip(INBOX, "burst")),
        ),
        get(skip(INBOX, "a"), partial(&[], skip(INBOX, "b"))),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.tune(|s| s.last_inbox_check -= 60);
    f.expect([
        get(
            listing(INBOX),
            partial(
                &[later.state(), recent.state(), history_row()],
                skip(INBOX, "another"),
            ),
        ),
        get(skip(INBOX, "b"), partial(&[], skip(INBOX, "c"))),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.done();
    assert_eq!(f.places("afternoon"), ["inbox"]);
    assert_eq!(f.status()["inboxCheckedAt"], last);
    for (from, to) in [("c", "d"), ("d", "e"), ("e", "f")] {
        f.tune(|s| s.last_inbox_check -= 60);
        f.expect([
            step(
                Method::GET,
                skip(INBOX, "burst"),
                error(500, "ErrorInternalServerError"),
            ),
            get(skip(INBOX, from), partial(&[], skip(INBOX, to))),
        ]);
        assert_eq!(f.sync().unwrap()["partial"], true);
        f.sync().unwrap();
        f.done();
    }
    f.tune(|s| {
        assert!(s.inbox_scan.as_ref().unwrap().1.at_front());
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "f")));
        s.last_inbox_check -= 60;
    });
    f.expect([get(
        listing(INBOX),
        partial(
            &[later.state(), recent.state(), known.state(), history_row()],
            skip(INBOX, "end"),
        ),
    )]);
    let before = f.server().calls.len();
    f.sync().unwrap();
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > last);
    f.done();
    assert!(
        f.server().calls[before..]
            .iter()
            .all(|c| !c.path().ends_with("/$value"))
    );
}

// An unfinished check of the front, a gap in the middle, and the original
// history import can all be live at once.
#[test]
fn second_wave_finishes_before_the_gap() {
    two_waves(false);
}

#[test]
fn second_wave_takes_over_after_the_gap() {
    two_waves(true);
}

fn two_waves(close_early: bool) {
    let known = mail("old", DESK, "Before", "Yesterday.");
    let morning = mail("morning", DESK, "Morning", "Today.");
    let mut f = Fixture::new(&[INBOX], &[&known, &morning]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history0")),
    )]);
    f.sync().unwrap();
    let last = now() - 60;
    f.tune(|s| {
        s.last_inbox_check = last;
        s.inbox_checked_at = Some(last);
    });
    let history = |i: usize| {
        get(
            skip(INBOX, &format!("history{i}")),
            partial(&[], skip(INBOX, &format!("history{}", i + 1))),
        )
    };
    f.expect([
        get(
            listing(INBOX),
            partial(&[morning.state()], skip(INBOX, "gap0")),
        ),
        history(0),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    let mut afternoon = Vec::new();
    for i in 0..20 {
        let name = format!("afternoon{i:02}");
        let m = mail(&name, DESK, &name, "Second wave");
        f.know(&m);
        afternoon.push(m.state());
    }
    afternoon.push(morning.state());
    afternoon.push(history_row());
    let front = || get(listing(INBOX), partial(&afternoon, skip(INBOX, "newest")));
    f.tune(|s| s.last_inbox_check -= 60);
    let gap = if close_early {
        vec![known.state(), history_row()]
    } else {
        vec![]
    };
    f.expect([
        front(),
        history(1),
        get(skip(INBOX, "gap0"), partial(&gap, skip(INBOX, "gap1"))),
        history(2),
    ]);
    f.sync().unwrap();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 14);
    for _ in 0..3 {
        f.sync().unwrap();
    }
    f.done();
    f.restart();
    f.tune(|s| s.last_inbox_check -= 60);
    f.expect([front()]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 22);
    let history_link = if close_early {
        "history3"
    } else {
        assert_eq!(f.status()["inboxCheckedAt"], last);
        f.expect([
            history(3),
            get(
                skip(INBOX, "gap1"),
                partial(&[known.state(), history_row()], skip(INBOX, "ignore")),
            ),
        ]);
        f.sync().unwrap();
        f.sync().unwrap();
        f.done();
        "history4"
    };
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > last);
    f.tune(|s| {
        assert!(s.inbox_scan.is_none());
        assert_eq!(
            s.inbox_head.first().map(String::as_str),
            afternoon[0]["id"].as_str()
        );
        assert_eq!(s.streams[0].next, Some(skip(INBOX, history_link)));
    });
    let server = f.server();
    assert_eq!(
        server
            .calls
            .iter()
            .filter(|c| c.path().ends_with("/$value"))
            .count(),
        22
    );
}

#[test]
fn recovers_a_damaged_body_on_the_second_page() {
    let known = mail("old", DESK, "Yesterday", "Yesterday.");
    let recent = mail("newest", DESK, "Morning", "Today.");
    let bad = mail("damaged", DESK, "Broken item", "Bad download.");
    let mut f = Fixture::new(&[INBOX], &[&known, &recent, &bad]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "old0")),
    )]);
    f.sync().unwrap();
    f.tune(|s| s.last_inbox_check -= 60);
    f.expect([get(
        listing(INBOX),
        partial(&[recent.state()], skip(INBOX, "middle")),
    )]);
    f.sync().unwrap();
    f.server().lookups = true;
    for attempt in 0..3 {
        f.expect([get(
            skip(INBOX, &format!("old{attempt}")),
            partial(&[], skip(INBOX, &format!("old{}", attempt + 1))),
        )]);
        f.sync().unwrap();
        f.restart();
        f.tune(|s| s.last_inbox_check = if attempt == 0 { now() } else { now() - 60 });
        f.expect([
            get(
                skip(INBOX, "middle"),
                partial(
                    &[bad.state(), known.state(), history_row()],
                    skip(INBOX, "ignore"),
                ),
            ),
            step(
                Method::GET,
                format!("{}/$value", bad.path()),
                error(500, "ErrorInternalServerError"),
            ),
        ]);
        let result = f.sync().unwrap();
        f.done();
        if attempt < 2 {
            assert_eq!(result["partial"], true);
        }
    }
    assert_eq!(f.places("broken"), ["inbox"]);
    assert_eq!(f.places("morning"), ["inbox"]);
    f.tune(|s| {
        assert!(s.inbox_scan.is_none());
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "old3")));
    });
}

#[test]
fn retries_a_broken_front_body_while_older_pages_advance() {
    for two_bursts in [false, true] {
        let old = mail("old", DESK, "Yesterday", "Before the import.");
        let first = mail("first", DESK, "Morning", "First burst.");
        let second = mail("second", DESK, "Afternoon", "Second burst.");
        let good = mail("good", DESK, "Agenda", "Meeting at noon.");
        let bad = mail("bad", DESK, "Minutes", "Unavailable text.");
        let mut f = Fixture::new(&[INBOX], &[&old, &first, &second, &good, &bad]);
        f.expect([get(
            listing(INBOX),
            partial(&[old.state()], skip(INBOX, "history0")),
        )]);
        f.sync().unwrap();
        f.server().lookups = true;
        f.server().broken = Some(("bad/$value", 500, "ErrorInternalServerError"));

        let link = |name: &str, i: usize| skip(INBOX, &format!("{name}{i}"));
        let mut history = 0;
        let mut turn = |page: Step| {
            f.tune(|s| s.last_inbox_check -= 60);
            f.expect([
                page,
                get(
                    link("history", history),
                    partial(&[], link("history", history + 1)),
                ),
            ]);
            f.sync().unwrap();
            f.sync().unwrap();
            f.done();
            history += 1;
            f.restart();
        };
        let gap = |i| get(link("gap", i), partial(&[], link("gap", i + 1)));
        turn(get(
            listing(INBOX),
            partial(&[first.state()], link("gap", 0)),
        ));
        let known = if two_bursts {
            turn(get(
                listing(INBOX),
                partial(&[second.state()], link("second", 0)),
            ));
            turn(gap(0));
            &second
        } else {
            &first
        };

        // Every front check is due. Neither a successful gap page nor the
        // original history import should reset retries for the broken body.
        let front = [good.state(), bad.state(), known.state()];
        for attempt in 0..3 {
            turn(get(listing(INBOX), partial(&front, skip(INBOX, "unused"))));
            if attempt < 2 {
                turn(gap(usize::from(two_bursts) + attempt));
            }
        }

        assert_eq!(f.places("agenda"), ["inbox"]);
        assert_eq!(f.places("minutes"), ["inbox"]);
        f.mailbox(|m| {
            assert_eq!(m.message(&good.id).unwrap().body.trim(), "Meeting at noon.");
            let header = m.message(&bad.id).unwrap();
            assert!(spoke_sync::body_unavailable(&header));
            assert!(header.body.is_empty());
            let sync = m.get::<SyncState>("sync").unwrap().unwrap();
            assert_eq!(sync.streams[0].next, Some(link("history", history)));
            assert!(sync.inbox_scan.is_some());
        });
    }
}

fn explicit_refresh(f: &Fixture) -> Result<Value> {
    let command = serde_json::from_value(json!({
        "op":"sync", "accountId":f.account.id, "token":"fixture", "inboxFirst":true
    }))
    .unwrap();
    f.engine()
        .dispatch(command, Arc::default(), |id, _, mode, cancel| {
            assert_eq!(id, f.account.id);
            assert!(mode == SyncMode::InboxFirst);
            let mut client =
                Client::with_transport_bound(f.account.clone(), Wire(f.server.clone()), SUBJECT)?;
            f.engine()
                .foreground_page(&f.account, &mut client, None, cancel, mode)
        })
}

#[test]
fn explicit_inbox_refresh_finds_mail_five_seconds_after_import_and_keeps_history() {
    let known = mail("known", DESK, "Earlier note", "Seen before.");
    let new = mail("arrived", DESK, "Arrived today", "Five seconds later.");
    let mut f = Fixture::new(&[INBOX], &[&known, &new]);
    let history = skip(INBOX, "history");
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], history.clone()),
    )]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let earlier = now() - 5;
    f.tune(|state| {
        state.last_inbox_check = earlier;
        state.inbox_checked_at = Some(earlier);
    });
    f.restart();
    f.expect([get(
        listing(INBOX),
        partial(
            &[new.state(), known.state(), history_row()],
            skip(INBOX, "irrelevant"),
        ),
    )]);
    let page = explicit_refresh(&f).unwrap();
    assert_eq!(page["more"], true);
    assert_eq!(page["incomplete"], true);
    assert_eq!(f.places("arrived"), ["inbox"]);
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    assert!(f.status()["lastSyncedAt"].is_null());
    f.expect([get(history, complete(&[], delta(INBOX, "end")))]);
    f.settle();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "end")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
}

#[test]
fn a_background_retry_checks_the_requested_inbox_before_resuming_history() {
    let old = mail("known", DESK, "Checked just before going offline", "Old");
    let new = mail("reconnected", DESK, "Back online", "New");
    let f = Fixture::new(&[INBOX], &[&old, &new]);
    let history = skip(INBOX, "import");
    f.expect([get(
        listing(INBOX),
        partial(&[old.state()], history.clone()),
    )]);
    assert_eq!(f.sync().unwrap()["more"], true);
    let before = now() - 5;
    f.tune(|state| {
        state.last_inbox_check = before;
        state.inbox_checked_at = Some(before);
        state.resume_import = true;
    });
    f.expect([
        get(
            listing(INBOX),
            partial(
                &[new.state(), old.state(), history_row()],
                skip(INBOX, "front"),
            ),
        ),
        get(history, complete(&[], delta(INBOX, "end"))),
    ]);
    let command = serde_json::from_value(json!({
        "op":"backgroundSync", "accountId":f.account.id, "token":"fixture", "inboxFirst":true
    }))
    .unwrap();
    f.engine()
        .dispatch(command, Arc::default(), |id, _, mode, cancel| {
            assert_eq!(id, f.account.id);
            assert!(mode == SyncMode::BackgroundInboxFirst);
            f.background(mode, cancel, Instant::now() + Duration::from_secs(20))
        })
        .unwrap();
    f.done();
    assert_eq!(f.places("Back online"), ["inbox"]);
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "end")));
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
}

#[test]
fn refresh_during_a_live_delta_finds_arrivals_without_losing_the_saved_page() {
    for mode in [
        SyncMode::InboxFirst,
        SyncMode::BackgroundInboxFirst,
        SyncMode::Foreground,
    ] {
        let known = mail("known", DESK, "Earlier note", "Yesterday.");
        let new = mail("arrived", DESK, "New arrival", "After the first page.");
        let mut f = Fixture::new(&[INBOX], &[&known, &new]);
        let next = skip(INBOX, "saved");
        f.expect([holds(INBOX, &[&known])]);
        f.settle();
        f.expect([get(delta(INBOX, "1"), partial(&[], next.clone()))]);
        assert_eq!(f.sync().unwrap()["more"], true);
        let before = now() - if mode == SyncMode::Foreground { 30 } else { 5 };
        let mut started = None;
        f.tune(|state| {
            state.last_inbox_check = before;
            state.inbox_checked_at = Some(before);
            started = state.streams[0].change_started;
        });
        assert!(started.is_some());
        f.restart();
        let start = f.server().calls.len();
        f.expect([
            get(
                listing(INBOX),
                complete(&[new.state(), known.state()], delta(INBOX, "peek")),
            ),
            get(next.clone(), complete(&[], delta(INBOX, "2"))),
        ]);
        if mode == SyncMode::BackgroundInboxFirst {
            f.background(
                mode,
                &Arc::default(),
                Instant::now() + Duration::from_secs(20),
            )
            .unwrap();
        } else {
            let page = if mode == SyncMode::InboxFirst {
                explicit_refresh(&f)
            } else {
                f.sync()
            };
            assert_eq!(page.unwrap()["more"], true);
            assert_eq!(f.places("New arrival"), ["inbox"]);
            assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > before);
            f.tune(|state| {
                assert_eq!(state.streams[0].cursor, Some(delta(INBOX, "1")));
                assert_eq!(state.streams[0].next.as_ref(), Some(&next));
                assert_eq!(state.streams[0].change_started, started);
            });
            f.settle();
        }
        f.done();
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
        assert_eq!(f.places("New arrival"), ["inbox"]);
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
        assert_eq!(
            f.server().calls[start..]
                .iter()
                .map(Call::path)
                .filter(|path| path.ends_with("/$value"))
                .collect::<Vec<_>>(),
            [format!("{}/$value", new.path())]
        );
    }
}

#[test]
fn continuing_a_live_delta_does_not_delay_the_next_inbox_check() {
    let f = Fixture::new(&[INBOX], &[]);
    f.expect([holds(INBOX, &[])]);
    f.settle();
    f.expect([
        get(delta(INBOX, "1"), partial(&[], skip(INBOX, "one"))),
        get(skip(INBOX, "one"), partial(&[], skip(INBOX, "two"))),
    ]);
    f.sync().unwrap();
    let before = now() - 5;
    f.tune(|state| state.last_inbox_check = before);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.done();
    f.tune(|state| {
        assert_eq!(state.last_inbox_check, before);
        assert!(state.check_head(Poll::Foreground(before + 15)));
    });
}

#[test]
fn an_older_live_delta_cannot_complete_an_unfinished_refresh_after_restart() {
    #[derive(Clone, Copy, Debug)]
    enum Front {
        Interrupted,
        MorePages,
        MoreBodies,
    }
    for front in [Front::Interrupted, Front::MorePages, Front::MoreBodies] {
        let mut f = Fixture::new(&[INBOX], &[]);
        f.expect([holds(INBOX, &[])]);
        f.settle();
        let saved = skip(INBOX, "saved");
        f.expect([get(delta(INBOX, "1"), partial(&[], saved.clone()))]);
        f.sync().unwrap();
        let earlier = now() - 40;
        f.tune(|s| s.inbox_checked_at = Some(earlier));

        let mut arrivals = Vec::new();
        for i in 0..13 {
            let name = format!("mail{i:02}");
            let mail = mail(&name, DESK, &name, "Just arrived.");
            f.know(&mail);
            arrivals.push(mail.state());
        }
        let start = f.server().calls.len();
        let request = match front {
            Front::Interrupted => step(Method::GET, listing(INBOX), Err(Remote::WindowClosed)),
            Front::MorePages => get(
                listing(INBOX),
                partial(&arrivals[..12], skip(INBOX, "newer")),
            ),
            Front::MoreBodies => get(listing(INBOX), complete(&arrivals, delta(INBOX, "peek"))),
        };
        f.expect([request]);
        let result = explicit_refresh(&f);
        if matches!(front, Front::Interrupted) {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap()["more"], true);
            assert_eq!(f.mailbox(|m| m.count()).unwrap(), 12);
        }
        f.done();
        f.restart();
        f.expect([get(saved, complete(&[], delta(INBOX, "2")))]);
        let page = f.sync().unwrap();
        f.done();
        assert_eq!(f.status()["inboxCheckedAt"], earlier, "{front:?}");
        assert_eq!(page["more"], true);
        assert_eq!(page["incomplete"], true);
        f.restart();
        f.expect([news(INBOX, "2", &arrivals, "3")]);
        f.settle();
        f.done();
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "3")));
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 13);
        let downloads = f.server().calls[start..]
            .iter()
            .filter(|c| c.path().ends_with("/$value"))
            .count();
        assert_eq!(downloads, 13, "{front:?}");
        assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
    }
}

#[test]
fn live_delta_reuses_only_unchanged_complete_inbox_messages() {
    let fixed = mail("same", DESK, "Unchanged", "Leave this alone.");
    let mut edited = mail("edit", DESK, "Before", "First copy.");
    let mut marked = mail("read", DESK, "Read status", "Still here.");
    let labels = mail("label", DESK, "Moved category", "File this.");
    let mail = [&fixed, &edited, &marked, &labels];
    let mut f = Fixture::new(&[INBOX], &mail);
    f.expect([holds(INBOX, &mail)]);
    f.settle();
    f.restart();
    edited.version += 1;
    edited.mime = edited.mime.replace("First copy.", "New copy.");
    marked.read = true;
    let mut tagged = labels.state();
    tagged["categories"] = json!(["work"]);
    f.know(&edited);
    f.know(&marked);
    let start = f.server().calls.len();
    f.expect([news(
        INBOX,
        "1",
        &[fixed.state(), edited.state(), marked.state(), tagged],
        "2",
    )]);
    f.settle();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
    assert_eq!(
        f.mailbox(|m| m.message(&edited.id)).unwrap().body.trim(),
        "New copy."
    );
    assert!(!f.mailbox(|m| m.message(&marked.id)).unwrap().unread);
    assert_eq!(
        f.mailbox(|m| m.message(&labels.id)).unwrap().labels,
        ["work"]
    );
    assert!(
        !f.server().calls[start..]
            .iter()
            .any(|c| c.path() == format!("{}/$value", fixed.path()))
    );
    // A deferred verification still needs to be resolved even if the change key matches.
    f.mailbox(|m| {
        m.mark_gap(Some("inbox")).unwrap();
        for mail in [&fixed, &edited, &marked, &labels] {
            m.defer_recheck(&mail.id, now() + 3600).unwrap();
        }
    });
    let start = f.server().calls.len();
    f.expect([news(INBOX, "2", &[fixed.state()], "3")]);
    f.sync().unwrap();
    f.done();
    assert!(
        f.server().calls[start..]
            .iter()
            .any(|c| c.path() == format!("{}/$value", fixed.path()))
    );
}

#[test]
fn refresh_during_a_live_delta_does_not_walk_cached_history() {
    let old: Vec<_> = (0..32)
        .map(|i| mail(&format!("old{i}"), DESK, "Earlier", "Already here."))
        .collect();
    let known: Vec<_> = old.iter().collect();
    let tied = mail("late", DESK, "Same time", "Just arrived.");
    let mut f = Fixture::new(&[INBOX], &known);
    f.know(&tied);
    f.expect([holds(INBOX, &known)]);
    f.settle();
    let saved = skip(INBOX, "saved");
    let later = skip(INBOX, "later");
    f.expect([get(delta(INBOX, "1"), partial(&[], saved.clone()))]);
    f.sync().unwrap();
    let at = now() - 45;
    f.tune(|s| s.inbox_checked_at = Some(at));
    let start = f.server().calls.len();
    let rows: Vec<_> = old.iter().map(Mail::state).collect();
    f.expect([get(listing(INBOX), partial(&rows, skip(INBOX, "history")))]);
    explicit_refresh(&f).unwrap();
    f.done();
    f.restart();
    f.expect([
        get(saved, partial(&[], later.clone())),
        get(later, complete(&[], delta(INBOX, "2"))),
        news(INBOX, "2", &[tied.state()], "3"),
    ]);
    for _ in 0..2 {
        assert_eq!(f.sync().unwrap()["more"], true);
        assert_eq!(f.status()["inboxCheckedAt"], at);
    }
    f.settle();
    f.done();
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "3")));
    assert_eq!(f.places("Same time"), ["inbox"]);
    assert_eq!(
        f.server().calls[start..]
            .iter()
            .filter(|c| c.path().ends_with("/$value"))
            .count(),
        1
    );
}

fn paused_burst() -> (Fixture, Vec<Mail>) {
    paused_burst_above(&[])
}

fn paused_burst_above(known: &[&Mail]) -> (Fixture, Vec<Mail>) {
    let mut f = Fixture::new(&[INBOX], known);
    f.expect([holds(INBOX, known)]);
    f.settle();
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "past0")))]);
    f.sync().unwrap();
    let arrivals: Vec<_> = (0..33)
        .map(|i| {
            let m = mail(&format!("new{i}"), DESK, "Arrival", "This morning.");
            f.know(&m);
            m
        })
        .collect();
    let first: Vec<_> = arrivals[..32].iter().map(Mail::state).collect();
    for (i, count) in [12, 24, 32].into_iter().enumerate() {
        f.expect([get(listing(INBOX), partial(&first, skip(INBOX, "recent")))]);
        if i == 0 {
            explicit_refresh(&f).unwrap();
        } else {
            f.sync().unwrap();
        }
        assert_eq!(
            f.mailbox(|m| m.count()).unwrap(),
            known.len() as i64 + count
        );
        f.expect([get(
            skip(INBOX, &format!("past{i}")),
            partial(&[], skip(INBOX, &format!("past{}", i + 1))),
        )]);
        f.sync().unwrap();
        f.done();
    }
    f.restart();
    (f, arrivals)
}

fn finish_burst(f: &Fixture, last: &Mail, past: &str) {
    f.expect([
        get(
            skip(INBOX, "recent"),
            complete(&[last.state()], delta(INBOX, "peek")),
        ),
        get(last.path(), last.state()),
    ]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 33);
    f.tune(|s| assert_eq!(s.streams[0].next, Some(skip(INBOX, past))));
}

#[test]
fn a_live_delta_keeps_reading_a_burst_beyond_the_first_32_arrivals() {
    let (f, arrivals) = paused_burst();
    finish_burst(&f, &arrivals[32], "past3");
}

#[test]
fn a_live_delta_keeps_the_burst_when_the_front_is_checked_again() {
    for manual in [true, false] {
        let (mut f, arrivals) = paused_burst();
        let first: Vec<_> = arrivals[..32].iter().map(Mail::state).collect();
        f.expect([get(listing(INBOX), partial(&first, skip(INBOX, "again")))]);
        if manual {
            explicit_refresh(&f).unwrap();
        } else {
            f.tune(|s| s.last_inbox_check = now() - 20);
            f.sync().unwrap();
        }
        f.restart();
        f.expect([get(
            skip(INBOX, "past3"),
            partial(&[], skip(INBOX, "past4")),
        )]);
        f.sync().unwrap();
        finish_burst(&f, &arrivals[32], "past4");
    }
}

#[test]
fn a_live_delta_resumes_the_burst_after_an_expired_page() {
    let (mut f, arrivals) = paused_burst();
    let first: Vec<_> = arrivals[..32].iter().map(Mail::state).collect();
    f.expect([step(
        Method::GET,
        skip(INBOX, "recent"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.restart();
    f.expect([
        get(skip(INBOX, "past3"), partial(&[], skip(INBOX, "past4"))),
        get(listing(INBOX), partial(&first, skip(INBOX, "recent"))),
        get(skip(INBOX, "past4"), partial(&[], skip(INBOX, "past5"))),
    ]);
    for _ in 0..3 {
        f.sync().unwrap();
    }
    finish_burst(&f, &arrivals[32], "past5");
}

#[test]
fn a_live_delta_replays_only_the_pages_it_reached_before_a_lost_link() {
    let mut old = mail("old", DESK, "Earlier note", "Yesterday.");
    old.at = "2026-11-01T08:00:00Z";
    let (mut f, mut arrivals) = paused_burst_above(&[&old]);
    for i in 33..65 {
        let m = mail(&format!("new{i}"), DESK, "Arrival", "This morning.");
        f.know(&m);
        arrivals.push(m);
    }
    f.server().lookups = true;
    let at = now() - 45;
    f.tune(|s| s.inbox_checked_at = Some(at));
    let first: Vec<_> = arrivals[..32].iter().map(Mail::state).collect();
    let second: Vec<_> = arrivals[32..64].iter().map(Mail::state).collect();
    let mut past = 3;
    let mut advance = |f: &Fixture, request: Step| {
        let from = skip(INBOX, &format!("past{past}"));
        past += 1;
        f.expect([
            request,
            get(from, partial(&[], skip(INBOX, &format!("past{past}")))),
        ]);
        f.sync().unwrap();
        f.sync().unwrap();
        f.done();
        assert_eq!(f.status()["inboxCheckedAt"], at);
    };
    for _ in 0..3 {
        advance(
            &f,
            get(
                skip(INBOX, "recent"),
                partial(&second, skip(INBOX, "third")),
            ),
        );
    }
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 1 + 64);
    let start = f.server().calls.len();
    for _ in 0..2 {
        advance(
            &f,
            step(
                Method::GET,
                skip(INBOX, "third"),
                error(410, "SyncStateNotFound"),
            ),
        );
        f.restart();
        advance(
            &f,
            get(listing(INBOX), partial(&first, skip(INBOX, "recent"))),
        );
        advance(
            &f,
            get(
                skip(INBOX, "recent"),
                partial(&second, skip(INBOX, "third")),
            ),
        );
    }
    advance(
        &f,
        get(
            skip(INBOX, "third"),
            partial(&[arrivals[64].state()], skip(INBOX, "cached")),
        ),
    );
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 1 + 65);
    advance(
        &f,
        get(
            skip(INBOX, "cached"),
            partial(&first, skip(INBOX, "history")),
        ),
    );
    // Every row so far has the same received time. Even a cached page
    // can hide a tie. Stop on the first older cached row.
    f.tune(|s| assert!(s.inbox_scan.is_some()));
    advance(
        &f,
        get(
            skip(INBOX, "history"),
            partial(&[old.state()], skip(INBOX, "deeper")),
        ),
    );
    f.tune(|s| {
        assert!(s.inbox_scan.is_none());
        assert!(s.inbox_gap);
        assert_eq!(s.streams[0].next, Some(skip(INBOX, &format!("past{past}"))));
    });
    assert_eq!(
        f.server().calls[start..]
            .iter()
            .filter(|c| c.path().ends_with("/$value"))
            .count(),
        1
    );
}

fn later_burst(f: &Fixture, n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let mut m = mail(&format!("later{i}"), DESK, "Later", "Just now.");
            m.at = "2026-12-03T10:00:00Z";
            f.know(&m);
            m.state()
        })
        .collect()
}

// Every check still owes the saved delta a turn.
fn check_and_advance(f: &Fixture, past: usize, step: Step, manual: bool) {
    f.expect([
        step,
        get(
            skip(INBOX, &format!("past{past}")),
            partial(&[], skip(INBOX, &format!("past{}", past + 1))),
        ),
    ]);
    if manual {
        explicit_refresh(f).unwrap();
    } else {
        f.sync().unwrap();
    }
    f.sync().unwrap();
    f.done();
}

#[test]
fn a_cached_history_page_does_not_cancel_a_second_burst() {
    for resumed_later in [false, true] {
        let mut old = mail("old", DESK, "Older", "Cached.");
        old.at = "2026-11-01T08:00:00Z";
        let (mut f, mut first) = paused_burst_above(&[&old]);
        let checked = now() - 60;
        f.tune(|s| s.inbox_checked_at = Some(checked));
        for i in 33..45 {
            let m = mail(&format!("new{i}"), DESK, "Arrival", "This morning.");
            f.know(&m);
            first.push(m);
        }
        let tail: Vec<_> = first[32..].iter().map(Mail::state).collect();
        let later = later_burst(&f, 33);
        f.server().lookups = true;
        for i in 0..3 {
            check_and_advance(
                &f,
                3 + i * 2,
                get(listing(INBOX), partial(&later[..32], skip(INBOX, "later"))),
                i == 0,
            );
            let saved = if i < 2 {
                get(skip(INBOX, "recent"), partial(&tail, skip(INBOX, "older")))
            } else {
                get(
                    skip(INBOX, "older"),
                    partial(&[old.state()], skip(INBOX, "history")),
                )
            };
            check_and_advance(&f, 4 + i * 2, saved, false);
        }
        f.restart();
        f.server().lookups = true;
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 78);
        if resumed_later {
            f.tune(|s| s.last_inbox_check = now() - 60);
            check_and_advance(
                &f,
                9,
                get(listing(INBOX), partial(&later[..32], skip(INBOX, "later"))),
                false,
            );
            f.restart();
            f.server().lookups = true;
        }
        let past = if resumed_later { 10 } else { 9 };
        check_and_advance(
            &f,
            past,
            get(
                skip(INBOX, "later"),
                complete(&later[32..], delta(INBOX, "peek")),
            ),
            false,
        );
        assert_eq!(f.mailbox(|m| m.count()).unwrap(), 79);
        f.tune(|s| {
            assert_eq!(
                s.streams[0].next,
                Some(skip(INBOX, &format!("past{}", past + 1)))
            );
            assert_eq!(s.inbox_checked_at, Some(checked));
            assert!(s.inbox_gap);
            assert!(s.inbox_scan.is_none());
        });
    }
}

#[test]
fn a_lost_link_still_reaches_the_gap_when_new_arrivals_shift_a_cached_page() {
    let (mut f, first) = paused_burst();
    check_and_advance(
        &f,
        3,
        step(
            Method::GET,
            skip(INBOX, "recent"),
            error(410, "SyncStateNotFound"),
        ),
        false,
    );
    f.restart();
    let later = later_burst(&f, 32);
    for i in 4..7 {
        check_and_advance(
            &f,
            i,
            get(listing(INBOX), partial(&later, skip(INBOX, "second"))),
            false,
        );
    }
    let cached: Vec<_> = first[..32].iter().map(Mail::state).collect();
    check_and_advance(
        &f,
        7,
        get(
            skip(INBOX, "second"),
            partial(&cached, skip(INBOX, "third")),
        ),
        false,
    );
    f.restart();
    f.server().lookups = true;
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 64);
    check_and_advance(
        &f,
        8,
        get(
            skip(INBOX, "third"),
            complete(&[first[32].state()], delta(INBOX, "peek")),
        ),
        false,
    );
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 65);
    f.tune(|s| assert_eq!(s.streams[0].next, Some(skip(INBOX, "past9"))));
}

#[test]
fn a_front_check_without_an_import_boundary_leaves_history_with_the_import() {
    let arrival = mail("fresh", DESK, "New", "New message.");
    let f = Fixture::new(&[INBOX], &[&arrival]);
    f.expect([get(listing(INBOX), partial(&[], skip(INBOX, "import1")))]);
    f.sync().unwrap();
    f.expect([get(
        listing(INBOX),
        partial(&[arrival.state()], skip(INBOX, "duplicate")),
    )]);
    explicit_refresh(&f).unwrap();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 1);
    f.tune(|s| {
        assert!(s.inbox_scan.is_none());
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "import1")));
    });
    f.done();
}

#[test]
fn a_live_delta_verifies_continuations_before_reusing_bodies() {
    for paired in [false, true] {
        let mut mail: Vec<_> = (0..32)
            .map(|i| mail(&format!("item{i}"), DESK, "Note", "Original."))
            .collect();
        let known: Vec<_> = mail.iter().collect();
        let mut f = Fixture::new(&[INBOX], &known);
        f.server().paired_reads = paired;
        f.server().lookups = true;
        f.expect([holds(INBOX, &known)]);
        f.settle();
        let rows: Vec<_> = mail.iter().map(Mail::state).collect();
        let next = skip(INBOX, "continuation");
        let start = f.server().calls.len();
        f.expect([get(delta(INBOX, "1"), partial(&rows[..16], next.clone()))]);
        f.sync().unwrap();
        f.restart();
        // All listing entries still describe the older versions. Only
        // the by-ID read reveals the two edits in the second half.
        let edited = [20, 27]; // Cache hits between the two downloads.
        for i in edited {
            mail[i].version += 1;
            mail[i].mime = mail[i].mime.replace("Original.", "Revised.");
            f.know(&mail[i]);
        }
        f.expect([get(next, complete(&rows[16..], delta(INBOX, "2")))]);
        f.settle();
        f.done();
        assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "2")));
        for i in edited {
            assert_eq!(
                f.mailbox(|m| m.message(&mail[i].id)).unwrap().body.trim(),
                "Revised."
            );
        }
        let server = f.server();
        let calls = &server.calls[start..];
        for m in &mail[16..] {
            assert!(calls.iter().any(|c| c.path() == m.path()));
        }
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.path().ends_with("/$value"))
                .count(),
            2,
            "paired {paired}"
        );
    }
}

#[test]
fn a_slow_front_check_during_a_live_delta_leaves_a_turn_for_archive() {
    let f = Fixture::new(&[INBOX, ARCHIVE], &[]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[])]);
    f.settle();
    let saved = skip(INBOX, "saved");
    f.expect([get(delta(INBOX, "1"), partial(&[], saved.clone()))]);
    f.sync().unwrap();
    f.tune(|state| {
        assert_eq!(state.turn, 1);
        state.last_inbox_check -= 20;
    });
    f.expect([
        get(listing(INBOX), complete(&[], delta(INBOX, "peek"))),
        news(ARCHIVE, "1", &[], "2"),
    ]);
    f.sync().unwrap();
    // The head read outlasted the interval. Even a broken continuation
    // cannot keep Archive waiting behind repeated overdue Inbox requests.
    f.tune(|state| state.last_inbox_check -= 20);
    f.server().broken = Some((INBOX, 500, "ErrorInternalServerError"));
    f.sync().unwrap();
    f.done();
    assert_eq!(f.cursor("archive"), Some(delta(ARCHIVE, "2")));
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
}

#[test]
fn explicit_inbox_refresh_borrows_a_live_turn_without_skipping_the_next_folder() {
    let new = mail("fresh", DESK, "Arrived today", "Five seconds later.");
    let f = Fixture::new(&[INBOX, ARCHIVE, FILINGS], &[&new]);
    f.expect([holds(INBOX, &[]), holds(ARCHIVE, &[]), holds(FILINGS, &[])]);
    f.settle();
    f.sync().unwrap();
    f.tune(|state| {
        assert_eq!(state.turn, 1);
        state.last_inbox_check = now() - 5;
    });
    f.expect([
        news(INBOX, "1", &[new.state()], "2"),
        news(ARCHIVE, "1", &[], "2"),
    ]);
    assert_eq!(explicit_refresh(&f).unwrap()["more"], true);
    assert_eq!(f.places("arrived"), ["inbox"]);
    assert_eq!(f.sync().unwrap()["more"], true);
    f.done();
}

#[test]
fn explicit_inbox_refresh_can_see_a_third_wave_before_older_pages_finish() {
    let known = mail("known", DESK, "Yesterday", "Known.");
    let morning = mail("morning", DESK, "Morning", "First wave.");
    let noon = mail("noon", DESK, "Lunch", "Second wave.");
    let evening = mail("evening", DESK, "Evening", "Third wave.");
    let f = Fixture::new(&[INBOX], &[&known, &morning, &noon, &evening]);
    f.expect([get(
        listing(INBOX),
        partial(&[known.state()], skip(INBOX, "history")),
    )]);
    f.sync().unwrap();
    for (row, previous, link) in [
        (&morning, None, "gap"),
        (&noon, Some(&morning), "second"),
        (&evening, Some(&noon), "third"),
    ] {
        let mut items = vec![row.state()];
        if let Some(previous) = previous {
            items.extend([previous.state(), history_row()]);
        }
        f.expect([get(listing(INBOX), partial(&items, skip(INBOX, link)))]);
        assert_eq!(explicit_refresh(&f).unwrap()["more"], true);
        f.done();
    }
    assert_eq!(f.places("evening"), ["inbox"]);
    f.expect([
        get(skip(INBOX, "history"), partial(&[], skip(INBOX, "rest"))),
        get(
            skip(INBOX, "gap"),
            complete(&[known.state()], delta(INBOX, "unused")),
        ),
    ]);
    f.sync().unwrap();
    f.sync().unwrap();
    f.done();
}

#[test]
fn explicit_inbox_refresh_preserves_gap_retries_across_restarts() {
    let known = mail("known", DESK, "Yesterday", "Known.");
    let morning = mail("morning", DESK, "Morning", "First wave.");
    let mut f = Fixture::new(&[INBOX], &[&known, &morning]);
    f.expect([
        get(
            listing(INBOX),
            partial(&[known.state()], skip(INBOX, "old0")),
        ),
        get(
            listing(INBOX),
            partial(&[morning.state()], skip(INBOX, "gap")),
        ),
    ]);
    f.sync().unwrap();
    explicit_refresh(&f).unwrap();
    for attempt in 0..3 {
        if attempt > 0 {
            f.restart();
            f.tune(|s| s.last_inbox_check = now() - 20);
            f.expect([get(
                listing(INBOX),
                partial(&[morning.state(), history_row()], skip(INBOX, "unused")),
            )]);
            explicit_refresh(&f).unwrap();
            f.tune(|s| assert_eq!(s.head_failures, attempt));
        }
        f.expect([
            get(
                skip(INBOX, &format!("old{attempt}")),
                partial(&[], skip(INBOX, &format!("old{}", attempt + 1))),
            ),
            step(
                Method::GET,
                skip(INBOX, "gap"),
                error(500, "ErrorInternalServerError"),
            ),
        ]);
        f.sync().unwrap();
        assert_eq!(f.sync().unwrap()["partial"], true);
        f.done();
    }
    f.tune(|s| {
        assert!(s.inbox_scan.as_ref().unwrap().1.at_front());
        assert_eq!(s.streams[0].next, Some(skip(INBOX, "old3")));
    });
}

fn paged_inbox_delta() -> (Fixture, Mail, i64) {
    let newest = mail("newest", DESK, "Latest", "Already here.");
    let f = Fixture::new(&[INBOX], &[&newest]);
    f.expect([holds(INBOX, &[&newest])]);
    f.settle();
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "more")))]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|s| s.inbox_checked_at = Some(earlier));
    (f, newest, earlier)
}

fn expire_inbox_link(f: &mut Fixture, link: String) {
    f.expect([step(Method::GET, link, error(410, "SyncStateNotFound"))]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.done();
    f.restart();
}

#[test]
fn relisting_after_an_expired_delta_page_and_anchor_checks_the_inbox_immediately() {
    let (mut f, newest, earlier) = paged_inbox_delta();
    expire_inbox_link(&mut f, skip(INBOX, "more"));
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    expire_inbox_link(&mut f, delta(INBOX, "1"));
    assert_eq!(f.cursor("inbox"), None);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);

    // The replay was only retrying a lost page. No front check was interrupted.
    f.expect([get(
        listing(INBOX),
        partial(&[newest.state()], skip(INBOX, "old")),
    )]);
    let before = now();
    f.sync().unwrap();
    f.done();
    assert!((before..=now()).contains(&f.status()["inboxCheckedAt"].as_i64().unwrap()));
}

#[test]
fn an_interrupted_front_check_survives_expiry_of_the_replayed_delta_page() {
    let (mut f, newest, earlier) = paged_inbox_delta();
    let mut missed = mail("missing", DESK, "Earlier", "New to this device.");
    missed.at = "2026-11-01T08:00:00Z";
    f.know(&missed);
    f.expect([step(Method::GET, listing(INBOX), Err(Remote::WindowClosed))]);
    assert!(explicit_refresh(&f).is_err());
    f.tune(|s| assert!(s.front_pending));

    expire_inbox_link(&mut f, skip(INBOX, "more"));
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "replay")))]);
    f.sync().unwrap();
    expire_inbox_link(&mut f, skip(INBOX, "replay"));
    assert_eq!(f.cursor("inbox"), None);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);

    f.expect([get(
        listing(INBOX),
        partial(&[newest.state()], skip(INBOX, "old")),
    )]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.expect([
        get(
            skip(INBOX, "old"),
            complete(&[missed.state()], delta(INBOX, "2")),
        ),
        get(missed.path(), missed.state()),
    ]);
    f.sync().unwrap();
    assert_eq!(f.places("earlier"), ["inbox"]);
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.expect([news(INBOX, "2", &[], "3")]);
    f.sync().unwrap();
    f.done();
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
}

#[test]
fn relisting_an_expired_inbox_cannot_certify_a_gap_from_an_earlier_refresh() {
    let newest = mail("newest", DESK, "Latest", "Already here.");
    let mut missed = mail("missing", DESK, "Earlier", "New to this device.");
    missed.at = "2026-11-01T08:00:00Z";
    let mut f = Fixture::new(&[INBOX], &[&newest]);
    f.know(&missed);
    f.expect([holds(INBOX, &[&newest])]);
    f.settle();
    f.expect([get(delta(INBOX, "1"), partial(&[], skip(INBOX, "more")))]);
    f.sync().unwrap();
    let earlier = now() - 60;
    f.tune(|s| s.inbox_checked_at = Some(earlier));
    let top = || {
        get(
            listing(INBOX),
            partial(&[newest.state()], skip(INBOX, "old")),
        )
    };
    f.expect([top()]);
    explicit_refresh(&f).unwrap();
    f.tune(|s| assert!(s.inbox_gap));

    f.expect([step(
        Method::GET,
        skip(INBOX, "more"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.restart();
    // Losing only a continuation cannot certify the gap or discard the
    // folder checkpoint. The checkpoint itself must expire to force a relist.
    assert_eq!(f.cursor("inbox"), Some(delta(INBOX, "1")));
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.tune(|s| assert!(s.inbox_gap));
    f.expect([step(
        Method::GET,
        delta(INBOX, "1"),
        error(410, "SyncStateNotFound"),
    )]);
    assert_eq!(f.sync().unwrap()["recovering"], true);
    f.restart();
    assert_eq!(f.cursor("inbox"), None);
    f.expect([top()]);
    f.sync().unwrap();
    f.done();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    // The new listing only saw the cached first row. A tap can show
    // fresher messages, but cannot yet confirm the rest of the gap.
    f.restart();
    f.expect([top()]);
    explicit_refresh(&f).unwrap();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.expect([
        get(
            skip(INBOX, "old"),
            complete(&[missed.state()], delta(INBOX, "2")),
        ),
        get(missed.path(), missed.state()),
    ]);
    f.sync().unwrap();
    assert_eq!(f.mailbox(|m| m.count()).unwrap(), 2);
    // The follow-up can itself be paged. It must not make the next
    // check wait for a single-page response on a busy mailbox.
    f.expect([
        get(delta(INBOX, "2"), partial(&[], skip(INBOX, "last"))),
        get(skip(INBOX, "last"), complete(&[], delta(INBOX, "3"))),
    ]);
    f.sync().unwrap();
    assert_eq!(f.status()["inboxCheckedAt"], earlier);
    f.sync().unwrap();
    f.done();
    assert!(f.status()["inboxCheckedAt"].as_i64().unwrap() > earlier);
}
