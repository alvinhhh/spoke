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
