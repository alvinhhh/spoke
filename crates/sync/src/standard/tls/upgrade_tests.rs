//! Loopback only. Each server generates a fresh certificate in memory.
//! Trust is local to the specific test client and never touches the OS.
use super::*;
use crate::standard::{imap, incoming, incoming::Incoming, pop3, smtp};
use rustls::{ServerConfig, ServerConnection, pki_types::PrivatePkcs8KeyDer};
use std::{io::BufRead, net::TcpListener};

mod imap_mailbox;
mod pop3_mailbox;

const HOST: &str = "inbox.example.test";
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy)]
enum Protocol {
    Imap,
    Pop3,
    Smtp,
}

impl Protocol {
    fn upgrade(self) -> Upgrade {
        match self {
            Self::Imap => incoming::imap,
            Self::Pop3 => incoming::pop3,
            Self::Smtp => smtp::start_tls,
        }
    }

    fn greeting(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Imap => (
                "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] ready\r\n",
                "T1 STARTTLS\r\n",
                "T1 OK switch\r\n",
            ),
            Self::Smtp => (
                "220 inbox.example.test\r\n",
                "STARTTLS\r\n",
                "220 switch\r\n",
            ),
            Self::Pop3 => ("+OK ready\r\n", "STLS\r\n", "+OK switch\r\n"),
        }
    }

    fn exchange(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Imap => &[
                (
                    "S1 CAPABILITY\r\n",
                    "* CAPABILITY IMAP4rev1\r\nS1 OK done\r\n",
                ),
                (
                    "S2 LOGIN \"ada\" \"pw\"\r\n",
                    "S2 OK [CAPABILITY IMAP4rev1] welcome\r\n",
                ),
                (
                    "S3 EXAMINE \"INBOX\"\r\n",
                    "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nS3 OK [READ-ONLY] done\r\n",
                ),
                ("S4 LOGOUT\r\n", "* BYE bye\r\nS4 OK done\r\n"),
            ],
            Self::Smtp => &[
                (
                    "EHLO [127.0.0.1]\r\n",
                    "250-inbox.example.test\r\n250 AUTH PLAIN\r\n",
                ),
                ("AUTH PLAIN AGFkYQBwdw==\r\n", "235 OK\r\n"),
                ("QUIT\r\n", ""),
            ],
            Self::Pop3 => &[
                ("USER ada\r\n", "+OK\r\n"),
                ("PASS pw\r\n", "+OK\r\n"),
                ("STAT\r\n", "+OK 0 0\r\n"),
                ("UIDL\r\n", "+OK\r\n.\r\n"),
                ("QUIT\r\n", "+OK bye\r\n"),
            ],
        }
    }
}

fn certificates() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec![HOST.to_owned()]).unwrap();
    let provider = config().crypto_provider().clone();
    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let client = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let key = PrivatePkcs8KeyDer::from(signing_key.serialize_der());
    let server = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key.into())
        .unwrap();
    (Arc::new(server), Arc::new(client))
}

fn accept_upgrade(
    mut stream: TcpStream,
    protocol: Protocol,
    cert: Arc<ServerConfig>,
) -> io::BufReader<StreamOwned<ServerConnection, TcpStream>> {
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
    let (hello, expected, reply) = protocol.greeting();
    stream.write_all(hello.as_bytes()).unwrap();
    if matches!(protocol, Protocol::Smtp) {
        let expected = b"EHLO [127.0.0.1]\r\n";
        let mut hello = [0; b"EHLO [127.0.0.1]\r\n".len()];
        stream.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, expected);
        stream
            .write_all(b"250-inbox.example.test\r\n250-AUTH LOGIN\r\n250 STARTTLS\r\n")
            .unwrap();
    }
    let mut command = vec![0; expected.len()];
    stream.read_exact(&mut command).unwrap();
    assert_eq!(command, expected.as_bytes());
    stream.write_all(reply.as_bytes()).unwrap();
    let encrypted = StreamOwned::new(ServerConnection::new(cert).unwrap(), stream);
    io::BufReader::new(encrypted)
}

fn serve(stream: TcpStream, protocol: Protocol, cert: Arc<ServerConfig>, accepted: bool) {
    let mut reader = accept_upgrade(stream, protocol, cert);
    if !accepted {
        no_authentication(&mut reader);
        return;
    }
    for (expected, response) in protocol.exchange() {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, *expected);
        if response.is_empty() {
            continue;
        }
        reader.get_mut().write_all(response.as_bytes()).unwrap();
        reader.get_mut().flush().unwrap();
    }
}

fn exercise(protocol: Protocol, name: &'static str, trust_test_server: bool) -> Result<()> {
    let (server, client) = certificates();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let accept = trust_test_server && name == HOST;
    let peer = std::thread::spawn(move || {
        serve(listener.accept().unwrap().0, protocol, server, accept);
    });
    let socket = Socket {
        stream,
        deadline: Instant::now() + TIMEOUT,
        budget: MAX_SESSION_BYTES,
        stop: Arc::default(),
    };
    let result = secure(
        ServerName::try_from(name).unwrap(),
        socket,
        Some(protocol.upgrade()),
        if trust_test_server { client } else { config() },
    )
    .and_then(|io| match protocol {
        Protocol::Smtp => smtp::probe(io, "ada", "pw", true),
        Protocol::Imap => imap::probe(
            imap::Endpoint::new(Incoming::Upgraded(io), name),
            "ada",
            "pw",
        ),
        Protocol::Pop3 => pop3::probe(Incoming::Upgraded(io), "ada", "pw"),
    });
    peer.join().unwrap();
    result
}

#[test]
fn required_upgrade_refusals_close_the_stream_without_a_fallback() {
    for (protocol, answer, expected) in [
        (
            Protocol::Imap,
            "T1 NO temporarily unavailable\r\n",
            Error::Server,
        ),
        (Protocol::Pop3, "-ERR try again later\r\n", Error::Server),
        (
            Protocol::Imap,
            "T1 NO [UNAVAILABLE] try later\r\n",
            Error::Server,
        ),
        (
            Protocol::Imap,
            "T1 BAD unknown command\r\n",
            Error::Unsupported,
        ),
        (Protocol::Imap, "* BYE connection limit\r\n", Error::Server),
        (
            Protocol::Pop3,
            "-ERR [SYS/TEMP] try later\r\n",
            Error::Server,
        ),
        (
            Protocol::Pop3,
            "-ERR [AUTH] use USER first\r\n",
            Error::Server,
        ),
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut server, _) = listener.accept().unwrap();
            server.set_read_timeout(Some(TIMEOUT)).unwrap();
            let (hello, command, _) = protocol.greeting();
            server.write_all(hello.as_bytes()).unwrap();
            let mut received = vec![0; command.len()];
            server.read_exact(&mut received).unwrap();
            assert_eq!(received, command.as_bytes());
            server.write_all(answer.as_bytes()).unwrap();
            // No credential, plaintext retry or TLS client hello.
            assert_eq!(server.read(&mut [0; 1]).unwrap(), 0);
        });
        let socket = Socket {
            stream,
            deadline: Instant::now() + TIMEOUT,
            budget: MAX_SESSION_BYTES,
            stop: Arc::default(),
        };
        let result = secure(
            ServerName::try_from(HOST).unwrap(),
            socket,
            Some(protocol.upgrade()),
            config(),
        );
        assert_eq!(result.err(), Some(expected));
        peer.join().unwrap();
    }
}

#[derive(PartialEq, Eq)]
enum CancelAt {
    Never,
    BeforeBody,
    AfterDot,
}

fn submit_over_tls(data: &str, replies: &'static [&'static str]) -> Result<()> {
    submit_with_cancel(data, replies, CancelAt::Never)
}

/// One verified loopback SMTP connection per outcome. Build the two answers
/// as separate TLS records before writing the short flight to the socket.
fn submit_with_cancel(
    data: &str,
    replies: &'static [&'static str],
    cancel: CancelAt,
) -> Result<()> {
    use spoke_model::{Account, Draft, Provider};
    let (server, client) = certificates();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let data = data.to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let interrupt = stop.clone();
    let peer = std::thread::spawn(move || {
        let mut server = accept_upgrade(listener.accept().unwrap().0, Protocol::Smtp, server);
        let mut commands = Protocol::Smtp.exchange()[..2].to_vec();
        commands.extend([
            ("MAIL FROM:<ada@example.test>\r\n", "250 ok\r\n"),
            ("RCPT TO:<ben@example.test>\r\n", "250 ok\r\n"),
            ("DATA\r\n", data.as_str()),
        ]);
        for (command, answer) in commands {
            let mut line = String::new();
            server.read_line(&mut line).unwrap();
            assert_eq!(line, command);
            if command == "DATA\r\n" && cancel == CancelAt::BeforeBody {
                interrupt.store(true, Ordering::Release);
            }
            server.get_mut().write_all(answer.as_bytes()).unwrap();
            server.get_mut().flush().unwrap();
        }
        if data.contains("421") || cancel == CancelAt::BeforeBody {
            no_authentication(&mut server);
            return;
        }
        for _ in 0..100 {
            let mut line = String::new();
            assert_ne!(server.read_line(&mut line).unwrap(), 0);
            if line == ".\r\n" {
                if cancel == CancelAt::AfterDot {
                    interrupt.store(true, Ordering::Release);
                }
                let socket = server.get_mut();
                let mut flight = Vec::new();
                for reply in replies {
                    socket.conn.writer().write_all(reply.as_bytes()).unwrap();
                    while socket.conn.wants_write() {
                        socket.conn.write_tls(&mut flight).unwrap();
                    }
                }
                socket.sock.write_all(&flight).unwrap();
                // Drop without waiting for QUIT or sending close_notify.
                return;
            }
        }
        panic!("message did not end");
    });
    let socket = Socket {
        stream,
        deadline: Instant::now() + TIMEOUT,
        budget: MAX_SESSION_BYTES,
        stop,
    };
    let wire = secure(
        ServerName::try_from(HOST).unwrap(),
        socket,
        Some(Protocol::Smtp.upgrade()),
        client,
    )?;
    let account = Account {
        id: "work".into(),
        name: "Ada".into(),
        email: "ada@example.test".into(),
        aliases: vec![],
        provider: Provider::Imap,
        sample: false,
        signature: String::new(),
    };
    let draft = Draft {
        account_id: account.id.clone(),
        to: "ben@example.test".into(),
        subject: "Quote".into(),
        body: "Yes".into(),
        ..Draft::default()
    };
    let result = smtp::submit(
        wire,
        "ada",
        "pw",
        true,
        &account,
        &draft,
        None,
        "one@example.test",
        &crate::DeliveryOptions::default(),
    );
    peer.join().unwrap();
    result
}

#[test]
fn smtp_cancellation_before_the_body_leaves_the_message_unsent() {
    assert_eq!(
        submit_with_cancel("354 go\r\n", &[], CancelAt::BeforeBody),
        Err(Error::Offline)
    );
}

#[test]
fn smtp_cancellation_after_the_dot_keeps_the_server_answer() {
    let go = "354 go\r\n";
    assert_eq!(
        submit_with_cancel(go, &["250 queued\r\n"], CancelAt::AfterDot),
        Ok(())
    );
    assert_eq!(
        submit_with_cancel(go, &["451 later\r\n"], CancelAt::AfterDot),
        Err(Error::Server)
    );
    assert_eq!(
        submit_with_cancel(go, &[], CancelAt::AfterDot),
        Err(Error::Ambiguous)
    );
    assert_eq!(
        submit_with_cancel(go, &["451 later\r\n", "250 queued\r\n"], CancelAt::AfterDot),
        Err(Error::Ambiguous)
    );
}

#[test]
fn smtp_does_not_retry_conflicting_answers_across_records_or_an_unanswered_dot() {
    let go = "354 go\r\n";
    assert_eq!(
        submit_over_tls(go, &["451 later\r\n", "250 queued\r\n"]),
        Err(Error::Ambiguous)
    );
    assert_eq!(submit_over_tls(go, &[]), Err(Error::Ambiguous));
    assert_eq!(submit_over_tls(go, &["250 done\r\n"]), Ok(()));
    assert_eq!(submit_over_tls(go, &["451 later\r\n"]), Err(Error::Server));
    assert_eq!(
        submit_over_tls("354 go\r\n421 closing\r\n", &[]),
        Err(Error::Server)
    );
}

#[test]
fn pending_mail_checks_decrypted_bytes_and_separate_tls_records_without_waiting() {
    let (server, client) = certificates();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = std::thread::spawn(move || {
        let mut server = accept_upgrade(listener.accept().unwrap().0, Protocol::Smtp, server);
        let mut command = String::new();
        server.read_line(&mut command).unwrap();
        assert_eq!(command, "DATA\r\n");
        server.get_mut().write_all(b"354 go\r\n").unwrap();
        server.get_mut().flush().unwrap();
        command.clear();
        server.read_line(&mut command).unwrap();
        assert_eq!(command, "line\r\n");
        server.get_mut().write_all(b"250 early\r\n").unwrap();
        server.get_mut().flush().unwrap();
        server.get_mut().conn.send_close_notify();
        server.get_mut().flush().unwrap();
    });
    let socket = Socket {
        stream,
        deadline: Instant::now() + TIMEOUT,
        budget: MAX_SESSION_BYTES,
        stop: Arc::default(),
    };
    let mut client = secure(
        ServerName::try_from(HOST).unwrap(),
        socket,
        Some(Protocol::Smtp.upgrade()),
        client,
    )
    .unwrap();
    client.write_all(b"DATA\r\n").unwrap();
    client.flush().unwrap();
    let mut line = [0; 8];
    client.read_exact(&mut line).unwrap();
    assert_eq!(&line, b"354 go\r\n");
    // The server is waiting for our next line. This must not block.
    assert_eq!(read_state(&mut client).unwrap(), ReadState::Idle);
    client.write_all(b"line\r\n").unwrap();
    client.flush().unwrap();
    peer.join().unwrap();
    // No intervening plaintext read. Wait for the loopback packet to reach
    // the socket rather than depending on a particular thread schedule.
    client.sock.stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    assert!(client.sock.stream.peek(&mut [0; 1]).unwrap() > 0);
    let before = client.sock.budget;
    assert_eq!(read_state(&mut client).unwrap(), ReadState::Pending);
    assert!(client.sock.budget < before);
    assert_eq!(read_state(&mut client).unwrap(), ReadState::Pending);
    let mut extra = [0; 11];
    client.read_exact(&mut extra).unwrap();
    assert_eq!(&extra, b"250 early\r\n");
    assert_eq!(read_state(&mut client).unwrap(), ReadState::Closed);
}

#[test]
fn mail_servers_receive_sign_in_only_inside_verified_tls() {
    for protocol in [Protocol::Imap, Protocol::Pop3, Protocol::Smtp] {
        assert_eq!(exercise(protocol, HOST, true), Ok(()));
    }
}

#[test]
fn an_untrusted_issuer_or_wrong_server_name_stops_before_sign_in() {
    for protocol in [Protocol::Imap, Protocol::Pop3, Protocol::Smtp] {
        assert_eq!(exercise(protocol, HOST, false), Err(Error::Certificate));
        assert_eq!(
            exercise(protocol, "other.example.test", true),
            Err(Error::Certificate)
        );
    }
}

fn no_authentication(reader: &mut impl Read) {
    match reader.read(&mut [0; 1]) {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
            ) => {}
        other => panic!("expected the connection to close before sign-in, got {other:?}"),
    }
}

#[test]
fn cancelling_an_outstanding_capability_request_suppresses_authentication() {
    for protocol in [Protocol::Imap, Protocol::Smtp] {
        let (server, client) = certificates();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let peer = std::thread::spawn(move || {
            let mut reader = accept_upgrade(listener.accept().unwrap().0, protocol, server);
            let (command, reply) = protocol.exchange()[0];
            let mut received = String::new();
            reader.read_line(&mut received).unwrap();
            assert_eq!(received, command);
            cancel.store(true, Ordering::Release);
            // A server can answer just as the user closes the dialog.
            // The client may already have closed the transport.
            let _ = reader.get_mut().write_all(reply.as_bytes());
            let _ = reader.get_mut().flush();
            no_authentication(&mut reader);
        });
        let socket = Socket {
            stream,
            stop,
            deadline: Instant::now() + TIMEOUT,
            budget: MAX_SESSION_BYTES,
        };
        let io = secure(
            ServerName::try_from(HOST).unwrap(),
            socket,
            Some(protocol.upgrade()),
            client,
        )
        .unwrap();
        let result = match protocol {
            Protocol::Imap => imap::probe(
                imap::Endpoint::new(Incoming::Upgraded(io), HOST),
                "ada",
                "pw",
            ),
            Protocol::Smtp => smtp::probe(io, "ada", "pw", true),
            Protocol::Pop3 => unreachable!(),
        };
        assert!(result.is_err());
        peer.join().unwrap();
    }
}
