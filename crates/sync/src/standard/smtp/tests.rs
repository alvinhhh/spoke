//! Every server here is a script in memory, and all names and secrets are made up.
use super::*;
use crate::parse_mime;
use spoke_model::{Attachment, Provider};
use std::{collections::VecDeque, io, mem};

const USER: &str = "user@example.test";
const SECRET: &str = "synthetic-secret";

const EHLO: &str = "EHLO [127.0.0.1]";
const AUTH: &str = "AUTH PLAIN AHVzZXJAZXhhbXBsZS50ZXN0AHN5bnRoZXRpYy1zZWNyZXQ=";
const MAIL: &str = "MAIL FROM:<user@example.test>";

const GREETING: &str = "220 mail.example.test\r\n";
const HELLO: &str = "250-mail.example.test\r\n250 AUTH LOGIN PLAIN\r\n";
const SIGNED_IN: &str = "235 ok\r\n";
const OK: &str = "250 ok\r\n";
const GO: &str = "354 go\r\n";

/// Reads commands and messages the way a server does. It answers each complete one with
/// the next line of its script. When that is empty, the client waits until it gives up.
#[derive(Default)]
struct Server {
    script: VecDeque<String>,
    /// Said by the server and not read by the client yet.
    unread: VecDeque<u8>,
    commands: Vec<String>,
    /// Without the final dot, but with the others still doubled.
    messages: Vec<String>,
    /// An unfinished command or message.
    partial: Vec<u8>,
    in_message: bool,
    /// Takes nothing more after this.
    breaks_after: Option<&'static str>,
    broken: bool,
    /// Hangs up instead of letting the client wait.
    hangs_up: bool,
    /// Splits replies across reads, even within a status code or CRLF.
    read_limit: Option<usize>,
    fail_final_flush: bool,
    closed_before_dot: bool,
    cancel_before_dot: bool,
}

impl Server {
    fn new(script: &[&str]) -> Self {
        Self {
            script: script.iter().map(|s| s.to_string()).collect(),
            ..Self::default()
        }
    }

    fn greeting(mut self, text: &str) -> Self {
        self.unread.extend(text.as_bytes());
        self
    }

    /// Accepts the message from `draft` up to its final dot.
    fn accepting(outcome: &str) -> Self {
        Self::new(&[HELLO, SIGNED_IN, OK, OK, OK, OK, OK, GO, outcome])
    }

    fn receive(&mut self, byte: u8) {
        self.partial.push(byte);
        self.broken = self
            .breaks_after
            .is_some_and(|end| self.partial.ends_with(end.as_bytes()));
        let end: &[u8] = if self.in_message {
            b"\r\n.\r\n"
        } else {
            b"\r\n"
        };
        if !self.partial.ends_with(end) {
            return;
        }
        let mut text = String::from_utf8(mem::take(&mut self.partial)).unwrap();
        if self.in_message {
            text.truncate(text.len() - 3);
            self.messages.push(text);
        } else {
            text.truncate(text.len() - 2);
            self.commands.push(text);
        }
        let reply = self.script.pop_front().unwrap_or_default();
        self.in_message = !self.in_message && reply.starts_with("354");
        self.unread.extend(reply.as_bytes());
    }

    fn heard_nothing(&self) -> bool {
        self.commands.is_empty() && self.partial.is_empty()
    }
}

impl SubmissionStream for &mut Server {
    fn commit(&mut self) -> Result<()> {
        if self.cancel_before_dot {
            return Err(Error::Offline);
        }
        Ok(())
    }

    fn read_state(&mut self) -> Result<ReadState> {
        Ok(if !self.unread.is_empty() {
            ReadState::Pending
        } else if self.closed_before_dot && self.in_message && !self.partial.is_empty() {
            ReadState::Closed
        } else {
            ReadState::Idle
        })
    }
}

impl Read for Server {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.unread.is_empty() && !self.hangs_up {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Only the requested read limit should split a scripted answer.
        self.unread.make_contiguous();
        let len = self.read_limit.unwrap_or(buf.len()).min(buf.len());
        self.unread.read(&mut buf[..len])
    }
}

impl Write for Server {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut taken = 0;
        // Short writes are normal on a socket.
        for &byte in data.iter().take(7) {
            if self.broken {
                break;
            }
            self.receive(byte);
            taken += 1;
        }
        if taken == 0 && !data.is_empty() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_final_flush && !self.messages.is_empty() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

fn account() -> Account {
    Account {
        id: "account-1".into(),
        provider: Provider::Imap,
        email: USER.into(),
        name: "Synthetic User".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    }
}

/// Goes to four mailboxes, one of them named twice.
fn draft() -> Draft {
    Draft {
        account_id: "account-1".into(),
        to: "Ann <ann@example.test>, bob@example.test".into(),
        cc: "cyd@example.test, ann@example.test".into(),
        bcc: "Hidden <hidden@example.test>".into(),
        subject: "Synthetic".into(),
        body: "Hello\nGoodbye\n".into(),
        ..Draft::default()
    }
}

fn send(server: &mut Server, draft: &Draft) -> Result<()> {
    send_from(server, &account(), draft, None)
}

fn send_from(
    server: &mut Server,
    account: &Account,
    draft: &Draft,
    parent: Option<&Message>,
) -> Result<()> {
    let id = "<sent-1@example.test>";
    submit(
        server,
        USER,
        SECRET,
        true,
        account,
        draft,
        parent,
        id,
        &DeliveryOptions::default(),
    )
}

/// Undoes the doubling as a server does.
fn received(message: &str) -> Vec<u8> {
    let lines = message.split_inclusive("\r\n");
    let lines = lines.map(|line| line.strip_prefix('.').unwrap_or(line));
    lines.collect::<String>().into_bytes()
}

#[test]
fn start_tls_leaves_the_handshake_alone() {
    let rest = "250 injected\r\n\u{16}\u{3}\u{1}";
    let mut server = Server::new(&[
        "250-mail.example.test\r\n250-SIZE 1000\r\n250 starttls\r\n",
        &format!("220 go\r\n{rest}"),
    ])
    .greeting(GREETING);
    assert_eq!(start_tls(&mut server), Ok(()));
    assert_eq!(server.commands, [EHLO, "STARTTLS"]);
    assert_eq!(server.unread, rest.as_bytes());
}

#[test]
fn start_tls_fails_unless_the_server_offers_and_accepts_it() {
    let offer = "250-mail.example.test\r\n250 STARTTLS\r\n";
    for (greeting, script, error, commands) in [
        ("554 no\r\n", vec![], Error::Forbidden, 0),
        ("421 busy\r\n", vec![], Error::Server, 0),
        (GREETING, vec!["502 what\r\n"], Error::Unsupported, 1),
        (GREETING, vec![HELLO], Error::Unsupported, 1),
        // The first line is a name, whatever it says.
        (GREETING, vec!["250 STARTTLS\r\n"], Error::Unsupported, 1),
        (GREETING, vec![offer, "454 later\r\n"], Error::Server, 2),
        (GREETING, vec![offer, "250 ok\r\n"], Error::Protocol, 2),
        (GREETING, vec![offer, ""], Error::Offline, 2),
    ] {
        let mut server = Server::new(&script).greeting(greeting);
        assert_eq!(start_tls(&mut server), Err(error), "{greeting}{script:?}");
        assert_eq!(server.commands, [EHLO, "STARTTLS"][..commands]);
    }
}

#[test]
fn probe_signs_in_and_leaves() {
    let mut direct = Server::new(&[HELLO, SIGNED_IN]).greeting(GREETING);
    assert_eq!(probe(&mut direct, USER, SECRET, false), Ok(()));
    assert_eq!(direct.commands, [EHLO, AUTH, "QUIT"]);

    let mut upgraded = Server::new(&[HELLO, SIGNED_IN]);
    assert_eq!(probe(&mut upgraded, USER, SECRET, true), Ok(()));
    assert_eq!(upgraded.commands, [EHLO, AUTH, "QUIT"]);
}

#[test]
fn probe_uses_login_when_plain_is_missing() {
    let mut server = Server::new(&[
        "250-mail.example.test\r\n250-auth XOAUTH2 login\r\n250 SIZE\r\n",
        "334 VXNlcm5hbWU6\r\n",
        "334 UGFzc3dvcmQ6\r\n",
        SIGNED_IN,
    ]);
    assert_eq!(probe(&mut server, USER, SECRET, true), Ok(()));
    // AUTH LOGIN sends "user@example.test" and "synthetic-secret" on separate lines.
    assert_eq!(
        server.commands,
        [
            EHLO,
            "AUTH LOGIN",
            "dXNlckBleGFtcGxlLnRlc3Q=",
            "c3ludGhldGljLXNlY3JldA==",
            "QUIT"
        ]
    );
}

#[test]
fn secrets_wait_for_a_known_mechanism() {
    for hello in [
        "250 mail.example.test\r\n",
        "250 AUTH PLAIN\r\n",
        "250-mail.example.test\r\n250 AUTH\r\n",
        "250-mail.example.test\r\n250 AUTH XOAUTH2 CRAM-MD5 PLAINISH\r\n",
        "250-mail.example.test\r\n250 XAUTH PLAIN LOGIN\r\n",
    ] {
        let mut server = Server::new(&[hello]);
        let result = probe(&mut server, USER, SECRET, true);
        assert_eq!(result, Err(Error::Unsupported), "{hello}");
        assert_eq!(server.commands, [EHLO, "QUIT"]);
    }
}

#[test]
fn a_refused_sign_in_is_not_repeated() {
    for (reply, error, leaves) in [
        ("535 5.7.8 wrong\r\n", Error::Unauthorized, true),
        (
            "534-5.7.9 use an\r\n534 5.7.9 app password\r\n",
            Error::Unauthorized,
            true,
        ),
        ("454 4.7.0 later\r\n", Error::Server, true),
        ("504 5.5.4 unknown\r\n", Error::Unsupported, true),
        ("525 5.7.13 disabled\r\n", Error::Forbidden, true),
        ("334 \r\n", Error::Protocol, false),
        ("250 ok\r\n", Error::Protocol, false),
        ("", Error::Offline, false),
    ] {
        let mut server = Server::new(&[HELLO, reply]);
        assert_eq!(
            probe(&mut server, USER, SECRET, true),
            Err(error),
            "{reply}"
        );
        assert_eq!(server.commands[..2], [EHLO, AUTH]);
        assert_eq!(server.commands[2..], ["QUIT"][..usize::from(leaves)]);
    }
}

#[test]
fn unusable_credentials_stay_here() {
    let longest = "x".repeat(MAX_CREDENTIALS - USER.len());
    for (user, secret) in [
        ("", SECRET),
        (USER, ""),
        ("user\r\nRSET", SECRET),
        (USER, "secret\0other"),
        (USER, &format!("{longest}x")),
    ] {
        let mut server = Server::new(&[HELLO, SIGNED_IN]);
        assert_eq!(probe(&mut server, user, secret, true), Err(Error::Invalid));
        assert!(server.heard_nothing());
    }
    let mut server = Server::new(&[HELLO, SIGNED_IN]);
    assert_eq!(probe(&mut server, USER, &longest, true), Ok(()));
    assert!(server.commands[1].len() + 2 <= 512);
}

#[test]
fn submit_names_blind_recipients_only_on_the_envelope() {
    let mut server = Server::accepting(OK);
    assert_eq!(send(&mut server, &draft()), Ok(()));
    let expected = [
        EHLO,
        AUTH,
        MAIL,
        "RCPT TO:<ann@example.test>",
        "RCPT TO:<bob@example.test>",
        "RCPT TO:<cyd@example.test>",
        "RCPT TO:<hidden@example.test>",
        "DATA",
        "QUIT",
    ];
    assert_eq!(server.commands, expected);

    let [message] = &server.messages[..] else {
        panic!("one message")
    };
    assert!(!message.to_lowercase().contains("bcc"));
    assert!(!message.to_lowercase().contains("hidden"));
    assert!(message.ends_with("\r\n\r\nHello\r\nGoodbye\r\n"));
    let mail = parse_mime(message.as_bytes()).unwrap();
    assert_eq!(mail.from, USER);
    assert_eq!(mail.to, ["ann@example.test", "bob@example.test"]);
    assert_eq!(mail.cc, ["cyd@example.test", "ann@example.test"]);
    assert_eq!(mail.internet_id, "sent-1@example.test");
}

#[test]
fn submit_works_with_blind_recipients_alone() {
    let draft = Draft {
        to: String::new(),
        cc: String::new(),
        ..draft()
    };
    let mut server = Server::new(&[HELLO, SIGNED_IN, OK, "251 forwarded\r\n", GO, OK]);
    server = server.greeting(GREETING);
    let id = "sent-2@example.test";
    let sent = submit(
        &mut server,
        USER,
        SECRET,
        false,
        &account(),
        &draft,
        None,
        id,
        &DeliveryOptions::default(),
    );
    assert_eq!(sent, Ok(()));
    let hidden = "RCPT TO:<hidden@example.test>";
    assert_eq!(server.commands[2..], [MAIL, hidden, "DATA", "QUIT"]);
    assert!(!server.messages[0].contains("hidden"));
}

#[test]
fn dots_in_a_message_cannot_end_it() {
    let smuggled = "Subject: inner\r\n\r\n.\r\nMAIL FROM:<x@example.test>\r\n..\r\n";
    // A soft break in quoted-printable text moves a dot to the start of a line.
    let wrapped = format!("{}.\n", "x".repeat(76));
    let draft = Draft {
        body: format!(".\n..\n.hidden\nplain.\n{wrapped}.\nQUIT\n."),
        attachments: vec![Attachment {
            name: "inner.eml".into(),
            mime: "message/rfc822".into(),
            data: STANDARD.encode(smuggled),
        }],
        ..draft()
    };
    let mut server = Server::accepting(OK);
    assert_eq!(send(&mut server, &draft), Ok(()));
    assert_eq!(server.commands.len(), 9);
    let [message] = &server.messages[..] else {
        panic!("one message")
    };
    assert!(message.contains("\r\n..\r\n...\r\n..hidden\r\nplain.\r\n"));
    assert!(message.contains("x=\r\n..\r\n"));
    let mail = parse_mime(&received(message)).unwrap();
    assert_eq!(mail.body.trim_end(), draft.body);
    let inner = STANDARD.decode(&mail.attachments[0].data).unwrap();
    assert_eq!(inner, smuggled.as_bytes());
}

#[test]
fn only_plain_lines_are_sent() {
    let longest = format!("{}\r\n", "x".repeat(MAX_LINE));
    assert_eq!(dotted(longest.as_bytes()), Ok(longest.clone().into_bytes()));
    assert_eq!(dotted(b".\r\n\r\n..a\r\n").unwrap(), b"..\r\n\r\n...a\r\n");
    for message in [
        "bare\nline\r\n",
        "bare\rline\r\n",
        "end\n.\r\n",
        "end\r\n.\n",
        "end\r\r\n",
        "no end",
        "nul\0\r\n",
        "caf\u{e9}\r\n",
        &format!("x{longest}"),
    ] {
        let result = dotted(message.as_bytes());
        assert_eq!(result, Err(Error::Invalid), "{message:?}");
    }
}

#[test]
fn one_refused_recipient_stops_the_message_for_all() {
    for refused in 0..4 {
        for (reply, error) in [
            ("550 5.1.1 unknown\r\n", Error::Invalid),
            ("504 5.5.2 incomplete\r\n", Error::Invalid),
            ("450 4.2.1 later\r\n", Error::Server),
            ("452-4.5.3 too\r\n452 4.5.3 many\r\n", Error::TooLarge),
            ("452-too many\r\n452 4.5.3 recipients\r\n", Error::TooLarge),
            ("452 4.5.30 later\r\n", Error::Server),
            ("252 cannot verify\r\n", Error::Protocol),
            ("259 unknown\r\n", Error::Protocol),
            ("250-accepted\r\n550 unknown\r\n", Error::Protocol),
            ("250-accepted\r\n250 5.1.1 unknown\r\n", Error::Protocol),
            ("250 accepted\r\n550 unknown\r\n", Error::Protocol),
            ("250-pending\r\n", Error::Offline),
            ("354 go\r\n", Error::Protocol),
            ("", Error::Offline),
        ] {
            let mut script = vec![HELLO, SIGNED_IN, OK];
            script.extend([OK; 4]);
            script[3 + refused] = reply;
            script.extend([GO, OK]);
            let mut server = Server::new(&script);
            assert_eq!(send(&mut server, &draft()), Err(error), "{reply}");
            assert!(!server.commands.contains(&"DATA".into()));
            assert!(server.messages.is_empty() && server.partial.is_empty());
            let answered = !matches!(error, Error::Protocol | Error::Offline);
            let last = server.commands.last().unwrap();
            assert_eq!(last == "QUIT", answered);
            assert_eq!(server.commands.len(), 4 + refused + usize::from(answered));
        }
    }
}

#[test]
fn an_extra_reply_cannot_answer_the_next_envelope_command_or_data() {
    for index in 1..=6 {
        for extra in [OK, "550 unknown\r\n"] {
            let mut script = [HELLO, SIGNED_IN, OK, OK, OK, OK, OK, GO, OK];
            let first = script[index];
            let replies = format!("{first}{extra}");
            script[index] = &replies;
            for limit in [None, Some(1), Some(first.len())] {
                let mut server = Server::new(&script);
                server.read_limit = limit;
                assert_eq!(send(&mut server, &draft()), Err(Error::Protocol));
                assert_eq!(server.commands.len(), index + 1);
                // After a premature DATA, even QUIT could become message text.
                assert!(!server.in_message);
                assert!(server.messages.is_empty() && server.partial.is_empty());
            }
        }
    }
}

#[test]
fn a_refused_sender_or_message_sends_nothing() {
    let mut sender = Server::new(&[HELLO, SIGNED_IN, "553 5.7.1 not yours\r\n"]);
    assert_eq!(send(&mut sender, &draft()), Err(Error::Forbidden));
    assert_eq!(sender.commands, [EHLO, AUTH, MAIL, "QUIT"]);

    for (reply, error) in [
        ("554 5.5.1 no\r\n", Error::Invalid),
        ("451 4.3.0 later\r\n", Error::Server),
        // Not an invitation to send the message.
        ("250 ok\r\n", Error::Protocol),
    ] {
        let mut server = Server::new(&[HELLO, SIGNED_IN, OK, OK, OK, OK, OK, reply, OK]);
        assert_eq!(send(&mut server, &draft()), Err(error), "{reply}");
        assert!(server.messages.is_empty() && server.partial.is_empty());
    }
}

#[test]
fn the_size_limit_is_checked_before_the_envelope() {
    let mail = Submission {
        from: USER,
        to: vec!["ann@example.test"],
        size: 100,
        data: b"Hello\r\n".to_vec(),
    };
    let deliver = |size: &str| {
        let mut server = Server::new(&[OK, OK, GO, OK]);
        let hello = format!("250-mail.example.test\r\n250 {size}\r\n");
        let result = Session::new(&mut server).deliver(&hello, &mail);
        (result, server.commands)
    };
    assert_eq!(deliver("SIZE 99"), (Err(Error::TooLarge), vec![]));
    for size in ["SIZE 100", "size 0", "SIZE", "SIZE many"] {
        let (result, commands) = deliver(size);
        assert_eq!(result, Ok(()), "{size}");
        assert_eq!(commands[0], format!("{MAIL} SIZE=100"));
    }
    assert_eq!(deliver("SIZES 1").1[0], MAIL);

    // The declared size is that of the message without doubled dots.
    let draft = Draft {
        body: ".\n.".into(),
        ..draft()
    };
    let account = account();
    let mail = Submission::new(
        &account,
        &draft,
        None,
        "a@example.test",
        &DeliveryOptions::default(),
    )
    .unwrap();
    assert!(mail.data.ends_with(b"\r\n\r\n..\r\n..\r\n"));
    assert_eq!(mail.data.len(), mail.size + 2);
}

#[test]
fn after_the_final_dot_only_a_refusal_is_certain() {
    for (reply, error) in [
        ("451 4.3.0 later\r\n", Error::Server),
        ("421 closing\r\n", Error::Server),
        ("452 4.3.1 full\r\n", Error::Server),
        ("552 5.3.4 too big\r\n", Error::TooLarge),
        ("550-5.7.1 looks\r\n550 5.7.1 like spam\r\n", Error::Invalid),
        ("554 no\r\n", Error::Invalid),
        ("530 sign in\r\n", Error::Unauthorized),
        ("", Error::Ambiguous),
        ("250 ok", Error::Ambiguous),
        ("550 no", Error::Ambiguous),
        ("250 ok\n", Error::Ambiguous),
        ("250-ok\r\n", Error::Ambiguous),
        ("250-ok\r\n550 no\r\n", Error::Ambiguous),
        ("550-no\r\n250 ok\r\n", Error::Ambiguous),
        ("250 ok\r\n550 no\r\n", Error::Ambiguous),
        ("451 later\r\n250 queued\r\n", Error::Ambiguous),
        ("250 ok\r550 no\r\n", Error::Ambiguous),
        ("451 later\0queued\r\n", Error::Ambiguous),
        ("499 malformed\r\n", Error::Ambiguous),
        ("354 4.5.3 unexpected\r\n", Error::Ambiguous),
        ("250 5.1.1 unknown\r\n", Error::Ambiguous),
        ("451 2.0.0 queued\r\n", Error::Ambiguous),
        ("221 bye\r\n", Error::Ambiguous),
        ("354 go\r\n", Error::Ambiguous),
        ("5.0.0 no\r\n", Error::Ambiguous),
        ("\r\n", Error::Ambiguous),
    ] {
        for hangs_up in [false, true] {
            let mut server = Server::accepting(reply);
            // Hangs up only once the script has run out.
            server.hangs_up = hangs_up;
            assert_eq!(send(&mut server, &draft()), Err(error), "{reply:?}");
            assert_eq!(server.messages.len(), 1);
            let leaves = error != Error::Ambiguous;
            assert_eq!(server.commands.len(), 8 + usize::from(leaves));
            assert_eq!(server.commands[7], "DATA");
        }
    }
}

#[test]
fn fragmented_multiline_replies_must_agree_before_delivery_is_settled() {
    for (reply, result) in [
        ("250-2.0.0 queued\r\n250 2.0.0 done\r\n", Ok(())),
        ("250 4.5.3.1 queued\r\n", Ok(())),
        ("451-4.3.0 busy\r\n451 4.3.0 later\r\n", Err(Error::Server)),
        (
            "550-refused\r\n550 5.5.3 too many\r\n",
            Err(Error::TooLarge),
        ),
        ("250-queued\r\n250 4.3.0 later\r\n", Err(Error::Ambiguous)),
        ("451-2.0.0 queued\r\n451 later\r\n", Err(Error::Ambiguous)),
        (
            "451-4.3.0 busy\r\n451 4.5.3 full\r\n",
            Err(Error::Ambiguous),
        ),
        ("451-later\r\n451 4.3.0 busy\r", Err(Error::Ambiguous)),
    ] {
        let accepted = "251-2.1.5 forwarded\r\n251 2.1.5 ok\r\n";
        let mut server = Server::new(&[HELLO, SIGNED_IN, OK, OK, accepted, OK, OK, GO, reply]);
        server.read_limit = Some(1);
        assert_eq!(send(&mut server, &draft()), result, "{reply:?}");
        assert_eq!(server.messages.len(), 1);
        let tail = if result == Err(Error::Ambiguous) {
            &["DATA"][..]
        } else {
            &["DATA", "QUIT"][..]
        };
        assert_eq!(&server.commands[7..], tail);
    }
}

#[test]
fn after_a_failed_final_flush_only_a_single_valid_answer_settles_the_message() {
    for (reply, expected) in [
        (OK, Ok(())),
        ("451 later\r\n", Err(Error::Server)),
        ("554 no\r\n", Err(Error::Invalid)),
        ("", Err(Error::Ambiguous)),
        ("250 que", Err(Error::Ambiguous)),
        ("451 later\r\n250 queued\r\n", Err(Error::Ambiguous)),
        ("250 queued\r\n550 rejected\r\n", Err(Error::Ambiguous)),
    ] {
        let mut server = Server::accepting(reply);
        server.fail_final_flush = true;
        server.read_limit = Some(1);
        assert_eq!(send(&mut server, &draft()), expected, "{reply:?}");
        assert_eq!(server.messages.len(), 1);
        assert_eq!(&server.commands[7..], ["DATA"]);
    }
}

#[test]
fn a_broken_connection_is_uncertain_from_the_final_dot_on() {
    for (breaks_after, error, messages) in [
        ("RCPT TO:<bob", Error::Offline, 0),
        ("Subject:", Error::Offline, 0),
        ("Hello\r\n", Error::Offline, 0),
        ("Goodbye\r", Error::Offline, 0),
        // The whole text has arrived, and whether the dot follows is unknown.
        ("Goodbye\r\n", Error::Ambiguous, 0),
        ("Goodbye\r\n.", Error::Ambiguous, 0),
        ("Goodbye\r\n.\r\n", Error::Ambiguous, 1),
    ] {
        let mut server = Server::accepting("");
        server.breaks_after = Some(breaks_after);
        assert_eq!(send(&mut server, &draft()), Err(error), "{breaks_after:?}");
        assert_eq!(server.messages.len(), messages);
    }

    // The answer arrived, so a failed goodbye does not matter.
    let mut server = Server::accepting(OK);
    server.breaks_after = Some("Goodbye\r\n.\r\n");
    assert_eq!(send(&mut server, &draft()), Ok(()));
    assert_eq!(server.commands.last().unwrap(), "DATA");
}

#[test]
fn conflicting_final_replies_do_not_authorize_a_retry_or_confirm_delivery() {
    for reply in ["451 later\r\n250 queued\r\n", "250 queued\r\n550 no\r\n"] {
        for hangs_up in [false, true] {
            for chunk in [1, 2, reply.find('\n').unwrap() + 1, reply.len()] {
                let mut server = Server::accepting(reply);
                server.hangs_up = hangs_up;
                server.read_limit = Some(chunk);
                assert_eq!(send(&mut server, &draft()), Err(Error::Ambiguous));
                assert_eq!(server.messages.len(), 1);
                assert_eq!(server.commands.last().unwrap(), "DATA");
            }
        }
    }
}

#[test]
fn a_fragmented_early_reply_cannot_confirm_a_later_message() {
    for hangs_up in [false, true] {
        let early = format!("{GO}{OK}");
        let mut server = Server::new(&[HELLO, SIGNED_IN, OK, OK, OK, OK, OK, &early]);
        server.read_limit = Some(1);
        server.hangs_up = hangs_up;
        assert_eq!(send(&mut server, &draft()), Err(Error::Protocol));
        assert!(server.messages.is_empty() && server.partial.is_empty());
    }
}

#[test]
fn an_early_refusal_retains_its_reason_and_stops_before_the_dot() {
    for (reply, expected) in [
        ("421 shutdown\r\n", Error::Server),
        ("552 too large\r\n", Error::TooLarge),
    ] {
        for read_limit in [None, Some(1)] {
            let early = format!("{GO}{reply}");
            let mut server = Server::new(&[HELLO, SIGNED_IN, OK, OK, OK, OK, OK, &early]);
            server.read_limit = read_limit;
            assert_eq!(send(&mut server, &draft()), Err(expected));
            assert!(server.messages.is_empty() && server.partial.is_empty());
            assert_eq!(server.commands.last().unwrap(), "DATA");
        }
    }
}

#[test]
fn a_cancel_before_the_dot_leaves_the_submission_incomplete() {
    let mut server = Server::accepting(OK);
    server.cancel_before_dot = true;
    assert_eq!(send(&mut server, &draft()), Err(Error::Offline));
    assert!(server.messages.is_empty());
    assert!(server.partial.ends_with(b"\r\n"));
    assert_eq!(&server.commands[7..], ["DATA"]);
}

#[test]
fn a_known_close_during_data_is_safe_to_retry() {
    let mut server = Server::accepting(OK);
    server.closed_before_dot = true;
    assert_eq!(send(&mut server, &draft()), Err(Error::Offline));
    assert!(server.messages.is_empty());
    assert!(server.partial.ends_with(b"Goodbye\r\n"));
}

#[test]
fn an_early_reply_is_no_answer() {
    let early = format!("{GO}{OK}");
    let mut server = Server::new(&[HELLO, SIGNED_IN, OK, OK, OK, OK, OK, &early]);
    assert_eq!(send(&mut server, &draft()), Err(Error::Protocol));
    assert!(server.messages.is_empty() && server.partial.is_empty());

    let mut server = Server::new(&[&format!("{HELLO}{SIGNED_IN}")]);
    let result = probe(&mut server, USER, SECRET, true);
    assert_eq!(result, Err(Error::Protocol));
    assert_eq!(server.commands, [EHLO]);
}

#[test]
fn malformed_replies_end_the_conversation() {
    for greeting in [
        "220 ready\n",
        "220_ready\r\n",
        "2x0 ready\r\n",
        "22\r\n",
        "\r\n",
        "220-ready\r\n250 ready\r\n",
        "220-ready\r\nready\r\n",
        "HTTP/1.1 400 Bad Request\r\n",
    ] {
        let mut server = Server::new(&[HELLO, SIGNED_IN]).greeting(greeting);
        let result = probe(&mut server, USER, SECRET, false);
        assert_eq!(result, Err(Error::Protocol), "{greeting:?}");
        assert!(server.heard_nothing());
    }
    for greeting in ["", "220 rea", "220-ready\r\n"] {
        for hangs_up in [false, true] {
            let mut server = Server::new(&[HELLO, SIGNED_IN]).greeting(greeting);
            server.hangs_up = hangs_up;
            let result = probe(&mut server, USER, SECRET, false);
            assert_eq!(result, Err(Error::Offline), "{greeting:?}");
            assert!(server.heard_nothing());
        }
    }
    let mut bare = Server::new(&[HELLO, "235\r\n"]).greeting("220-\r\n220\r\n");
    assert_eq!(probe(&mut bare, USER, SECRET, false), Ok(()));
}

/// Repeats itself and counts what the client reads.
struct Endless(&'static [u8], usize);

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        for byte in buf.iter_mut() {
            *byte = self.0[self.1 % self.0.len()];
            self.1 += 1;
        }
        Ok(buf.len())
    }
}

impl Write for Endless {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn endless_replies_are_cut_off() {
    for text in [&b"220-more\r\n"[..], b"220 ", b"\0"] {
        let mut server = Endless(text, 0);
        assert_eq!(start_tls(&mut server), Err(Error::Protocol));
        assert_eq!(server.1 as u64, MAX_REPLY);

        let mut server = Endless(text, 0);
        let result = probe(&mut server, USER, SECRET, false);
        assert_eq!(result, Err(Error::Protocol));
        assert!(server.1 as u64 <= 2 * MAX_REPLY);
    }
}

#[test]
fn a_draft_that_fails_local_checks_is_never_sent() {
    let sample = Account {
        sample: true,
        ..account()
    };
    let other_provider = Account {
        provider: Provider::Gmail,
        ..account()
    };
    let other_account = Account {
        id: "account-2".into(),
        ..account()
    };
    let bad_sender = Account {
        email: "user@example.test> SIZE=1".into(),
        ..account()
    };
    let foreign = Message {
        account_id: "account-2".into(),
        ..Message::default()
    };
    let to = |to: &str| Draft {
        to: to.into(),
        cc: String::new(),
        bcc: String::new(),
        ..draft()
    };
    // Three fields, because each of them is limited as well.
    let list = |n: usize| {
        let all = (0..200).map(|i| format!("u{i}@field{n}.test"));
        all.collect::<Vec<_>>().join(",")
    };
    let crowd = Draft {
        cc: list(1),
        bcc: list(2),
        ..to(&list(0))
    };
    let blind = Draft {
        bcc: "x@example.test\r\nDATA".into(),
        ..draft()
    };
    for (account, draft, parent, error) in [
        (&sample, draft(), None, Error::AccountMismatch),
        (&other_provider, draft(), None, Error::AccountMismatch),
        (&other_account, draft(), None, Error::AccountMismatch),
        (&account(), draft(), Some(&foreign), Error::AccountMismatch),
        (&bad_sender, draft(), None, Error::Invalid),
        (&account(), to(""), None, Error::Invalid),
        (&account(), to("ann"), None, Error::Invalid),
        (
            &account(),
            to("ann@example.test>\r\nDATA"),
            None,
            Error::Invalid,
        ),
        (
            &account(),
            to("<ann@example.test> NOTIFY=NEVER"),
            None,
            Error::Invalid,
        ),
        (
            &account(),
            to("j\u{f6}rg@example.test"),
            None,
            Error::Invalid,
        ),
        (&account(), blind, None, Error::Invalid),
        (&account(), crowd, None, Error::TooLarge),
    ] {
        let mut server = Server::accepting(OK);
        let result = send_from(&mut server, account, &draft, parent);
        assert_eq!(result, Err(error), "{} {}", account.id, draft.to);
        assert!(server.heard_nothing());
    }
}
