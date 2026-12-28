//! Retrieves an inbox over real loopback TLS, then resumes from its cursor.
use super::*;
use spoke_model::Page;

type Script = Vec<(&'static str, String)>;

/// Several TLS records long, with a line that would end the command outside a literal.
fn mime(id: &str, subject: &str) -> String {
    format!(
        "From: Ben <ben@example.test>\r\nTo: ada@example.test\r\nSubject: {subject}\r\n\
         Message-ID: <{id}@example.test>\r\nContent-Type: text/plain\r\n\r\n\
         S8 OK not a reply\r\n{}The end of {id}\r\n",
        "A synthetic line.\r\n".repeat(2500)
    )
}

/// Plays one session, with implicit TLS or STARTTLS, and requests one page from it.
fn receive(start_tls: bool, cursor: Option<&str>, script: Script) -> Page {
    let (server, client) = certificates();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = std::thread::spawn(move || {
        let stream = listener.accept().unwrap().0;
        let mut reader = if start_tls {
            accept_upgrade(stream, Protocol::Imap, server)
        } else {
            stream.set_read_timeout(Some(TIMEOUT)).unwrap();
            stream.set_write_timeout(Some(TIMEOUT)).unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(server).unwrap(), stream);
            tls.write_all(b"* OK ready\r\n").unwrap();
            io::BufReader::new(tls)
        };
        for (n, (command, reply)) in script.iter().enumerate() {
            let tag = format!("S{}", n + 1);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, format!("{tag} {command}\r\n"));
            let reply = format!("{reply}{tag} OK done\r\n");
            reader.get_mut().write_all(reply.as_bytes()).unwrap();
            reader.get_mut().flush().unwrap();
        }
    });
    let socket = Socket {
        stream,
        deadline: Instant::now() + TIMEOUT,
        budget: MAX_SESSION_BYTES,
        stop: Arc::default(),
    };
    let upgrade = start_tls.then(|| Protocol::Imap.upgrade());
    let result =
        secure(ServerName::try_from(HOST).unwrap(), socket, upgrade, client).and_then(|io| {
            let io = if start_tls {
                Incoming::Upgraded(io)
            } else {
                Incoming::Implicit(io)
            };
            let io = imap::Endpoint::new(io, HOST);
            imap::page(io, "ada", "pw", "work", cursor, 20, false)
        });
    // A failed expectation on the server explains more than the client's error.
    peer.join().unwrap();
    let (page, coverage) = result.unwrap();
    assert!(!coverage.limited);
    page
}

/// Everything up to the open inbox, which has `count` messages, the last with UID `last`.
fn opening(count: u32, last: u32, modseq: u32) -> Script {
    let next = last + 1;
    let caps = "* CAPABILITY IMAP4rev1 CONDSTORE\r\n";
    vec![
        ("CAPABILITY", caps.into()),
        ("LOGIN \"ada\" \"pw\"", String::new()),
        ("CAPABILITY", caps.into()),
        ("LIST \"\" \"*\"", "* LIST () \"/\" INBOX\r\n".into()),
        (
            "STATUS \"INBOX\" (UIDVALIDITY MESSAGES UIDNEXT UNSEEN HIGHESTMODSEQ)",
            format!(
                "* STATUS INBOX (UIDVALIDITY 7 MESSAGES {count} UIDNEXT {next} UNSEEN 1 \
                 HIGHESTMODSEQ {modseq})\r\n"
            ),
        ),
        (
            "EXAMINE \"INBOX\"",
            format!(
                "* {count} EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\n* OK [UIDNEXT {next}] next\r\n\
                 * OK [HIGHESTMODSEQ {modseq}] changes\r\n"
            ),
        ),
    ]
}

fn details(n: u32, uid: u32, flags: &str, raw: &str) -> String {
    format!(
        "* {n} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"01-Jan-2026 00:00:00 +0000\" \
         RFC822.SIZE {})\r\n",
        raw.len()
    )
}

fn content(n: u32, uid: u32, raw: &str) -> String {
    format!(
        "* {n} FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n",
        raw.len()
    )
}

#[test]
fn inbox_mail_arrives_over_tls_and_the_next_connection_fetches_only_new_mail() {
    for start_tls in [false, true] {
        let raw = mime("one", "Quote");
        let mut script = opening(1, 3, 5);
        script.extend([
            ("UID SEARCH UID 1:*", "* SEARCH 3\r\n".into()),
            (
                "UID FETCH 3 (UID FLAGS INTERNALDATE RFC822.SIZE)",
                details(1, 3, "\\Seen \\Flagged", &raw),
            ),
            ("UID FETCH 3 (UID BODY.PEEK[])", content(1, 3, &raw)),
            ("LOGOUT", "* BYE bye\r\n".into()),
        ]);
        let first = receive(start_tls, None, script);
        assert_eq!((first.messages.len(), first.next), (1, None));
        let old = &first.messages[0];
        assert_eq!(
            (old.account_id.as_str(), old.folder.as_str()),
            ("work", "inbox")
        );
        assert_eq!(old.from, "ben@example.test");
        assert_eq!(old.subject, "Quote");
        assert!(old.body.starts_with("S8 OK not a reply"));
        assert!(old.body.trim_end().ends_with("The end of one"));
        assert!(!old.unread && old.starred);

        // The script has no request for the content of the old message.
        let raw = mime("two", "Reply");
        let mut script = opening(2, 4, 9);
        script.extend([
            ("UID SEARCH UID 4:*", "* SEARCH 4\r\n".into()),
            ("UID FETCH 3:3 (UID FLAGS) (CHANGEDSINCE 5)", String::new()),
            (
                "UID FETCH 4 (UID FLAGS INTERNALDATE RFC822.SIZE)",
                details(2, 4, "", &raw),
            ),
            ("UID FETCH 4 (UID BODY.PEEK[])", content(2, 4, &raw)),
            ("LOGOUT", "* BYE bye\r\n".into()),
        ]);
        let second = receive(start_tls, first.cursor.as_deref(), script);
        assert_eq!((second.messages.len(), second.next), (1, None));
        assert!(second.removed.is_empty() && second.cursor.is_some());
        let new = &second.messages[0];
        assert_ne!(new.id, old.id);
        assert_eq!(new.subject, "Reply");
        assert!(new.body.trim_end().ends_with("The end of two"));
        assert!(new.unread && !new.starred);
    }
}
