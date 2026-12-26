use super::{
    folders::{arrange, decode, listed},
    signin::{Client, Says, Script},
    uids::Uids,
    wire::{Kind, Response, Status, Value, Wire},
    *,
};

/// Reads all responses in a text, which arrives in pieces of this size.
fn read(text: &str, piece: usize, keep: usize) -> (Vec<Response>, Error) {
    struct Pieces<'a>(&'a [u8], usize);
    impl Read for Pieces<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.1.min(self.0.len()).min(buffer.len());
            buffer[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }
    let mut wire = Wire::new(Pieces(text.as_bytes(), piece));
    wire.keep = keep;
    let mut out = Vec::new();
    loop {
        match wire.response() {
            Ok(response) => out.push(response),
            Err(e) => return (out, e),
        }
    }
}

fn atom(text: &str) -> Value {
    Value::Atom(text.into())
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn status(kind: Kind, code: &[Value]) -> Status {
    Status {
        kind,
        code: code.to_vec(),
    }
}

#[test]
fn responses_are_understood_however_they_arrive() {
    let cases = [
        (
            "* 3 FETCH (UID 7 FLAGS (\\Seen Work) BODY[HEADER.FIELDS (MESSAGE-ID)] {5}\r\na)\r\nb X NIL)\r\n",
            Response::Data(vec![
                atom("3"),
                atom("FETCH"),
                Value::List(vec![
                    atom("UID"),
                    atom("7"),
                    atom("FLAGS"),
                    Value::List(vec![atom("\\Seen"), atom("Work")]),
                    atom("BODY[HEADER.FIELDS (MESSAGE-ID)]"),
                    text("a)\r\nb"),
                    atom("X"),
                    atom("NIL"),
                ]),
            ]),
        ),
        (
            "* list () \"\\\\\" \"a \\\"b\\\" (c\"\r\n",
            Response::Data(vec![
                atom("list"),
                Value::List(vec![]),
                text("\\"),
                text("a \"b\" (c"),
            ]),
        ),
        (
            "* LIST () NIL {4+}\r\nname\r\n",
            Response::Data(vec![
                atom("LIST"),
                Value::List(vec![]),
                atom("NIL"),
                text("name"),
            ]),
        ),
        (
            "* 1 FETCH (BINARY[1] ~{2}\r\nab BODY[]<0> {9}\r\n123456789)\r\n",
            Response::Data(vec![
                atom("1"),
                atom("FETCH"),
                Value::List(vec![
                    atom("BINARY[1]"),
                    text("ab"),
                    atom("BODY[]<0>"),
                    Value::Skipped,
                ]),
            ]),
        ),
        // Text for people can look like anything.
        (
            "* OK [UIDNEXT 7] ends like a literal {50}\r\n",
            Response::Status(status(Kind::Ok, &[atom("UIDNEXT"), atom("7")])),
        ),
        ("* NO (\"\r\n", Response::Status(status(Kind::No, &[]))),
        (
            "* BAD [never closed\r\n",
            Response::Status(status(Kind::Bad, &[])),
        ),
        (
            "S1 ok [COPYUID 1 2 3:4] done\r\n",
            Response::Done(
                b"S1".to_vec(),
                status(
                    Kind::Ok,
                    &[atom("COPYUID"), atom("1"), atom("2"), atom("3:4")],
                ),
            ),
        ),
        (
            "S2 NO\r\n",
            Response::Done(b"S2".to_vec(), status(Kind::No, &[])),
        ),
        ("+ text\r\n", Response::Continue),
        ("+\r\n", Response::Continue),
        (
            "* SEARCH 1 20 4294967295 (MODSEQ 9)\r\n",
            Response::Numbers(vec![1, 20, u32::MAX]),
        ),
        ("* SEARCH\r\n", Response::Numbers(vec![])),
        ("* search 5 \r\n", Response::Numbers(vec![5])),
        // A list that is not closed ends with its line.
        (
            "* 1 FETCH (UID 7\r\n",
            Response::Data(vec![
                atom("1"),
                atom("FETCH"),
                Value::List(vec![atom("UID"), atom("7")]),
            ]),
        ),
        ("* X ) y\r\n", Response::Data(vec![atom("X"), atom("y")])),
    ];
    for piece in [1, 2, 7, 1000] {
        // Each one also has to leave the next one intact, with an empty line between.
        let all: String = cases
            .iter()
            .map(|(text, _)| format!("{text}\r\n"))
            .collect();
        let (responses, end) = read(&all, piece, 5);
        assert_eq!(end, Error::Offline);
        assert_eq!(responses.len(), cases.len());
        for (response, (text, expected)) in responses.iter().zip(&cases) {
            assert_eq!(response, expected, "{text}");
        }
    }
}

#[test]
fn nonsense_ends_the_session_without_a_panic() {
    let deep = format!("* X {}\r\n", "(".repeat(17));
    let many = format!("* X {}\r\n", "1 ".repeat(100_001));
    for (input, error) in [
        ("HTTP/1.1 400 Bad\r\n", Error::Protocol),
        ("S1 MAYBE\r\n", Error::Protocol),
        ("* SEARCH 1 x\r\n", Error::Protocol),
        ("* SEARCH 4294967296\r\n", Error::Protocol),
        ("* X \"open\r\n", Error::Protocol),
        ("* X {}\r\n", Error::Protocol),
        ("* X {5\r\n", Error::Protocol),
        ("* X {5} \r\n", Error::Protocol),
        ("* X {99999999999999999999}\r\n", Error::Protocol),
        // Nothing is reserved for a size that a server merely claims.
        ("* X {18446744073709551615}\r\nabc", Error::Offline),
        ("* X {5}\r\nabc", Error::Offline),
        ("* X (", Error::Offline),
        ("* BYE\r\n* X", Error::Server),
        (&deep, Error::Protocol),
        (&many, Error::Protocol),
    ] {
        for piece in [1, 1000] {
            let start: String = input.chars().take(40).collect();
            assert_eq!(read(input, piece, usize::MAX).1, error, "{start}");
        }
    }
    // Damaged versions of a normal conversation.
    let normal = "* OK [CAPABILITY A] x\r\n* LIST (\\Sent) \"/\" {4}\r\nSent\r\n\
                  * 1 FETCH (UID 2 BODY[TEXT] {3}\r\nabc FLAGS ())\r\n* SEARCH 1 2\r\nS1 OK [X (1)] y\r\n";
    let mut random = Random(11);
    for _ in 0..300 * seeds() {
        let mut bytes = normal.as_bytes().to_vec();
        for _ in 0..1 + random.below(4) {
            let at = random.below(bytes.len());
            let byte = b"\r\n (){}[]\"\\*+9a\0"[random.below(16)];
            match random.below(3) {
                0 => bytes[at] = byte,
                1 => bytes.insert(at, byte),
                _ => _ = bytes.remove(at),
            }
        }
        read(&String::from_utf8(bytes).unwrap(), 1 + random.below(9), 100);
    }
}

#[test]
fn a_line_that_never_ends_is_cut_off() {
    struct Endless;
    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            buffer.fill(b'a');
            Ok(buffer.len())
        }
    }
    let mut wire = Wire::new(b"* OK ".chain(Endless));
    assert_eq!(wire.response(), Err(Error::Protocol));
}

#[test]
fn ambiguous_fetches_never_deliver_a_body() {
    for answer in [
        "UID 1 UID 2 BODY[] {3}\r\nabc",
        "UID 1 BODY[] {3}\r\nabc uid 1",
        "UID 1 BODY[] {3}\r\nabc UID",
        "UID 1 BODY[] \"first\" body[] \"second\"",
        "BODY[] NIL UID 1 BODY[] \"second\"",
        "UID 1 BODY[] \"first\" BODY[] NIL",
        "UID 1 BODY[HEADER] \"header\"",
        "UID 1 BODY[]<0> \"partial\"",
        "UID 1 BODY[] \"whole\" BODY[TEXT] \"text\"",
        "UID 1 BODY[] \"whole\" BODY.PEEK[] \"second\"",
        "FLAGS (\\Seen) BODY[] \"unidentified\"",
        "\"UID\" 1 BODY[] \"unidentified\"",
    ] {
        let mut script = Script::new([
            Says("* OK [CAPABILITY IMAP4rev1] hi\r\n"),
            Client("S1 LOGIN \"ada\" \"pw\"\r\n"),
            Says("S1 OK [CAPABILITY IMAP4rev1] hi\r\n"),
            Client("S2 UID FETCH 1:2 (UID BODY.PEEK[])\r\n"),
            Says(format!("* 1 FETCH ({answer})\r\nS2 OK done\r\n").leak()),
        ]);
        let mut session = Session::start(&mut script, "ada", "pw").unwrap();
        let result = session.fetch("1:2", "(UID BODY.PEEK[])", 100, |_| {
            panic!("delivered ambiguous FETCH: {answer}")
        });
        assert_eq!(result, Err(Error::Protocol), "{answer}");
    }
}

#[test]
fn bodies_follow_their_uids_in_any_order_among_flag_updates() {
    let mut script = Script::new([
        Says("* OK [CAPABILITY IMAP4rev1] hi\r\n"),
        Client("S1 LOGIN \"ada\" \"pw\"\r\n"),
        Says("S1 OK [CAPABILITY IMAP4rev1] hi\r\n"),
        Client("S2 UID FETCH 7:9 (UID BODY.PEEK[])\r\n"),
        Says(
            "* 3 FETCH (body[] {3}\r\nabc UID 9)\r\n\
             * 1 FETCH (FLAGS (\\Seen))\r\n\
             * 3 FETCH (FLAGS () UID 9)\r\n\
             * 2 FETCH (UID 8 BODY[] NIL)\r\n\
             * 1 FETCH (UID 7 BODY[] \"xyz\")\r\nS2 OK done\r\n",
        ),
        Client("S3 UID FETCH 8 (UID BODY.PEEK[HEADER])\r\n"),
        Says("* 2 FETCH (BODY[header] \"header\" UID 8)\r\nS3 OK done\r\n"),
    ]);
    let mut session = Session::start(&mut script, "ada", "pw").unwrap();
    let mut items = Vec::new();
    session
        .fetch("7:9", "(UID BODY.PEEK[])", 100, |item| {
            items.push((item.uid, item.body, item.flags.is_some()));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        items,
        [
            (9, Some(b"abc".to_vec()), false),
            (9, None, true),
            (8, None, false),
            (7, Some(b"xyz".to_vec()), false),
        ]
    );
    let mut header = None;
    session
        .fetch("8", "(UID BODY.PEEK[HEADER])", 100, |item| {
            header = item.body;
            Ok(())
        })
        .unwrap();
    assert_eq!(header, Some(b"header".to_vec()));
}

#[test]
fn a_limit_that_leads_nowhere_ends_the_search() {
    let mut script = Script::new([
        Says("* OK [CAPABILITY IMAP4rev1] hi\r\n"),
        Client("S1 LOGIN \"ada\" \"pw\"\r\n"),
        Says("S1 OK [CAPABILITY IMAP4rev1] hi\r\n"),
        Client("S2 UID SEARCH UNSEEN\r\n"),
        Says("* SEARCH 9 8\r\nS2 OK [MESSAGELIMIT 2 8] more\r\n"),
        Client("S3 UID SEARCH UID 1:7 UNSEEN\r\n"),
        // The code can also come before the end.
        Says("* SEARCH 7\r\n* NO [MESSAGELIMIT 2 5] more\r\nS3 OK [EXPUNGEISSUED] x\r\n"),
        Client("S4 UID SEARCH UID 1:4 UNSEEN\r\n"),
        Says("* SEARCH 1\r\nS4 OK [MESSAGELIMIT 2 1] that was the last one\r\n"),
        Client("S5 UID SEARCH ALL\r\n"),
        Says("* SEARCH 9 8\r\nS5 OK [MESSAGELIMIT 2 8] more\r\n"),
        Client("S6 UID SEARCH UID 1:7 ALL\r\n"),
        Says("* SEARCH 9 8\r\nS6 OK [MESSAGELIMIT 2 8] more\r\n"),
    ]);
    let mut session = Session::start(&mut script, "ada", "pw").unwrap();
    assert_eq!(
        session.search("UNSEEN"),
        Ok([1, 7, 8, 9].into_iter().collect())
    );
    assert_eq!(session.search("ALL"), Err(Error::Protocol));
}

#[test]
fn an_extended_search_only_counts_its_own_uids() {
    let caps = "[CAPABILITY IMAP4rev1 ESEARCH]";
    let greeting = format!("* OK {caps} hi\r\n");
    let (greeting, welcome) = (greeting.leak(), format!("S1 OK {caps} hi\r\n").leak());
    for (answer, expected) in [
        (
            "* ESEARCH (TAG \"S2\") UID ALL 3,7:9\r\n",
            Ok(vec![9, 8, 7, 3]),
        ),
        (
            "* ESEARCH (TAG \"S2\") UID COUNT 2 ALL 1:2\r\n",
            Ok(vec![2, 1]),
        ),
        ("* ESEARCH (TAG \"S2\") UID\r\n", Ok(vec![])),
        ("* ESEARCH (TAG \"S2\")\r\n", Ok(vec![])),
        ("", Ok(vec![])),
        // Not for this command, although this one has no result.
        ("* ESEARCH (TAG \"S1\") UID ALL 5\r\n", Ok(vec![])),
        // Positions instead of UIDs.
        ("* ESEARCH (TAG \"S2\") ALL 5\r\n", Err(Error::Protocol)),
        (
            "* ESEARCH (TAG \"S2\") UID ALL 5:*\r\n",
            Err(Error::Protocol),
        ),
        ("* ESEARCH (TAG \"S2\") UID ALL\r\n", Err(Error::Protocol)),
        // A server may still answer in the old way.
        ("* SEARCH 4\r\n", Ok(vec![4])),
    ] {
        let mut script = Script::new([
            Says(greeting),
            Client("S1 LOGIN \"ada\" \"pw\"\r\n"),
            Says(welcome),
            Client("S2 UID SEARCH RETURN (ALL) ALL\r\n"),
            Says(format!("{answer}S2 OK done\r\n").leak()),
        ]);
        let mut session = Session::start(&mut script, "ada", "pw").unwrap();
        let found = session.search("ALL").map(|uids| uids.newest().collect());
        assert_eq!(found, expected, "{answer}");
    }
}

#[test]
fn uid_sets_behave_like_sets() {
    let mut random = Random(5);
    let mut pick = || -> BTreeSet<u32> {
        let count = random.below(14);
        (0..count).map(|_| 1 + random.below(24) as u32).collect()
    };
    let pack = |set: &BTreeSet<u32>| set.iter().copied().collect::<Uids>();
    for round in 0..40 * seeds() {
        let (a, b) = (pick(), pick());
        let (x, y) = (pack(&a), pack(&b));
        assert_eq!(x.or(&y), pack(&(&a | &b)));
        assert_eq!(x.and(&y), pack(&(&a & &b)));
        assert_eq!(x.minus(&y), pack(&(&a - &b)));
        assert_eq!(x.differ(&y), pack(&(&a ^ &b)));
        assert_eq!(x.len(), a.len() as u64);
        assert_eq!((x.min(), x.max()), (a.first().copied(), a.last().copied()));
        assert!(x.newest().eq(a.iter().rev().copied()));
        let uid = round as u32 % 26;
        assert_eq!(x.contains(uid), a.contains(&uid));
        assert!(x.above(uid).newest().eq(a.range(uid + 1..).rev().copied()));
        let (mut more, mut less, mut rest) = (x.clone(), x.clone(), x.clone());
        more.insert(uid.max(1));
        less.remove(uid);
        assert_eq!(more, x.or(&pack(&[uid.max(1)].into())));
        assert_eq!(less, x.minus(&pack(&[uid].into())));
        let taken = rest.take(round % 5);
        assert!(taken.iter().eq(a.iter().rev().take(round % 5)));
        assert_eq!(rest.len() + taken.len() as u64, x.len());
        // Both text forms keep the set as it is.
        let stored = serde_json::to_string(&x).unwrap();
        assert_eq!(serde_json::from_str::<Uids>(&stored).unwrap(), x);
        assert_eq!(Uids::parse(&x.to_string()).unwrap_or_default(), x);
    }
}

#[test]
fn uid_sets_reach_from_the_first_to_the_last_uid() {
    let all = Uids::parse("4294967295:1").unwrap();
    assert_eq!(
        (all.len(), all.to_string().as_str()),
        (4_294_967_295, "1:4294967295")
    );
    let mut some = all.clone();
    some.remove(u32::MAX);
    some.remove(1);
    assert_eq!(some.to_string(), "2:4294967294");
    assert_eq!(all.minus(&some).to_string(), "1,4294967295");
    assert!(all.above(u32::MAX).is_empty());
    assert_eq!(all.above(0), all);
    for set in [&all, &some, &Uids::default()] {
        let stored = serde_json::to_string(set).unwrap();
        assert_eq!(&serde_json::from_str::<Uids>(&stored).unwrap(), set);
    }
    for text in [
        "",
        "0",
        "*",
        "1:*",
        "1:",
        ":1",
        "1,,2",
        "1,",
        "a",
        "+1",
        "1:2:3",
        "4294967296",
    ] {
        assert_eq!(Uids::parse(text), None, "{text}");
    }
    // Not base64, half a range, an endless number, and ranges that touch.
    for text in ["!", "AQ", "gICAgICAgAE", "AAA", "AQABAA", "AQD_____Dw"] {
        let text = format!("\"{text}\"");
        assert!(serde_json::from_str::<Uids>(&text).is_err(), "{text}");
    }
}

/// Folder titles and names in the order in which they are synchronized.
fn arranged(lines: &[(&str, &str)]) -> Vec<(String, String)> {
    let listed = lines.iter().filter_map(|(flags, name)| {
        let flags = flags.split_whitespace().map(atom).collect();
        listed(&[Value::List(flags), text("/"), text(name)], false)
    });
    let folders = arrange(listed.collect()).into_iter();
    folders.map(|m| (m.folder, m.name)).collect()
}

#[test]
fn folders_get_their_role_from_a_flag_first_and_then_from_their_name() {
    let pair = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
    let expect = |lines: &[(&str, &str)], expected: &[(&str, &str)]| {
        let expected: Vec<_> = expected.iter().map(pair).collect();
        assert_eq!(arranged(lines), expected);
    };
    expect(&[], &[("inbox", "INBOX")]);
    expect(
        &[
            ("\\HasNoChildren", "Spam"),
            ("\\Trash", "Papierkorb"),
            ("", "Trash"),
            ("\\Sent", "Gesendet"),
            ("\\Junk", "Unerw&APw-nscht"),
            ("", "inbox"),
            ("", "Projects/Archive"),
            ("\\Drafts", "Entw&APw-rfe"),
            ("", "Archive"),
            ("\\Noselect", "Projects"),
        ],
        &[
            ("inbox", "INBOX"),
            ("sent", "Gesendet"),
            ("archive", "Archive"),
            ("drafts", "Entw&APw-rfe"),
            ("Spam", "Spam"),
            ("Trash", "Trash"),
            ("Projects/Archive", "Projects/Archive"),
            ("spam", "Unerw&APw-nscht"),
            ("trash", "Papierkorb"),
        ],
    );
    // Folders below the inbox, and views that would return every message twice.
    expect(
        &[
            ("", "INBOX/Sent Messages"),
            ("", "INBOX/Deleted Messages"),
            ("", "INBOX/Work/Trash"),
            ("\\All", "[Gmail]/All Mail"),
            ("\\Flagged", "[Gmail]/Starred"),
            ("\\Important", "[Gmail]/Important"),
            ("\\NonExistent", "Lost"),
        ],
        &[
            ("inbox", "INBOX"),
            ("sent", "INBOX/Sent Messages"),
            ("INBOX/Work/Trash", "INBOX/Work/Trash"),
            ("trash", "INBOX/Deleted Messages"),
        ],
    );
}

#[test]
fn folder_names_are_shown_the_way_people_write_them() {
    for (name, title) in [
        ("Entw&APw-rfe", Some("Entw\u{fc}rfe")),
        ("&U,BTFw-", Some("\u{53f0}\u{5317}")),
        ("&2D3eAA-", Some("\u{1f600}")),
        ("Tom &- Jerry", Some("Tom & Jerry")),
        ("Plain", Some("Plain")),
        ("Tom & Jerry", None),
        ("&AGE", None),
        ("&2D0-", None),
        ("&!-", None),
    ] {
        assert_eq!(decode(name).as_deref(), title, "{name}");
    }
    let values = |name: &str| [Value::List(vec![]), atom("NIL"), text(name)];
    let title = |name: &str, unicode| listed(&values(name), unicode).map(|l| l.title);
    assert_eq!(title("Tom & Jerry", false).unwrap(), "Tom & Jerry");
    // The second revision uses UTF-8.
    assert_eq!(title("Entw&APw-rfe", true).unwrap(), "Entw&APw-rfe");
    for name in ["", "a\r\nb", &"x".repeat(1001)] {
        assert_eq!(title(name, false), None);
    }
}

#[test]
fn every_message_has_exactly_one_id() {
    for name in ["INBOX", "Entw&APw-rfe", "a:b/c d", "\u{53f0}\u{5317}"] {
        let id = id(name, 7, u32::MAX);
        assert!(id.is_ascii() && !id.contains(char::is_whitespace));
        let place = Place::read(&id).unwrap();
        assert_eq!(
            (place.name.as_str(), place.validity, place.uid),
            (name, 7, u32::MAX)
        );
    }
    for id in [
        "",
        "imap:",
        "imap:SU5CT1g",
        "imap:SU5CT1g:1",
        "imap:SU5CT1g:1:0",
        "imap:SU5CT1g:0:1",
        "imap:SU5CT1g:01:1",
        "imap:SU5CT1g:+1:1",
        "imap:SU5CT1g:1:1:1",
        "imap:SU5CT1g:1:4294967296",
        "imap:SU5CT1g=:1:1",
        "imap:SU5CT1h:1:1",
        "imap::1:1",
        "imap:DQo:1:1",
        "imap:_w:1:1",
        "pop3:SU5CT1g:1:1",
        " imap:SU5CT1g:1:1",
    ] {
        assert_eq!(Place::read(id), Err(Error::Invalid), "{id}");
    }
}

#[test]
fn a_message_shows_what_the_server_says_about_it() {
    let server = shared(MODERN);
    let reply = "From: Pat <pat@example.test>\r\nSubject: Re: Hello\r\nMessage-ID: <b@x>\r\n\
                 In-Reply-To: <a@x>\r\nReferences: <a@x>\r\n\r\nYes\r\n";
    {
        let mut server = server.borrow_mut();
        server.place("INBOX", server::raw("Hello", "a@x", "Hi"));
        server.place("INBOX", reply.into());
        server.place("INBOX", b"\r\n \r\n".to_vec());
        for flag in [
            "\\Seen",
            "\\Recent",
            "$Forwarded",
            "NonJunk",
            "Work",
            "Later",
        ] {
            server.flag("INBOX", 1, flag, true);
        }
    }
    let mut store = Store::default();
    store.sync(&server, 10);
    let [first, second, third] = [1, 2, 3].map(|uid| store.mail[&id("INBOX", 11, uid)].clone());
    assert_eq!(first.labels, ["Work", "Later"]);
    assert_eq!((first.at, first.unread), (1_767_225_660, false));
    assert_eq!(first.thread_id, second.thread_id);
    assert_ne!(first.revision, second.revision);
    // Nothing can be read from it, but it is not lost.
    assert!(body_unavailable(&third) && third.unread);
    server.borrow_mut().flag("INBOX", 1, "Later", false);
    store.sync(&server, 10);
    let changed = &store.mail[&first.id];
    assert_ne!(changed.revision, first.revision);
    assert_eq!((changed.labels.len(), &changed.body), (1, &first.body));
}
