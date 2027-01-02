//! A broken folder must neither drain the cache nor stall the rest of the account.
use super::*;

fn seed(server: &Shared, name: &str, count: u32) {
    for n in 1..=count {
        server.borrow_mut().deliver(name, &format!("{name} {n}"));
    }
}

#[test]
fn renumbering_waits_for_a_complete_search_even_across_missing_folders() {
    for name in ["INBOX", "Sent"] {
        for reply in ["NO [SERVERBUG] failed", "OK empty", "* SEARCH 1"] {
            let server = shared(MODERN);
            let mut store = Store::default();
            seed(&server, name, 4);
            store.sync(&server, 100);
            let previous = store.mail.clone();
            server.borrow_mut().renumber(name);
            server.borrow_mut().folder(name).search = Some(reply);
            for _ in 0..2 {
                let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
                assert!(store.done && coverage.limited, "{name}, {reply}");
                for key in previous.keys() {
                    assert!(store.mail.contains_key(key), "{key}, {reply}");
                }
            }
            if name != "INBOX" {
                server.borrow_mut().folder(name).listed = false;
                let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
                assert!(store.done && coverage.limited);
                assert!(previous.keys().all(|key| store.mail.contains_key(key)));
                server.borrow_mut().folder(name).listed = true;
            }
            server.borrow_mut().folder(name).search = None;
            store.sync(&server, 2);
            assert_same(&store, &server);
        }
    }
}

#[test]
fn a_late_status_cannot_mask_renumbering_before_an_interrupted_fetch() {
    let server = shared(MODERN);
    seed(&server, "INBOX", 1);
    let mut store = Store::default();
    store.sync(&server, 100);
    server.borrow_mut().renumber("INBOX");
    server.borrow_mut().deliver("INBOX", "New arrival");

    // The old Inbox status arrives after its tagged completion, while Sent is pending.
    let mut io = Connection::new(&server);
    io.replace_reply = Some((
        "STATUS \"Sent\"",
        "* STATUS INBOX (MESSAGES 1 UIDNEXT 2 UIDVALIDITY 11 UNSEEN 1 HIGHESTMODSEQ 2)\r\n\
         * STATUS Sent (MESSAGES 0 UIDNEXT 1 UIDVALIDITY 12 UNSEEN 0 HIGHESTMODSEQ 1)\r\n\
         {tag} OK done",
    ));
    io.cut_after = Some("UID FETCH");
    let (ids, coverage) = store.call(io, 1, false).unwrap();
    assert!(ids.is_empty() && coverage.limited && !store.done);
    assert!(covered_folders(store.cursor.as_deref().unwrap()).is_empty());
    assert!(store.mail.contains_key(&id("INBOX", 11, 1)));

    let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(ids, [id("INBOX", 111, 2)]);
    assert!(!store.done && store.mail.contains_key(&id("INBOX", 11, 1)));
    store.sync(&server, 1);
    assert_same(&store, &server);
}

#[test]
fn a_partial_fetch_keeps_renumbered_mail_until_replay() {
    for command in [
        "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)",
        "UID FETCH 1 (UID BODY.PEEK[])",
    ] {
        let server = shared(MODERN);
        seed(&server, "INBOX", 1);
        let mut store = Store::default();
        store.sync(&server, 100);
        server.borrow_mut().renumber("INBOX");
        let mut io = Connection::new(&server);
        io.replace_reply = Some((command, "* 1 FETCH (UID 1 FLAGS ())\r\n{tag} OK done"));
        let (ids, _) = store.call(io, 100, false).unwrap();
        assert!(ids.is_empty() && !store.done, "{command}");
        assert!(store.mail.contains_key(&id("INBOX", 11, 1)));
        assert!(covered_folders(store.cursor.as_deref().unwrap()).is_empty());

        let saved = store.cursor.clone();
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH");
        assert_eq!(store.call(io, 100, false).unwrap_err(), Error::Offline);
        assert_eq!(store.cursor, saved);
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_eq!(store.received, 2);
    }
}

#[test]
fn refusal_while_confirming_a_missing_uid_keeps_the_rest_of_the_page() {
    for skip in [false, true] {
        let server = shared(MODERN);
        seed(&server, "INBOX", 2);
        server.borrow_mut().mail("INBOX", 2).trouble = Trouble::Everything;
        let mut store = Store::default();
        let mut io = Connection::new(&server);
        io.replace_reply = Some((
            "UID FETCH 1:2 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "* 1 FETCH (UID 1 FLAGS () RFC822.SIZE 200)\r\n{tag} OK done",
        ));
        let (ids, _) = store.call(io, 100, skip).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 1)]);
        assert!(!store.done);
        server.borrow_mut().mail("INBOX", 2).trouble = Trouble::None;
        let (ids, _) = store.call(Connection::new(&server), 100, skip).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 2)]);
        assert!(store.done);
        assert_same(&store, &server);
    }
}

#[test]
fn a_truncated_fetch_replays_only_the_missing_update() {
    let server = shared(MODERN);
    seed(&server, "INBOX", 1);
    let mut store = Store::default();
    store.sync(&server, 100);
    server.borrow_mut().flag("INBOX", 1, "\\Flagged", true);
    server.borrow_mut().deliver("INBOX", "New");
    let mut io = Connection::new(&server);
    io.replace_reply = Some((
        "UID FETCH 1:2 (UID FLAGS INTERNALDATE RFC822.SIZE)",
        "* 2 FETCH (UID 2 FLAGS () RFC822.SIZE 200)\r\n{tag} OK done",
    ));
    let (ids, _) = store.call(io, 100, false).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 2)]);
    assert!(!store.done && !store.mail[&id("INBOX", 11, 1)].starred);
    let (ids, _) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 1)]);
    assert!(store.done);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_restored_validity_keeps_every_reappearing_id_until_it_is_fetched() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "Sent", 5);
    store.sync(&server, 100);
    server.borrow_mut().renumber("Sent");
    server.borrow_mut().folder("Sent").search = Some("OK empty");
    store.call(Connection::new(&server), 100, false).unwrap();
    server.borrow_mut().folder("Sent").validity = 12;
    server.borrow_mut().folder("Sent").search = None;
    server.borrow_mut().expunge("Sent", 2);
    for _ in 0..4 {
        store.call(Connection::new(&server), 1, false).unwrap();
        for uid in [1, 3, 4, 5] {
            assert!(store.mail.contains_key(&id("Sent", 12, uid)));
        }
    }
    assert!(store.done);
    assert_same(&store, &server);
}

#[test]
fn a_temporary_list_omission_limits_coverage_until_it_returns() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "Archive", 1);
    store.sync(&server, 100);
    server.borrow_mut().folder("Archive").listed = false;
    let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert!(coverage.limited && store.done);
    assert_same(&store, &server);
    server.borrow_mut().folder("Archive").listed = true;
    let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert!(coverage.is_complete() && store.done);
}

#[test]
fn denied_examines_yield_to_later_folders_and_end_the_round() {
    for deny_inbox in [false, true] {
        let server = shared(MODERN);
        let mut store = Store::default();
        {
            let mut server = server.borrow_mut();
            server.folders.truncate(1);
            if deny_inbox {
                server.deliver("INBOX", "First");
                server.folder("INBOX").deny_examine = true;
            }
            for n in (1 + u32::from(deny_inbox))..=21 {
                let name = format!("Box {n}");
                server.folders.push(Folder::new(&name, "", 100 + n));
                server.deliver(&name, &name);
                server.folder(&name).deny_examine = n <= 20;
            }
        }
        // Every STATUS succeeds, but the first twenty visits are denied.
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
        let mut expected = Vec::new();
        if !deny_inbox {
            let uid = server.borrow_mut().deliver("INBOX", "Recent");
            expected.push(id("INBOX", 11, uid));
        }
        expected.push(id("Box 21", 121, 1));
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(ids, expected);
        assert!(coverage.limited && store.done);
        let covered = covered_folders(store.cursor.as_deref().unwrap());
        assert!(covered.iter().any(|name| name == "Box 21"));
        assert!(!covered.iter().any(|name| name == "Box 20"));

        // Even a completely unsuccessful round must reach an idle cursor.
        server.borrow_mut().deliver("Box 21", "Another");
        server.borrow_mut().folder("Box 21").deny_examine = true;
        for done in [false, true] {
            let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert!(ids.is_empty() && coverage.limited);
            assert_eq!(store.done, done);
        }
        for folder in &mut server.borrow_mut().folders {
            folder.deny_examine = false;
        }
        store.sync(&server, 100);
        assert_same(&store, &server);
    }
}

#[test]
fn an_inbox_denial_without_other_work_and_account_errors_still_surface() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 1);
    server.borrow_mut().folder("INBOX").deny_examine = true;
    assert_eq!(
        store
            .call(Connection::new(&server), 100, false)
            .unwrap_err(),
        Error::Forbidden
    );
    seed(&server, "Archive", 1);
    let mut io = Connection::new(&server);
    io.replace_reply = Some(("EXAMINE \"INBOX\"", "{tag} NO [AUTHORIZATIONFAILED] denied"));
    assert_eq!(store.call(io, 100, false).unwrap_err(), Error::Unauthorized);
    assert!(store.cursor.is_none());
}

#[test]
fn a_folder_that_breaks_the_connection_yields_to_other_folders_and_older_mail() {
    for (reply, error) in [
        (None, Error::Offline),
        (Some("* BYE unavailable"), Error::Server),
        (Some("wrong-tag OK unexpected"), Error::Protocol),
    ] {
        let server = shared(MODERN);
        let mut store = Store::default();
        seed(&server, "INBOX", 25);
        seed(&server, "Sent", 1);
        seed(&server, "Archive", 2);
        store.call(Connection::new(&server), 16, false).unwrap();
        let broken = || {
            let mut io = Connection::new(&server);
            io.cut_after = Some("EXAMINE \"Sent\"");
            io.cut_reply = reply;
            io
        };
        let (ids, coverage) = store.call(broken(), 100, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
        let newest = server.borrow_mut().deliver("INBOX", "Newest");
        let (ids, coverage) = store.call(broken(), 100, false).unwrap();
        assert_eq!(ids.first(), Some(&id("INBOX", 11, newest)));
        assert!(coverage.limited && !store.done);
        assert_eq!(store.mail.len(), 28);
        assert!(store.mail.contains_key(&id("Archive", 13, 2)));
        assert!(store.mail.contains_key(&id("INBOX", 11, 1)));
        // Sent dropped twice, with an arrival in between. The pass can
        // finish, but a fresh check must still report the outage.
        let (ids, coverage) = store.call(broken(), 100, false).unwrap();
        assert!(ids.is_empty() && store.done && coverage.limited);
        assert_eq!(store.call(broken(), 100, false).unwrap_err(), error);
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_repeated_disconnect_opening_sent_can_end_the_pass_with_a_limited_cursor() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 2);
    seed(&server, "Sent", 1);
    let broken = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("EXAMINE \"Sent\"");
        io
    };
    let (ids, _) = store.call(broken(), 100, false).unwrap();
    assert_eq!(ids.len(), 2);
    assert!(!store.done);
    for _ in 0..2 {
        assert_eq!(store.call(broken(), 100, false), Err(Error::Offline));
    }

    // Preserve evidence of the interrupted connection. A fresh connection
    // must check the Inbox before the current round can finish.
    let (ids, coverage) = store.call(broken(), 100, true).unwrap();
    assert!(ids.is_empty() && coverage.limited && !store.done);
    assert!(covered_folders(store.cursor.as_deref().unwrap()).is_empty());
    let latest = server.borrow_mut().deliver("INBOX", "Parcel received");
    let (ids, coverage) = store.call(broken(), 100, false).unwrap();
    assert_eq!(ids, [id("INBOX", 11, latest)]);
    assert!(store.done && coverage.limited);
    let folders = covered_folders(store.cursor.as_deref().unwrap());
    assert!(folders.iter().any(|name| name == "inbox"));
    assert!(!folders.iter().any(|name| name == "sent"));

    let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids, [id("Sent", 12, 1)]);
    assert!(store.done && coverage.is_complete());
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_repeated_disconnect_reading_secondary_folder_state_keeps_the_last_good_copy() {
    for (command, error) in [
        ("EXAMINE \"Sent\"", Error::WindowClosed),
        ("UID SEARCH", Error::Offline),
        ("UID FETCH 1:1 (UID FLAGS)", Error::Offline),
    ] {
        let server = shared(MODERN);
        let mut store = Store::default();
        seed(&server, "INBOX", 1);
        seed(&server, "Sent", 1);
        store.sync(&server, 100);
        let saved = store.mail.clone();
        if command.starts_with("UID FETCH") {
            server.borrow_mut().flag("Sent", 1, "\\Flagged", true);
        } else {
            server.borrow_mut().deliver("Sent", "Receipt");
        }
        let broken = || {
            let mut io = Connection::new(&server);
            io.cut_after = Some(command);
            io.error = Some(error);
            io
        };
        for _ in 0..2 {
            assert_eq!(store.call(broken(), 100, false), Err(error), "{command}");
        }
        let (ids, coverage) = store.call(broken(), 100, true).unwrap();
        assert!(
            ids.is_empty() && coverage.limited && !store.done,
            "{command}"
        );
        let (ids, coverage) = store.call(broken(), 100, false).unwrap();
        assert!(
            ids.is_empty() && coverage.limited && store.done,
            "{command}"
        );
        assert_eq!(store.mail, saved, "{command}");
        let covered = covered_folders(store.cursor.as_deref().unwrap());
        assert!(!covered.iter().any(|name| name == "sent"));
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_repeated_disconnect_cannot_reopen_the_same_pass_on_every_inbox_arrival() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "Sent", 1);
    for n in 1..=3 {
        let uid = server
            .borrow_mut()
            .deliver("INBOX", &format!("Delivery {n}"));
        let mut io = Connection::new(&server);
        io.cut_after = Some("EXAMINE \"Sent\"");
        let (ids, coverage) = store.call(io, 100, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, uid)]);
        assert!(coverage.limited);
        assert_eq!(store.done, n == 3);
    }
    store.sync(&server, 100);
    assert_same(&store, &server);
}

#[test]
fn a_body_deadline_in_sent_cannot_restart_the_import_on_each_inbox_delivery() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 2);
    store.sync(&server, 100);
    seed(&server, "Sent", 1);
    server.borrow_mut().mail("Sent", 1).size = Some(20 << 20);
    let stuck = id("Sent", 12, 1);
    for n in 1..=8 {
        let uid = server
            .borrow_mut()
            .deliver("INBOX", &format!("Delivery {n}"));
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 1 (UID BODY.PEEK[])");
        io.cut_reply = Some("* 1 FETCH (UID 1 BODY[] {20971520}\r\npartial");
        io.error = Some(Error::WindowClosed);
        let (ids, coverage) = store.call(io, 100, false).unwrap();
        assert!(ids.contains(&id("INBOX", 11, uid)));
        if store.done {
            assert!(coverage.is_complete());
            break;
        }
        assert!(coverage.limited);
        assert_eq!(coverage.unavailable, usize::from(ids.contains(&stuck)));
    }
    assert!(
        store.done,
        "a short background window must eventually settle"
    );
    let header = &store.mail[&stuck];
    assert!(header.body.is_empty() && crate::body_unavailable(header));
    assert_eq!(header.subject, "Sent 1");
    let repaired = message(Connection::new(&server), "ada", "pw", "acct", &stuck).unwrap();
    store.mail.insert(stuck, repaired);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_repeated_disconnect_opening_the_inbox_still_needs_a_connection() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 1);
    for skip in [false, false, true] {
        let mut io = Connection::new(&server);
        io.cut_after = Some("EXAMINE \"INBOX\"");
        assert_eq!(store.call(io, 100, skip), Err(Error::Offline));
        assert!(store.cursor.is_none());
    }
    store.sync(&server, 100);
    assert_same(&store, &server);
}

#[test]
fn a_broken_status_is_isolated_and_retried_on_the_next_round() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 1);
    seed(&server, "Sent", 1);
    seed(&server, "Archive", 1);
    for _ in 0..3 {
        let mut io = Connection::new(&server);
        io.cut_after = Some("STATUS \"Sent\"");
        let (_, coverage) = store.call(io, 100, false).unwrap();
        assert!(coverage.limited);
    }
    assert!(store.done);
    assert_eq!(store.subjects(), ["Archive 1", "INBOX 1"]);
    store.sync(&server, 100);
    assert_same(&store, &server);
}

#[test]
fn inbox_status_recovers_during_a_long_archive_backfill() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 1);
    seed(&server, "Archive", 10_000);
    store.call(Connection::new(&server), 16, false).unwrap();
    assert!(!store.done);

    // First lose the pipeline, then the individual Inbox probe.
    for _ in 0..2 {
        let mut io = Connection::new(&server);
        io.cut_after = Some("STATUS \"INBOX\"");
        let (ids, coverage) = store.call(io, 1, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
    }
    let newest = server.borrow_mut().deliver("INBOX", "New arrival");
    let inbox = id("INBOX", 11, newest);
    for round in 0..4 {
        let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
        assert!(!store.done);
        let inventory = Inventory::read(store.cursor.as_deref().unwrap());
        if round == 0 {
            // The connection recovered but this page skipped the source.
            assert_eq!(inventory.same_generation(&inbox), None);
        }
        if ids.first() == Some(&inbox) {
            assert_eq!(inventory.same_generation(&inbox), Some(true));
            break;
        }
    }
    assert_eq!(store.mail[&inbox].subject, "New arrival");
    assert_harmless(&server);
}

#[test]
fn persistent_status_disconnects_leave_room_for_new_mail_and_backfill() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "Sent", 1);
    seed(&server, "Archive", 20);
    let broken = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("STATUS \"Sent\"");
        io
    };
    for _ in 0..2 {
        let (ids, coverage) = store.call(broken(), 1, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
    }
    // Each call starts from the serialized checkpoint on a fresh connection.
    for round in 0..2 {
        let uid = server.borrow_mut().deliver("INBOX", "New arrival");
        let (ids, _) = store.call(broken(), 1, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, uid)]);
        for offset in 0..2 {
            let (ids, _) = store.call(broken(), 1, false).unwrap();
            assert_eq!(ids, [id("Archive", 13, 20 - 2 * round - offset)]);
        }
        let (ids, coverage) = store.call(broken(), 1, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
    }
    store.sync(&server, 1);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn one_refused_message_does_not_block_the_rest_of_the_page() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 30);
    seed(&server, "Sent", 2);
    server.borrow_mut().mail("INBOX", 30).trouble = Trouble::Everything;
    store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(store.mail.len(), 31);
    assert!(!store.done);
    assert_eq!(
        store
            .call(Connection::new(&server), 100, false)
            .unwrap_err(),
        Error::Server
    );
    let (ids, coverage) = store.call(Connection::new(&server), 100, true).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 30)]);
    assert!(store.done && coverage.unavailable == 1);
}

#[test]
fn an_interrupted_folder_gets_another_turn_during_a_long_backfill() {
    let server = shared(MODERN);
    seed(&server, "INBOX", 40);
    seed(&server, "Sent", 1);
    let mut store = Store {
        cursor: Some(r#"{"v":1,"i":true,"f":[{"n":"INBOX"},{"n":"Sent"}]}"#.into()),
        ..Store::default()
    };
    store.call(Connection::new(&server), 16, false).unwrap();
    let mut io = Connection::new(&server);
    io.cut_after = Some("EXAMINE \"Sent\"");
    store.call(io, 1, false).unwrap();
    for _ in 0..3 {
        let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(store.mail[&ids[0]].folder, "inbox");
    }
    let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(ids, [id("Sent", 12, 1)]);
    store.sync(&server, 100);
    assert_same(&store, &server);
}

#[test]
fn a_count_change_during_search_invalidates_removals_until_a_stable_scan() {
    for (arrival, removal) in [(true, false), (false, true), (true, true)] {
        let server = shared(MODERN);
        let mut store = Store::default();
        seed(&server, "INBOX", 2);
        store.sync(&server, 100);
        server.borrow_mut().expunge("INBOX", 2);
        server.borrow_mut().deliver("INBOX", "Third");
        // AUTHENTICATE, CAPABILITY, LIST, four STATUS commands and EXAMINE.
        // The mock reports the change after the hits, before the tagged OK.
        server.borrow_mut().meanwhile = Some((
            8,
            Box::new(move |server| {
                assert!(server.log.last().unwrap().starts_with("UID SEARCH"));
                if removal {
                    server.expunge("INBOX", 3);
                }
                if arrival {
                    server.deliver("INBOX", "Fourth");
                }
                if !removal {
                    server.folder("INBOX").search = Some("* SEARCH 3 4");
                }
            }),
        ));
        let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert!(store.done && coverage.limited);
        assert!(store.mail.contains_key(&id("INBOX", 11, 1)));
        assert!(store.mail.contains_key(&id("INBOX", 11, 2)));
        if arrival {
            assert!(store.mail.contains_key(&id("INBOX", 11, 4)));
        }
        let saved = Inventory::read(store.cursor.as_deref().unwrap());
        assert!(!saved.has_retirements());
        assert!(!saved.complete.iter().any(|name| name == "inbox"));

        server.borrow_mut().folder("INBOX").search = None;
        let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert!(store.done && coverage.is_complete());
        assert_same(&store, &server);
    }
}

#[test]
fn an_expunge_cannot_mask_a_truncated_search_at_the_same_modseq() {
    for reply in ["* SEARCH 3", "* SEARCH 4"] {
        let server = shared(MODERN);
        let mut store = Store::default();
        seed(&server, "INBOX", 2);
        store.sync(&server, 100);
        server.borrow_mut().expunge("INBOX", 1);
        server.borrow_mut().deliver("INBOX", "Third");
        server.borrow_mut().deliver("INBOX", "Fourth");
        server.borrow_mut().folder("INBOX").search = Some(reply);

        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(ids.len(), 1);
        assert!(store.done && coverage.limited);
        assert!(store.mail.contains_key(&id("INBOX", 11, 1)));
        let covered = covered_folders(store.cursor.as_deref().unwrap());
        assert!(!covered.iter().any(|name| name == "inbox"));

        // No further mailbox change will prompt CONDSTORE to revisit this folder.
        server.borrow_mut().folder("INBOX").search = None;
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(ids.len(), 1);
        assert!(store.done && coverage.is_complete());
        assert_same(&store, &server);
    }
}

#[test]
fn a_missing_middle_uid_and_an_expunge_are_reconciled_on_the_same_page() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 2);
    store.sync(&server, 100);
    server.borrow_mut().expunge("INBOX", 1);
    seed(&server, "INBOX", 3);
    let mut io = Connection::new(&server);
    io.replace_reply = Some(("UID SEARCH", "* SEARCH 3 5\r\n{tag} OK truncated"));
    let (_, coverage) = store.call(io, 100, false).unwrap();
    assert!(store.done && coverage.is_complete());
    assert_same(&store, &server);
}

#[test]
fn ordinary_appends_only_check_new_uids_even_when_the_server_skips_numbers() {
    for next in [3, 9] {
        let server = shared(MODERN);
        let mut store = Store::default();
        seed(&server, "INBOX", 2);
        store.sync(&server, 100);
        server.borrow_mut().log.clear();
        server.borrow_mut().folder("INBOX").next = next;
        server.borrow_mut().deliver("INBOX", "New");
        store.sync(&server, 100);
        assert_same(&store, &server);
        let server = server.borrow();
        assert!(!server.log.iter().any(|cmd| cmd.ends_with("UID 1:*")));
        let checks: Vec<_> = server
            .log
            .iter()
            .filter(|cmd| cmd.starts_with("UID FETCH ") && cmd.ends_with("(UID FLAGS)"))
            .map(String::as_str)
            .collect();
        if next == 3 {
            assert!(checks.is_empty());
        } else {
            assert!(checks.contains(&"UID FETCH 3:9 (UID FLAGS)"));
            assert!(checks.iter().all(|cmd| cmd.starts_with("UID FETCH 3:")));
        }
    }
}

#[test]
fn a_refused_sparse_uid_check_falls_back_to_search() {
    let server = shared(MODERN);
    let mut store = Store::default();
    seed(&server, "INBOX", 2);
    store.sync(&server, 100);
    server.borrow_mut().folder("INBOX").next = 9;
    server.borrow_mut().deliver("INBOX", "New");
    server.borrow_mut().log.clear();
    let mut io = Connection::new(&server);
    io.replace_reply = Some(("UID FETCH 3:9 (UID FLAGS)", "{tag} NO unavailable"));
    let (_, coverage) = store.call(io, 100, false).unwrap();
    assert!(store.done && coverage.is_complete());
    assert!(
        server
            .borrow()
            .log
            .iter()
            .any(|cmd| cmd.ends_with("UID 1:*"))
    );
    assert_same(&store, &server);
}
