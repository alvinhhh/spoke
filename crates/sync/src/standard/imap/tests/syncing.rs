use super::*;

/// A change by someone else.
fn disturb(server: &mut Server, random: &mut Random) {
    let names: Vec<String> = server.folders.iter().map(|f| f.name.clone()).collect();
    let name = names[random.below(names.len())].as_str();
    let uids: Vec<u32> = server.folder(name).mail.iter().map(|m| m.uid).collect();
    let uid = uids.get(random.below(uids.len().max(1))).copied();
    let number = server.modseq;
    match (random.below(14), uid) {
        (0..=3, _) => _ = server.deliver(name, &format!("Mail {number}")),
        (4..=7, Some(uid)) => {
            let flags = ["\\Seen", "\\Flagged", "\\Deleted", "Work"];
            let flag = flags[random.below(flags.len())];
            server.flag(name, uid, flag, random.below(2) == 0);
        }
        (8, Some(uid)) => server.expunge(name, uid),
        (9 | 10, Some(uid)) => {
            let target = names[random.below(names.len())].as_str();
            server.shift(name, uid, target);
        }
        (11, _) => server.renumber(name),
        (12, _) if name.starts_with("Project") => server.folders.retain(|f| f.name != name),
        (12, _) if names.len() < 9 => {
            // A folder that is created again must not have the old number.
            let name = format!("Project {}", random.below(3));
            if server.find(&name).is_none() {
                let folder = Folder::new(&name, "", 1000 + number as u32);
                server.folders.push(folder);
            }
        }
        (13, _) if name != "INBOX" => {
            let folder = server.folder(name);
            match random.below(3) {
                0 => folder.listed ^= true,
                1 => folder.refused ^= true,
                _ => folder.search = folder.search.xor(Some("OK nothing")),
            }
        }
        _ => {}
    }
}

/// Runs many syncs with random changes before and during each, and with connections
/// that end at random. In the end the store has to match the server.
fn survive(caps: &str, limit: usize, first: u64) {
    for seed in first..first + seeds() as u64 {
        let server = shared(caps);
        server.borrow_mut().limit = limit;
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut store = Store::default();
        for _ in 0..20 {
            for _ in 0..random.below(7) {
                disturb(&mut server.borrow_mut(), &mut random);
            }
            if random.below(2) == 0 {
                let mut other = Random(random.0 | 1);
                let event = move |server: &mut Server| {
                    for _ in 0..3 {
                        disturb(server, &mut other);
                    }
                };
                server.borrow_mut().meanwhile = Some((random.below(30), Box::new(event)));
            }
            let mut io = Connection::new(&server);
            io.chunk = 1 + random.below(300);
            if random.below(3) == 0 {
                io.cut = Some(random.below(9000));
            }
            let size = 1 + random.below(30) as u16;
            if let Err(e) = store.call(io, size, false) {
                let passing = [Error::Offline, Error::Server, Error::Protocol];
                assert!(passing.contains(&e), "seed {seed}: {e:?}");
            }
        }
        {
            let mut server = server.borrow_mut();
            server.meanwhile = None;
            for folder in &mut server.folders {
                (folder.listed, folder.refused, folder.search) = (true, false, None);
            }
        }
        store.settle(&server);
        println!("seed {seed}");
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn random_changes_end_in_the_state_of_a_modern_server() {
    survive(MODERN, 0, 1);
}

#[test]
fn random_changes_end_in_the_state_of_a_server_without_extensions() {
    survive(BASIC, 0, 100_000);
}

#[test]
fn random_changes_end_in_the_state_of_a_server_with_the_second_revision() {
    survive(SECOND, 0, 200_000);
}

#[test]
fn random_changes_end_in_the_state_of_a_server_with_a_message_limit() {
    survive(&format!("{MODERN} MESSAGELIMIT=3"), 3, 300_000);
    survive(&format!("{BASIC} MESSAGELIMIT=2"), 2, 400_000);
}

#[test]
fn random_changes_end_in_the_state_of_a_server_that_hides_its_limit() {
    survive(MODERN, 3, 500_000);
}

/// Adds messages with numbered subjects.
fn fill(server: &Shared, name: &str, count: usize) {
    for n in 1..=count {
        let subject = format!("{name} {n:03}");
        server.borrow_mut().deliver(name, &subject);
    }
}

fn filled(caps: &str) -> (Shared, Store) {
    let server = shared(caps);
    fill(&server, "INBOX", 9);
    fill(&server, "Sent", 4);
    fill(&server, "Archive", 2);
    let mut store = Store::default();
    store.sync(&server, 100);
    assert_same(&store, &server);
    server.borrow_mut().log.clear();
    (server, store)
}

#[test]
fn the_newest_mail_comes_first_and_one_sign_in_brings_many_messages() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 150);
    fill(&server, "Sent", 30);
    let mut store = Store::default();
    let (ids, coverage) = store.call(Connection::new(&server), 16, false).unwrap();
    let newest = (135..=150).rev().map(|uid| id("INBOX", 11, uid));
    assert_eq!(ids, newest.collect::<Vec<_>>());
    assert!(coverage.is_complete() && !store.done);
    // The next call starts with the other folder and goes on with older mail.
    let (ids, _) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids.len(), 100);
    assert_eq!(ids[0], id("Sent", 12, 30));
    assert_eq!(ids[16], id("INBOX", 11, 134));
    store.sync(&server, 100);
    assert_eq!((store.received, server.borrow().logins), (180, 3));
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_refresh_opens_only_what_changed() {
    let (server, mut store) = filled(MODERN);
    let opened = || {
        let log = std::mem::take(&mut server.borrow_mut().log);
        let opened = log.into_iter().filter(|c| c.starts_with("EXAMINE"));
        opened.collect::<Vec<_>>()
    };
    store.sync(&server, 100);
    assert!(opened().is_empty());
    server.borrow_mut().flag("Sent", 2, "\\Flagged", true);
    store.sync(&server, 100);
    assert_eq!(opened(), ["EXAMINE \"Sent\""]);
    assert_eq!(store.received, 16);
    assert_same(&store, &server);
}

#[test]
fn keyword_only_changes_without_condstore_fetch_only_changed_messages() {
    let (server, mut store) = filled(&format!("{BASIC} MESSAGELIMIT=2"));
    server.borrow_mut().limit = 2;
    let start = store.received;
    for (n, (label, on)) in [
        ("Work", true),
        ("Later", true),
        ("Work", false),
        ("Later", false),
    ]
    .into_iter()
    .enumerate()
    {
        // The oldest UID requires following every MESSAGELIMIT response.
        server.borrow_mut().flag("INBOX", 1, label, on);
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_eq!(store.received, start + n + 1);
        server.borrow_mut().log.clear();
        store.sync(&server, 100);
        assert!(server.borrow().log.iter().all(|c| !c.contains("BODY.")));
    }
    server.borrow_mut().flag("Sent", 4, "Later", true);
    store.settle(&server);
    assert_same(&store, &server);
    assert_eq!(store.received, start + 5);
}

#[test]
fn an_incomplete_flag_scan_preserves_cached_mail_until_the_next_check() {
    let (server, mut store) = filled(BASIC);
    server.borrow_mut().flag("INBOX", 1, "Work", true);
    store.sync(&server, 100);
    server.borrow_mut().flag("INBOX", 1, "Work", false);
    let before = store.received;
    let mut io = Connection::new(&server);
    io.replace_reply = Some(("UID FETCH 1:9 (UID FLAGS)", "{tag} OK truncated"));
    let (_, coverage) = store.call(io, 100, false).unwrap();
    assert!(coverage.limited && store.done);
    assert_eq!(store.received, before);
    assert_eq!(store.mail[&id("INBOX", 11, 1)].labels, ["Work"]);

    // A response containing only the newest UID is enough to retry below it.
    let mut io = Connection::new(&server);
    io.replace_reply = Some((
        "UID FETCH 1:9 (UID FLAGS)",
        "* 9 FETCH (UID 9 FLAGS ())\r\n{tag} OK truncated",
    ));
    let (_, coverage) = store.call(io, 100, false).unwrap();
    assert!(coverage.is_complete() && store.done);
    assert_eq!(store.received, before + 1);
    assert_same(&store, &server);
}

#[test]
fn keyword_order_and_private_flags_do_not_trigger_body_downloads() {
    let (server, mut store) = filled(BASIC);
    let initial_size = store.cursor.as_ref().unwrap().len();
    let label = "Long".repeat(24);
    server.borrow_mut().flag("INBOX", 1, &label, true);
    server.borrow_mut().flag("INBOX", 1, "Work", true);
    store.sync(&server, 100);
    assert_same(&store, &server);
    let before = store.received;
    assert!(store.cursor.as_ref().unwrap().len() < initial_size + 64);
    server.borrow_mut().mail("INBOX", 1).flags.reverse();
    server.borrow_mut().flag("INBOX", 1, "$Forwarded", true);
    store.sync(&server, 100);
    assert_eq!(store.received, before);
}

#[test]
fn an_older_basic_cursor_revalidates_once_and_resumes_between_pages() {
    let server = shared(BASIC);
    fill(&server, "INBOX", 5);
    server.borrow_mut().flag("INBOX", 1, "Work", true);
    let mut store = Store::default();
    store.sync(&server, 100);
    let mut old = cursor::State::read(store.cursor.as_deref()).unwrap();
    old.folders[0].keywords = None;
    store.cursor = Some(old.write().unwrap());
    server.borrow_mut().flag("INBOX", 1, "Work", false);

    store.call(Connection::new(&server), 2, false).unwrap();
    assert!(!store.done);
    assert_eq!(store.mail.len(), 5);
    let saved = store.cursor.clone();
    let mut io = Connection::new(&server);
    io.cut_after = Some("UID FETCH");
    assert!(store.call(io, 2, false).is_err());
    assert_eq!(store.cursor, saved);
    store.sync(&server, 2);
    assert_same(&store, &server);
    store.settle(&server);
    assert_eq!(store.received, 10);
}

/// Repeats a sync with a connection that ends after each number of bytes.
fn cut_everywhere(server: &Shared, before: &Store, error: Option<Error>) {
    let io = Connection::new(server);
    let sent = io.sent.clone();
    let mut whole = before.clone();
    whole.call(io, 100, false).unwrap();
    assert!(whole.done);
    let total = *sent.borrow();
    for cut in (0..total).step_by(1 + total / (10 * seeds())) {
        let mut store = before.clone();
        let mut io = Connection::new(server);
        (io.cut, io.error, io.chunk) = (Some(cut), error, 1 + cut % 90);
        match store.call(io, 100, false) {
            // What claims to be complete has to be.
            Ok(_) if store.done => assert_same(&store, server),
            Ok(_) => {}
            Err(e) => {
                assert_eq!(e, error.unwrap_or(Error::Offline));
                assert_eq!(store.cursor, before.cursor);
            }
        }
        store.sync(server, 100);
        assert_same(&store, server);
        assert_eq!(store.received, whole.received, "cut after {cut} bytes");
    }
}

#[test]
fn a_connection_that_ends_anywhere_neither_loses_nor_repeats_mail() {
    for caps in [MODERN, BASIC] {
        let (server, store) = filled(caps);
        cut_everywhere(&server, &Store::default(), None);
        {
            let mut server = server.borrow_mut();
            server.flag("INBOX", 3, "\\Flagged", true);
            server.flag("INBOX", 1, "Work", true);
            server.expunge("INBOX", 5);
            server.shift("INBOX", 7, "Archive");
            server.deliver("INBOX", "New");
            server.renumber("Sent");
        }
        cut_everywhere(&server, &store, None);
        cut_everywhere(&server, &store, Some(Error::WindowClosed));
        assert_harmless(&server);
    }
}

#[test]
fn a_renumbered_folder_keeps_each_message_until_its_replacement_arrives() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        let mut store = Store::default();
        store.sync(&server, 100);
        let old = store.mail.clone();
        server.borrow_mut().folder("INBOX").mail.reverse();
        server.borrow_mut().renumber("INBOX");
        for calls in 1..=4 {
            store.call(Connection::new(&server), 10, false).unwrap();
            assert_eq!(store.done, calls == 4);
            let inventory = Inventory::read(store.cursor.as_deref().unwrap());
            for uid in old.keys() {
                assert_eq!(inventory.same_generation(uid), Some(false));
            }
            let visible = store.mail.values().filter(|m| {
                !store.mail.values().any(|new| {
                    m.internet_id == new.internet_id && inventory.supersedes(&new.id, &m.id)
                })
            });
            let mut ids = visible.map(|m| &m.internet_id).collect::<Vec<_>>();
            let mut expected = old.values().map(|m| &m.internet_id).collect::<Vec<_>>();
            ids.sort();
            expected.sort();
            assert_eq!(ids, expected, "page {calls}");
        }
        assert_same(&store, &server);
    }
}

#[test]
fn a_restored_backup_replaces_mail_that_has_the_same_number() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        {
            let mut server = server.borrow_mut();
            let folder = server.folder("INBOX");
            folder.mail.truncate(5);
            folder.next = 6;
            folder.modseq = 5;
            server.modseq = 5;
            server.deliver("INBOX", "Another message");
        }
        store.sync(&server, 100);
        assert_same(&store, &server);
    }
}

#[test]
fn mail_is_removed_only_if_its_folder_is_really_gone() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        let all = store.subjects().len();
        // Not listed for a while, or not open for a while.
        server.borrow_mut().folder("Archive").listed = false;
        store.sync(&server, 100);
        assert_eq!(store.mail.len(), all);
        server.borrow_mut().folder("Archive").listed = true;
        server.borrow_mut().folder("Archive").refused = true;
        store.sync(&server, 100);
        assert_eq!(store.mail.len(), all);
        server.borrow_mut().folder("Archive").refused = false;
        store.sync(&server, 100);
        assert_eq!(store.received, all);
        server.borrow_mut().folders.retain(|f| f.name != "Archive");
        store.sync(&server, 100);
        assert_eq!(store.mail.len(), all - 2);
        assert_same(&store, &server);
    }
}

#[test]
fn an_unlisted_folder_can_temporarily_deny_access_without_losing_mail() {
    for caps in [MODERN, BASIC] {
        for status in ["NO [NOPERM] denied", "NO temporarily inaccessible"] {
            let (server, mut store) = filled(caps);
            let count = store.mail.len();
            {
                let mut server = server.borrow_mut();
                let archive = server.folder("Archive");
                archive.listed = false;
                archive.status_failure = Some(status);
                server.deliver("INBOX", "New arrival");
            }
            let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert!(coverage.limited);
            assert_eq!(store.mail.len(), count + 1);
            assert!(store.mail.contains_key(&id("Archive", 13, 1)));
            {
                let mut server = server.borrow_mut();
                let archive = server.folder("Archive");
                archive.listed = true;
                archive.status_failure = None;
            }
            let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert!(!coverage.limited);
            assert_eq!(store.received, count + 1);
            assert_same(&store, &server);
        }
    }
}

#[test]
fn an_unvisited_new_destination_keeps_the_source_visible_across_pages() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        let subject = store.mail[&id("INBOX", 11, 2)].subject.clone();
        {
            let mut server = server.borrow_mut();
            server.folders.push(Folder::new("Orders", "", 20));
            server.shift("INBOX", 2, "Orders");
            server.deliver("Orders", "A later order");
            server.deliver("INBOX", "A new message");
        }
        for round in 0..5 {
            store.call(Connection::new(&server), 1, false).unwrap();
            assert!(store.subjects().contains(&subject.as_str()), "page {round}");
            if store.done {
                break;
            }
        }
        assert!(store.done);
        assert!(!store.mail.contains_key(&id("INBOX", 11, 2)));
        assert_same(&store, &server);
    }
}

#[test]
fn a_move_to_a_populated_folder_survives_interrupted_examine_and_retry() {
    let (server, mut store) = filled(MODERN);
    let source = id("INBOX", 11, 2);
    let subject = store.mail[&source].subject.clone();
    let uid = server.borrow_mut().shift("INBOX", 2, "Archive");
    let interrupted = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("EXAMINE \"Archive\"");
        io
    };

    let (ids, coverage) = store.call(interrupted(), 100, false).unwrap();
    assert!(ids.is_empty() && coverage.limited && !store.done);
    assert_eq!(store.mail[&source].subject, subject);
    let saved = store.cursor.clone();
    assert!(Inventory::read(saved.as_deref().unwrap()).has_retirements());
    assert_eq!(
        store.call(interrupted(), 100, false).unwrap_err(),
        Error::Offline
    );
    assert_eq!(store.cursor, saved);
    assert_eq!(store.mail[&source].subject, subject);

    // A failed STATUS is not evidence that the destination is unchanged.
    server.borrow_mut().folder("Archive").status_failure = Some("NO [NOPERM] denied");
    let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert!(coverage.limited && store.done);
    assert_eq!(store.mail[&source].subject, subject);
    server.borrow_mut().folder("Archive").status_failure = None;

    // A tagged refusal leaves the connection usable, but the move unresolved.
    let mut io = Connection::new(&server);
    io.replace_reply = Some(("EXAMINE \"Archive\"", "{tag} NO [NOPERM] unavailable"));
    let (_, coverage) = store.call(io, 100, false).unwrap();
    assert!(coverage.limited && store.done);
    assert_eq!(store.mail[&source].subject, subject);

    server.borrow_mut().deliver("Archive", "More recent");
    store.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(store.mail[&source].subject, subject);
    let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(ids, [id("Archive", 13, uid)]);
    assert_eq!(store.mail[&ids[0]].subject, subject);
    assert!(store.done && !store.mail.contains_key(&source));
    assert_same(&store, &server);
}

#[test]
fn a_move_into_trash_that_never_answered_status_survives_restart() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        let mut store = Store::default();
        let source = id("INBOX", 11, 1);
        server.borrow_mut().deliver("INBOX", "Keep me");
        server.borrow_mut().folder("Trash").status_failure = Some("NO [NOPERM] denied");
        let (_, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
        assert!(store.done && coverage.limited && store.mail.contains_key(&source));

        let uid = server.borrow_mut().shift("INBOX", 1, "Trash");
        server.borrow_mut().deliver("Trash", "More recent");
        for round in 1..=3 {
            // A denied STATUS must neither force endless pages nor block other mail.
            server.borrow_mut().deliver("Archive", "Other mail");
            let (ids, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
            assert_eq!(ids, [id("Archive", 13, round)]);
            assert!(store.done && coverage.limited && store.mail.contains_key(&source));
            let saved = Inventory::read(store.cursor.as_deref().unwrap());
            assert!(saved.has_retirements());
            assert!(!saved.complete.iter().any(|name| name == "trash"));
        }

        server.borrow_mut().folder("Trash").status_failure = None;
        let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(ids, [id("Trash", 14, uid + 1)]);
        assert!(!store.done && store.mail.contains_key(&source));
        let (ids, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(ids, [id("Trash", 14, uid)]);
        assert!(store.done && coverage.is_complete());
        assert_same(&store, &server);
    }
}

#[test]
fn a_move_after_status_keeps_the_source_until_the_destination_is_checked_again() {
    for (target, clear) in [
        ("Trash", false),
        ("Sent", false),
        ("Sent", true),
        ("Orders", false),
    ] {
        let (server, mut store) = filled(BASIC);
        let source = id("INBOX", 11, 2);
        let subject = store.mail[&source].subject.clone();
        // AUTHENTICATE, CAPABILITY, LIST and all four STATUS replies precede
        // the scheduled Inbox flag check. Nothing else prompts that EXAMINE.
        server.borrow_mut().meanwhile = Some((
            7,
            Box::new(move |server| {
                assert_eq!(server.log.last().unwrap(), "EXAMINE \"INBOX\"");
                assert!(server.log.iter().any(|c| c.starts_with("STATUS \"Trash\"")));
                if target == "Orders" {
                    server.folders.push(Folder::new(target, "", 20));
                }
                if clear {
                    for uid in 1..=4 {
                        server.expunge(target, uid);
                    }
                }
                server.shift("INBOX", 2, target);
                server.deliver(target, "More recent");
            }),
        ));
        let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
        assert!(ids.is_empty() && !store.done && store.mail.contains_key(&source));
        let saved = Inventory::read(store.cursor.as_deref().unwrap());
        assert!(saved.has_retirements());
        assert!(
            !saved
                .complete
                .iter()
                .any(|name| name.eq_ignore_ascii_case(target))
        );

        let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(store.mail[&ids[0]].subject, "More recent");
        assert!(!store.done && store.mail.contains_key(&source));
        let (ids, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(store.mail[&ids[0]].subject, subject);
        assert!(store.done && coverage.is_complete());
        assert_same(&store, &server);
    }
}

#[test]
fn a_destination_revealed_after_list_prevents_an_apparent_deletion() {
    let (server, mut store) = filled(MODERN);
    let source = id("INBOX", 11, 2);
    {
        let mut server = server.borrow_mut();
        let mut orders = Folder::new("Orders", "", 20);
        orders.listed = false;
        server.folders.push(orders);
        server.shift("INBOX", 2, "Orders");
        // Both STATUS snapshots agree on every previously listed folder.
        server.meanwhile = Some((
            7,
            Box::new(|server| {
                assert_eq!(server.log.last().unwrap(), "EXAMINE \"INBOX\"");
                server.folder("Orders").listed = true;
            }),
        ));
    }
    let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
    assert!(ids.is_empty() && !store.done && store.mail.contains_key(&source));
    server.borrow_mut().folder("Orders").listed = false;
    let (ids, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
    assert!(ids.is_empty() && store.done && coverage.limited);
    assert!(store.mail.contains_key(&source));
    server.borrow_mut().folder("Orders").listed = true;
    let (ids, _) = store.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(ids, [id("Orders", 20, 1)]);
    assert!(store.done);
    assert_same(&store, &server);
}

#[test]
fn a_real_expunge_finishes_without_reopening_unchanged_destinations() {
    let (server, mut store) = filled(MODERN);
    server.borrow_mut().expunge("INBOX", 2);
    assert_eq!(store.sync(&server, 1), 1);
    assert_same(&store, &server);
    assert!(!Inventory::read(store.cursor.as_deref().unwrap()).has_retirements());
    for _ in 0..3 {
        server.borrow_mut().log.clear();
        assert_eq!(store.sync(&server, 1), 1);
        let server = server.borrow();
        assert!(!server.log.iter().any(|c| c.starts_with("EXAMINE ")));
        assert_eq!(
            server
                .log
                .iter()
                .filter(|c| c.starts_with("STATUS "))
                .count(),
            4
        );
    }
}

#[test]
fn denied_status_on_previously_empty_trash_holds_a_moved_message() {
    let (server, mut store) = filled(MODERN);
    let source = id("INBOX", 11, 2);
    let uid = server.borrow_mut().shift("INBOX", 2, "Trash");
    server.borrow_mut().folder("Trash").status_failure = Some("NO [NOPERM] denied");
    let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert!(ids.is_empty() && store.done && coverage.limited);
    assert!(store.mail.contains_key(&source));
    let saved = Inventory::read(store.cursor.as_deref().unwrap());
    assert!(saved.has_retirements());
    assert!(!saved.complete.iter().any(|name| name == "trash"));

    server.borrow_mut().folder("Trash").status_failure = None;
    let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids, [id("Trash", 14, uid)]);
    assert!(store.done && coverage.is_complete());
    assert_same(&store, &server);
}

#[test]
fn a_move_to_an_empty_folder_keeps_the_source_until_the_older_uid_arrives() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        let source = id("INBOX", 11, 2);
        let subject = store.mail[&source].subject.clone();
        {
            let mut server = server.borrow_mut();
            server.shift("INBOX", 2, "Trash");
            server.deliver("Trash", "More recent");
        }
        store.call(Connection::new(&server), 1, false).unwrap();
        assert!(store.subjects().contains(&"More recent"));
        assert!(store.subjects().contains(&subject.as_str()));
        store.sync(&server, 1);
        assert!(!store.mail.contains_key(&source));
        assert_same(&store, &server);
    }
}

#[test]
fn a_closed_or_partially_listed_destination_cannot_confirm_a_removal() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        let source = id("INBOX", 11, 2);
        {
            let mut server = server.borrow_mut();
            server.folders.push(Folder::new("Orders", "", 20));
            server.shift("INBOX", 2, "Orders");
            server.deliver("Orders", "More recent");
            server.folder("Orders").refused = true;
        }
        let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert!(coverage.limited && store.mail.contains_key(&source));
        {
            let mut server = server.borrow_mut();
            let orders = server.folder("Orders");
            orders.refused = false;
            orders.search = Some("* SEARCH 2");
        }
        let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert!(coverage.limited && store.mail.contains_key(&source));
        assert!(store.subjects().contains(&"More recent"));
        server.borrow_mut().folder("Orders").search = None;
        store.sync(&server, 1);
        assert!(!store.mail.contains_key(&source));
        assert_same(&store, &server);
    }
}

#[test]
fn a_changed_special_use_flag_refreshes_old_rows_without_a_status_change() {
    let server = shared(MODERN);
    server.borrow_mut().folders.retain(|f| f.name != "Archive");
    server
        .borrow_mut()
        .folders
        .push(Folder::new("Filed", "", 30));
    fill(&server, "Filed", 4);
    let mut store = Store::default();
    store.sync(&server, 100);
    let first = id("Filed", 30, 1);
    assert_eq!(store.mail[&first].folder, "Filed");
    // Previous releases stored no LIST role. Refresh this folder once
    // even when STATUS looks unchanged on the first upgraded sync.
    let mut legacy: serde_json::Value =
        serde_json::from_str(store.cursor.as_deref().unwrap()).unwrap();
    for item in legacy["f"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("role");
    }
    store.cursor = Some(legacy.to_string());
    for (flag, role) in [(r"\Archive", "archive"), ("", "Filed")] {
        let previous = store.received;
        server.borrow_mut().folder("Filed").flags = flag.into();
        store.sync(&server, 1);
        assert!(store.mail.values().all(|m| m.folder == role));
        assert_eq!(store.received, previous + 4);
        store.sync(&server, 1);
        assert_eq!(
            store.received,
            previous + 4,
            "the role has not changed again"
        );
    }
}

#[test]
fn a_wrong_answer_about_one_folder_removes_nothing_and_does_not_stop_the_others() {
    type Lie = fn(&mut Folder);
    let lies: [Lie; 3] = [
        |f| f.search = Some("OK nothing"),
        |f| f.search = Some("NO [SERVERBUG] the index is broken"),
        |f| f.counted = false,
    ];
    for caps in [MODERN, BASIC] {
        for lie in lies {
            let (server, mut store) = filled(caps);
            server.borrow_mut().expunge("Sent", 2);
            server.borrow_mut().deliver("Sent", "Hidden");
            server.borrow_mut().deliver("Archive", "New");
            lie(server.borrow_mut().folder("Sent"));
            let (_, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert!(coverage.limited && store.done);
            let subjects = store.subjects();
            assert!(subjects.contains(&"New") && !subjects.contains(&"Hidden"));
            for uid in [1, 3, 4] {
                assert!(store.mail.contains_key(&id("Sent", 12, uid)));
            }
            // It is looked at again until the answers make sense.
            server.borrow_mut().folder("Sent").search = None;
            server.borrow_mut().folder("Sent").counted = true;
            store.sync(&server, 100);
            assert_same(&store, &server);

            // The inbox is too important to go on without it.
            server.borrow_mut().deliver("INBOX", "Newer");
            lie(server.borrow_mut().folder("INBOX"));
            let before = store.mail.len();
            let result = store.call(Connection::new(&server), 100, false);
            assert!(result.is_err() || result.is_ok_and(|(_, c)| c.limited));
            assert_eq!(store.mail.len(), before);
        }
    }
}

#[test]
fn mail_marked_as_deleted_is_hidden_until_the_mark_is_gone() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        for deleted in [true, false, true] {
            server.borrow_mut().flag("INBOX", 4, "\\Deleted", deleted);
            store.sync(&server, 100);
            let shown = store.mail.contains_key(&id("INBOX", 11, 4));
            assert_eq!(shown, !deleted);
            assert_same(&store, &server);
        }
        server.borrow_mut().expunge("INBOX", 4);
        store.sync(&server, 100);
        assert_same(&store, &server);
    }
}

#[test]
fn a_moved_message_does_not_disappear_in_between() {
    for caps in [MODERN, BASIC] {
        let (server, mut store) = filled(caps);
        let before: Vec<String> = store.subjects().iter().map(|s| s.to_string()).collect();
        fill(&server, "INBOX", 3);
        server.borrow_mut().shift("INBOX", 2, "Archive");
        server.borrow_mut().shift("INBOX", 8, "Trash");
        store.done = false;
        while !store.done {
            store.call(Connection::new(&server), 1, false).unwrap();
            let now = store.subjects();
            assert!(before.iter().all(|s| now.contains(&s.as_str())));
        }
        assert_same(&store, &server);
    }
}

/// Calls the way the caller does: after two failures it skips what fails.
fn persist(server: &Shared, store: &mut Store) -> usize {
    let mut failures = 0;
    for calls in 1..100 {
        match store.call(Connection::new(server), 100, failures >= 2) {
            Ok(_) if store.done => return calls,
            Ok(_) => failures = 0,
            Err(_) => failures += 1,
        }
        assert!(failures < 3, "it fails although it may skip");
    }
    panic!("the sync never ends");
}

#[test]
fn mail_that_cannot_be_loaded_becomes_a_placeholder_and_stops_nothing_else() {
    for caps in [MODERN, BASIC] {
        for trouble in [Trouble::Content, Trouble::Everything, Trouble::Crash] {
            let server = shared(caps);
            fill(&server, "INBOX", 30);
            fill(&server, "Archive", 3);
            server.borrow_mut().mail("INBOX", 12).trouble = trouble;
            let mut store = Store::default();
            let calls = persist(&server, &mut store);
            assert!(calls <= 10, "{trouble:?} took {calls} calls");
            assert_eq!(store.mail.len(), 33);
            let broken = id("INBOX", 11, 12);
            for (id, message) in &store.mail {
                assert_eq!(body_unavailable(message), *id == broken);
                let known = trouble != Trouble::Everything || *id != broken;
                assert_eq!(!message.subject.is_empty(), known);
            }
            // Later it can be loaded on its own.
            let load = || message(Connection::new(&server), "ada", "pw", "acct", &broken);
            assert!(load().is_err());
            server.borrow_mut().mail("INBOX", 12).trouble = Trouble::None;
            store.mail.insert(broken.clone(), load().unwrap());
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn new_mail_survives_an_older_body_disconnect_during_an_archive_import() {
    for caps in [MODERN, BASIC] {
        for interrupted in [false, true] {
            let server = shared(caps);
            fill(&server, "INBOX", 30);
            let mut store = Store::default();
            store.call(Connection::new(&server), 18, false).unwrap();
            server.borrow_mut().mail("INBOX", 12).trouble = Trouble::Crash;
            // The server sends 1..11 before cutting off 12, leaving a
            // hole between delivered UIDs.
            let (ids, coverage) = store.call(Connection::new(&server), 12, false).unwrap();
            assert_eq!(ids.len(), 11);
            assert!(coverage.limited && !store.done);
            let fresh = server.borrow_mut().deliver("INBOX", "New arrival");
            if interrupted {
                // The next cursor already knows both UIDs but has neither body.
                let mut io = Connection::new(&server);
                io.cut_after = Some("UID FETCH 12,31 (UID FLAGS INTERNALDATE RFC822.SIZE)");
                let (ids, coverage) = store.call(io, 8, false).unwrap();
                assert!(ids.is_empty() && coverage.limited && !store.done);
            }
            fill(&server, "Archive", 128);
            // Let the existing cooldown run out while Archive makes progress.
            for newest in [128, 120, 112] {
                let (ids, _) = store.call(Connection::new(&server), 8, false).unwrap();
                assert_eq!(ids.len(), 8);
                assert_eq!(ids[0], id("Archive", 13, newest));
            }
            server.borrow_mut().log.clear();
            let (ids, coverage) = store.call(Connection::new(&server), 8, false).unwrap();
            assert_eq!(ids, [id("INBOX", 11, fresh)]);
            assert!(coverage.limited && !store.done);
            assert_eq!(store.mail[&ids[0]].subject, "New arrival");
            assert!(!store.mail.contains_key(&id("INBOX", 11, 12)));
            let log = std::mem::take(&mut server.borrow_mut().log);
            let bodies: Vec<_> = log
                .iter()
                .filter(|c| c.contains("BODY.PEEK[]"))
                .map(String::as_str)
                .collect();
            assert_eq!(
                bodies,
                [
                    "UID FETCH 31 (UID BODY.PEEK[])",
                    "UID FETCH 12 (UID BODY.PEEK[])",
                ]
            );

            let (ids, _) = store.call(Connection::new(&server), 8, false).unwrap();
            assert_eq!(ids[0], id("Archive", 13, 104));
            server.borrow_mut().mail("INBOX", 12).trouble = Trouble::None;
            store.sync(&server, 100);
            assert_eq!(store.received, 31 + 128);
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn newest_arrival_survives_a_disconnect_in_the_same_fetch_after_cooldown() {
    for caps in [MODERN, BASIC] {
        for metadata in [false, true] {
            let server = shared(caps);
            fill(&server, "INBOX", 30);
            let mut store = Store::default();
            store.sync(&server, 100);
            fill(&server, "Archive", 128);
            store.call(Connection::new(&server), 8, false).unwrap();

            let bad = server.borrow_mut().deliver("INBOX", "Interrupted");
            let fresh = server.borrow_mut().deliver("INBOX", "New arrival");
            if !metadata {
                server.borrow_mut().mail("INBOX", bad).trouble = Trouble::Crash;
            }
            let interrupted = || {
                let mut io = Connection::new(&server);
                if metadata {
                    // Matches both 31:32 and 31 alone, on every connection.
                    io.cut_after = Some("UID FETCH 31");
                }
                io
            };
            server.borrow_mut().log.clear();
            let (ids, coverage) = store.call(interrupted(), 8, false).unwrap();
            assert!(ids.is_empty() && coverage.limited && !store.done);
            let combined = if metadata {
                "UID FETCH 31:32 (UID FLAGS INTERNALDATE RFC822.SIZE)"
            } else {
                "UID FETCH 31:32 (UID BODY.PEEK[])"
            };
            assert!(server.borrow().log.iter().any(|c| c == combined));

            for newest in [120, 112, 104] {
                let (ids, _) = store.call(interrupted(), 8, false).unwrap();
                assert_eq!(ids.len(), 8);
                assert_eq!(ids[0], id("Archive", 13, newest));
            }
            let state = cursor::State::read(store.cursor.as_deref()).unwrap();
            let inbox = &state.folders[0];
            assert_eq!(inbox.cooldown, 0);
            assert_eq!(inbox.have.max(), Some(30));
            assert_eq!(inbox.want.to_string(), "31:32");

            let (ids, coverage) = store.call(interrupted(), 8, false).unwrap();
            assert_eq!(ids, [id("INBOX", 11, fresh)]);
            assert_eq!(store.mail[&ids[0]].subject, "New arrival");
            assert!(coverage.limited && !store.done);
            let state = cursor::State::read(store.cursor.as_deref()).unwrap();
            assert_eq!(state.folders[0].want.to_string(), "31");
            assert!(!store.mail.contains_key(&id("INBOX", 11, bad)));

            server.borrow_mut().mail("INBOX", bad).trouble = Trouble::None;
            store.sync(&server, 100);
            assert_eq!(store.received, 32 + 128);
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn a_crashing_arrival_leaves_room_for_inbox_history_during_archive_import() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 30);
        let mut store = Store::default();
        store.call(Connection::new(&server), 8, false).unwrap();
        fill(&server, "Archive", 128);
        let bad = server.borrow_mut().deliver("INBOX", "Interrupted");
        server.borrow_mut().mail("INBOX", bad).trouble = Trouble::Crash;
        let (ids, coverage) = store.call(Connection::new(&server), 8, false).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);

        for newest in [128, 120, 112] {
            let (ids, _) = store.call(Connection::new(&server), 8, false).unwrap();
            assert_eq!(ids.len(), 8);
            assert_eq!(ids[0], id("Archive", 13, newest));
        }
        // The same cursor must also make progress when only one UID fits.
        let mut small = store.clone();
        let (ids, _) = small.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 22)]);
        assert!(!small.done);
        server.borrow_mut().log.clear();
        let (ids, coverage) = store.call(Connection::new(&server), 8, false).unwrap();
        let history = (16..=22).rev().map(|uid| id("INBOX", 11, uid));
        assert_eq!(ids, history.collect::<Vec<_>>());
        assert!(coverage.limited && !store.done);
        let log = std::mem::take(&mut server.borrow_mut().log);
        let bodies: Vec<_> = log
            .iter()
            .filter(|c| c.contains("BODY.PEEK[]"))
            .map(String::as_str)
            .collect();
        assert_eq!(
            bodies,
            [
                "UID FETCH 16:22 (UID BODY.PEEK[])",
                "UID FETCH 31 (UID BODY.PEEK[])"
            ]
        );
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "1:15,31");

        server.borrow_mut().mail("INBOX", bad).trouble = Trouble::None;
        store.sync(&server, 100);
        assert_eq!(store.received, 31 + 128);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_failed_group_retries_healthy_peers_even_as_more_mail_arrives() {
    for caps in [MODERN, BASIC] {
        for metadata in [false, true] {
            let server = shared(caps);
            fill(&server, "INBOX", 30);
            let mut store = Store::default();
            store.sync(&server, 100);
            fill(&server, "Archive", 128);
            store.call(Connection::new(&server), 8, false).unwrap();
            fill(&server, "INBOX", 3);
            if !metadata {
                server.borrow_mut().mail("INBOX", 31).trouble = Trouble::Crash;
            }
            let interrupted = || {
                let mut io = Connection::new(&server);
                if metadata {
                    io.cut_after = Some("UID FETCH 31");
                }
                io
            };
            let (ids, coverage) = store.call(interrupted(), 8, false).unwrap();
            assert!(ids.is_empty() && coverage.limited && !store.done);
            for newest in [120, 112, 104] {
                let (ids, _) = store.call(interrupted(), 8, false).unwrap();
                assert_eq!(ids.len(), 8);
                assert_eq!(ids[0], id("Archive", 13, newest));
            }
            let mut quiet = store.clone();
            let (ids, coverage) = quiet.call(interrupted(), 8, false).unwrap();
            assert_eq!(ids, [33, 32].map(|uid| id("INBOX", 11, uid)));
            assert!(coverage.limited && !quiet.done);

            server.borrow_mut().deliver("INBOX", "Another arrival");
            let (ids, coverage) = store.call(interrupted(), 8, false).unwrap();
            assert_eq!(ids, [34, 33, 32].map(|uid| id("INBOX", 11, uid)));
            assert!(coverage.limited && !store.done);
            let state = cursor::State::read(store.cursor.as_deref()).unwrap();
            assert_eq!(state.folders[0].want.to_string(), "31");

            server.borrow_mut().mail("INBOX", 31).trouble = Trouble::None;
            store.sync(&server, 100);
            assert_eq!(store.received, 34 + 128);
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn a_missing_metadata_probe_cannot_discard_a_queued_body() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 30);
        let mut store = Store::default();
        store.sync(&server, 100);
        fill(&server, "INBOX", 2);
        let mut io = Connection::new(&server);
        io.replace_reply = Some((
            "UID FETCH 31:32 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "* 32 FETCH (UID 32 FLAGS () RFC822.SIZE 200)\r\n{tag} OK done",
        ));
        io.cut_after = Some("UID FETCH 31 (UID FLAGS)");
        let (ids, coverage) = store.call(io, 8, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 32)]);
        assert!(coverage.limited && !store.done);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "31");
        assert!(store.mail.contains_key(&id("INBOX", 11, 32)));

        store.sync(&server, 8);
        assert_eq!(store.received, 32);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn an_unreadable_header_does_not_hide_older_mail_or_the_next_arrival() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        server.borrow_mut().mail("INBOX", 24).trouble = Trouble::Disconnect;
        let saved = store.cursor.clone();
        for _ in 0..2 {
            assert_eq!(
                store.call(Connection::new(&server), 100, false),
                Err(Error::Offline)
            );
            assert_eq!(store.cursor, saved);
        }
        let (ids, coverage) = store.call(Connection::new(&server), 100, true).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "1:24");
        fill(&server, "INBOX", 1);
        let (ids, coverage) = store.call(Connection::new(&server), 1, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 41)]);
        assert!(coverage.limited && !store.done);
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(
            ids,
            (1..24)
                .rev()
                .map(|uid| id("INBOX", 11, uid))
                .collect::<Vec<_>>()
        );
        assert!(coverage.limited && store.done);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "24");
        assert!(!store.mail.contains_key(&id("INBOX", 11, 24)));
        assert!(!state.covered.iter().any(|name| name == "inbox"));
        server.borrow_mut().mail("INBOX", 24).trouble = Trouble::None;
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, 24)]);
        assert!(coverage.is_complete() && store.done);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn unreadable_headers_retry_after_their_peers_even_when_the_last_uid_fails() {
    for caps in [MODERN, BASIC] {
        for bad in [&[14][..], &[24, 23], &[1, 14, 24]] {
            let server = shared(caps);
            fill(&server, "INBOX", 40);
            let mut store = Store::default();
            store.call(Connection::new(&server), 16, false).unwrap();
            for &uid in bad {
                server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
            }
            assert!(persist(&server, &mut store) < 25);
            let expected = 40 - bad.len();
            assert_eq!(store.received, expected);
            let state = cursor::State::read(store.cursor.as_deref()).unwrap();
            assert_eq!(state.folders[0].want, bad.iter().copied().collect());
            // Still broken on the next round. Try each once, after new mail.
            let new = server.borrow_mut().deliver("INBOX", "Next receipt");
            server.borrow_mut().log.clear();
            let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert_eq!(ids, [id("INBOX", 11, new)]);
            assert!(coverage.limited);
            assert!(store.sync(&server, 100) <= bad.len() + 1);
            let probes = server
                .borrow()
                .log
                .iter()
                .filter(|c| c.contains("BODY.PEEK[HEADER]"))
                .count();
            assert_eq!(probes, bad.len());
            assert_eq!(store.received, expected + 1);
            // A connection drop is never authority to discard mail.
            server.borrow_mut().expunge("INBOX", 40);
            store.sync(&server, 100);
            assert!(store.mail.contains_key(&id("INBOX", 11, 40)));
            for &uid in bad {
                server.borrow_mut().mail("INBOX", uid).trouble = Trouble::None;
            }
            store.sync(&server, 100);
            assert_eq!(store.received, 41);
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn two_bad_inbox_headers_do_not_wait_for_a_large_archive() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        fill(&server, "Archive", 5000);
        for mail in &mut server.borrow_mut().folder("Archive").mail {
            mail.date -= 5000 * 60;
        }
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        for uid in [24, 20] {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
        }
        server.borrow_mut().log.clear();
        // Even the interrupted pages return cursors, so no call gets a skip retry.
        let mut inbox = Vec::new();
        for _ in 0..21 {
            let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert!(!store.done && coverage.unavailable == 0);
            inbox.extend(
                ids.into_iter()
                    .filter(|id| store.mail[id].folder == "inbox"),
            );
            if inbox.len() == 22 {
                break;
            }
        }
        let expected = (1..24)
            .rev()
            .filter(|&uid| uid != 20)
            .map(|uid| id("INBOX", 11, uid));
        assert_eq!(inbox, expected.collect::<Vec<_>>());
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "20,24");
        assert_eq!(state.folders[0].defer_fetch.to_string(), "24");
        assert!(
            state
                .folders
                .iter()
                .any(|f| f.name == "Archive" && f.want.len() > 3000)
        );
        let log = std::mem::take(&mut server.borrow_mut().log);
        assert_eq!(
            log.iter()
                .filter(|c| c.contains("BODY.PEEK[HEADER]"))
                .count(),
            1
        );
        assert!(
            log.iter()
                .any(|c| c == "UID FETCH 24 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])")
        );
        assert!(log.iter().filter(|c| c.starts_with("UID FETCH ")).count() <= 120);
        assert_harmless(&server);
    }
}

#[test]
fn deliveries_reset_the_outage_limit_and_known_retries_do_not_consume_it() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        let bad = [24, 20, 15, 10, 5];
        for uid in bad {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
        }
        assert!(persist(&server, &mut store) <= 26);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].retry_fetch, bad.into_iter().collect());
        assert_eq!(state.folders[0].want, state.folders[0].retry_fetch);
        assert_eq!(store.received, 35);
        for uid in 1..=4 {
            assert!(store.mail.contains_key(&id("INBOX", 11, uid)));
        }

        // Another unreadable arrival joins the old ones. Retry each old UID
        // just once, even though they all fail without an intervening delivery.
        let new = server.borrow_mut().deliver("INBOX", "Interrupted");
        server.borrow_mut().mail("INBOX", new).trouble = Trouble::Disconnect;
        server.borrow_mut().log.clear();
        assert!(persist(&server, &mut store) <= 10);
        let log = std::mem::take(&mut server.borrow_mut().log);
        for uid in bad {
            let probe = format!("UID FETCH {uid} (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])");
            assert_eq!(log.iter().filter(|&c| c == &probe).count(), 1);
        }
        assert_eq!(store.received, 35);
        for uid in bad.into_iter().chain([new]) {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::None;
        }
        store.sync(&server, 100);
        assert_eq!(store.received, 41);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_run_of_adjacent_disconnects_does_not_mask_the_rest_of_the_inbox() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        for uid in 19..=24 {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
        }
        assert!(persist(&server, &mut store) <= 30);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].retry_fetch.to_string(), "19:24");
        assert_eq!(store.received, 34);
        for uid in 1..=18 {
            assert!(store.mail.contains_key(&id("INBOX", 11, uid)));
        }
        for uid in 19..=24 {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::None;
        }
        store.sync(&server, 100);
        assert_eq!(store.received, 40);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_server_wide_fetch_outage_stops_at_the_same_cursor() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        for uid in 1..=24 {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
        }
        for _ in 0..4 {
            let (ids, coverage) = store.call(Connection::new(&server), 100, true).unwrap();
            assert!(ids.is_empty() && coverage.limited && !store.done);
        }
        let cursor = store.cursor.clone();
        for _ in 0..2 {
            let page = store.call(Connection::new(&server), 100, true);
            assert!(matches!(page, Err(Error::Offline)));
            assert_eq!(store.cursor, cursor);
        }
        assert_eq!(store.received, 16);
        for uid in 1..=24 {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::None;
        }
        store.sync(&server, 100);
        store.sync(&server, 100);
        assert_eq!(store.received, 40);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_verified_deleted_message_breaks_a_streak_of_disconnects() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 40);
        server.borrow_mut().flag("INBOX", 22, "\\Deleted", true);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        let bad = [24, 23, 21, 20, 19];
        for uid in bad {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::Disconnect;
        }
        // The server answered for UID 22. Don't treat the next three
        // broken headers as part of a mailbox-wide outage.
        assert!(persist(&server, &mut store) <= 26);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].retry_fetch, bad.into_iter().collect());
        assert_eq!(store.received, 34);
        assert!(!store.mail.contains_key(&id("INBOX", 11, 22)));
        for uid in 1..=18 {
            assert!(store.mail.contains_key(&id("INBOX", 11, uid)));
        }
        for uid in bad {
            server.borrow_mut().mail("INBOX", uid).trouble = Trouble::None;
        }
        store.sync(&server, 100);
        assert_eq!(store.received, 39);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_protocol_failure_on_one_fetch_never_substitutes_a_header_or_releases_a_move() {
    for caps in [MODERN, BASIC] {
        for cut in [
            "UID FETCH 2 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])",
            "UID FETCH 2 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "UID FETCH 2 (UID BODY.PEEK[])",
        ] {
            let server = shared(caps);
            fill(&server, "INBOX", 1);
            let mut store = Store::default();
            store.sync(&server, 100);
            fill(&server, "Sent", 1);
            assert_eq!(server.borrow_mut().shift("INBOX", 1, "Sent"), 2);
            let mut group = Connection::new(&server);
            group.cut_after = Some("UID FETCH 1:2 (UID FLAGS INTERNALDATE RFC822.SIZE)");
            group.error = Some(Error::Protocol);
            let (ids, coverage) = store.call(group, 100, false).unwrap();
            assert!(ids.is_empty() && coverage.limited && !store.done);
            let state = cursor::State::read(store.cursor.as_deref()).unwrap();
            assert!(state.folders.iter().all(|f| f.defer_fetch.is_empty()));
            let mut io = Connection::new(&server);
            io.cut_after = Some(cut);
            io.error = Some(Error::Protocol);
            let (ids, coverage) = store.call(io, 100, true).unwrap();
            assert!(ids.is_empty() && coverage.limited && !store.done, "{cut}");
            assert_eq!(coverage.unavailable, 0);
            let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
            assert_eq!(ids, [id("Sent", 12, 1)]);
            assert!(coverage.limited && store.done);
            assert!(store.mail.contains_key(&id("INBOX", 11, 1)));
            assert!(!store.mail.contains_key(&id("Sent", 12, 2)));
            store.sync(&server, 100);
            assert_same(&store, &server);
            assert_harmless(&server);
        }
    }
}

#[test]
fn a_bad_header_in_each_of_two_folders_does_not_block_the_other_mail() {
    let server = shared(MODERN);
    for name in ["INBOX", "Archive"] {
        fill(&server, name, 23);
        server.borrow_mut().mail(name, 12).trouble = Trouble::Disconnect;
    }
    let mut store = Store::default();
    assert!(persist(&server, &mut store) < 25);
    assert_eq!(store.received, 44);
    for name in ["INBOX", "Archive"] {
        server.borrow_mut().mail(name, 12).trouble = Trouble::None;
    }
    store.sync(&server, 100);
    assert_eq!(store.received, 46);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_header_disconnect_in_a_cooling_inbox_does_not_starve_a_cooling_archive() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 17);
        fill(&server, "Archive", 7);
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        let mut state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "1");
        state.folders[0].cooldown = 2;
        state
            .folders
            .iter_mut()
            .find(|f| f.name == "Archive")
            .unwrap()
            .cooldown = 3;
        store.cursor = Some(state.write().unwrap());
        server.borrow_mut().mail("INBOX", 1).trouble = Trouble::Disconnect;
        assert!(persist(&server, &mut store) <= 5);
        assert_eq!(store.mail.len(), 23);
        let state = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert_eq!(state.folders[0].want.to_string(), "1");
        assert!(!state.covered.iter().any(|name| name == "inbox"));
        assert!(state.covered.iter().any(|name| name == "archive"));
        server.borrow_mut().mail("INBOX", 1).trouble = Trouble::None;
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_header_deferral_does_not_apply_to_a_replacement_uid() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 18);
    let mut store = Store::default();
    store.call(Connection::new(&server), 16, false).unwrap();
    server.borrow_mut().mail("INBOX", 2).trouble = Trouble::Disconnect;
    store.call(Connection::new(&server), 100, true).unwrap();
    server.borrow_mut().mail("INBOX", 2).trouble = Trouble::None;
    server.borrow_mut().renumber("INBOX");
    let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    assert!(ids.contains(&id("INBOX", 111, 2)));
    assert!(store.done && coverage.is_complete());
    assert_same(&store, &server);
}

#[test]
fn a_backlog_metadata_disconnect_can_be_split_without_a_saved_hint() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 40);
    let mut store = Store::default();
    store.call(Connection::new(&server), 16, false).unwrap();
    let saved = store.cursor.clone();
    let interrupted = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 1:24 (UID FLAGS INTERNALDATE RFC822.SIZE)");
        io
    };
    for _ in 0..2 {
        assert_eq!(store.call(interrupted(), 100, false), Err(Error::Offline));
        assert_eq!(store.cursor, saved);
    }
    // A complete outage must stop after a bounded number of attempts,
    // without walking past the whole backlog or manufacturing a header.
    let mut offline = store.clone();
    let disconnected = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH");
        io
    };
    for _ in 0..4 {
        let (ids, coverage) = offline.call(disconnected(), 100, true).unwrap();
        assert!(ids.is_empty() && coverage.limited && !offline.done);
    }
    let held = offline.cursor.clone();
    let state = cursor::State::read(held.as_deref()).unwrap();
    assert_eq!(state.folders[0].want.to_string(), "1:24");
    for skip in [false, false, true, true] {
        assert_eq!(offline.call(disconnected(), 100, skip), Err(Error::Offline));
        assert_eq!(offline.cursor, held);
    }

    server.borrow_mut().log.clear();
    let (ids, coverage) = store.call(interrupted(), 100, true).unwrap();
    let history = (1..=24).rev().map(|uid| id("INBOX", 11, uid));
    assert_eq!(ids, history.collect::<Vec<_>>());
    assert!(store.done && coverage.is_complete());
    let log = std::mem::take(&mut server.borrow_mut().log);
    assert!(log.iter().filter(|c| c.contains("RFC822.SIZE")).count() <= 5);
    assert!(store.call(interrupted(), 100, true).unwrap().0.is_empty());
    assert_eq!(store.received, 40);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_skip_retry_probes_peers_before_a_saved_single_retry() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 31);
    let mut store = Store::default();
    store.call(Connection::new(&server), 16, false).unwrap();
    let mut state = cursor::State::read(store.cursor.as_deref()).unwrap();
    assert_eq!(state.folders[0].want.to_string(), "1:15");
    state.folders[0].retry_last = Some(15);
    store.cursor = Some(state.write().unwrap());
    let saved = store.cursor.clone();
    for _ in 0..2 {
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 1:14 (UID FLAGS INTERNALDATE RFC822.SIZE)");
        assert_eq!(store.call(io, 100, false), Err(Error::Offline));
        assert_eq!(store.cursor, saved);
    }

    let mut small = store.clone();
    let (ids, _) = small.call(Connection::new(&server), 1, true).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 14)]);
    let (ids, _) = small.call(Connection::new(&server), 1, false).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 15)]);

    // UID 10 still breaks the size request after the single probes.
    let mut interrupted = store.clone();
    let mut io = Connection::new(&server);
    io.cut_after = Some("UID FETCH 1:10 (UID FLAGS INTERNALDATE RFC822.SIZE)");
    let (ids, coverage) = interrupted.call(io, 100, true).unwrap();
    assert_eq!(ids, [14, 13, 12, 11].map(|uid| id("INBOX", 11, uid)));
    assert!(coverage.limited && !interrupted.done);
    let state = cursor::State::read(interrupted.cursor.as_deref()).unwrap();
    assert_eq!(state.folders[0].want.to_string(), "1:10,15");

    server.borrow_mut().log.clear();
    let (ids, _) = store.call(Connection::new(&server), 100, true).unwrap();
    let order = (1..=14).rev().chain([15]).map(|uid| id("INBOX", 11, uid));
    assert_eq!(ids, order.collect::<Vec<_>>());
    let log = std::mem::take(&mut server.borrow_mut().log);
    assert_eq!(log.iter().filter(|c| c.contains("RFC822.SIZE")).count(), 6);
    assert_same(&store, &server);
}

#[test]
fn a_skip_retry_probes_changed_flags_above_a_saved_split() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 31);
    let mut store = Store::default();
    store.call(Connection::new(&server), 16, false).unwrap();
    let mut state = cursor::State::read(store.cursor.as_deref()).unwrap();
    state.folders[0].isolate_fetch = true;
    store.cursor = Some(state.write().unwrap());
    let saved = store.cursor.clone();
    for uid in [30, 31] {
        server.borrow_mut().flag("INBOX", uid, "\\Flagged", true);
    }
    let interrupted = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 30:31 (UID FLAGS INTERNALDATE RFC822.SIZE)");
        io
    };
    for _ in 0..2 {
        assert_eq!(store.call(interrupted(), 100, false), Err(Error::Offline));
        assert_eq!(store.cursor, saved);
    }
    server.borrow_mut().log.clear();
    let (ids, _) = store.call(interrupted(), 100, true).unwrap();
    assert_eq!(ids[..2], [31, 30].map(|uid| id("INBOX", 11, uid)));
    let log = std::mem::take(&mut server.borrow_mut().log);
    let mut sizes = log.iter().filter(|c| c.contains("RFC822.SIZE"));
    assert_eq!(
        sizes.next().unwrap(),
        "UID FETCH 31 (UID FLAGS INTERNALDATE RFC822.SIZE)"
    );
    assert!(sizes.count() <= 4);
    assert_same(&store, &server);
}

#[test]
fn a_single_backlog_metadata_disconnect_keeps_a_verified_header() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 17);
        for flag in ["\\Seen", "\\Flagged", "Work"] {
            server.borrow_mut().flag("INBOX", 1, flag, true);
        }
        let mut store = Store::default();
        store.call(Connection::new(&server), 16, false).unwrap();
        let saved = store.cursor.clone();
        let before = cursor::State::read(saved.as_deref()).unwrap();
        assert_eq!(before.folders[0].want.to_string(), "1");
        let interrupted = || {
            let mut io = Connection::new(&server);
            io.cut_after = Some("UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)");
            io
        };
        server.borrow_mut().log.clear();
        for _ in 0..2 {
            assert_eq!(store.call(interrupted(), 100, false), Err(Error::Offline));
            assert_eq!(store.cursor, saved);
        }
        assert!(!server.borrow().log.iter().any(|c| c.contains("BODY.PEEK")));

        server.borrow_mut().log.clear();
        let (ids, coverage) = store.call(interrupted(), 100, true).unwrap();
        let stuck = id("INBOX", 11, 1);
        assert_eq!(ids, std::slice::from_ref(&stuck));
        assert!(coverage.limited && !store.done);
        assert_eq!(coverage.unavailable, 1);
        let header = &store.mail[&stuck];
        assert_eq!(header.subject, "INBOX 001");
        assert!(!header.unread && header.starred);
        assert!(header.labels.iter().any(|label| label == "Work"));
        assert!(body_unavailable(header) && header.body.is_empty());
        let after = cursor::State::read(store.cursor.as_deref()).unwrap();
        assert!(after.folders[0].want.is_empty());
        assert_eq!(after.folders[0].have.to_string(), "1:17");
        assert_eq!(after.folders[0].retry_last, None);
        let log = std::mem::take(&mut server.borrow_mut().log);
        let fetches: Vec<_> = log
            .iter()
            .filter(|c| c.starts_with("UID FETCH "))
            .map(String::as_str)
            .collect();
        assert_eq!(
            fetches,
            [
                "UID FETCH 1 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])",
                "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            ]
        );

        let (ids, coverage) = store.call(interrupted(), 100, false).unwrap();
        assert!(ids.is_empty() && store.done && coverage.is_complete());
        assert_eq!(store.received, 17);
        let repaired = message(Connection::new(&server), "ada", "pw", "acct", &stuck).unwrap();
        assert!(!body_unavailable(&repaired));
        store.mail.insert(stuck, repaired);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_size_deadline_keeps_the_verified_header_and_server_date() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 2);
    let mut store = Store::default();
    store.call(Connection::new(&server), 1, false).unwrap();
    let saved = store.cursor.clone();
    let interrupted = || {
        let mut io = Connection::new(&server);
        io.replace_reply = Some((
            "UID FETCH 1 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])",
            "* 1 FETCH (UID 1 FLAGS () INTERNALDATE \"01-Jan-2020 00:00:00 +0000\" BODY[HEADER] {65}\r\n\
             Date: Fri, 1 Jan 2021 00:00:00 +0000\r\nSubject: Delayed report\r\n\r\n)\r\n{tag} OK done",
        ));
        io.cut_after = Some("UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)");
        io.error = Some(Error::WindowClosed);
        io
    };
    for _ in 0..2 {
        assert_eq!(
            store.call(interrupted(), 100, false),
            Err(Error::WindowClosed)
        );
        assert_eq!(store.cursor, saved);
    }
    for partial in [
        "* 1 FETCH (UID 1 FLAGS (\\Deleted))",
        "* 1 FETCH (UID 1 FLAGS () INTERNALDATE \"02-Jan-2020 00:00:00 +0000\")",
    ] {
        let mut io = interrupted();
        io.cut_reply = Some(partial);
        assert_eq!(store.call(io, 100, true), Err(Error::WindowClosed));
        assert_eq!(store.cursor, saved);
    }
    let (ids, coverage) = store.call(interrupted(), 100, true).unwrap();
    assert_eq!(ids, [id("INBOX", 11, 1)]);
    assert!(coverage.limited && !store.done);
    assert_eq!(coverage.unavailable, 1);
    let header = &store.mail[&ids[0]];
    assert!(body_unavailable(header) && header.body.is_empty());
    assert_eq!(header.subject, "Delayed report");
    let server_date = crate::parse_mime(b"Date: Wed, 1 Jan 2020 00:00:00 +0000\r\n\r\n")
        .unwrap()
        .at;
    assert_eq!(header.at, server_date);
    let after = cursor::State::read(store.cursor.as_deref()).unwrap();
    assert_eq!(after.folders[0].front, Some(server_date));
    assert!(after.folders[0].want.is_empty());
    let (ids, _) = store.call(interrupted(), 100, false).unwrap();
    assert!(ids.is_empty() && store.done);
}

#[test]
fn a_metadata_disconnect_without_unambiguous_header_proof_keeps_the_cursor() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 2);
        let mut store = Store::default();
        store.call(Connection::new(&server), 1, false).unwrap();
        let saved = store.cursor.clone();
        let probe = "UID FETCH 1 (UID FLAGS INTERNALDATE BODY.PEEK[HEADER])";
        let size = "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)";
        for reply in [
            "{tag} OK omitted",
            "* 1 FETCH (UID 2 FLAGS () BODY[HEADER] \"Subject: other\")\r\n{tag} OK done",
            "* 1 FETCH (UID 1 BODY[HEADER] \"Subject: missing flags\")\r\n{tag} OK done",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] NIL)\r\n{tag} OK done",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] {0}\r\n)\r\n{tag} OK done",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] {2}\r\n\r\n)\r\n{tag} OK done",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] \"Subject: refused\")\r\n{tag} NO refused",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] \"Subject: limited\")\r\n\
             {tag} OK [MESSAGELIMIT 1 1] limited",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] \"Subject: changed\")\r\n\
             {tag} OK [UIDVALIDITY 99] changed",
            "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] \"Subject: first\")\r\n\
             * 1 FETCH (UID 1 FLAGS (\\Deleted))\r\n{tag} OK done",
        ] {
            let mut io = Connection::new(&server);
            io.replace_reply = Some((probe, reply));
            io.cut_after = Some(size);
            assert_eq!(store.call(io, 100, true), Err(Error::Offline), "{reply}");
            assert_eq!(store.cursor, saved);
        }
        for (cut, partial) in [
            (
                probe,
                "* 1 FETCH (UID 1 FLAGS () BODY[HEADER] \"Subject: unconfirmed\")",
            ),
            (size, "* 1 FETCH (UID 1 FLAGS (\\Deleted))"),
            (size, "* 1 EXPUNGE"),
        ] {
            let mut io = Connection::new(&server);
            io.cut_after = Some(cut);
            io.cut_reply = Some(partial);
            assert_eq!(store.call(io, 100, true), Err(Error::Offline), "{partial}");
            assert_eq!(store.cursor, saved);
        }
        for (cut, error) in [(probe, Error::WindowClosed), (size, Error::Protocol)] {
            let mut io = Connection::new(&server);
            io.cut_after = Some(cut);
            io.error = Some(error);
            assert_eq!(store.call(io, 100, true), Err(error));
            assert_eq!(store.cursor, saved);
        }
        assert_eq!(store.received, 1);
        store.sync(&server, 100);
        assert_same(&store, &server);
    }
}

#[test]
fn a_single_retry_respects_deleted_flags_and_the_normal_size_limit() {
    for caps in [MODERN, BASIC] {
        let server = shared(caps);
        fill(&server, "INBOX", 2);
        let mut store = Store::default();
        store.call(Connection::new(&server), 1, false).unwrap();
        let mut repaired = store.clone();
        let (_, coverage) = repaired.call(Connection::new(&server), 100, true).unwrap();
        assert!(coverage.is_complete() && repaired.done);
        assert_same(&repaired, &server);

        server.borrow_mut().mail("INBOX", 1).size = Some(37 << 20);
        server.borrow_mut().log.clear();
        let mut large = store.clone();
        let (_, coverage) = large.call(Connection::new(&server), 100, true).unwrap();
        assert_eq!(coverage.unavailable, 1);
        assert_eq!(large.mail[&id("INBOX", 11, 1)].subject, "INBOX 001");
        let log = std::mem::take(&mut server.borrow_mut().log);
        assert_eq!(
            log.iter()
                .filter(|c| c.contains("BODY.PEEK[HEADER]"))
                .count(),
            1
        );
        assert!(!log.iter().any(|c| c.contains("BODY.PEEK[]")));

        server.borrow_mut().mail("INBOX", 1).size = None;
        server.borrow_mut().flag("INBOX", 1, "\\Deleted", true);
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE)");
        let (ids, coverage) = store.call(io, 100, true).unwrap();
        assert!(ids.is_empty() && coverage.limited && !store.done);
        assert_eq!(coverage.unavailable, 0);
        store.sync(&server, 100);
        assert_eq!(store.received, 1);
        assert_same(&store, &server);
        server.borrow_mut().flag("INBOX", 1, "\\Deleted", false);
        store.sync(&server, 100);
        assert_same(&store, &server);
        assert_harmless(&server);
    }
}

#[test]
fn a_single_missing_body_does_not_limit_history_to_one_batch_per_page() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 160);
    server.borrow_mut().mail("INBOX", 140).trouble = Trouble::Crash;
    let mut store = Store::default();
    store.call(Connection::new(&server), 16, false).unwrap();
    // First the server cuts off 140..144. After probing 144..141,
    // only 140 is missing from the interrupted body request.
    for expected in [15, 23] {
        let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
        assert_eq!(ids.len(), expected);
        assert!(coverage.limited && !store.done);
    }
    server.borrow_mut().log.clear();
    let (ids, coverage) = store.call(Connection::new(&server), 100, false).unwrap();
    let history = (7..=105).rev().map(|uid| id("INBOX", 11, uid));
    assert_eq!(ids, history.collect::<Vec<_>>());
    assert!(coverage.limited && !store.done);
    assert!(!store.mail.contains_key(&id("INBOX", 11, 140)));
    let log = std::mem::take(&mut server.borrow_mut().log);
    assert_eq!(log.iter().filter(|c| c.contains("BODY.PEEK[]")).count(), 6);
    assert!(log.iter().any(|c| c == "UID FETCH 140 (UID BODY.PEEK[])"));

    server.borrow_mut().mail("INBOX", 140).trouble = Trouble::None;
    store.sync(&server, 100);
    assert_eq!(store.received, 160);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_large_interrupted_fetch_resumes_in_batches_after_bounded_probes() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 16);
    let mut store = Store::default();
    store.sync(&server, 100);
    fill(&server, "INBOX", 100);
    let mut io = Connection::new(&server);
    io.cut_after = Some("UID FETCH 17:116 (UID FLAGS INTERNALDATE RFC822.SIZE)");
    let (ids, coverage) = store.call(io, 100, false).unwrap();
    assert!(ids.is_empty() && coverage.limited && !store.done);

    server.borrow_mut().log.clear();
    let (ids, _) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids.len(), 100);
    assert!(store.done);
    let log = std::mem::take(&mut server.borrow_mut().log);
    assert!(log.iter().filter(|c| c.contains("RFC822.SIZE")).count() <= 5);
    assert!(log.iter().filter(|c| c.contains("BODY.PEEK[]")).count() <= 9);
    assert_eq!(store.received, 116);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn new_mail_shares_metadata_but_keeps_its_own_body_batch() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 12);
    server.borrow_mut().mail("INBOX", 12).trouble = Trouble::Crash;
    let mut store = Store::default();
    store.call(Connection::new(&server), 100, false).unwrap();
    // The pending UID is above every delivered UID. It recovers just as
    // two new messages arrive, all three fitting in a single page.
    server.borrow_mut().mail("INBOX", 12).trouble = Trouble::None;
    fill(&server, "INBOX", 2);
    server.borrow_mut().log.clear();
    let (ids, _) = store.call(Connection::new(&server), 100, false).unwrap();
    assert_eq!(ids, [14, 13, 12].map(|uid| id("INBOX", 11, uid)));
    assert!(store.done);
    let log = std::mem::take(&mut server.borrow_mut().log);
    let fetches: Vec<_> = log
        .iter()
        .filter(|c| c.contains("RFC822.SIZE") || c.contains("BODY.PEEK[]"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        fetches,
        [
            "UID FETCH 12:14 (UID FLAGS INTERNALDATE RFC822.SIZE)",
            "UID FETCH 13:14 (UID BODY.PEEK[])",
            "UID FETCH 12 (UID BODY.PEEK[])",
        ]
    );
    assert_eq!(store.received, 14);
    assert_same(&store, &server);
}

#[test]
fn imap_deadlines_keep_the_header_and_resume_past_the_interrupted_body() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 3);
    server.borrow_mut().mail("INBOX", 2).size = Some(20 << 20);
    let mut store = Store::default();
    store.call(Connection::new(&server), 1, false).unwrap();
    let cursor = store.cursor.clone();
    let interrupted = || {
        let mut io = Connection::new(&server);
        io.cut_after = Some("UID FETCH 2 (UID BODY.PEEK[])");
        io.cut_reply = Some("* 2 FETCH (UID 2 BODY[] {20971520}\r\npartial");
        io.error = Some(Error::WindowClosed);
        io
    };
    for _ in 0..2 {
        assert_eq!(
            store.call(interrupted(), 100, false),
            Err(Error::WindowClosed)
        );
        assert_eq!(store.cursor, cursor);
    }
    let stuck = id("INBOX", 11, 2);
    let (ids, coverage) = store.call(interrupted(), 100, true).unwrap();
    assert_eq!(ids, std::slice::from_ref(&stuck));
    assert!(coverage.limited && !store.done);
    assert_eq!(coverage.unavailable, 1);
    let header = &store.mail[&stuck];
    assert_eq!(header.subject, "INBOX 002");
    assert!(body_unavailable(header) && header.body.is_empty());

    // Keep cutting the same UID. Neither the remaining history nor a new
    // delivery should need another attempt at its body.
    let new = server.borrow_mut().deliver("INBOX", "New arrival");
    let (ids, _) = store.call(interrupted(), 100, false).unwrap();
    assert_eq!(ids, [id("INBOX", 11, new), id("INBOX", 11, 1)]);
    assert!(store.done);
    assert_eq!(store.received, 4);
    let repaired = message(Connection::new(&server), "ada", "pw", "acct", &stuck).unwrap();
    store.mail.insert(stuck, repaired);
    assert_same(&store, &server);
    assert_harmless(&server);
}

#[test]
fn a_message_above_the_size_limit_is_listed_without_its_content() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 3);
    server.borrow_mut().mail("INBOX", 2).size = Some(37 << 20);
    let mut store = Store::default();
    let (ids, coverage) = store.call(Connection::new(&server), 10, false).unwrap();
    assert_eq!((ids.len(), coverage.unavailable, store.done), (3, 1, true));
    let large = id("INBOX", 11, 2);
    let alone = message(Connection::new(&server), "ada", "pw", "acct", &large).unwrap();
    for message in [&store.mail[&large], &alone] {
        assert!(body_unavailable(message) && message.body.is_empty());
        assert_eq!(message.subject, "INBOX 002");
    }
    let loads = |c: &&String| c.starts_with("UID FETCH 2 ") && c.contains("BODY.PEEK[]");
    assert_eq!(server.borrow().log.iter().filter(loads).count(), 0);
}

#[test]
fn large_messages_are_spread_over_several_calls() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 3);
    for uid in 1..=3 {
        server.borrow_mut().mail("INBOX", uid).size = Some(20 << 20);
    }
    let mut store = Store::default();
    for uid in [3, 2, 1] {
        let (ids, _) = store.call(Connection::new(&server), 10, false).unwrap();
        assert_eq!(ids, [id("INBOX", 11, uid)]);
    }
    assert!(store.done);
}

#[test]
fn one_message_can_be_loaded_again_while_it_exists() {
    for caps in [MODERN, BASIC, SECOND] {
        let (server, store) = filled(caps);
        let load = |id: &str| message(Connection::new(&server), "ada", "pw", "acct", id);
        for (id, message) in &store.mail {
            assert_eq!(&load(id).unwrap(), message);
        }
        assert_eq!(load(&id("INBOX", 12, 1)), Err(Error::Conflict));
        for (name, validity, uid) in [("INBOX", 11, 10), ("Other", 11, 1)] {
            assert_eq!(load(&id(name, validity, uid)), Err(Error::NotFound));
        }
        server.borrow_mut().flag("INBOX", 1, "\\Deleted", true);
        assert_eq!(load(&id("INBOX", 11, 1)), Err(Error::NotFound));
    }
}

#[test]
fn an_unreadable_cursor_is_reported_before_the_first_byte() {
    for cursor in [
        "",
        "{}",
        "null",
        "uid 7",
        r#"{"v":2,"f":[]}"#,
        r#"{"v":1}"#,
        r#"{"v":1,"f":[{"n":"INBOX","h":"!"}]}"#,
    ] {
        let result = page(Untouched, "ada", "pw", "acct", Some(cursor), 10, false);
        assert_eq!(result.unwrap_err(), Error::Expired, "{cursor}");
    }
}

#[test]
fn a_mailbox_with_too_many_folders_says_that_it_is_incomplete() {
    let server = shared(MODERN);
    for n in 0..400 {
        let folder = Folder::new(&format!("List {n}"), "", 100 + n);
        server.borrow_mut().folders.push(folder);
    }
    let mut store = Store::default();
    let (_, coverage) = store.call(Connection::new(&server), 10, false).unwrap();
    assert!(coverage.limited && store.done);
}

#[test]
fn a_cursor_stays_small_in_a_large_mailbox() {
    let server = shared(MODERN);
    fill(&server, "INBOX", 300);
    let mut store = Store::default();
    store.sync(&server, 100);
    assert!(store.cursor.unwrap().len() < 1000);
}

#[test]
fn a_single_folder_omission_is_not_evidence_to_delete_cached_mail() {
    let server = shared(MODERN);
    let uid = server.borrow_mut().deliver("Archive", "Open invoice");
    let key = id("Archive", 13, uid);
    let load = || message(Connection::new(&server), "ada", "pw", "acct", &key);
    assert!(load().is_ok());
    server.borrow_mut().folder("Archive").listed = false;
    assert_eq!(load(), Err(Error::Forbidden));
    server.borrow_mut().folder("Archive").listed = true;
    assert!(load().is_ok());
    server.borrow_mut().expunge("Archive", uid);
    assert_eq!(load(), Err(Error::NotFound));
}
