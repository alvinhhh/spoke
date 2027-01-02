use super::*;
use std::collections::VecDeque;

const USER: &str = "pat";
const SECRET: &str = "open sesame";
const NOON: i64 = 1_798_106_400;

/// A connection to a server that is played by a function. It is closed when the
/// server has nothing left to say, where a real one would wait.
struct Wire<F> {
    answer: F,
    said: VecDeque<u8>,
    commands: Vec<String>,
    /// Bytes for each read, to split the replies anywhere.
    step: usize,
}

impl<F: FnMut(&str) -> Vec<u8>> Wire<F> {
    fn new(greeting: impl Into<Vec<u8>>, step: usize, answer: F) -> Self {
        Self {
            answer,
            said: greeting.into().into(),
            commands: Vec::new(),
            step,
        }
    }
}

impl<F> Read for Wire<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = buf.len().min(self.step).min(self.said.len());
        for (to, from) in buf.iter_mut().zip(self.said.drain(..size)) {
            *to = from;
        }
        Ok(size)
    }
}

impl<F: FnMut(&str) -> Vec<u8>> Write for Wire<F> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let text = std::str::from_utf8(data).unwrap();
        let command = text.strip_suffix("\r\n").expect("one whole command");
        assert!(!command.contains(['\r', '\n']) && data.len() <= 255);
        self.commands.push(command.into());
        self.said.extend((self.answer)(command));
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A connection that must not be used.
struct Untouched;

impl Read for Untouched {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("nothing may be read")
    }
}

impl Write for Untouched {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("nothing may be sent")
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Reply<T> = (&'static str, T);

/// Plays commands and replies that must happen in exactly this order.
fn play<T>(
    lines: &[Reply<&str>],
    run: impl FnOnce(&mut Wire<&mut dyn FnMut(&str) -> Vec<u8>>) -> Result<T>,
) -> Result<T> {
    let mut rest = lines[1..].iter();
    let mut answer = |command: &str| {
        let (expected, reply) = rest.next().expect(command);
        assert_eq!(command, *expected);
        reply.as_bytes().to_vec()
    };
    let mut wire = Wire::new(
        lines[0].1,
        usize::MAX,
        &mut answer as &mut dyn FnMut(&str) -> _,
    );
    let result = run(&mut wire);
    assert_eq!(wire.commands.len(), lines.len() - 1, "{:?}", wire.commands);
    result
}

/// Plays a session that is already signed in to a maildrop of two messages.
fn signed_in(lines: &[Reply<&str>]) -> Result<(Page, Coverage)> {
    let start = [
        ("", "+OK ready\r\n"),
        ("USER pat", "+OK\r\n"),
        ("PASS open sesame", "+OK\r\n"),
        ("STAT", "+OK 2 320\r\n"),
    ];
    let lines = [&start, lines].concat();
    play(&lines, |io| page(io, USER, SECRET, "acct", None, 10))
}

fn mail(id: &str) -> String {
    format!(
        "From: Lee <lee@example.test>\r\nSubject: {id}\r\n\
         Date: Thu, 24 Dec 2026 10:00:00 +0000\r\n\r\n.{id}\r\n..\r\nEnd\r\n"
    )
}

/// Encodes the lines of a reply as a server does.
fn stuffed(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive("\r\n") {
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
    }
    out + ".\r\n"
}

/// A maildrop that other clients change between sessions.
#[derive(Default)]
struct Maildrop {
    /// Unique-ids in the order of their message numbers.
    mail: Vec<String>,
    contents: HashMap<&'static str, String>,
    /// Sizes that are not the real ones.
    sizes: HashMap<&'static str, usize>,
    refused: Vec<String>,
    /// The connection ends in the middle of these.
    broken: Vec<String>,
    no_top: bool,
    truncate_top: bool,
    ignore_top_lines: bool,
    step: usize,
    commands: Vec<String>,
}

impl Maildrop {
    fn new(ids: &str) -> Self {
        Self {
            mail: ids.chars().map(String::from).collect(),
            step: 4096,
            ..Default::default()
        }
    }

    fn content(&self, id: &str) -> String {
        self.contents.get(id).cloned().unwrap_or_else(|| mail(id))
    }

    fn listing(&self, value: impl Fn(&str) -> String) -> String {
        let line = |(n, id): (usize, &String)| format!("{} {}\r\n", n + 1, value(id));
        let lines: String = self.mail.iter().enumerate().map(line).collect();
        format!("+OK\r\n{lines}.\r\n")
    }

    /// Panics for every command that could change something.
    fn answer(&self, command: &str) -> String {
        let (command, argument) = command.split_once(' ').unwrap_or((command, ""));
        let id = || {
            let number: usize = argument.split(' ').next().unwrap().parse().unwrap();
            &self.mail[number - 1]
        };
        match command {
            "USER" | "PASS" | "QUIT" => "+OK\r\n".into(),
            "STAT" => format!("+OK {} 0\r\n", self.mail.len()),
            "UIDL" => self.listing(str::to_owned),
            "LIST" => self.listing(|id| {
                let size = self.sizes.get(id).copied();
                size.unwrap_or_else(|| self.content(id).len()).to_string()
            }),
            "TOP" if self.no_top => "-ERR what?\r\n".into(),
            "TOP" if self.truncate_top => "+OK\r\nSubject: truncated\r\n".into(),
            "TOP" if self.ignore_top_lines => format!("+OK\r\n{}", stuffed(&self.content(id()))),
            "TOP" => {
                assert!(argument.ends_with(" 0"));
                let content = self.content(id());
                let end = content.find("\r\n\r\n").unwrap() + 4;
                format!("+OK\r\n{}", stuffed(&content[..end]))
            }
            "RETR" if self.refused.contains(id()) => "-ERR [SYS/TEMP] Internal error\r\n".into(),
            "RETR" if self.broken.contains(id()) => "+OK\r\nSubject: half\r\n\r\nHa".into(),
            "RETR" => format!("+OK\r\n{}", stuffed(&self.content(id()))),
            _ => panic!("{command} is not for receiving mail"),
        }
    }

    fn receive(
        &mut self,
        cursor: Option<&str>,
        limit: u16,
        limits: Limits,
    ) -> Result<(Page, Coverage)> {
        self.receive_with_recovery(cursor, limit, limits, false)
    }

    fn receive_with_recovery(
        &mut self,
        cursor: Option<&str>,
        limit: u16,
        limits: Limits,
        skip_failing: bool,
    ) -> Result<(Page, Coverage)> {
        let answer = |command: &str| self.answer(command).into_bytes();
        let mut wire = Wire::new("+OK ready\r\n", self.step, answer);
        let io = &mut wire;
        let result = receive(
            move || Session::open(io, USER, SECRET, limits),
            "acct",
            cursor,
            limit,
            skip_failing,
        );
        let commands = wire.commands;
        let loaded = |c: &String| c.starts_with("RETR") || c.starts_with("TOP");
        let quit = commands.iter().any(|c| c == "QUIT");
        assert!(!quit || !commands.iter().any(loaded), "{commands:?}");
        self.commands = commands;
        if let Ok((page, _)) = &result {
            assert!(page.messages.len() <= limit.into() && page.removed.is_empty());
            assert!(page.next.is_some() != page.cursor.is_some());
        }
        result
    }

    fn page(&mut self, cursor: Option<&str>, limit: u16) -> (Page, Coverage) {
        self.receive(cursor, limit, LIMITS).unwrap()
    }

    /// Follows `next` to the end. Returns the subjects of each page.
    fn pages(&mut self, limit: u16, limits: Limits) -> (Vec<String>, Coverage) {
        let (mut pages, mut cursor) = (Vec::new(), None);
        loop {
            let (page, coverage) = self.receive(cursor.as_deref(), limit, limits).unwrap();
            pages.push(subjects(&page));
            assert!(pages.len() < 100, "paging has to end");
            if page.next.is_none() {
                return (pages, coverage);
            }
            cursor = page.next;
        }
    }
}

fn subjects(page: &Page) -> String {
    page.messages.iter().map(|m| m.subject.as_str()).collect()
}

#[test]
fn a_session_reads_without_changing_the_maildrop() {
    let first = "+OK 95 octets\r\nFrom: Lee <lee@example.test>\r\nSubject: First\r\n\
                 Date: Thu, 24 Dec 2026 10:00:00 +0000\r\n\r\nHi\r\n..\r\n...\r\n.\r\n";
    let (page, coverage) = signed_in(&[
        (
            "UIDL",
            "+OK\r\n1 whqtswO00WBw418f9t5JxYwZ\r\n2 QhdPYR:00WBw1Ph7x7\r\n.\r\n",
        ),
        ("LIST", "+OK 2 messages\r\n1 95 and more\r\n2 20\r\n.\r\n"),
        ("RETR 2", "+OK\r\nSubject: Second\r\n\r\nYo\r\n.\r\n"),
        ("RETR 1", first),
    ])
    .unwrap();
    assert!(coverage.is_complete() && page.next.is_none() && page.removed.is_empty());
    let [second, first] = &page.messages[..] else {
        panic!("two messages");
    };
    assert_eq!(
        (second.subject.as_str(), second.body.as_str()),
        ("Second", "Yo\n")
    );
    // Another id would show all mail a second time.
    assert_eq!(second.id, "pop:atpjvwCJAeFmunAN");
    let expected = Message {
        account_id: "acct".into(),
        id: "pop:uen7WxjyJZg9oMP1".into(),
        from: "lee@example.test".into(),
        sender_name: "Lee".into(),
        subject: "First".into(),
        body: "Hi\n.\n..\n".into(),
        html_version: Some(spoke_model::READER_HTML_VERSION),
        at: NOON,
        unread: true,
        folder: "inbox".into(),
        revision: "1".into(),
        ..Default::default()
    };
    assert_eq!(*first, expected);
}

#[test]
fn exact_lookup_retries_only_the_renumbered_uidl() {
    let mut server = Maildrop::new("ab");
    server.sizes.insert("b", LIMITS.message + 1);
    let (page, _) = server.page(None, 1);
    let cached = &page.messages[0];
    assert!(body_unavailable(cached));
    assert_eq!(server.commands.last().unwrap(), "TOP 2 0");

    server.sizes.clear();
    server.mail = Maildrop::new("bcc").mail;
    let mut wire = Wire::new("+OK\r\n", 1, |cmd| server.answer(cmd).into_bytes());
    let loaded = find(
        || Ok(Incoming::Implicit(&mut wire)),
        USER,
        SECRET,
        "acct",
        &cached.id,
    )
    .unwrap();
    assert_eq!(loaded.id, cached.id);
    assert_eq!(loaded.account_id, "acct");
    assert_eq!(loaded.subject, "b");
    assert_eq!(loaded.body, ".b\n..\nEnd\n");
    assert_eq!(loaded.revision, "1");
    assert_eq!(
        wire.commands,
        [
            "USER pat",
            "PASS open sesame",
            "STAT",
            "UIDL",
            "LIST",
            "RETR 1"
        ]
    );
}

#[test]
fn exact_lookup_validates_ids_before_connecting() {
    let connect = || -> Result<Incoming<Untouched>> { panic!("unexpected connection") };
    for id in [
        "",
        "1",
        "pop:1",
        "imap:atpjvwCJAeFmunAN",
        "pop:atpjvwCJAeFmunAN=",
        "pop:atpjvwCJAeFmunA=",
        "pop:atpjvwCJAeFmunA/",
        "pop:atpjvwCJAeFmun\r\n",
    ] {
        assert_eq!(
            find(connect, USER, SECRET, "acct", id),
            Err(Error::Invalid),
            "{id:?}"
        );
    }
    assert_eq!(
        find(connect, USER, SECRET, "", "pop:atpjvwCJAeFmunAN"),
        Err(Error::AccountMismatch)
    );
}

#[test]
fn exact_lookup_requires_one_matching_uidl_and_a_bounded_body() {
    let lookup = |account: &str, replies: &[Reply<&str>]| {
        let start = [
            ("", "+OK\r\n"),
            ("USER pat", "+OK\r\n"),
            ("PASS open sesame", "+OK\r\n"),
            ("STAT", "+OK 2 320\r\n"),
        ];
        play(&[&start[..], replies].concat(), |io| {
            find(
                || Ok(Incoming::Implicit(io)),
                USER,
                SECRET,
                account,
                "pop:atpjvwCJAeFmunAN",
            )
        })
    };
    let uidl = ("UIDL", "+OK\r\n2 other\r\n1 QhdPYR:00WBw1Ph7x7\r\n.\r\n");
    assert_eq!(lookup("other", &[uidl]), Err(Error::NotFound));
    for (reply, error) in [
        ("-ERR\r\n", Error::Unsupported),
        ("+OK\r\n1 other\r\n2 new\r\n.\r\n", Error::NotFound),
        ("+OK\r\n1 QhdPYR:00WBw1Ph7x7\r\n.\r\n", Error::Protocol),
        (
            "+OK\r\n1 QhdPYR:00WBw1Ph7x7\r\n2 QhdPYR:00WBw1Ph7x7\r\n.\r\n",
            Error::Protocol,
        ),
        (
            "+OK\r\n1 bad id\r\n2 QhdPYR:00WBw1Ph7x7\r\n.\r\n",
            Error::Protocol,
        ),
    ] {
        assert_eq!(lookup("acct", &[("UIDL", reply)]), Err(error));
    }
    assert_eq!(
        lookup("acct", &[uidl, ("LIST", "+OK\r\n2 5\r\n.\r\n")]),
        Err(Error::Protocol)
    );
    assert_eq!(
        lookup("acct", &[uidl, ("LIST", "+OK\r\n1 99999999\r\n.\r\n")]),
        Err(Error::TooLarge)
    );
    for (reply, error) in [
        ("-ERR\r\n", Error::NotFound),
        ("+OK\r\nSubject: short\r\n\r\nHi\r\n.\r\n", Error::Protocol),
        ("+OK\r\nSubject: truncated\r\n", Error::Offline),
    ] {
        assert_eq!(
            lookup(
                "acct",
                &[uidl, ("LIST", "+OK\r\n1 120\r\n.\r\n"), ("RETR 1", reply)]
            ),
            Err(error)
        );
    }
}

#[test]
fn exact_lookup_observes_the_window_and_actual_download_limit() {
    let limits = Limits {
        messages: 1,
        message: 32,
        ..LIMITS
    };
    for (ids, error, last) in [
        ("ab", Error::TooLarge, "UIDL"),
        ("aa", Error::Protocol, "UIDL"),
        ("ba", Error::TooLarge, "RETR 2"),
    ] {
        let mut server = Maildrop::new(ids);
        server.sizes.insert("a", 1);
        let mut wire = Wire::new("+OK\r\n", 1, |cmd| server.answer(cmd).into_bytes());
        let session = Session::open(&mut wire, USER, SECRET, limits).unwrap();
        assert_eq!(session.find("acct", key("acct", b"a").unwrap()), Err(error));
        assert_eq!(wire.commands.last().unwrap(), last);
    }
}

#[test]
fn stls_consumes_one_greeting_and_authenticates_only_on_the_upgraded_stream() {
    let lines = [
        ("", "+OK ready\r\n"),
        ("STLS", "+OK begin TLS\r\n"),
        ("USER pat", "+OK\r\n"),
        ("PASS open sesame", "+OK 1 message\r\n"),
        ("STAT", "+OK 1 120\r\n"),
        ("UIDL", "+OK\r\n1 a\r\n.\r\n"),
        ("QUIT", "+OK bye\r\n"),
    ];
    play(&lines, |io| {
        io.step = 1;
        crate::standard::incoming::pop3(io)?;
        probe(Incoming::Upgraded(io), USER, SECRET)
    })
    .unwrap();
}

#[test]
fn stls_rejects_refusal_injection_and_oversized_replies_without_sending_a_username() {
    for greeting in [
        "+OKAY\r\n",
        "+OK\n",
        "-ERR unavailable\r\n",
        "+OK ready\r\n+OK injected\r\n",
    ] {
        assert!(play(&[("", greeting)], |io| crate::standard::incoming::pop3(io)).is_err());
    }
    let long = format!("+OK {}\r\n", "a".repeat(507));
    for response in [
        "-ERR try USER\r\n",
        "+OKAY\r\n",
        "+ok\r\n",
        "+OK \rtext\r\n",
        "+OK\r\n+OK injected\r\n",
        "+OK",
        "",
        &long,
    ] {
        let lines = [("", "+OK ready\r\n"), ("STLS", response)];
        assert!(play(&lines, |io| crate::standard::incoming::pop3(io)).is_err());
    }
}

#[test]
fn a_probe_signs_in_and_lists_the_maildrop() {
    let session = |uidl| {
        [
            ("", "+OK ready <1896.69@example.test>\r\n"),
            ("USER pat", "+OK\r\n"),
            ("PASS open sesame", "+OK 1 message\r\n"),
            ("STAT", "+OK 1 120 extra\r\n"),
            ("UIDL", uidl),
            ("QUIT", "+OK bye\r\n"),
        ]
    };
    let lines = session("+OK\r\n1 a\r\n.\r\n");
    assert_eq!(play(&lines, |io| probe(io, USER, SECRET)), Ok(()));
    // The reply to QUIT does not matter.
    let lines = [&lines[..5], &[("QUIT", "")]].concat();
    assert_eq!(play(&lines, |io| probe(io, USER, SECRET)), Ok(()));
    let lines = session("-ERR unknown command\r\n");
    let result = play(&lines[..5], |io| probe(io, USER, SECRET));
    assert_eq!(result, Err(Error::Unsupported));
}

#[test]
fn sign_in_errors_tell_what_to_do() {
    let busy = Err(Error::RateLimited { retry_after: 30 });
    for (reply, expected) in [
        ("-ERR invalid password\r\n", Err(Error::Unauthorized)),
        ("-ERR\r\n", Err(Error::Unauthorized)),
        ("-ERR [AUTH] expired\r\n", Err(Error::Unauthorized)),
        ("-ERR maildrop already locked\r\n", busy),
        ("-ERR Unable to lock maildrop.\r\n", busy),
        ("-ERR  MAILDROP ALREADY LOCKED  \r\n", busy),
        (
            "-ERR [AUTH] maildrop already locked\r\n",
            Err(Error::Unauthorized),
        ),
        ("-ERR account locked\r\n", Err(Error::Unauthorized)),
        (
            "-ERR invalid password, unable to lock maildrop\r\n",
            Err(Error::Unauthorized),
        ),
        ("-ERR [IN-USE] locked\r\n", busy),
        ("-ERR [in-use/other] \u{fc}\r\n", busy),
        (
            "-ERR [LOGIN-DELAY] wait\r\n",
            Err(Error::RateLimited { retry_after: 300 }),
        ),
        ("-ERR [SYS/TEMP] later\r\n", Err(Error::Server)),
        ("-ERR [SYS/PERM] not enabled\r\n", Err(Error::Forbidden)),
        ("-ERR [OTHER] text\r\n", Err(Error::Unauthorized)),
        ("-ERR text [SYS/TEMP]\r\n", Err(Error::Unauthorized)),
        // Not a status line.
        ("+ok\r\n", Err(Error::Protocol)),
        ("+OKAY\r\n", Err(Error::Protocol)),
        (" +OK\r\n", Err(Error::Protocol)),
        ("\r\n", Err(Error::Protocol)),
        ("+OK\n", Err(Error::Protocol)),
        ("+OK", Err(Error::Offline)),
        ("", Err(Error::Offline)),
        // The second line would pass for the reply to the next command.
        ("+OK\r\n+OK 0 0\r\n", Err(Error::Protocol)),
    ] {
        let lines = [
            ("", "+OK ready\r\n"),
            ("USER pat", "+OK\r\n"),
            ("PASS open sesame", reply),
        ];
        assert_eq!(
            play(&lines, |io| probe(io, USER, SECRET)),
            expected,
            "{reply}"
        );
    }
    for (greeting, expected) in [
        ("-ERR too many connections\r\n", Error::Server),
        ("-ERR [SYS/PERM] closed\r\n", Error::Forbidden),
        ("* OK IMAP4rev1 ready\r\n", Error::Protocol),
        ("+OK ready\r\n+OK\r\n", Error::Protocol),
    ] {
        let result = play(&[("", greeting)], |io| probe(io, USER, SECRET));
        assert_eq!(result, Err(expected), "{greeting}");
    }
    for (length, expected) in [(512, Error::Offline), (513, Error::Protocol)] {
        let greeting = format!("+OK {}\r\n", "x".repeat(length - 6));
        let lines = [("", greeting.as_str()), ("USER pat", "")];
        let lines = &lines[..if length > 512 { 1 } else { 2 }];
        assert_eq!(play(lines, |io| probe(io, USER, SECRET)), Err(expected));
    }
}

#[test]
fn unusable_input_never_reaches_the_server() {
    let long = "x".repeat(249);
    for text in ["", "a\r\nDELE 1", "a\nb", "a\0b", "a\u{85}b", &long] {
        assert_eq!(probe(Untouched, text, SECRET), Err(Error::Invalid));
        assert_eq!(probe(Untouched, USER, text), Err(Error::Invalid));
    }
    for cursor in [
        "",
        "pop1.",
        "pop0..",
        "pop1.AAAA.",
        "pop1..=",
        "pop1.. ",
        "pop2...",
        "pop2.AAAA..",
        "pop2.AAAAAAAAAAAAAAAAAAAA..",
        "pop3..pop1..",
        "pop3.AAAA.pop1..",
        "pop3.AAAAAAAAAAAAAAAA.pop3.AAAAAAAAAAAAAAAA.pop1..",
        "pop3.AAAAAAAAAAAAAAAA.pop1..",
        &format!("pop3.{}.pop1..", "A".repeat(16 * (MAX_RETRY + 1))),
        "17",
    ] {
        let result = page(Untouched, USER, SECRET, "acct", Some(cursor), 10);
        assert_eq!(result, Err(Error::Expired), "{cursor}");
    }
    let result = page(Untouched, USER, SECRET, "", None, 10);
    assert_eq!(result, Err(Error::AccountMismatch));
    // The longest command that a server has to accept.
    let mut commands = Vec::new();
    let answer = |command: &str| {
        commands.push(command.to_owned());
        b"+OK\r\n".to_vec()
    };
    let wire = Wire::new("+OK\r\n", 1, answer);
    let secret = format!("p\u{e4}ss {}", "x".repeat(242));
    assert!(Session::open(wire, USER, &secret, LIMITS).is_ok());
    assert_eq!(commands[1], format!("PASS {secret}"));
}

#[test]
fn listings_are_read_strictly() {
    let long = format!("1 {}\r\n", "x".repeat(71));
    for lines in [
        "1\r\n",
        "1 \r\n",
        "0 a\r\n",
        "3 a\r\n",
        "+1 a\r\n",
        "x a\r\n",
        " 1 a\r\n",
        "1  a\r\n",
        "1 a b\r\n",
        "1 a \r\n",
        "1 a\t\r\n",
        "1 \u{e9}\r\n",
        "1 a\n2 b\r\n",
        "..1 a\r\n",
        "\r\n",
        "1 a\r\n1 b\r\n",
        "99999999999999999999 a\r\n",
        &long,
    ] {
        let reply = format!("+OK\r\n{lines}2 b\r\n.\r\n");
        let result = signed_in(&[("UIDL", &reply)]);
        assert_eq!(result, Err(Error::Protocol), "{lines}");
    }
    // Data after the end is no reply to anything.
    let result = signed_in(&[("UIDL", "+OK\r\n1 a\r\n.\r\n+OK\r\n")]);
    assert_eq!(result, Err(Error::Protocol));
    let result = signed_in(&[("UIDL", "+OK\r\n1 a\r\n2 b\r\n")]);
    assert_eq!(result, Err(Error::Offline));
    for size in ["x", "", "-1", "+1"] {
        let reply = format!("+OK\r\n1 {size}\r\n.\r\n");
        let result = signed_in(&[("UIDL", "+OK\r\n1 a\r\n2 b\r\n.\r\n"), ("LIST", &reply)]);
        assert_eq!(result, Err(Error::Protocol), "{size}");
    }
    for stat in ["+OK", "+OK 2", "+OK 2 x", "+OK -2 1", "+OK 4294967296 1"] {
        let lines = [
            ("", "+OK\r\n"),
            ("USER pat", "+OK\r\n"),
            ("PASS open sesame", "+OK\r\n"),
            ("STAT", &format!("{stat}\r\n")),
        ];
        let result = play(&lines, |io| probe(io, USER, SECRET));
        assert_eq!(result, Err(Error::Protocol), "{stat}");
    }
}

#[test]
fn an_incomplete_uidl_cannot_advance_the_cursor() {
    let mut server = Maildrop::new("abc");
    server.refused.push("b".into());
    let (first, _) = server.page(None, 2);
    assert_eq!(subjects(&first), "c");
    let resume = first.next.as_deref().unwrap();
    // STAT still says three. A valid terminator alone cannot establish that a
    // downloaded, deferred or unseen message has disappeared.
    for ids in ["1 a\r\n2 b\r\n", "1 a\r\n3 c\r\n", "2 b\r\n3 c\r\n", ""] {
        let answer = |command: &str| match command {
            "UIDL" => format!("+OK\r\n{ids}.\r\n").into_bytes(),
            _ => server.answer(command).into_bytes(),
        };
        let mut wire = Wire::new("+OK\r\n", 1, answer);
        let result = page(&mut wire, USER, SECRET, "acct", Some(resume), 9);
        assert_eq!(result, Err(Error::Protocol), "{ids:?}");
        assert_eq!(wire.commands.last().unwrap(), "UIDL");
    }
    server.refused.clear();
    server.mail = Maildrop::new("cab").mail;
    let (rest, coverage) = server.page(Some(resume), 9);
    assert_eq!(subjects(&rest), "ab");
    assert!(rest.cursor.is_some() && coverage.is_complete());
}

#[test]
fn a_partial_list_cannot_checkpoint_a_short_download() {
    let mut server = Maildrop::new("abc");
    server.refused.push("b".into());
    let (first, _) = server.page(None, 2);
    assert_eq!(subjects(&first), "c");
    let resume = first.next.as_deref().unwrap();

    // After renumbering, b is a retry and a is new. Either RETR could
    // return a valid MIME prefix without its final line.
    server.mail = Maildrop::new("cab").mail;
    server.refused.clear();
    let full = mail("a") + "Final line.\r\n";
    let size = full.len();
    for rows in [
        String::new(),
        format!("1 10\r\n3 {size}\r\n"),
        format!("1 10\r\n2 {size}\r\n"),
    ] {
        let answer = |command: &str| match command {
            "LIST" => format!("+OK\r\n{rows}.\r\n").into_bytes(),
            _ => server.answer(command).into_bytes(),
        };
        let mut wire = Wire::new("+OK\r\n", 1, answer);
        let result = page(&mut wire, USER, SECRET, "acct", Some(resume), 9);
        assert_eq!(result, Err(Error::Protocol), "{rows:?}");
        assert_eq!(wire.commands.last().unwrap(), "LIST");
    }

    // The size of c is unnecessary because it was already downloaded.
    server.contents.insert("a", full);
    server.contents.insert("b", mail("b") + "Final line.\r\n");
    let answer = |command: &str| match command {
        "LIST" => format!("+OK\r\n3 {size}\r\n2 {size}\r\n.\r\n").into_bytes(),
        _ => server.answer(command).into_bytes(),
    };
    let wire = Wire::new("+OK\r\n", 1, answer);
    let (rest, coverage) = page(wire, USER, SECRET, "acct", Some(resume), 9).unwrap();
    assert_eq!(subjects(&rest), "ab");
    assert!(rest.messages.iter().all(|m| m.body.contains("Final line.")));
    assert!(rest.cursor.is_some() && coverage.is_complete());
    let (idle, _) = server.page(rest.cursor.as_deref(), 9);
    assert!(idle.messages.is_empty());
}

#[test]
fn listings_may_have_any_order_and_repeat_a_unique_id() {
    let id = "~".repeat(70);
    let uidl = format!("+OK\r\n2 {id}\r\n1 {id}\r\n.\r\n");
    let (page, coverage) = signed_in(&[
        ("UIDL", &uidl),
        ("LIST", "+OK\r\n2 10\r\n.\r\n"),
        ("RETR 2", "+OK\r\nSubject: Copy\r\n\r\n.\r\n"),
    ])
    .unwrap();
    assert!(coverage.is_complete() && page.cursor.is_some());
    assert_eq!(subjects(&page), "Copy");
}

#[test]
fn only_a_dot_between_crlf_ends_a_message() {
    let read = |text: &str, step| {
        let wire = Wire::new(text, step, |_: &str| Vec::new());
        let mut out = Vec::new();
        Session::new(wire, LIMITS)
            .content(&mut out, 1000)
            .map(|()| String::from_utf8(out).unwrap())
    };
    // With a bare LF as line ending, the sender of this message could write the
    // reply to the next command.
    let trap = "Hi\n.\r\n+OK\r\nSubject: Forged\r\n\n.\n\r.\r\n\r\r\n";
    assert_eq!(read(&stuffed(trap), 4096).unwrap(), trap);
    // Every text over these characters has to come back unchanged.
    let mut seed = 7u32;
    let mut random = |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % below
    };
    for _ in 0..300 {
        let length = random(12);
        let pick = (0..length).map(|_| ["\r\n", "\r", "\n", ".", "a"][random(5) as usize]);
        let mut text: String = pick.collect();
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        let wire = stuffed(&text);
        for step in [1, 2, 3, 4096] {
            assert_eq!(read(&wire, step).as_ref(), Ok(&text), "{wire:?}");
        }
        for end in 0..wire.len() {
            assert_eq!(read(&wire[..end], 4096), Err(Error::Offline), "{wire:?}");
        }
    }
    assert_eq!(read(&"x".repeat(5000), 4096), Err(Error::TooLarge));
    assert_eq!(read(&"x\r\n".repeat(5000), 7), Err(Error::TooLarge));
}

#[test]
fn pages_follow_the_unique_ids_while_the_maildrop_changes() {
    let mut server = Maildrop::new("abcdef");
    let (first, _) = server.page(None, 2);
    assert_eq!(subjects(&first), "fe");
    // One message arrives. A loaded and a waiting one are deleted, so all others
    // get new numbers.
    server.mail = Maildrop::new("abdfg").mail;
    let (second, _) = server.page(first.next.as_deref(), 2);
    assert_eq!(subjects(&second), "gd");
    // Even another order brings nothing twice.
    server.mail = Maildrop::new("gbafd").mail;
    let (third, coverage) = server.page(second.next.as_deref(), 2);
    assert_eq!(subjects(&third), "ab");
    assert!(third.next.is_none() && coverage.is_complete());

    // Without news there is nothing to load, and QUIT is safe.
    let (idle, _) = server.page(third.cursor.as_deref(), 2);
    assert_eq!(
        (subjects(&idle), &idle.cursor),
        (String::new(), &third.cursor)
    );
    let commands = ["USER pat", "PASS open sesame", "STAT", "UIDL", "QUIT"];
    assert_eq!(server.commands, commands);

    // A refresh only loads what is new, also when everything else is gone.
    server.mail = Maildrop::new("hbafi").mail;
    let (news, _) = server.page(idle.cursor.as_deref(), 9);
    assert_eq!(subjects(&news), "ih");
    server.mail = Maildrop::new("k").mail;
    let (news, _) = server.page(news.cursor.as_deref(), 9);
    assert_eq!((subjects(&news).as_str(), server.commands.len()), ("k", 6));
    server.mail.clear();
    let (empty, _) = server.page(news.cursor.as_deref(), 9);
    assert_eq!(empty.cursor.as_deref(), Some("pop1.."));

    // The cursor of another account matches nothing.
    server.mail = Maildrop::new("k").mail;
    let answer = |command: &str| server.answer(command).into_bytes();
    let wire = Wire::new("+OK\r\n", 4096, answer);
    let (other, _) = page(wire, USER, SECRET, "other", news.cursor.as_deref(), 9).unwrap();
    assert_eq!(subjects(&other), "k");
    assert_ne!(other.messages[0].id, news.messages[0].id);
}

#[test]
fn a_disconnect_does_not_forget_downloads_outside_the_window() {
    let limits = Limits {
        messages: 2,
        ..LIMITS
    };
    let mut server = Maildrop::new("xab");
    let (first, coverage) = server.receive(None, 9, limits).unwrap();
    assert_eq!(subjects(&first), "ba");
    assert!(coverage.limited);

    // The arrival pushes a out of the window and disconnects during RETR.
    server.mail.push("c".into());
    server.broken.push("c".into());
    let (paused, _) = server.receive(first.cursor.as_deref(), 9, limits).unwrap();
    assert!(paused.messages.is_empty() && paused.next.is_some());
    server.broken.clear();
    let (arrival, _) = server.receive(paused.next.as_deref(), 9, limits).unwrap();
    assert_eq!(subjects(&arrival), "c");

    // Another client removes b and c. Only x has never been downloaded.
    server.mail.truncate(2);
    let (older, coverage) = server
        .receive(arrival.cursor.as_deref(), 9, limits)
        .unwrap();
    assert_eq!(subjects(&older), "x");
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert!(older.cursor.is_some() && coverage.is_complete());
    let state = State::decode(older.cursor.as_deref().unwrap()).unwrap();
    assert_eq!(state.done.len(), 2);
}

#[test]
fn another_account_inherits_neither_downloads_nor_retries() {
    let mut server = Maildrop::new("abc");
    server.refused.push("b".into());
    let (first, _) = server.page(None, 2);
    assert_eq!(subjects(&first), "c");
    server.refused.clear();
    let answer = |command: &str| server.answer(command).into_bytes();
    let wire = Wire::new("+OK\r\n", 1, answer);
    let (other, coverage) = page(wire, USER, SECRET, "other", first.next.as_deref(), 9).unwrap();
    assert_eq!(subjects(&other), "cba");
    assert!(other.cursor.is_some() && coverage.is_complete());
    assert!(other.messages.iter().all(|m| m.account_id == "other"));

    let (rest, _) = server.page(first.next.as_deref(), 9);
    assert_eq!(subjects(&rest), "ab");
    for message in first.messages.iter().chain(&rest.messages) {
        assert_eq!(message.account_id, "acct");
        assert!(other.messages.iter().all(|m| m.id != message.id));
    }
}

#[test]
fn every_message_arrives_once_however_the_sessions_go() {
    for seed in 1..30u32 {
        let mut state = seed;
        let mut random = |below: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % below
        };
        let mut server = Maildrop::new("abcdefgh");
        server.step = [1, 5, 4096][random(3)];
        let mut names = ('i'..='z').map(String::from);
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        let mut settled = false;
        for round in 0..60 {
            server.refused.clear();
            server.broken.clear();
            if round < 30 {
                for _ in 0..random(3) {
                    server.mail.extend(names.next());
                }
                if !server.mail.is_empty() && random(3) == 0 {
                    server.mail.remove(random(server.mail.len()));
                }
                if server.mail.len() > 1 && random(4) == 0 {
                    let (a, b) = (random(server.mail.len()), random(server.mail.len()));
                    server.mail.swap(a, b);
                }
                for id in &server.mail {
                    match random(8) {
                        0 => server.refused.push(id.clone()),
                        1 => server.broken.push(id.clone()),
                        _ => {}
                    }
                }
            }
            let limit = 1 + random(4) as u16;
            let Ok((page, _)) = server.receive(cursor.as_deref(), limit, LIMITS) else {
                assert!(round < 30, "nothing fails any more");
                continue;
            };
            for message in &page.messages {
                assert!(seen.insert(message.subject.clone()), "{seed}: twice");
                assert_eq!(message.body, format!(".{}\n..\nEnd\n", message.subject));
            }
            settled = page.next.is_none();
            cursor = page.next.or(page.cursor);
        }
        assert!(
            settled && server.mail.iter().all(|id| seen.contains(id)),
            "{seed}"
        );
    }
}

#[test]
fn a_lost_connection_keeps_the_mail_that_arrived() {
    let mut server = Maildrop::new("abcdef");
    server.broken = vec!["d".into()];
    let (first, coverage) = server.page(None, 10);
    assert_eq!(subjects(&first), "fe");
    assert_eq!(server.commands.last().unwrap(), "RETR 4");
    assert!(coverage.is_complete() && first.next.is_some());
    // It was not to blame yet, so it keeps its place.
    server.broken.clear();
    let (second, _) = server.page(first.next.as_deref(), 10);
    assert_eq!(subjects(&second), "dcba");
}

#[test]
fn a_short_retr_is_not_checkpointed_even_with_a_valid_mime_prefix() {
    let mut server = Maildrop::new("abc");
    server.step = 1;
    let full = mail("c") + "Amended price: USD 650.\r\n";
    server.sizes.insert("c", full.len());
    server.contents.insert("c", mail("c"));

    let (first, _) = server.page(None, 9);
    assert!(first.messages.is_empty());
    assert_eq!(server.commands.last().unwrap(), "RETR 3");
    let (next, _) = server.page(first.next.as_deref(), 9);
    assert_eq!(subjects(&next), "ba");
    let cursor = next.next.unwrap();
    assert_eq!(
        server.receive(Some(&cursor), 9, LIMITS),
        Err(Error::Protocol)
    );
    server.contents.insert("c", full);
    let (retry, coverage) = server.page(Some(&cursor), 9);
    assert_eq!(subjects(&retry), "c");
    assert!(retry.messages[0].body.contains("USD 650"));
    assert!(retry.cursor.is_some() && coverage.is_complete());
}

#[test]
fn a_short_retr_after_a_success_does_not_discard_or_replay_that_success() {
    let mut server = Maildrop::new("abc");
    // One additional octet is enough. The body contains dot-stuffed lines.
    server.sizes.insert("b", mail("b").len() + 1);
    let (page, _) = server.page(None, 9);
    assert_eq!(subjects(&page), "c");
    assert_eq!(server.commands.last().unwrap(), "RETR 2");
    server.sizes.clear();
    let (final_page, _) = server.page(page.next.as_deref(), 9);
    assert_eq!(subjects(&final_page), "ba");
    assert!(final_page.cursor.is_some());
}

#[test]
fn a_message_that_breaks_every_session_holds_up_no_other() {
    let mut server = Maildrop::new("abcdef");
    server.broken = vec!["f".into()];
    let (first, _) = server.page(None, 3);
    assert!(first.messages.is_empty());
    let (retry, _) = server.page(first.next.as_deref(), 3);
    assert!(retry.messages.is_empty());
    assert_eq!(server.commands[5..], ["RETR 6"]);
    let (second, _) = server.page(retry.next.as_deref(), 3);
    assert_eq!(subjects(&second), "edc");
    let (third, _) = server.page(second.next.as_deref(), 3);
    assert_eq!(subjects(&third), "ba");
    let result = server.receive(third.next.as_deref(), 3, LIMITS);
    assert_eq!(result, Err(Error::Offline));
    // New mail still comes first, and the message is not lost.
    server.mail.push("g".into());
    let (fourth, _) = server.page(third.next.as_deref(), 3);
    assert_eq!(subjects(&fourth), "g");
    server.broken.clear();
    let (fifth, coverage) = server.page(fourth.next.as_deref(), 3);
    assert_eq!(subjects(&fifth), "f");
    assert!(fifth.cursor.is_some() && coverage.is_complete());
}

#[test]
fn only_a_fully_enumerated_maildrop_supplies_pending_arrival_exclusions() {
    let mut server = Maildrop::new("abc");
    server.refused.push("b".into());
    for messages in [2, 3] {
        let limits = Limits { messages, ..LIMITS };
        let (first, _) = server.receive(None, 1, limits).unwrap();
        assert!(first.next.is_some() && first.pop_waiting.is_empty());
        let (end, coverage) = server.receive(first.next.as_deref(), 9, limits).unwrap();
        assert!(end.cursor.is_some() && coverage.limited);
        assert_eq!(end.pop_waiting.len(), usize::from(messages == 3));
        assert!(!end.pop_overflow);
        assert!(
            serde_json::to_value(&end)
                .unwrap()
                .get("popWaiting")
                .is_none()
        );
    }
}

#[test]
fn last_retry_previews_small_mail_once_and_recovers_by_uidl() {
    let mut server = Maildrop::new("ab");
    server.broken.push("a".into());
    let (first, _) = server.page(None, 9);
    assert_eq!(subjects(&first), "b");
    let (deferred, _) = server.page(first.next.as_deref(), 9);
    assert!(deferred.messages.is_empty());
    let retry = deferred.next.as_deref().unwrap();
    for _ in 0..2 {
        assert_eq!(server.receive(Some(retry), 9, LIMITS), Err(Error::Offline));
        assert_eq!(server.commands[5..], ["RETR 1"]);
    }

    let (preview, coverage) = server
        .receive_with_recovery(Some(retry), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["TOP 1 0", "RETR 1"]);
    assert_eq!(subjects(&preview), "a");
    let header = &preview.messages[0];
    assert_eq!(header.revision, "0");
    assert!(body_unavailable(header) && header.body.is_empty());
    assert!(coverage.limited && coverage.unavailable == 1);
    assert_eq!(preview.pop_waiting, std::slice::from_ref(&header.id));
    let cursor = preview.cursor.as_deref().unwrap();
    assert_eq!(server.receive(Some(cursor), 9, LIMITS), Err(Error::Offline));
    let (paused, coverage) = server
        .receive_with_recovery(Some(cursor), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert!(paused.messages.is_empty() && coverage.limited);
    assert_eq!(paused.cursor.as_deref(), Some(cursor));

    server.mail = Maildrop::new("bac").mail;
    let (arrival, coverage) = server
        .receive_with_recovery(paused.cursor.as_deref(), 9, LIMITS, true)
        .unwrap();
    assert_eq!(subjects(&arrival), "c");
    assert_eq!(server.commands[5..], ["RETR 3", "RETR 2"]);
    assert!(arrival.cursor.is_some() && coverage.limited);
    assert_eq!(arrival.pop_waiting, preview.pop_waiting);
    server.broken.clear();
    let (full, coverage) = server.page(arrival.cursor.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 2"]);
    assert_eq!(subjects(&full), "a");
    assert_eq!(full.messages[0].id, header.id);
    assert_eq!(full.messages[0].revision, "1");
    assert!(full.pop_waiting.is_empty());
    assert!(full.messages[0].body.contains("End") && coverage.is_complete());
    let (idle, _) = server.page(full.cursor.as_deref(), 9);
    assert!(idle.messages.is_empty());
}

#[test]
fn last_retry_of_a_recovered_small_message_saves_the_body_immediately() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    let (first, _) = server.page(None, 9);
    server.broken.clear();
    let (full, coverage) = server
        .receive_with_recovery(first.next.as_deref(), 9, LIMITS, true)
        .unwrap();
    assert_eq!(subjects(&full), "a");
    assert_eq!(server.commands[5..], ["TOP 1 0", "RETR 1"]);
    assert_eq!(full.messages[0].revision, "1");
    assert!(full.messages[0].body.contains("End"));
    assert!(full.cursor.is_some() && coverage.is_complete());
    let (idle, _) = server.page(full.cursor.as_deref(), 9);
    assert!(idle.messages.is_empty());
}

#[test]
fn last_retry_can_finish_when_each_refresh_has_a_new_delivery() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    let (first, _) = server.page(None, 9);
    let mut cursor = first.next.unwrap();
    for name in ["b", "c", "d"] {
        server.mail.push(name.into());
        let (page, coverage) = server
            .receive_with_recovery(Some(&cursor), 9, LIMITS, true)
            .unwrap();
        assert!(page.next.is_none() && coverage.limited);
        if name == "b" {
            assert_eq!(subjects(&page), "ba");
            assert!(body_unavailable(&page.messages[1]));
        } else {
            assert_eq!(subjects(&page), name);
            assert!(
                !server
                    .commands
                    .iter()
                    .any(|command| command.starts_with("TOP"))
            );
        }
        cursor = page.cursor.unwrap();
    }
    server.broken.clear();
    let (full, coverage) = server.page(Some(&cursor), 9);
    assert_eq!(subjects(&full), "a");
    assert!(full.cursor.is_some() && coverage.is_complete());
}

#[test]
fn a_refused_sibling_does_not_hide_an_interrupted_or_short_message() {
    for short in [false, true] {
        let mut server = Maildrop::new("an");
        server.refused.push("n".into());
        if short {
            server.sizes.insert("a", mail("a").len() + 1);
        } else {
            server.broken.push("a".into());
        }
        let (deferred, _) = server.page(None, 9);
        assert!(deferred.messages.is_empty());
        let (headers, coverage) = server
            .receive_with_recovery(deferred.next.as_deref(), 9, LIMITS, true)
            .unwrap();
        assert!(coverage.limited && headers.next.is_none());
        assert_eq!(subjects(&headers), "na");
        assert!(headers.messages.iter().all(body_unavailable));
        server.refused.clear();
        server.sizes.clear();
        server.broken.clear();
        let (complete, coverage) = server.page(headers.cursor.as_deref(), 9);
        assert_eq!(subjects(&complete), "na");
        assert!(coverage.is_complete());
        for (message, header) in complete.messages.iter().zip(&headers.messages) {
            assert_eq!(message.id, header.id);
            assert!(message.body.contains("End"));
        }
    }
}

#[test]
fn interrupted_retries_show_each_header_once_across_limited_cursors() {
    let mut server = Maildrop::new("ab");
    server.broken = server.mail.clone();
    let (first, _) = server.page(None, 9);
    let (retry, _) = server.page(first.next.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 2"]);
    let (second, _) = server.page(retry.next.as_deref(), 9);
    let (last, _) = server.page(second.next.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 1"]);
    let mut cursor = last.next.unwrap();
    for expected in ["b", "a", "", ""] {
        let (page, coverage) = server
            .receive_with_recovery(Some(&cursor), 9, LIMITS, true)
            .unwrap();
        assert_eq!(subjects(&page), expected);
        assert!(page.messages.iter().all(body_unavailable));
        assert!(page.next.is_none() && coverage.limited);
        cursor = page.cursor.unwrap();
    }
    server.broken.clear();
    let (full, coverage) = server.page(Some(&cursor), 9);
    assert_eq!(subjects(&full), "ba");
    assert!(coverage.is_complete());
}

#[test]
fn a_cut_first_download_gets_one_fresh_page_before_a_long_import() {
    let mut server = Maildrop::new("abc");
    server.broken.push("c".into());
    let (cut, coverage) = server.page(None, 2);
    assert!(cut.messages.is_empty() && coverage.interrupted);
    server.broken.clear();
    let (fresh, _) = server.page(cut.next.as_deref(), 2);
    assert_eq!(subjects(&fresh), "cb");

    server.broken.push("c".into());
    let (again, _) = server.page(cut.next.as_deref(), 2);
    let (rest, _) = server.page(again.next.as_deref(), 2);
    assert_eq!(subjects(&rest), "ba");
}

#[test]
fn a_new_interrupted_first_message_keeps_its_turn_during_another_retry() {
    let mut server = Maildrop::new("abc");
    server.broken.push("c".into());
    let (cut, _) = server.page(None, 2);
    server.mail.push("d".into());
    server.broken.push("d".into());
    let (again, _) = server.page(cut.next.as_deref(), 2);
    assert!(again.messages.is_empty());
    assert_eq!(server.commands[5..], ["RETR 3"]);
    server.broken.clear();
    let (retried, _) = server.page(again.next.as_deref(), 2);
    assert_eq!(subjects(&retried), "db");
    let (rest, _) = server.page(retried.next.as_deref(), 2);
    assert_eq!(subjects(&rest), "ac");
}

#[test]
fn a_single_new_delivery_gets_a_fresh_connection_before_permanent_retries() {
    let mut server = Maildrop::new("ab");
    let mut state = State::default();
    state.defer(key("acct", b"a").unwrap());
    let cursor = state.encode(&[]);
    server.broken = vec!["a".into(), "b".into()];
    let (cut, _) = server.page(Some(&cursor), 2);
    server.broken.pop();
    let (retried, _) = server.page(Some(&cut.next.unwrap()), 2);
    assert_eq!(subjects(&retried), "b");
}

#[test]
fn a_recovered_retry_frees_a_fresh_attempt_for_the_next_untried_key() {
    let mut server = Maildrop::new("abcdefghijklmnopABCDEFGHIJKLMNOP");
    server.refused = server.mail.clone();
    let (full, _) = server.page(None, MAX_RETRY as u16);

    // After a window of refusals, the first saved retry recovers. Z is
    // next in the scan but hasn't had a connection of its own yet.
    server.mail.push("Z".into());
    server.refused.retain(|uid| uid != "P");
    let (recovered, _) = server.page(Some(&full.next.unwrap()), 1);
    assert_eq!(subjects(&recovered), "P");
    assert!(!server.commands.iter().any(|cmd| cmd == "RETR 33"));
    server.broken.push("Z".into());
    let (cut, _) = server.page(Some(&recovered.next.unwrap()), 1);
    assert_eq!(server.commands[5..], ["RETR 33"]);
    let fresh = cut.next.unwrap();
    let state = State::decode(&fresh).unwrap();
    assert!(state.first && state.scan == Some(key("acct", b"Z").unwrap()));
    assert_eq!(state.retry.len(), MAX_RETRY - 1);
    server.broken.clear();
    let (delivered, _) = server.page(Some(&fresh), 1);
    assert_eq!(subjects(&delivered), "Z");
}

#[test]
fn an_untried_scan_key_gets_one_fresh_attempt_after_a_retry_disappears() {
    let mut server = Maildrop::new("abcdefghijklmnop");
    server.refused = server.mail.clone();
    let (full, _) = server.page(None, MAX_RETRY as u16);
    server.mail.extend(["Y", "X"].map(String::from));
    server.broken = vec!["X".into(), "Y".into()];
    let (paused, coverage) = server.page(full.cursor.as_deref(), 1);
    assert_eq!(server.commands[5..], ["RETR 18"]);
    assert!(coverage.interrupted && coverage.limited && paused.pop_overflow);
    let cursor = paused.cursor.unwrap();
    let y = key("acct", b"Y").unwrap();
    assert_eq!(State::decode(&cursor).unwrap().scan, Some(y));

    // X evicted p. Removing a opens a slot before Y's first transfer.
    server.mail.remove(0);
    let (cut, coverage) = server.page(Some(&cursor), 1);
    assert_eq!(server.commands[5..], ["RETR 16"]);
    assert!(cut.messages.is_empty() && coverage.interrupted && !coverage.limited);
    let fresh = cut.next.unwrap();
    let state = State::decode(&fresh).unwrap();
    assert!(state.first && state.scan == Some(y));
    assert_eq!(state.retry.len(), MAX_RETRY - 1);

    server.mail.push("Z".into());
    server.broken.pop();
    let (delivered, _) = server.page(Some(&fresh), 1);
    assert_eq!(subjects(&delivered), "Y");

    // If the fresh connection also drops, defer Y and let Z through.
    server.broken.push("Y".into());
    let (again, _) = server.page(Some(&fresh), 1);
    assert_eq!(server.commands[5..], ["RETR 16"]);
    let next = again.next.unwrap();
    let state = State::decode(&next).unwrap();
    assert_eq!(state.retry.len(), MAX_RETRY);
    assert_eq!(state.retry.last(), Some(&y));
    let (arrival, _) = server.page(Some(&next), 1);
    assert_eq!(subjects(&arrival), "Z");
}

#[test]
fn ordinary_page_timeouts_do_not_park_recent_mail_behind_the_backlog() {
    let mut server = Maildrop::new("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");
    let mut cursor = None;
    // A new transfer runs out of time near the end of every page. The
    // previous one can finish immediately on a fresh connection.
    for n in 0..=MAX_RETRY {
        let incoming = format!("arrival-{n}");
        server.mail.push(incoming.clone());
        let next = char::from(b'Z' - n as u8);
        server.broken = vec![char::from(b'Y' - n as u8).to_string()];
        let (page, coverage) = server
            .receive_with_recovery(cursor.as_deref(), 5, LIMITS, true)
            .unwrap();
        assert_eq!(subjects(&page), format!("{incoming}{next}"));
        assert!(coverage.interrupted && !coverage.limited);
        let saved = page.next.unwrap();
        assert!(State::decode(&saved).unwrap().retry.is_empty());
        cursor = Some(saved);
    }
    server.broken.clear();
    let (rest, coverage) = server.page(cursor.as_deref(), 100);
    assert_eq!(rest.messages.len(), 52 - MAX_RETRY - 1);
    assert!(coverage.is_complete() && !coverage.interrupted && rest.cursor.is_some());
}

#[test]
fn repeated_interruptions_of_the_same_uidl_yield_to_older_mail_and_arrivals() {
    let mut server = Maildrop::new("abcdefgh");
    server.broken.push("h".into());
    let mut cursor = None;
    for name in ["i", "j", "k"] {
        server.mail.push(name.into());
        let (page, _) = server
            .receive_with_recovery(cursor.as_deref(), 3, LIMITS, true)
            .unwrap();
        let expected = if name == "k" { "kgf" } else { name };
        assert_eq!(subjects(&page), expected);
        cursor = page.next;
    }
    let (rest, coverage) = server
        .receive_with_recovery(cursor.as_deref(), 9, LIMITS, true)
        .unwrap();
    assert_eq!(subjects(&rest), "edcbah");
    assert!(coverage.limited && rest.cursor.is_some());
    server.broken.clear();
    let (full, coverage) = server.page(rest.cursor.as_deref(), 9);
    assert_eq!(subjects(&full), "h");
    assert!(coverage.is_complete());
}

#[test]
fn a_message_that_always_follows_a_new_delivery_can_still_get_a_header() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    let mut cursor = None;
    for (n, name) in ["b", "c", "d", "e"].into_iter().enumerate() {
        server.mail.push(name.into());
        let (page, coverage) = server
            .receive_with_recovery(cursor.as_deref(), 9, LIMITS, n >= 2)
            .unwrap();
        if name == "e" {
            assert_eq!(subjects(&page), "ea");
            assert!(body_unavailable(&page.messages[1]));
            assert!(coverage.limited && page.cursor.is_some());
        } else {
            assert_eq!(subjects(&page), name);
            assert!(page.next.is_some());
        }
        cursor = page.next.or(page.cursor);
    }
    server.broken.clear();
    let (full, coverage) = server.page(cursor.as_deref(), 9);
    assert_eq!(subjects(&full), "a");
    assert!(coverage.is_complete());
}

#[test]
fn a_dropped_header_for_mail_above_the_download_limit_can_pause_and_recover() {
    let mut server = Maildrop::new("a");
    let limits = Limits {
        message: 1024,
        header: 256,
        ..LIMITS
    };
    server
        .contents
        .insert("a", mail("a") + &"x".repeat(2100) + "\r\n");
    server.truncate_top = true;
    let (first, _) = server.receive(None, 9, limits).unwrap();
    let (paused, coverage) = server
        .receive_with_recovery(first.next.as_deref(), 9, limits, true)
        .unwrap();
    assert!(paused.messages.is_empty() && coverage.limited && paused.next.is_none());
    assert_eq!(server.commands[5..], ["TOP 1 0"]);
    server.truncate_top = false;
    let (preview, coverage) = server.receive(paused.cursor.as_deref(), 9, limits).unwrap();
    assert_eq!(subjects(&preview), "a");
    assert!(body_unavailable(&preview.messages[0]) && !coverage.limited);
}

#[test]
fn new_deliveries_report_the_deferred_message_even_when_its_header_disconnects() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    let (first, _) = server.page(None, 9);
    let mut cursor = first.next.unwrap();
    for name in ["b", "c"] {
        server.mail.push(name.into());
        let (page, coverage) = server.page(Some(&cursor), 9);
        assert_eq!(subjects(&page), name);
        assert_eq!(coverage.unavailable, 0);
        assert!(coverage.interrupted && !coverage.limited);
        cursor = page.next.unwrap();
    }
    server.mail.push("d".into());
    server.truncate_top = true;
    let (paused, coverage) = server
        .receive_with_recovery(Some(&cursor), 9, LIMITS, true)
        .unwrap();
    assert_eq!(subjects(&paused), "d");
    assert!(paused.next.is_none() && coverage.limited && coverage.interrupted);
    assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
    server.truncate_top = false;
    let (retry, coverage) = server
        .receive_with_recovery(paused.cursor.as_deref(), 9, LIMITS, true)
        .unwrap();
    assert_eq!(subjects(&retry), "a");
    assert!(coverage.limited && coverage.interrupted);
    server.broken.clear();
    let (complete, coverage) = server.page(retry.cursor.as_deref(), 9);
    assert_eq!(subjects(&complete), "a");
    assert!(coverage.is_complete());
}

#[test]
fn last_retry_refused_top_leaves_a_limited_cursor() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    server.no_top = true;
    let (first, _) = server.page(None, 9);
    let (paused, coverage) = server
        .receive_with_recovery(first.next.as_deref(), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["TOP 1 0", "RETR 1"]);
    assert!(paused.messages.is_empty() && coverage.limited && coverage.unavailable == 0);
    let cursor = paused.cursor.as_deref().unwrap();
    let (again, coverage) = server
        .receive_with_recovery(Some(cursor), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert!(again.messages.is_empty() && coverage.limited);
    assert_eq!(again.cursor.as_deref(), Some(cursor));
    server.broken.clear();
    let (full, coverage) = server.page(again.cursor.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert_eq!(subjects(&full), "a");
    assert!(coverage.is_complete());
}

#[test]
fn last_retry_requires_a_valid_session_listing_and_matching_uidl() {
    let mut server = Maildrop::new("a");
    server.broken.push("a".into());
    let (first, _) = server.page(None, 9);
    let retry = first.next.as_deref().unwrap();
    for (command, reply, error) in [
        ("PASS open sesame", "-ERR\r\n", Error::Unauthorized),
        ("STAT", "", Error::Offline),
        ("UIDL", "+OK\r\n1 a\r\n", Error::Offline),
        ("UIDL", "+OK\r\n1 bad id\r\n.\r\n", Error::Protocol),
        ("LIST", "", Error::Offline),
        ("LIST", "+OK\r\n.\r\n", Error::Protocol),
    ] {
        let answer = |request: &str| {
            if request == command {
                reply.as_bytes().to_vec()
            } else {
                server.answer(request).into_bytes()
            }
        };
        let mut wire = Wire::new("+OK\r\n", 1, answer);
        let result = page_with_recovery(&mut wire, USER, SECRET, "acct", Some(retry), 9, true);
        assert_eq!(result, Err(error));
        assert_eq!(wire.commands.last().unwrap(), command);
    }

    server.broken.clear();
    server.no_top = true;
    server.sizes.insert("a", mail("a").len() + 1);
    assert_eq!(server.receive(Some(retry), 9, LIMITS), Err(Error::Protocol));
    let (short, coverage) = server
        .receive_with_recovery(Some(retry), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["TOP 1 0", "RETR 1"]);
    assert!(short.messages.is_empty() && short.cursor.is_some() && coverage.limited);
    server.sizes.clear();
    let (complete, coverage) = server.page(short.cursor.as_deref(), 9);
    assert_eq!(subjects(&complete), "a");
    assert!(coverage.is_complete());
    server.mail[0] = "b".into();
    let (replacement, coverage) = server
        .receive_with_recovery(Some(retry), 9, LIMITS, true)
        .unwrap();
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert_eq!(subjects(&replacement), "b");
    assert!(coverage.is_complete());
}

#[test]
fn an_interrupted_retry_does_not_block_recovered_mail() {
    let mut server = Maildrop::new("abc");
    server.broken = vec!["b".into(), "a".into()];
    let (first, _) = server.page(None, 1);
    assert_eq!(subjects(&first), "c");
    let (failed_b, _) = server.page(first.next.as_deref(), 9);
    let (retry_b, _) = server.page(failed_b.next.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 2"]);
    let (failed_a, _) = server.page(retry_b.next.as_deref(), 9);
    let (retry_a, _) = server.page(failed_a.next.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert!(
        failed_b.messages.is_empty() && failed_a.messages.is_empty() && retry_a.messages.is_empty()
    );

    // Both messages are now retries. Only the one behind the broken one recovers.
    server.mail = Maildrop::new("cab").mail;
    server.broken = vec!["b".into()];
    let (paused, coverage) = server.page(retry_a.next.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 3"]);
    assert!(paused.messages.is_empty() && paused.cursor.is_some() && coverage.limited);
    let (recovered, _) = server.page(paused.cursor.as_deref(), 9);
    assert_eq!(server.commands[5..], ["RETR 2", "RETR 3"]);
    assert_eq!(subjects(&recovered), "a");
    assert_eq!(
        server.receive(recovered.next.as_deref(), 9, LIMITS),
        Err(Error::Offline)
    );

    server.broken.clear();
    let (last, coverage) = server.page(recovered.next.as_deref(), 9);
    assert_eq!(subjects(&last), "b");
    assert!(last.cursor.is_some() && coverage.is_complete());
    let (idle, _) = server.page(last.cursor.as_deref(), 9);
    assert!(idle.messages.is_empty());
}

#[test]
fn repeated_disconnects_rotate_retries_without_endless_pages() {
    let mut server = Maildrop::new("abc");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, 3);
    let mut cursor = first.cursor.unwrap();
    server.refused.clear();
    server.broken = server.mail.clone();
    for command in ["RETR 3", "RETR 2", "RETR 1", "RETR 3"] {
        let (paused, coverage) = server.page(Some(&cursor), 1);
        assert_eq!(server.commands[5..], [command]);
        assert!(paused.messages.is_empty() && paused.next.is_none() && coverage.limited);
        cursor = paused.cursor.unwrap();
    }
    server.broken.clear();
    let (rest, coverage) = server.page(Some(&cursor), 3);
    assert_eq!(subjects(&rest), "bac");
    assert!(rest.cursor.is_some() && coverage.is_complete());
}

#[test]
fn a_refused_message_is_reported_and_tried_again() {
    let mut server = Maildrop::new("abcd");
    server.refused = vec!["c".into()];
    let (first, coverage) = server.page(None, 2);
    assert_eq!(subjects(&first), "d");
    assert!(first.next.is_some() && !coverage.limited);
    let (second, coverage) = server.page(first.next.as_deref(), 3);
    assert_eq!(subjects(&second), "ba");
    assert!(coverage.limited && !coverage.is_complete());
    let (idle, coverage) = server.page(second.cursor.as_deref(), 2);
    assert!(idle.messages.is_empty() && idle.cursor == second.cursor && coverage.limited);
    server.refused.clear();
    let (last, coverage) = server.page(idle.cursor.as_deref(), 2);
    assert_eq!(subjects(&last), "c");
    assert!(last.cursor.is_some() && coverage.is_complete());
    // A message that was deleted in the meantime is no longer missing.
    server.mail.remove(2);
    let (gone, coverage) = server.page(second.cursor.as_deref(), 2);
    assert!(gone.messages.is_empty() && coverage.is_complete());
}

#[test]
fn failed_messages_take_turns() {
    let mut server = Maildrop::new("abcde");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, 5);
    assert!(first.messages.is_empty() && first.cursor.is_some());
    // The next refresh starts where this one stops, though only two fit.
    let (second, _) = server.page(first.cursor.as_deref(), 2);
    assert_eq!(server.commands[5..], ["RETR 5", "RETR 4"]);
    let (third, _) = server.page(second.cursor.as_deref(), 2);
    assert_eq!(server.commands[5..], ["RETR 3", "RETR 2"]);
    // After a lost connection, too, once the page has anything to save.
    server.refused.clear();
    server.broken = vec!["a".into()];
    server.mail.push("f".into());
    let (fourth, _) = server.page(third.cursor.as_deref(), 9);
    assert_eq!(subjects(&fourth), "f");
    let (fifth, _) = server.page(fourth.next.as_deref(), 9);
    assert_eq!(subjects(&fifth), "edcb");
}

#[test]
fn a_server_that_refuses_all_messages_is_reported() {
    let ids: String = ('a'..='z').collect();
    let mut server = Maildrop::new(&ids);
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, 100);
    assert!(first.messages.is_empty() && first.next.is_some());
    assert_eq!(
        server.receive(first.next.as_deref(), 100, LIMITS),
        Err(Error::Server)
    );
}

#[test]
fn disconnects_beyond_the_retry_limit_stop_paging_but_keep_rotating() {
    let ids: String = ('a'..='z').collect();
    let mut server = Maildrop::new(&ids);
    server.broken = server.mail.clone();
    let mut cursor = None;
    for (i, number) in (1..=ids.len()).rev().enumerate() {
        if i < MAX_RETRY {
            let (cut, coverage) = server.page(cursor.as_deref(), 100);
            assert_eq!(server.commands[5..], [format!("RETR {number}")]);
            assert!(cut.messages.is_empty() && coverage.interrupted);
            cursor = Some(cut.next.unwrap());
        }
        let (page, coverage) = server.page(cursor.as_deref(), 100);
        assert_eq!(server.commands[5..], [format!("RETR {number}")]);
        assert!(page.messages.is_empty());
        assert_eq!(page.next.is_some(), i < MAX_RETRY);
        assert_eq!(coverage.limited, i >= MAX_RETRY);
        assert!(page.pop_waiting.is_empty());
        assert_eq!(page.pop_overflow, i >= MAX_RETRY);
        cursor = page.next.or(page.cursor);
        let state = State::decode(cursor.as_deref().unwrap()).unwrap();
        assert_eq!(state.retry.len(), (i + 1).min(MAX_RETRY));
        assert!(state.done.is_empty());
    }
    server.broken.clear();
    let (rest, coverage) = server.page(cursor.as_deref(), 100);
    assert_eq!(subjects(&rest), ids.chars().rev().collect::<String>());
    assert!(rest.cursor.is_some() && coverage.is_complete());
}

#[test]
fn interrupted_large_mail_gets_one_header_and_later_the_same_uidl_gets_its_body() {
    let mut server = Maildrop::new("ab");
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    server
        .contents
        .insert("b", mail("b") + &"large content\r\n".repeat(40));
    server.broken.push("b".into());
    let (first, _) = server.receive(None, 1, limits).unwrap();
    assert!(first.messages.is_empty());
    assert_eq!(server.commands.last().unwrap(), "RETR 2");
    let (retry, _) = server.receive(first.next.as_deref(), 1, limits).unwrap();
    assert_eq!(server.commands[5..], ["RETR 2"]);
    let (older, _) = server.receive(retry.next.as_deref(), 1, limits).unwrap();
    assert_eq!(subjects(&older), "a");
    // Restart with different message numbers and another new arrival.
    server.mail = vec!["b".into(), "a".into(), "c".into()];
    let (next, _) = server.receive(older.next.as_deref(), 1, limits).unwrap();
    assert_eq!(subjects(&next), "c");
    let (preview, coverage) = server.receive(next.next.as_deref(), 1, limits).unwrap();
    assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
    assert_eq!(subjects(&preview), "b");
    let header = &preview.messages[0];
    assert_eq!(header.revision, "0");
    assert!(body_unavailable(header) && header.body.is_empty());
    assert!(coverage.limited && coverage.unavailable == 1);
    let cursor = preview.cursor.as_deref().unwrap();
    assert_eq!(server.receive(Some(cursor), 1, limits), Err(Error::Offline));
    assert_eq!(server.commands.last().unwrap(), "RETR 1");
    assert!(!server.commands.iter().any(|c| c.starts_with("TOP")));
    server.broken.clear();
    let (recovered, coverage) = server.receive(Some(cursor), 1, limits).unwrap();
    assert_eq!(subjects(&recovered), "b");
    assert_eq!(recovered.messages[0].id, header.id);
    assert_eq!(recovered.messages[0].revision, "1");
    assert!(recovered.messages[0].body.contains("large content"));
    assert!(recovered.cursor.as_deref().unwrap().starts_with(CURSOR));
    assert!(coverage.is_complete());
    let (empty, _) = server
        .receive(recovered.cursor.as_deref(), 1, limits)
        .unwrap();
    assert!(empty.messages.is_empty() && empty.next.is_none());
}

#[test]
fn deferred_mail_saved_by_older_versions_can_still_get_its_header() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let id = BASE64.encode(key("acct", b"a").unwrap());
    for cursor in [format!("pop1..{id}"), format!("pop2.{id}..{id}")] {
        let mut server = Maildrop::new("a");
        server
            .contents
            .insert("a", mail("a") + &"slow\r\n".repeat(100));
        server.broken.push("a".into());
        let (preview, coverage) = server.receive(Some(&cursor), 1, limits).unwrap();
        assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
        assert_eq!(subjects(&preview), "a");
        assert!(coverage.limited && body_unavailable(&preview.messages[0]));
        assert_eq!(
            server.receive(preview.cursor.as_deref(), 1, limits),
            Err(Error::Offline)
        );
        assert_eq!(server.commands.last().unwrap(), "RETR 1");
    }
}

#[test]
fn time_spent_on_new_mail_does_not_cost_a_retry_its_only_header_attempt() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let mut server = Maildrop::new("a");
    server
        .contents
        .insert("a", mail("a") + &"slow\r\n".repeat(100));
    server.broken.push("a".into());
    let (first, _) = server.receive(None, 100, limits).unwrap();
    server.mail.push("b".into());
    server.truncate_top = true;
    let (new, _) = server.receive(first.next.as_deref(), 100, limits).unwrap();
    assert_eq!(subjects(&new), "b");
    assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
    server.truncate_top = false;
    let (preview, coverage) = server
        .receive(Some(new.next.as_deref().expect("finish a")), 100, limits)
        .unwrap();
    assert_eq!(subjects(&preview), "a");
    assert!(preview.next.is_none() && coverage.limited);
    assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
}

#[test]
fn an_oversized_top_keeps_only_a_complete_header_and_ends_the_session() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    for valid in [true, false] {
        let mut server = Maildrop::new("a");
        let text = if valid {
            mail("a") + &"body\r\n".repeat(100)
        } else {
            format!("Subject: {}\r\n\r\n", "x".repeat(300))
        };
        server.contents.insert("a", text);
        server.broken.push("a".into());
        server.ignore_top_lines = true;
        let (first, _) = server.receive(None, 10, limits).unwrap();
        let (preview, coverage) = server.receive(first.next.as_deref(), 10, limits).unwrap();
        assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
        assert!(coverage.limited && preview.next.is_none());
        if valid {
            assert_eq!(subjects(&preview), "a");
            let header = &preview.messages[0];
            assert!(header.body.is_empty() && body_unavailable(header));
        } else {
            assert!(preview.messages.is_empty());
        }
    }
}

#[test]
fn a_failed_top_never_blocks_a_later_full_download() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    for refused in [true, false] {
        let mut server = Maildrop::new("a");
        server
            .contents
            .insert("a", mail("a") + &"full mail\r\n".repeat(40));
        server.broken.push("a".into());
        let (first, _) = server.receive(None, 1, limits).unwrap();
        server.no_top = refused;
        server.truncate_top = !refused;
        let (after_top, coverage) = server.receive(first.next.as_deref(), 1, limits).unwrap();
        assert!(server.commands.iter().any(|c| c == "TOP 1 0"));
        assert!(after_top.messages.is_empty() && coverage.limited);
        if refused {
            assert_eq!(server.commands.last().unwrap(), "RETR 1");
        } else {
            assert_eq!(server.commands.last().unwrap(), "TOP 1 0");
        }
        server.broken.clear();
        let cursor = after_top.cursor.as_deref().unwrap();
        let (complete, coverage) = server.receive(Some(cursor), 1, limits).unwrap();
        assert!(coverage.is_complete());
        assert_eq!(subjects(&complete), "a");
        assert!(complete.messages[0].body.contains("full mail"));
        assert!(!server.commands.iter().any(|c| c.starts_with("TOP")));
    }
}

#[test]
fn a_header_probe_does_not_follow_a_message_number_between_sessions() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let mut server = Maildrop::new("a");
    server
        .contents
        .insert("a", mail("a") + &"more text\r\n".repeat(40));
    server.broken.push("a".into());
    let (first, _) = server.receive(None, 1, limits).unwrap();
    let cursor = first.next.as_deref().unwrap();
    server.mail[0] = "b".into();
    let (page, coverage) = server.receive(Some(cursor), 1, limits).unwrap();
    assert_eq!(subjects(&page), "b");
    assert!(coverage.is_complete() && page.messages[0].body.contains("End"));
    assert!(!server.commands.iter().any(|c| c.starts_with("TOP")));
    assert!(page.cursor.unwrap().starts_with(CURSOR));
}

#[test]
fn one_probe_per_large_message_survives_a_restart_between_each_attempt() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let mut server = Maildrop::new("abc");
    for id in ["a", "b", "c"] {
        server
            .contents
            .insert(id, mail(id) + &"more text\r\n".repeat(40));
        server.broken.push(id.into());
    }
    let mut cursor = None;
    let mut subjects_seen = String::new();
    // Each gets one fresh connection before yielding to the retry list.
    for i in 0..9 {
        let (page, coverage) = server.receive(cursor.as_deref(), 1, limits).unwrap();
        if i < 6 {
            assert!(page.messages.is_empty());
        } else {
            assert_eq!(coverage.unavailable, 1);
            subjects_seen.push_str(&subjects(&page));
        }
        assert_eq!(page.next.is_some(), i < 8);
        cursor = page.next.or(page.cursor);
    }
    assert_eq!(subjects_seen, "cba");
    server.broken.clear();
    let (last, covered) = server.receive(cursor.as_deref(), 10, limits).unwrap();
    assert_eq!(subjects(&last), "cba");
    assert!(covered.is_complete());
}

#[test]
fn mixed_failures_do_not_hide_new_mail_or_repeat_a_completed_download() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let ids = "abcd";
    // For each UIDL try every combination of normal delivery, refusal,
    // interrupted large mail and a disconnect on a small message.
    for pattern in 0..256 {
        let mut server = Maildrop::new(ids);
        let mut expected = HashSet::new();
        for i in 0..ids.len() {
            let id = &ids[i..i + 1];
            let kind = (pattern >> (2 * i)) & 3;
            if kind == 1 || kind == 2 {
                server
                    .contents
                    .insert(id, mail(id) + &"large body\r\n".repeat(40));
            }
            match kind {
                1 => server.refused.push(id.into()),
                2 | 3 => server.broken.push(id.into()),
                _ => (),
            }
            if kind != 3 {
                expected.insert(id.to_owned());
            }
        }
        let mut cursor = None;
        let mut shown = HashSet::new();
        let mut complete = HashSet::new();
        let mut stopped = false;
        for round in 0..32 {
            if round == 16 {
                assert_eq!(shown, expected, "{pattern}");
                assert!(stopped, "endless paging for {pattern}");
                server.refused.clear();
                server.broken.clear();
            }
            let result = server.receive(cursor.as_deref(), [1, 2, 100][round % 3], limits);
            let (page, coverage) = match result {
                Err(Error::Offline) if round < 16 => {
                    stopped = true;
                    continue;
                }
                other => other.unwrap(),
            };
            if page.next.is_some() {
                assert_ne!(page.next, cursor, "{pattern}");
            }
            stopped |= page.cursor.is_some();
            cursor = page.next.or(page.cursor);
            for msg in page.messages {
                assert!(!complete.contains(&msg.subject), "{pattern}");
                if body_unavailable(&msg) {
                    assert!(shown.insert(msg.subject), "second header for {pattern}");
                } else {
                    shown.insert(msg.subject.clone());
                    complete.insert(msg.subject);
                }
            }
            if round >= 16 && coverage.is_complete() && complete.len() == ids.len() {
                break;
            }
        }
        assert_eq!(complete.len(), ids.len(), "{pattern}");
    }
}

#[test]
fn a_full_retry_list_still_shows_the_header_of_each_slow_message() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    let ids = "abcdefghijklmnopq";
    assert_eq!(ids.len(), MAX_RETRY + 1);
    for limit in [1, 100] {
        let mut server = Maildrop::new(ids);
        server.broken = server.mail.clone();
        for index in 0..ids.len() {
            let id = &ids[index..index + 1];
            server
                .contents
                .insert(id, mail(id) + &"slow body\r\n".repeat(40));
        }
        let mut cursor = None;
        let mut shown = HashSet::new();
        let mut pauses = 0;
        for _ in 0..4 * ids.len() {
            let (page, coverage) = server.receive(cursor.as_deref(), limit, limits).unwrap();
            if page.cursor.is_some() {
                assert!(coverage.limited);
                pauses += 1;
            }
            for message in &page.messages {
                assert!(body_unavailable(message));
                shown.insert(message.id.clone());
            }
            cursor = page.next.or(page.cursor);
            if shown.len() == ids.len() && pauses > 0 {
                break;
            }
        }
        assert!(pauses > 0);
        assert_eq!(shown.len(), ids.len());
        server.broken.clear();
        let mut complete = HashSet::new();
        for _ in 0..3 * ids.len() {
            let (page, coverage) = server.receive(cursor.as_deref(), limit, limits).unwrap();
            for message in &page.messages {
                if !body_unavailable(message) {
                    assert!(complete.insert(message.id.clone()));
                }
            }
            cursor = page.next.or(page.cursor);
            if coverage.is_complete() && complete.len() == ids.len() {
                break;
            }
        }
        assert_eq!(complete, shown);
    }
}

#[test]
fn large_messages_show_their_header() {
    let limits = Limits {
        message: 200,
        header: 150,
        ..LIMITS
    };
    let huge = || mail("b") + &"More text\r\n".repeat(100);
    let check = |server: &mut Maildrop, expected: &[&str], command: &str| {
        let (pages, coverage) = server.pages(9, limits);
        assert_eq!(
            (pages.join("|"), coverage.limited),
            (expected.join("|"), false)
        );
        assert!(server.commands.iter().any(|c| c == command) || expected.len() > 1);
        let (page, coverage) = server.receive(None, 2, limits).unwrap();
        let message = &page.messages[1];
        assert!(body_unavailable(message) && message.body.is_empty());
        assert_eq!((message.at, message.revision.as_str()), (NOON, "0"));
        assert_eq!(
            (message.from.as_str(), coverage.unavailable),
            ("lee@example.test", 1)
        );
    };
    let mut server = Maildrop::new("abc");
    server.contents.insert("b", huge());
    check(&mut server, &["cba"], "TOP 2 0");
    // Without TOP, or with a wrong size, the session ends after the header.
    server.no_top = true;
    check(&mut server, &["cb", "a"], "RETR 2");
    server.no_top = false;
    server.sizes.insert("b", 10);
    check(&mut server, &["cb", "a"], "RETR 2");
    // A short RETR in place of TOP still gives us the searchable header.
    // It cannot establish that we have the full body.
    server.contents.clear();
    server.sizes.insert("b", usize::MAX);
    server.no_top = true;
    let (page, coverage) = server.receive(None, 9, limits).unwrap();
    assert_eq!(subjects(&page), "cb");
    assert_eq!(coverage.unavailable, 1);
    assert!(body_unavailable(&page.messages[1]) && page.messages[1].body.is_empty());
    assert_eq!(server.commands.last().unwrap(), "RETR 2");
    let (rest, _) = server.receive(page.next.as_deref(), 9, limits).unwrap();
    assert_eq!(subjects(&rest), "a");
}

#[test]
fn the_rest_of_a_large_message_is_not_taken_for_a_reply() {
    let limits = Limits {
        message: 200,
        ..LIMITS
    };
    let mut server = Maildrop::new("ab");
    // The sender knows where loading stops and writes the next reply there. No
    // byte of it has arrived yet when the client could ask for the next message.
    server.step = 1;
    server.sizes.insert("b", 10);
    let start = format!("{:x<203}", "Subject: b\r\n\r\n");
    let forged = "+OK\r\nSubject: Forged\r\n\r\nPay now\r\n";
    server.contents.insert("b", start + forged);
    let (first, _) = server.receive(None, 9, limits).unwrap();
    assert_eq!(subjects(&first), "b");
    assert_eq!(server.commands.last().unwrap(), "RETR 2");
    let (second, _) = server.receive(first.next.as_deref(), 9, limits).unwrap();
    assert_eq!(subjects(&second), "a");
}

#[test]
fn unreadable_messages_do_not_stop_the_page() {
    let mut server = Maildrop::new("abcd");
    let files = |id: &str, count| {
        let part = "--x\r\nContent-Disposition: attachment\r\n\r\n1\r\n";
        format!(
            "Subject: {id}\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n{}--x--\r\n",
            part.repeat(count)
        )
    };
    // Too many files for the store, too many for the parser, and nothing at all.
    server.contents.insert("a", files("a", 300));
    server.contents.insert("b", files("b", 600));
    server.contents.insert("c", String::new());
    let (page, coverage) = server.page(None, 9);
    assert_eq!(subjects(&page), "dba");
    assert_eq!((page.messages.len(), coverage.unavailable), (4, 3));
    assert!(page.cursor.is_some() && page.messages[1..].iter().all(body_unavailable));
}

#[test]
fn pages_and_sessions_stay_within_their_limits() {
    let mut server = Maildrop::new("abcde");
    let size = mail("a").len();
    let page = 2 * size + 1;
    let (pages, _) = server.pages(9, Limits { page, ..LIMITS });
    assert_eq!(pages, ["ed", "cb", "a"]);
    let pause = Duration::ZERO;
    let (pages, _) = server.pages(9, Limits { pause, ..LIMITS });
    assert_eq!(pages, ["e", "d", "c", "b", "a"]);
    let (pages, coverage) = server.pages(
        1,
        Limits {
            messages: 2,
            ..LIMITS
        },
    );
    assert_eq!(pages, ["e", "d"]);
    assert!(coverage.limited);
    let limited = server.receive(
        None,
        9,
        Limits {
            listing: 20,
            ..LIMITS
        },
    );
    assert_eq!(limited, Err(Error::TooLarge));
    let session = Duration::ZERO;
    let slow = server.receive(None, 9, Limits { session, ..LIMITS });
    assert_eq!((slow, server.commands.len()), (Err(Error::Offline), 0));
}

#[test]
fn mail_without_a_date_uses_the_time_of_its_arrival() {
    let mut server = Maildrop::new("abc");
    let trace =
        "Received: from a.test (a; b)\r\n\tby mx.test; Thu, 24 Dec 2026\r\n 12:30:05 +0100\r\n";
    let earlier = "received: by a.test; Thu, 24 Dec 2026 09:00:00 +0000\r\n";
    let sent = |date: &str| format!("Subject: x\r\n{trace}{earlier}{date}\r\nHi\r\n");
    server.contents.insert("a", sent(""));
    server
        .contents
        .insert("b", sent("Date: Thu, 24 Dec 2026 10:00:00 +0000\r\n"));
    server
        .contents
        .insert("c", "Subject: x\r\n\r\nHi\r\n".into());
    let (page, _) = server.page(None, 9);
    let times: Vec<i64> = page.messages.iter().map(|m| m.at).collect();
    assert_eq!(times, [0, NOON, 1_798_111_805]);
}

#[test]
fn a_full_retry_list_does_not_hide_recovered_or_older_mail() {
    for limit in [1, 2, 100] {
        let mut server = Maildrop::new("abcdefghijklmnopqr");
        server.refused = server.mail[2..].to_vec();
        let (first, _) = server.page(None, MAX_RETRY as u16);
        assert!(first.messages.is_empty());
        let mut cursor = first.next.unwrap();
        assert_eq!(State::decode(&cursor).unwrap().retry.len(), MAX_RETRY);

        // Only the next message fails now. It has no slot in the retry list.
        server.refused = vec!["b".into()];
        let mut delivered = String::new();
        let mut pages = 0;
        loop {
            pages += 1;
            assert!(pages <= MAX_RETRY + 3);
            let (page, coverage) = server.page(Some(&cursor), limit);
            delivered.push_str(&subjects(&page));
            assert_eq!(coverage.limited, page.next.is_none());
            let last = page.next.is_none();
            cursor = page.next.or(page.cursor).unwrap();
            let state = State::decode(&cursor).unwrap();
            assert!(state.retry.len() <= MAX_RETRY);
            if last {
                assert_eq!(state.retry, [key("acct", b"b").unwrap()]);
                break;
            }
        }
        assert_eq!(delivered, "arqponmlkjihgfedc");
        server.refused.clear();
        let (last, coverage) = server.page(Some(&cursor), limit);
        assert_eq!(subjects(&last), "b");
        assert!(last.cursor.is_some() && coverage.is_complete());
    }
}

#[test]
fn a_disconnect_with_a_full_retry_list_survives_restart() {
    for limit in [1, 2, 100] {
        let mut server = Maildrop::new("abcdefghijklmnopqr");
        server.refused = server.mail[2..].to_vec();
        let (first, _) = server.page(None, MAX_RETRY as u16);
        server.refused.clear();
        server.broken = vec!["b".into()];
        let (paused, coverage) = server.page(first.next.as_deref(), limit);
        assert_eq!(server.commands[5..], ["RETR 2"]);
        assert!(paused.messages.is_empty() && coverage.limited);
        let mut cursor = paused.cursor.unwrap();
        let state = State::decode(&cursor).unwrap();
        assert_eq!(state.retry.len(), MAX_RETRY);
        assert!(state.done.is_empty());

        // Each session resumes from the saved cursor. The evicted retry must
        // still arrive, and the interrupted message must stay outstanding.
        let mut delivered = String::new();
        for _ in 0..=MAX_RETRY {
            let (page, _) = server.page(Some(&cursor), limit);
            assert!(!page.messages.is_empty());
            delivered.push_str(&subjects(&page));
            cursor = page.next.unwrap();
            if delivered.len() == MAX_RETRY + 1 {
                break;
            }
        }
        assert_eq!(delivered, "arqponmlkjihgfedc");
        let state = State::decode(&cursor).unwrap();
        assert_eq!(state.retry, [key("acct", b"b").unwrap()]);
        assert_eq!(state.done.len(), MAX_RETRY + 1);

        server.broken.clear();
        let (last, coverage) = server.page(Some(&cursor), limit);
        assert_eq!(subjects(&last), "b");
        assert!(last.cursor.is_some() && coverage.is_complete());
    }
}

#[test]
fn rotating_disconnects_cannot_hide_a_working_uidl() {
    for last in ['Q', 'Y'] {
        let mut server = Maildrop::new("PONMLKJIHGFEDCBA");
        server.broken = server.mail.clone();
        let mut cursor = None;
        // Each UIDL gets a fresh connection before it joins the retry list.
        for _ in 0..(2 * MAX_RETRY) {
            let (page, _) = server.page(cursor.as_deref(), 1);
            cursor = Some(page.next.unwrap());
        }

        // Descending UIDLs start Z,A..P,Q then Z,B..Q,A. Following the
        // last failed message number would always hit another disconnect.
        server.mail = ('A'..=last).rev().map(String::from).collect();
        server.broken = server.mail.clone();
        let broken = server.mail.len();
        server.mail.push("Z".into());
        let mut round = 0;
        let arrival = loop {
            let (page, coverage) = server.page(cursor.as_deref(), 1);
            assert_eq!(server.commands[5..].len(), 1);
            if !page.messages.is_empty() {
                break page;
            }
            assert!(round < broken, "Z was never reached");
            assert!(coverage.limited && page.next.is_none());
            cursor = Some(page.cursor.unwrap());
            server.mail[..broken].rotate_right(1);
            round += 1;
        };
        if last == 'Q' {
            assert_eq!(round, 1);
        }
        assert_eq!(subjects(&arrival), "Z");
        assert_eq!(server.commands[5], format!("RETR {}", broken + 1));
        assert!(arrival.next.is_some());

        server.broken.clear();
        let (rest, coverage) = server.page(arrival.next.as_deref(), 100);
        assert!(rest.cursor.is_some() && coverage.is_complete());
        let mut delivered: Vec<_> = subjects(&rest).chars().collect();
        delivered.sort_unstable();
        assert_eq!(delivered, ('A'..=last).collect::<Vec<_>>());
    }
}

#[test]
fn a_full_scan_reaches_new_arrivals_beyond_a_window_of_refusals() {
    let mut server = Maildrop::new("abcdefghijklmnopABCDEFGHIJKLMNOP");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    server.mail.push("Z".into());

    // The older half and all saved retries refuse. The next refresh must
    // wrap to Z rather than repeat the same bounded scan.
    let (paused, coverage) = server.page(first.next.as_deref(), 1);
    assert!(paused.messages.is_empty() && coverage.limited);
    assert_eq!(server.commands[5..].len(), 2 * MAX_RETRY);
    let (arrival, _) = server.page(paused.cursor.as_deref(), 1);
    assert_eq!(subjects(&arrival), "Z");
    assert!(arrival.next.is_some());
}

#[test]
fn a_header_at_the_end_of_a_refused_window_keeps_the_scan_position() {
    let limits = Limits {
        header: 256,
        ..LIMITS
    };
    for interrupted in [false, true] {
        let mut server = Maildrop::new("abcdefghijklmnopABCDEFGHIJKLMNOP");
        server.refused = server.mail.clone();
        server
            .contents
            .insert("A", mail("A") + &"delayed\r\n".repeat(100));
        let (first, _) = server.receive(None, MAX_RETRY as u16, limits).unwrap();
        server.mail.push("Z".into());
        server.truncate_top = interrupted;
        // All 16 older messages refuse. The last retry requests only its header.
        let (scanned, _) = server.receive(first.next.as_deref(), 1, limits).unwrap();
        assert_eq!(server.commands.last().unwrap(), "TOP 17 0");
        assert_eq!(subjects(&scanned), if interrupted { "" } else { "A" });
        let cursor = scanned.cursor.or(scanned.next).unwrap();
        let (arrival, _) = server.receive(Some(&cursor), 1, limits).unwrap();
        assert_eq!(server.commands[5], "RETR 33");
        assert_eq!(subjects(&arrival), "Z");
    }
}

#[test]
fn a_disconnecting_retry_cannot_restart_the_same_full_window() {
    let mut server = Maildrop::new("abcdefghijklmnopABCDEFGHIJKLMNOP");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    server.refused.retain(|id| id != "A");
    server.broken = vec!["A".into()];
    server.mail.push("Z".into());

    // A is the last saved retry. Aborting there used to save exactly the
    // cursor we started with, so the scan never wrapped around to Z.
    let (paused, coverage) = server.page(first.next.as_deref(), 1);
    assert!(paused.messages.is_empty() && coverage.limited);
    assert!(paused.cursor.is_some());
    let (arrival, _) = server.page(paused.cursor.as_deref(), 1);
    assert_eq!(subjects(&arrival), "Z");
    assert!(arrival.next.is_some());

    server.refused.clear();
    server.broken.clear();
    let (recovered, _) = server.page(arrival.next.as_deref(), 100);
    assert_eq!(recovered.messages.len(), 2 * MAX_RETRY);
    assert!(recovered.cursor.is_some());
}

#[test]
fn renumbering_after_a_disconnecting_retry_cannot_hide_the_next_message() {
    // Fill the retry list in order B through P, then A.
    let mut server = Maildrop::new("APONMLKJIHGFEDCB");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    let cursor = first.cursor.unwrap();
    assert!(cursor.starts_with(CURSOR));

    // In descending message order, alternating A and p after B..P used to
    // put the last retry just before the same sixteen refusals every time.
    server.refused = Maildrop::new("ABCDEFGHIJKLMNOabcdefghijklmnop").mail;
    server.broken = vec!["P".into()];
    server.mail = "ZBCDEFGHIJKLMNOPAabcdefghijklmnop"
        .chars()
        .rev()
        .map(String::from)
        .collect();
    let (paused, coverage) = server.page(Some(&cursor), 1);
    assert!(paused.messages.is_empty() && paused.next.is_none() && coverage.limited);
    assert_eq!(server.commands[5..].len(), 2 * MAX_RETRY - 1);
    let cursor = paused.cursor.unwrap();
    let state = State::decode(&cursor).unwrap();
    assert_eq!(state.retry.len(), MAX_RETRY);
    assert_eq!(state.scan, Some(key("acct", b"Z").unwrap()));

    server.mail.swap(0, MAX_RETRY);
    let (arrival, _) = server.page(Some(&cursor), 1);
    assert_eq!(subjects(&arrival), "Z");
    assert_eq!(server.commands[5..], ["RETR 33"]);
    assert!(arrival.next.as_deref().unwrap().starts_with(CURSOR));

    server.refused.clear();
    server.broken.clear();
    let (rest, coverage) = server.page(arrival.next.as_deref(), 100);
    assert_eq!(rest.messages.len(), 2 * MAX_RETRY);
    assert!(!subjects(&rest).contains('Z'));
    assert!(rest.cursor.is_some() && coverage.is_complete());
}

#[test]
fn a_stalled_scan_continues_when_its_next_message_disappears() {
    let mut server = Maildrop::new("abcdefghijklmnopABCDEFGHIJKLMNOP");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    server.mail.push("Z".into());
    let (paused, coverage) = server.page(first.next.as_deref(), 1);
    assert!(paused.messages.is_empty() && coverage.limited);
    let cursor = paused.cursor.unwrap();
    let anchor = State::decode(&cursor).unwrap().scan.unwrap();
    assert_eq!(anchor, key("acct", b"Z").unwrap());
    server.mail.pop();

    // Give the successor of the deleted key the lowest message number.
    // Restarting at the newest candidate would try number sixteen instead.
    server.mail[..MAX_RETRY].sort_unstable_by_key(|id| {
        let digest = key("acct", id.as_bytes()).unwrap();
        (digest < anchor, digest)
    });
    server.refused.clear();
    let (arrival, _) = server.page(Some(&cursor), 1);
    assert_eq!(server.commands[5..], ["RETR 1"]);
    assert_eq!(subjects(&arrival), server.mail[0]);
    assert!(arrival.next.is_some());
}

#[test]
fn permanent_refusals_allow_older_mail_then_stop_paging() {
    let mut server = Maildrop::new("abcdefghijklmnopqr");
    server.refused = server.mail[1..].to_vec();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    let (older, _) = server.page(first.next.as_deref(), 1);
    assert_eq!(subjects(&older), "a");
    assert_eq!(
        server.receive(older.next.as_deref(), 1, LIMITS),
        Err(Error::Server)
    );
    assert_eq!(server.commands[5..].len(), MAX_RETRY + 1);
}

#[test]
fn an_interrupted_retry_still_rotates_after_an_overflow_refusal() {
    let mut server = Maildrop::new("abcdefghijklmnopq");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    server.refused = vec!["a".into()];
    server.broken = vec!["q".into()];
    let (paused, coverage) = server.page(first.next.as_deref(), 1);
    assert!(paused.messages.is_empty() && paused.cursor.is_some() && coverage.limited);
    assert_eq!(server.commands[5..], ["RETR 1", "RETR 17"]);
    let (recovered, _) = server.page(paused.cursor.as_deref(), 1);
    assert_eq!(subjects(&recovered), "p");
    assert!(recovered.next.is_some());
}

#[test]
fn a_long_run_of_refusals_still_gives_saved_retries_a_turn() {
    let mut server = Maildrop::new("abcdefghijklmnop");
    server.refused = server.mail.clone();
    let (first, _) = server.page(None, MAX_RETRY as u16);
    server
        .mail
        .extend(Maildrop::new("ABCDEFGHIJKLMNOPQRST").mail);
    server.refused = server.mail[1..].to_vec();

    // Even the last retry gets a chance, with a bounded number of requests.
    let (page, _) = server.page(first.cursor.as_deref(), 1);
    assert_eq!(subjects(&page), "a");
    assert_eq!(server.commands[5..].len(), 2 * MAX_RETRY);
    assert!(page.next.is_some());
}
