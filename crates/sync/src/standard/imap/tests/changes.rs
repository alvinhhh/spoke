use super::*;

const NO_CODES: &str = "IMAP4rev1 AUTH=PLAIN MOVE";

fn change(server: &Shared, id: &str, op: &Mutation) -> Result<Option<String>> {
    let result = mutate(Connection::new(server), "ada", "pw", id, op);
    assert_harmless(server);
    result
}

fn with_reply(
    server: &Shared,
    op: &Mutation,
    command: &'static str,
    reply: &'static str,
) -> Result<Option<String>> {
    let mut io = Connection::new(server);
    io.replace_reply = Some((command, reply));
    let result = mutate(io, "ada", "pw", &id("INBOX", 11, 2), op);
    assert_harmless(server);
    assert_eq!(sent(server, command), 1);
    result
}

fn to(folder: &str) -> Mutation {
    Mutation::Move {
        folder: folder.into(),
    }
}

fn label(label: &str, value: bool) -> Mutation {
    Mutation::Label {
        label: label.into(),
        value,
    }
}

/// Everything that a change could alter.
fn state(server: &Shared) -> String {
    let server = server.borrow();
    let folders = server.folders.iter();
    let mail = folders.map(|f| {
        let mail = f.mail.iter().map(|m| (m.uid, &m.flags));
        (&f.name, f.validity, mail.collect::<Vec<_>>())
    });
    format!("{:?}", mail.collect::<Vec<_>>())
}

fn sent(server: &Shared, start: &str) -> usize {
    let log = &server.borrow().log;
    log.iter().filter(|c| c.starts_with(start)).count()
}

fn with_mail(caps: &str) -> Shared {
    let server = shared(caps);
    for subject in ["One", "Two", "Three"] {
        server.borrow_mut().deliver("INBOX", subject);
    }
    server
}

#[test]
fn flags_and_labels_are_set_and_cleared() {
    for caps in [MODERN, BASIC, SECOND] {
        let server = with_mail(caps);
        let two = id("INBOX", 11, 2);
        for (flag, on, off) in [
            (
                "\\Flagged",
                Mutation::Star { value: true },
                Mutation::Star { value: false },
            ),
            (
                "\\Seen",
                Mutation::Read { value: true },
                Mutation::Read { value: false },
            ),
            ("Work", label("Work", true), label("Work", false)),
        ] {
            for (op, set) in [(on, true), (off, false)] {
                // The second time there is nothing left to do.
                for stores in [1, 0] {
                    server.borrow_mut().log.clear();
                    assert_eq!(change(&server, &two, &op), Ok(None));
                    assert_eq!(server.borrow_mut().mail("INBOX", 2).has(flag), set);
                    assert_eq!(sent(&server, "UID STORE"), stores);
                }
            }
        }
        let others = [1, 3].map(|uid| server.borrow_mut().mail("INBOX", uid).flags.len());
        assert_eq!(others, [0, 0]);
    }
}

#[test]
fn a_change_to_mail_that_is_gone_is_not_reported_as_done() {
    for caps in [MODERN, BASIC] {
        let server = with_mail(caps);
        let before = state(&server);
        for (place, expected) in [
            (id("INBOX", 11, 9), Error::NotFound),
            (id("INBOX", 12, 2), Error::Conflict),
            (id("Elsewhere", 11, 2), Error::NotFound),
        ] {
            for op in [
                Mutation::Star { value: true },
                Mutation::Star { value: false },
                Mutation::Read { value: true },
                label("Work", true),
            ] {
                assert_eq!(change(&server, &place, &op), Err(expected));
            }
            for op in [Mutation::Archive, to("inbox")] {
                let result = change(&server, &place, &op);
                // Without a safe move there is no need to look for the message.
                let refused = caps == BASIC && result == Err(Error::Unsupported);
                assert!(refused || result == Err(expected), "{result:?}");
            }
        }
        assert_eq!(state(&server), before);
        assert_eq!(sent(&server, "UID STORE") + sent(&server, "UID MOVE"), 0);
    }
}

#[test]
fn a_flag_that_would_not_last_is_refused() {
    let star = Mutation::Star { value: true };
    let work = label("Work", true);
    let cases = [
        (Some(r"\Seen \*"), false, &star, Err(Error::Unsupported)),
        (Some(r"\Flagged"), false, &star, Ok(None)),
        (
            Some(r"\Seen \Flagged"),
            false,
            &work,
            Err(Error::Unsupported),
        ),
        (Some(r"\Seen work"), false, &work, Ok(None)),
        (Some(""), true, &star, Err(Error::Forbidden)),
        (None, true, &star, Err(Error::Forbidden)),
        // A server that does not say which flags last keeps all of them.
        (None, false, &star, Ok(None)),
    ];
    for (permanent, read_only, op, expected) in cases {
        let server = with_mail(MODERN);
        {
            let mut server = server.borrow_mut();
            let folder = server.folder("INBOX");
            folder.permanent = permanent.map(str::to_owned);
            folder.read_only = read_only;
        }
        let before = state(&server);
        let result = change(&server, &id("INBOX", 11, 1), op);
        assert_eq!(result, expected, "{permanent:?}");
        assert_eq!(state(&server) == before, expected.is_err());
    }
    let server = with_mail(MODERN);
    server.borrow_mut().fake_flags = true;
    let result = change(&server, &id("INBOX", 11, 1), &star);
    assert_eq!(result, Err(Error::Unsupported));
}

#[test]
fn what_no_server_can_do_is_refused_before_the_first_byte() {
    let long = "x".repeat(101);
    for name in [
        "",
        "two words",
        "gr\u{f6}\u{df}e",
        "a(b",
        "a\"b",
        "a\r\nb",
        "\\Seen",
        "$Work",
        "Junk",
        "spoke:body-unavailable",
        &long,
    ] {
        let place = id("INBOX", 11, 1);
        let result = mutate(Untouched, "ada", "pw", &place, &label(name, true));
        assert_eq!(result, Err(Error::Unsupported), "{name:?}");
    }
    for place in ["", "imap:SU5CT1g:0:1", "gmail:1"] {
        let result = mutate(Untouched, "ada", "pw", place, &Mutation::Archive);
        assert_eq!(result, Err(Error::Invalid));
        let result = message(Untouched, "ada", "pw", "acct", place);
        assert_eq!(result.unwrap_err(), Error::Invalid);
    }
}

#[test]
fn a_confirmed_move_returns_the_new_id_and_can_be_undone() {
    for caps in [MODERN, SECOND] {
        let server = with_mail(caps);
        let folder = Folder::new("Projects/2026", "", 21);
        server.borrow_mut().folders.push(folder);
        let start = id("INBOX", 11, 2);
        for (op, name, validity) in [
            (Mutation::Archive, "Archive", 13),
            (Mutation::Trash, "Trash", 14),
            (to("sent"), "Sent", 12),
            (to("Projects/2026"), "Projects/2026", 21),
        ] {
            let moved = change(&server, &start, &op).unwrap().unwrap();
            assert_eq!(moved, id(name, validity, 1));
            let raw = server.borrow_mut().mail(name, 1).raw.clone();
            assert_eq!(crate::parse_mime(&raw).unwrap().subject, "Two");
            // Undo, and restore the first state for the next case.
            let back = change(&server, &moved, &to("inbox")).unwrap().unwrap();
            assert_eq!(
                back,
                id("INBOX", 11, server.borrow_mut().folder("INBOX").next - 1)
            );
            assert_eq!(change(&server, &moved, &to("inbox")), Err(Error::NotFound));
            let mut server = server.borrow_mut();
            let inbox = server.folder("INBOX");
            inbox.mail.last_mut().unwrap().uid = 2;
            inbox.mail.sort_by_key(|m| m.uid);
        }
    }
}

#[test]
fn a_move_to_the_same_folder_changes_nothing() {
    for caps in [MODERN, BASIC] {
        let server = with_mail(caps);
        let (before, two) = (state(&server), id("INBOX", 11, 2));
        assert_eq!(change(&server, &two, &to("inbox")), Ok(Some(two.clone())));
        assert_eq!(state(&server), before);
    }
}

#[test]
fn an_unguarded_change_never_creates_a_missing_folder() {
    let server = with_mail(MODERN);
    server.borrow_mut().folders.retain(|f| f.name == "INBOX");
    let (before, two) = (state(&server), id("INBOX", 11, 2));
    for (op, error) in [
        (Mutation::Archive, Error::Unsupported),
        (Mutation::Trash, Error::Unsupported),
        (to("spam"), Error::Unsupported),
        (to("Projects"), Error::Unsupported),
    ] {
        assert_eq!(change(&server, &two, &op), Err(error));
    }
    assert_eq!(state(&server), before);

    // The destination might disappear after LIST but before STATUS.
    let server = with_mail(MODERN);
    server.borrow_mut().meanwhile =
        Some((3, Box::new(|s| s.folders.retain(|f| f.name != "Archive"))));
    assert_eq!(
        guarded(&server, &Mutation::Archive, TWO),
        Err(Error::Unsupported)
    );
    assert_eq!(sent(&server, "UID MOVE"), 0);
}

fn without_archive(caps: &str) -> Shared {
    let server = with_mail(caps);
    server.borrow_mut().folders.retain(|f| f.name != "Archive");
    server
}

fn archive_checked(io: Connection) -> Result<Option<String>> {
    mutate_checked(
        io,
        "ada",
        "pw",
        &id("INBOX", 11, 2),
        &Mutation::Archive,
        Some(TWO),
        &mut |_| Ok(()),
    )
}

#[test]
fn done_on_a_new_mailbox_creates_archive_once_and_checks_the_source_again() {
    let server = without_archive(MODERN);
    let moved = archive_checked(Connection::new(&server)).unwrap().unwrap();
    assert_eq!(moved, id("Archive", 30, 1));
    assert_eq!(sent(&server, "CREATE"), 1);
    assert_eq!(sent(&server, r#"CREATE "Archive""#), 1);
    assert_eq!(sent(&server, "LIST"), 2);
    assert_eq!(sent(&server, "UID MOVE"), 1);
    let log = &server.borrow().log;
    let created = log.iter().position(|c| c.starts_with("CREATE")).unwrap();
    let moved = log.iter().position(|c| c.starts_with("UID MOVE")).unwrap();
    for before in [&log[..created], &log[created + 1..moved]] {
        assert!(
            before
                .iter()
                .any(|c| c.starts_with("UID FETCH 2 ") && c.contains("MESSAGE-ID"))
        );
    }
}

#[test]
fn done_does_not_guess_the_destination_or_create_for_a_stale_message() {
    let server = without_archive(MODERN);
    assert_eq!(
        guarded(&server, &Mutation::Archive, "old@example.test"),
        Err(Error::Conflict)
    );
    server.borrow_mut().folders.retain(|f| f.name != "Trash");
    for op in [to("archive"), to("Invoices"), Mutation::Trash] {
        assert_eq!(guarded(&server, &op, TWO), Err(Error::Unsupported));
    }
    assert_eq!(
        guarded(&without_archive(BASIC), &Mutation::Archive, TWO),
        Err(Error::Unsupported)
    );
    for (name, flags) in [
        ("Filed", r"\Archive \Noselect"),
        ("Everything", r"\All"),
        ("Archives", r"\Noselect"),
        ("Archive/2024", ""),
        ("INBOX/Archive", r"\Noselect"),
        ("Archive", r"\Trash"),
        ("archive", r"\Trash"),
        ("Filed", r"\Archive \Trash"),
    ] {
        let server = without_archive(MODERN);
        server
            .borrow_mut()
            .folders
            .push(Folder::new(name, flags, 90));
        assert_eq!(
            guarded(&server, &Mutation::Archive, TWO),
            Err(Error::Unsupported),
            "{name}"
        );
        assert_eq!(sent(&server, "UID MOVE"), 0);
    }
}

#[test]
fn incomplete_lists_never_justify_creation() {
    for reply in [
        "* LIST () \"/\" INBOX\r\n* LIST broken \"/\" Filed\r\n{tag} OK",
        "* LIST () \"/\" INBOX\r\n* LIST (()) \"/\" Filed\r\n{tag} OK",
        "* LIST () \"/\" INBOX\r\n* LIST () \"//\" Filed\r\n{tag} OK",
        "* LIST () \"/\" INBOX\r\n* LIST () bad Filed\r\n{tag} OK",
        "* LIST () \"/\" INBOX\r\n* LIST () \"/\"\r\n{tag} OK",
        "{tag} BAD unsupported extension",
        "{tag} OK",
    ] {
        let server = without_archive(MODERN);
        let mut io = Connection::new(&server);
        io.replace_reply = Some(("LIST", reply));
        assert_eq!(archive_checked(io), Err(Error::Unsupported), "{reply}");
        assert_eq!(sent(&server, "CREATE"), 0);
        assert_eq!(sent(&server, "UID MOVE"), 0);
    }
}

#[test]
fn concurrent_archive_creation_needs_a_confirmed_role_and_unchanged_source() {
    // AUTHENTICATE, CAPABILITY, LIST, SELECT, UID FETCH, CREATE, LIST.
    let server = without_archive(MODERN);
    server.borrow_mut().meanwhile = Some((
        5,
        Box::new(|s| {
            s.folders.push(Folder::new("Archive", r"\Archive", 91));
        }),
    ));
    assert_eq!(
        archive_checked(Connection::new(&server)),
        Ok(Some(id("Archive", 91, 1)))
    );
    assert_eq!(sent(&server, "CREATE"), 1);
    assert_eq!(sent(&server, "UID MOVE"), 1);

    for change in 0..4 {
        let server = without_archive(MODERN);
        server.borrow_mut().meanwhile = Some((
            6,
            Box::new(move |s| match change {
                0 => s.folder("Archive").listed = false,
                1 => s.folder("Archive").flags = r"\Trash".into(),
                2 => s.expunge("INBOX", 2),
                _ => s.folder("INBOX").validity += 1,
            }),
        ));
        let expected = match change {
            2 => Error::NotFound,
            3 => Error::Conflict,
            _ => Error::Unsupported,
        };
        assert_eq!(archive_checked(Connection::new(&server)), Err(expected));
        assert!(server.borrow().meanwhile.is_none());
        assert_eq!(sent(&server, "CREATE"), 1);
        assert_eq!(sent(&server, "UID MOVE"), 0);
    }
}

#[test]
fn interrupted_archive_creation_never_submits_a_move_blindly() {
    let server = without_archive(MODERN);
    let mut io = Connection::new(&server);
    io.cut_after = Some("CREATE");
    assert!(archive_checked(io).is_err());
    assert_eq!(sent(&server, "UID MOVE"), 0);
    assert_eq!(sent(&server, "CREATE"), 1);
    assert_eq!(
        archive_checked(Connection::new(&server)),
        Ok(Some(id("Archive", 30, 1)))
    );
    assert_eq!(sent(&server, "CREATE"), 1);
    assert_eq!(sent(&server, "UID MOVE"), 1);
}

#[test]
fn archive_creation_rejection_does_not_mean_the_message_disappeared() {
    for (reply, expected) in [
        ("{tag} NO [NONEXISTENT] missing", Error::Unsupported),
        ("{tag} NO [NOPERM] denied", Error::Forbidden),
        ("{tag} NO [UNAVAILABLE] later", Error::Server),
    ] {
        let server = without_archive(MODERN);
        let mut io = Connection::new(&server);
        io.replace_reply = Some(("CREATE", reply));
        assert_eq!(archive_checked(io), Err(expected));
        assert_eq!(sent(&server, "UID MOVE"), 0);
    }
}

#[test]
fn a_server_without_a_safe_move_is_left_alone() {
    let server = with_mail(BASIC);
    let (before, two) = (state(&server), id("INBOX", 11, 2));
    for op in [Mutation::Archive, Mutation::Trash, to("archive")] {
        assert_eq!(change(&server, &two, &op), Err(Error::Unsupported));
    }
    assert_eq!(state(&server), before);
    assert_eq!(sent(&server, "SELECT") + sent(&server, "UID"), 0);
}

#[test]
fn a_move_that_did_not_happen_is_an_error() {
    for caps in [MODERN, NO_CODES] {
        let server = with_mail(caps);
        server.borrow_mut().fake_moves = true;
        let before = state(&server);
        let result = change(&server, &id("INBOX", 11, 2), &Mutation::Archive);
        assert_eq!(result, Err(Error::Conflict));
        assert_eq!(state(&server), before);
        server.borrow_mut().folder("INBOX").read_only = true;
        let result = change(&server, &id("INBOX", 11, 2), &Mutation::Archive);
        assert_eq!(result, Err(Error::Forbidden));
    }
}

#[test]
fn without_a_code_only_a_unique_match_gets_a_new_id() {
    let two = id("INBOX", 11, 2);
    let copy = |server: &mut Server| {
        let copy = server.mail("INBOX", 2).clone();
        let uid = server.place("Archive", copy.raw);
        server.mail("Archive", uid).date = copy.date;
    };
    type Case<'a> = (&'a str, Box<dyn Fn(&mut Server)>, Option<u32>);
    let cases: [Case; 7] = [
        (NO_CODES, Box::new(|_| {}), Some(1)),
        // An older copy was there before, so it cannot be the moved message.
        (NO_CODES, Box::new(copy), Some(2)),
        // A copy that arrives at the same time could be either.
        (
            NO_CODES,
            Box::new(move |s| s.meanwhile = Some((5, Box::new(copy)))),
            None,
        ),
        // Another message that arrives at the same time is told apart.
        (
            NO_CODES,
            Box::new(|s| {
                let other = |s: &mut Server| _ = s.deliver("Archive", "Two");
                s.meanwhile = Some((5, Box::new(other)));
            }),
            Some(2),
        ),
        // Without a Message-ID the size and the date prove nothing.
        (
            NO_CODES,
            Box::new(|s| {
                let mail = s.mail("INBOX", 2);
                let text = String::from_utf8(mail.raw.clone()).unwrap();
                mail.raw = text.replace("Message-ID", "X-Nothing").into();
            }),
            None,
        ),
        // The server only looks at a part of the folder.
        (
            "IMAP4rev1 AUTH=PLAIN MOVE MESSAGELIMIT=1",
            Box::new(|s| {
                let other = |s: &mut Server| _ = s.deliver("Archive", "Other");
                s.meanwhile = Some((5, Box::new(other)));
                s.limit = 1;
            }),
            None,
        ),
        // UIDPLUS can omit the code as well.
        (MODERN, Box::new(copy), Some(2)),
    ];
    for (n, (caps, prepare, expected)) in cases.into_iter().enumerate() {
        let server = with_mail(caps);
        server.borrow_mut().silent_moves = true;
        prepare(&mut server.borrow_mut());
        let moved = change(&server, &two, &Mutation::Archive);
        let expected = expected.map(|uid| id("Archive", 13, uid));
        assert_eq!(moved, Ok(expected), "case {n}");
        assert!(server.borrow().meanwhile.is_none(), "case {n}");
        let inbox: Vec<u32> = server
            .borrow_mut()
            .folder("INBOX")
            .mail
            .iter()
            .map(|m| m.uid)
            .collect();
        assert_eq!(inbox, [1, 3]);
    }
}

#[test]
fn a_refused_status_does_not_prevent_a_move_or_hide_its_id() {
    for silent in [true, false] {
        let server = with_mail(MODERN);
        server.borrow_mut().silent_moves = silent;
        let moved = with_reply(
            &server,
            &Mutation::Archive,
            "STATUS ",
            "{tag} NO not available",
        );
        assert_eq!(moved, Ok(Some(id("Archive", 13, 1))));
        assert_eq!(sent(&server, "UID MOVE"), 1);
    }
    // The destination may permit delivery but neither STATUS nor EXAMINE.
    let server = with_mail(MODERN);
    server.borrow_mut().folder("Archive").refused = true;
    let moved = change(&server, &id("INBOX", 11, 2), &Mutation::Archive);
    assert_eq!(moved, Ok(Some(id("Archive", 13, 1))));
}

#[test]
fn a_known_archive_generation_guards_copyuid_even_when_uidnext_is_missing() {
    for validity in [12, 13] {
        for via_status in [true, false] {
            let server = with_mail(MODERN);
            let mut io = Connection::new(&server);
            if via_status {
                server.borrow_mut().folder("Archive").deny_examine = true;
                io.replace_reply = Some((
                    "STATUS ",
                    if validity == 12 {
                        "* STATUS \"Archive\" (MESSAGES 0 UIDVALIDITY 12)\r\n{tag} OK done"
                    } else {
                        "* STATUS \"Archive\" (MESSAGES 0 UIDVALIDITY 13)\r\n{tag} OK done"
                    },
                ));
            } else {
                server.borrow_mut().folder("Archive").status_failure = Some("NO refused");
                io.replace_reply = Some((
                    "EXAMINE ",
                    if validity == 12 {
                        "* 0 EXISTS\r\n* OK [UIDVALIDITY 12] valid\r\n{tag} OK [READ-ONLY] done"
                    } else {
                        "* 0 EXISTS\r\n* OK [UIDVALIDITY 13] valid\r\n{tag} OK [READ-ONLY] done"
                    },
                ));
            }
            let result = mutate_checked(
                io,
                "ada",
                "pw",
                &id("INBOX", 11, 2),
                &Mutation::Archive,
                Some(TWO),
                &mut |_| panic!("no UIDNEXT to record"),
            );
            assert_eq!(sent(&server, "UID MOVE"), 1);
            let expected = if validity == 12 {
                Err(Error::Ambiguous)
            } else {
                Ok(Some(id("Archive", 13, 1)))
            };
            assert_eq!(
                result, expected,
                "validity {validity}, via STATUS {via_status}"
            );
        }
    }
}

#[test]
fn copyuid_needs_a_successful_move_and_an_absent_source() {
    for (fake, reply, expected) in [
        (
            false,
            "{tag} OK [COPYUID 13 2 1] moved",
            Ok(Some(id("Archive", 13, 1))),
        ),
        (true, "{tag} NO [NOPERM] refused", Err(Error::Forbidden)),
        (
            true,
            "{tag} OK [COPYUID 13 2 1] copied",
            Err(Error::Conflict),
        ),
        (
            false,
            "* OK [COPYUID 13 2 1] copied\r\n{tag} NO [NOPERM] failed",
            Err(Error::Ambiguous),
        ),
        (
            false,
            "{tag} NO [COPYUID 13 2 1] failed",
            Err(Error::Ambiguous),
        ),
        (
            false,
            "* 2 EXPUNGE\r\n{tag} NO failed",
            Err(Error::Ambiguous),
        ),
        (
            false,
            "* OK [COPYUID 13 2 1] copied\r\n{tag} OK [COPYUID 13 2 2] moved",
            Err(Error::Ambiguous),
        ),
        (
            false,
            "{tag} OK [COPYUID 13 3 1] wrong source",
            Err(Error::Ambiguous),
        ),
        (
            false,
            "{tag} OK [COPYUID 14 2 1] wrong validity",
            Err(Error::Ambiguous),
        ),
    ] {
        let server = with_mail(MODERN);
        server.borrow_mut().fake_moves = fake;
        let result = with_reply(&server, &Mutation::Archive, "UID MOVE", reply);
        assert_eq!(result, expected, "{reply}");
    }
    let server = with_mail(MODERN);
    server.borrow_mut().deliver("Archive", "Older");
    let result = with_reply(
        &server,
        &Mutation::Archive,
        "UID MOVE",
        "{tag} OK [COPYUID 13 2 1] old copy",
    );
    assert_eq!(result, Err(Error::Ambiguous));
}

#[test]
fn missing_or_contradictory_store_evidence_is_ambiguous() {
    let star = Mutation::Star { value: true };
    for (fake, reply, expected) in [
        (true, "{tag} NO [NOPERM] refused", Err(Error::Forbidden)),
        (false, "{tag} OK done", Ok(None)),
        (
            false,
            "* 2 FETCH (UID 2 FLAGS (\\Flagged \\Deleted))\r\n{tag} OK done",
            Err(Error::Conflict),
        ),
        (
            false,
            "* 2 FETCH (UID 2 FLAGS (\\Flagged))\r\n{tag} NO failed",
            Err(Error::Ambiguous),
        ),
    ] {
        let server = with_mail(MODERN);
        server.borrow_mut().fake_flags = fake;
        assert_eq!(with_reply(&server, &star, "UID STORE", reply), expected);
    }
    let server = with_mail(MODERN);
    // Between the initial flag check and STORE the message disappears.
    server.borrow_mut().meanwhile = Some((4, Box::new(|s| s.expunge("INBOX", 2))));
    assert_eq!(
        change(&server, &id("INBOX", 11, 2), &star),
        Err(Error::Ambiguous)
    );
    assert_eq!(sent(&server, "UID STORE"), 1);
}

#[test]
fn a_partial_destination_fetch_cannot_identify_a_unique_copy() {
    for incomplete in [true, false] {
        let server = with_mail(MODERN);
        server.borrow_mut().silent_moves = true;
        // An older message arrived after STATUS. The fetch returns either an
        // incomplete header for it or omits it entirely without MESSAGELIMIT.
        server.borrow_mut().meanwhile = Some((
            5,
            Box::new(move |s| {
                let uid = s.deliver("Archive", "Other");
                if incomplete {
                    s.mail("Archive", uid).raw = b"Subject: other\r\n\r\n".to_vec();
                } else {
                    s.meanwhile = Some((3, Box::new(|s| s.expunge("Archive", 1))));
                }
            }),
        ));
        let result = change(&server, &id("INBOX", 11, 2), &Mutation::Archive);
        assert_eq!(result, Ok(None));
        assert_eq!(sent(&server, "UID MOVE"), 1);
        assert!(server.borrow().meanwhile.is_none());
    }
}

#[test]
fn disappearance_into_another_folder_does_not_confirm_the_requested_move() {
    let server = with_mail(MODERN);
    server.borrow_mut().meanwhile = Some((
        6,
        Box::new(|s| {
            s.shift("INBOX", 2, "Trash");
        }),
    ));
    let result = change(&server, &id("INBOX", 11, 2), &Mutation::Archive);
    assert_eq!(result, Err(Error::Ambiguous));
    assert_eq!(sent(&server, "UID MOVE"), 1);
    assert!(server.borrow_mut().folder("Archive").mail.is_empty());
}

#[test]
fn a_change_that_breaks_off_never_claims_too_much() {
    for caps in [MODERN, NO_CODES] {
        for op in [Mutation::Star { value: true }, Mutation::Archive] {
            let start = with_mail(caps);
            start.borrow_mut().silent_moves = caps == NO_CODES;
            let io = Connection::new(&start);
            let (two, bytes) = (id("INBOX", 11, 2), io.sent.clone());
            let before = state(&start);
            mutate(io, "ada", "pw", &two, &op).unwrap();
            let after = state(&start);
            let total = *bytes.borrow();
            for cut in (0..=total).step_by(3) {
                let server = with_mail(caps);
                server.borrow_mut().silent_moves = caps == NO_CODES;
                let mut io = Connection::new(&server);
                io.cut = Some(cut);
                let result = mutate(io, "ada", "pw", &two, &op);
                match result {
                    Ok(_) => assert_eq!(state(&server), after),
                    Err(Error::Offline) => assert_eq!(state(&server), before),
                    Err(e) => assert_eq!(e, Error::Ambiguous),
                }
                // Repeating it is safe in any case.
                let again = change(&server, &two, &op);
                assert!(matches!(again, Ok(_) | Err(Error::NotFound)));
                assert_eq!(state(&server), after);
            }
        }
    }
}

#[test]
fn a_change_whose_answer_is_lost_is_ambiguous() {
    for (op, start) in [
        (Mutation::Star { value: true }, "UID STORE"),
        (Mutation::Archive, "UID MOVE"),
    ] {
        let server = with_mail(MODERN);
        let mut io = Connection::new(&server);
        io.cut_after = Some(start);
        let two = id("INBOX", 11, 2);
        assert_eq!(mutate(io, "ada", "pw", &two, &op), Err(Error::Ambiguous));
        let server = server.borrow();
        let done = server.folders[0].mail.iter().find(|m| m.uid == 2);
        assert!(done.is_none_or(|m| m.has("\\Flagged")));
    }
}

#[test]
fn a_sync_after_a_move_agrees_with_the_new_id() {
    for caps in [MODERN, SECOND, NO_CODES] {
        let server = with_mail(caps);
        server.borrow_mut().silent_moves = caps == NO_CODES;
        let mut store = Store::default();
        store.sync(&server, 100);
        let old = id("INBOX", 11, 2);
        let new = change(&server, &old, &Mutation::Archive).unwrap().unwrap();
        let mut message = store.mail.remove(&old).unwrap();
        (message.id, message.folder) = (new.clone(), "archive".into());
        store.mail.insert(new, message);
        assert_same(&store, &server);
        store.sync(&server, 100);
        assert_same(&store, &server);
    }
}

const TWO: &str = "11-2-inbox@example.test";

fn guarded(server: &Shared, op: &Mutation, expected: &str) -> Result<Option<String>> {
    let result = mutate_checked(
        Connection::new(server),
        "ada",
        "pw",
        &id("INBOX", 11, 2),
        op,
        Some(expected),
        &mut |_| Ok(()),
    );
    assert_harmless(server);
    result
}

#[test]
fn presence_reads_only_uid_and_flags_and_requires_a_complete_answer() {
    let server = with_mail(MODERN);
    let check = |place: &str| present(Connection::new(&server), "ada", "pw", place);
    let two = id("INBOX", 11, 2);
    server.borrow_mut().mail("INBOX", 2).trouble = Trouble::Content;
    assert_eq!(check(&two), Ok(true));
    assert_eq!(sent(&server, "EXAMINE "), 1);
    assert_eq!(sent(&server, "UID FETCH 2 (UID FLAGS)"), 1);
    assert_eq!(sent(&server, "UID "), 1);
    for prefix in ["SELECT", "LIST", "STATUS"] {
        assert_eq!(sent(&server, prefix), 0);
    }
    assert_eq!(check(&id("INBOX", 99, 2)), Err(Error::Conflict));
    assert_eq!(check(&id("Elsewhere", 11, 2)), Ok(false));
    assert_eq!(sent(&server, "UID FETCH"), 1);
    assert_eq!(check(&id("INBOX", 11, 9)), Ok(false));
    server.borrow_mut().flag("INBOX", 2, "\\dElEtEd", true);
    assert_eq!(check(&two), Ok(false));
    server.borrow_mut().folder("INBOX").refused = true;
    assert_eq!(check(&two), Err(Error::Forbidden));
    assert_harmless(&server);
    assert_eq!(
        present(Untouched, "ada", "pw", "invalid"),
        Err(Error::Invalid)
    );
}

#[test]
fn renumbered_source_is_not_proof_of_a_move() {
    let server = with_mail(MODERN);
    server.borrow_mut().folder("INBOX").validity += 1;
    let before = state(&server);
    for op in [Mutation::Archive, Mutation::Trash, to("sent")] {
        assert_eq!(guarded(&server, &op, TWO), Err(Error::Conflict));
    }
    assert_eq!(state(&server), before);
    assert_eq!(sent(&server, "UID "), 0);
}

#[test]
fn broken_or_refused_flags_never_establish_absence_or_allow_store() {
    for reply in [
        "{tag} NO failed",
        "{tag} NO [NONEXISTENT] refused",
        "{tag} OK [MESSAGELIMIT 1 2] partial",
        "* 2 FETCH (UID 2)\r\n{tag} OK no flags",
        "* 2 FETCH (FLAGS ())\r\n{tag} OK no uid",
        "* 2 FETCH (UID 2 FLAGS NIL)\r\n{tag} OK malformed",
        "* 2 FETCH (UID 2 FLAGS (\\Deleted) FLAGS ())\r\n{tag} OK duplicate",
        "* 2 FETCH (UID 2 FLAGS ())\r\n* 2 FETCH (UID 2 FLAGS (\\Deleted))\r\n{tag} OK contradictory",
    ] {
        let server = with_mail(MODERN);
        let mut io = Connection::new(&server);
        io.replace_reply = Some(("UID FETCH", reply));
        assert!(
            present(io, "ada", "pw", &id("INBOX", 11, 2)).is_err(),
            "{reply}"
        );
        server.borrow_mut().log.clear();
        assert!(
            with_reply(&server, &Mutation::Star { value: true }, "UID FETCH", reply).is_err(),
            "{reply}"
        );
        assert_eq!(sent(&server, "UID STORE"), 0);
    }
    let server = with_mail(MODERN);
    let mut io = Connection::new(&server);
    io.replace_reply = Some((
        "UID FETCH",
        "* 1 FETCH (UID 1 FLAGS (\\Deleted))\r\n* 2 FETCH (UID 2 FLAGS ())\r\n{tag} OK done",
    ));
    assert_eq!(present(io, "ada", "pw", &id("INBOX", 11, 2)), Ok(true));
}

#[test]
fn guarded_changes_compare_the_message_id_before_any_write() {
    for op in [
        Mutation::Star { value: true },
        Mutation::Read { value: true },
        label("Work", true),
        Mutation::Archive,
        Mutation::Trash,
        to("sent"),
        to("inbox"),
    ] {
        for expected in ["different@example.test", "", "11-2-INBOX@example.test"] {
            let server = with_mail(MODERN);
            let before = state(&server);
            assert_eq!(guarded(&server, &op, expected), Err(Error::Conflict));
            assert_eq!(state(&server), before);
            assert_eq!(sent(&server, "UID STORE") + sent(&server, "UID MOVE"), 0);
        }
        let server = with_mail(MODERN);
        let result = guarded(&server, &op, TWO);
        assert!(result.is_ok(), "{result:?}");
        let server = server.borrow();
        let reads: Vec<_> = server.log.iter().filter(|c| c.contains("BODY")).collect();
        assert_eq!(reads.len(), 1);
        assert!(reads[0].contains("BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]"));
    }
}

#[test]
fn missing_destination_evidence_never_bypasses_the_guard() {
    let server = with_mail(MODERN);
    server.borrow_mut().folder("Archive").refused = true;
    assert_eq!(
        guarded(&server, &Mutation::Archive, "other@example.test"),
        Err(Error::Conflict)
    );
    assert_eq!(sent(&server, "UID MOVE"), 0);
    assert_eq!(
        guarded(&server, &Mutation::Archive, TWO),
        Ok(Some(id("Archive", 13, 1)))
    );
}

#[test]
fn guarded_moves_use_the_same_id_as_sync_and_refuse_duplicate_fields() {
    let server = with_mail(NO_CODES);
    server.borrow_mut().silent_moves = true;
    let raw = b"Subject: Two\r\nmEsSaGe-ID:\r\n\t<MiXeD@example.test>\r\n\r\nTwo";
    let cached = crate::parse_mime(raw).unwrap().internet_id;
    assert_eq!(cached, "MiXeD@example.test");
    server.borrow_mut().mail("INBOX", 2).raw = raw.to_vec();
    assert_eq!(
        guarded(&server, &Mutation::Archive, &cached),
        Ok(Some(id("Archive", 13, 1)))
    );

    let server = with_mail(MODERN);
    server.borrow_mut().mail("INBOX", 2).raw =
        format!("Message-ID: <{TWO}>\r\nMessage-ID: <other@example.test>\r\n\r\nbody").into();
    assert_eq!(
        guarded(&server, &Mutation::Archive, TWO),
        Err(Error::Protocol)
    );
    assert_eq!(sent(&server, "UID MOVE"), 0);
}

#[test]
fn a_missing_resource_before_select_or_during_store_does_not_prove_absence() {
    for command in ["AUTHENTICATE", "UID STORE"] {
        let server = with_mail(MODERN);
        server.borrow_mut().fake_flags = true;
        let result = with_reply(
            &server,
            &Mutation::Star { value: true },
            command,
            "{tag} NO [NONEXISTENT] unavailable",
        );
        assert_eq!(result, Err(Error::Server));
    }
}

#[test]
fn a_blank_cached_id_requires_positive_evidence_of_an_absent_header() {
    for op in [Mutation::Star { value: true }, Mutation::Archive] {
        let server = with_mail(MODERN);
        server.borrow_mut().mail("INBOX", 2).raw = b"Subject: no id\r\n\r\nbody".to_vec();
        assert_eq!(guarded(&server, &op, TWO), Err(Error::Conflict));
        assert!(guarded(&server, &op, "").is_ok());
        for expected in ["", TWO] {
            for reply in [
                "{tag} NO [NOPERM] denied",
                "* 2 FETCH (UID 2 FLAGS ())\r\n{tag} OK omitted",
                "* 2 FETCH (UID 2 FLAGS () BODY[HEADER.FIELDS (MESSAGE-ID)] NIL)\r\n{tag} OK nil",
                "* 2 FETCH (UID 2 FLAGS () BODY[HEADER.FIELDS (MESSAGE-ID)] {0}\r\n)\r\n{tag} OK empty",
                "* 2 FETCH (UID 2 FLAGS () BODY[] {2}\r\n\r\n)\r\n{tag} OK wrong section",
            ] {
                let server = with_mail(MODERN);
                let mut io = Connection::new(&server);
                io.replace_reply = Some(("UID FETCH", reply));
                let result = mutate_checked(
                    io,
                    "ada",
                    "pw",
                    &id("INBOX", 11, 2),
                    &op,
                    Some(expected),
                    &mut |_| Ok(()),
                );
                assert!(result.is_err(), "{reply}");
                assert_eq!(sent(&server, "UID STORE") + sent(&server, "UID MOVE"), 0);
            }
        }
    }
}

#[test]
fn deleted_mail_cannot_be_changed_even_with_the_right_id() {
    let server = with_mail(MODERN);
    server.borrow_mut().flag("INBOX", 2, "\\Deleted", true);
    for op in [
        Mutation::Star { value: true },
        Mutation::Archive,
        to("inbox"),
    ] {
        assert_eq!(guarded(&server, &op, TWO), Err(Error::NotFound));
        assert_eq!(
            change(&server, &id("INBOX", 11, 2), &op),
            Err(Error::NotFound)
        );
    }
    assert_eq!(sent(&server, "UID STORE") + sent(&server, "UID MOVE"), 0);
}

#[test]
fn a_surviving_source_is_a_conflict_and_a_missing_target_is_unsupported() {
    for (reply, expected) in [
        ("{tag} OK done", Error::Conflict),
        ("{tag} OK [COPYUID 13 2 1] done", Error::Conflict),
        ("{tag} NO [TRYCREATE] missing", Error::Unsupported),
        ("{tag} NO [NONEXISTENT] missing", Error::Unsupported),
    ] {
        for check in [None, Some(TWO)] {
            let server = with_mail(MODERN);
            server.borrow_mut().fake_moves = true;
            let mut io = Connection::new(&server);
            io.replace_reply = Some(("UID MOVE", reply));
            let result = mutate_checked(
                io,
                "ada",
                "pw",
                &id("INBOX", 11, 2),
                &Mutation::Archive,
                check,
                &mut |_| Ok(()),
            );
            assert_eq!(result, Err(expected));
            assert_eq!(sent(&server, "UID MOVE"), 1);
        }
    }
}

#[test]
fn destination_range_must_be_saved_before_move_but_only_after_checking_the_source() {
    for (expected, fail) in [(TWO, true), (TWO, false), ("other@example.test", false)] {
        let server = with_mail(MODERN);
        server.borrow_mut().deliver("Archive", "Old");
        let mut saved = Vec::new();
        let result = mutate_checked(
            Connection::new(&server),
            "ada",
            "pw",
            &id("INBOX", 11, 2),
            &Mutation::Archive,
            Some(expected),
            &mut |first| {
                assert_eq!(sent(&server, "UID MOVE"), 0);
                saved.push(first.to_owned());
                if fail { Err(Error::Server) } else { Ok(()) }
            },
        );
        if expected != TWO {
            assert!(saved.is_empty());
            assert_eq!(result, Err(Error::Conflict));
        } else {
            assert_eq!(saved, [id("Archive", 13, 2)]);
            if fail {
                assert_eq!(result, Err(Error::Server));
            } else {
                assert_eq!(result, Ok(Some(id("Archive", 13, 2))));
            }
        }
        assert_eq!(
            sent(&server, "UID MOVE"),
            usize::from(expected == TWO && !fail)
        );
    }
}
