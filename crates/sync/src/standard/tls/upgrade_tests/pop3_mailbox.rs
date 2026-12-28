use super::*;

#[test]
fn reconnect_skips_known_uidls_even_when_message_numbers_change() {
    let (server, client) = certificates();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let poll = |cursor: Option<&str>, commands: &'static [(&str, &str)]| {
        let stream = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        let peer = loop {
            match listener.accept() {
                Ok((peer, _)) => break peer,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("POP3 accept failed: {e}"),
            }
        };
        peer.set_nonblocking(false).unwrap();
        let cert = server.clone();
        let worker = std::thread::spawn(move || {
            let mut reader = accept_upgrade(peer, Protocol::Pop3, cert);
            let login = &Protocol::Pop3.exchange()[..2];
            for &(command, reply) in login.iter().chain(commands) {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, command);
                reader.get_mut().write_all(reply.as_bytes()).unwrap();
                reader.get_mut().flush().unwrap();
            }
            // After RETR even QUIT could commit a server-side deletion.
            no_authentication(&mut reader);
        });
        let socket = Socket {
            stream,
            deadline,
            budget: MAX_SESSION_BYTES,
            stop: Arc::default(),
        };
        let wire = secure(
            ServerName::try_from(HOST).unwrap(),
            socket,
            Some(incoming::pop3),
            client.clone(),
        )
        .unwrap();
        let result = pop3::page(Incoming::Upgraded(wire), "ada", "pw", "work", cursor, 10);
        worker.join().unwrap();
        let (page, coverage) = result.unwrap();
        assert!(coverage.is_complete() && page.removed.is_empty());
        assert!(page.next.is_none() && page.cursor.is_some());
        page
    };

    let first = poll(
        None,
        &[
            ("STAT\r\n", "+OK 1 45\r\n"),
            ("UIDL\r\n", "+OK\r\n1 alpha\r\n.\r\n"),
            ("LIST\r\n", "+OK\r\n1 45\r\n.\r\n"),
            (
                "RETR 1\r\n",
                "+OK\r\nFrom: ada@example.test\r\nSubject: One\r\n\r\nOne\r\n.\r\n",
            ),
        ],
    );
    assert_eq!(first.messages.len(), 1);
    assert_eq!(first.messages[0].subject, "One");
    assert_eq!(first.messages[0].body, "One\n");

    const LISTING: (&str, &str) = ("UIDL\r\n", "+OK\r\n1 beta\r\n2 alpha\r\n.\r\n");
    let resumed = poll(
        first.cursor.as_deref(),
        &[
            ("STAT\r\n", "+OK 2 91\r\n"),
            LISTING,
            ("LIST\r\n", "+OK\r\n1 46\r\n2 45\r\n.\r\n"),
            (
                "RETR 1\r\n",
                "+OK\r\nFrom: ada@example.test\r\nSubject: Two\r\n\r\n..Two\r\n.\r\n",
            ),
        ],
    );
    assert_eq!(resumed.messages.len(), 1);
    assert_ne!(resumed.messages[0].id, first.messages[0].id);
    assert_eq!(resumed.messages[0].subject, "Two");
    assert_eq!(resumed.messages[0].body, ".Two\n");

    let idle = poll(
        resumed.cursor.as_deref(),
        &[
            ("STAT\r\n", "+OK 2 91\r\n"),
            LISTING,
            ("QUIT\r\n", "+OK bye\r\n"),
        ],
    );
    assert!(idle.messages.is_empty());
    assert_eq!(idle.cursor, resumed.cursor);
}
