use super::*;
use std::{collections::VecDeque, io};

/// An exact conversation. Each step is what one side says next.
pub enum Step {
    Server(&'static str),
    Client(&'static str),
}
pub use Step::{Client, Server as Says};

pub struct Script {
    steps: VecDeque<Step>,
    heard: Vec<u8>,
    chunk: usize,
}

impl Script {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            heard: Vec::new(),
            chunk: 7,
        }
    }
}

impl Read for &mut Script {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.steps.front_mut() {
            Some(Says(text)) => {
                let count = text.len().min(buffer.len()).min(self.chunk);
                buffer[..count].copy_from_slice(&text.as_bytes()[..count]);
                *text = &text[count..];
                if text.is_empty() {
                    self.steps.pop_front();
                }
                Ok(count)
            }
            Some(Client(text)) => panic!("the client should have said {text:?}"),
            None => Ok(0),
        }
    }
}

impl Write for &mut Script {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.heard.extend_from_slice(bytes);
        while let Some(Client(text)) = self.steps.front() {
            let Some(rest) = self.heard.strip_prefix(text.as_bytes()) else {
                assert!(
                    text.as_bytes().starts_with(&self.heard),
                    "expected {text:?}, heard {:?}",
                    String::from_utf8_lossy(&self.heard)
                );
                break;
            };
            self.heard = rest.to_vec();
            self.steps.pop_front();
        }
        let speaking = !matches!(self.steps.front(), Some(Client(_)));
        assert!(!speaking || self.heard.is_empty(), "spoke out of turn");
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn start(user: &str, secret: &str, steps: impl IntoIterator<Item = Step>) -> Result<()> {
    let mut script = Script::new(steps);
    let result = Session::start(&mut script, user, secret).map(drop);
    // After an error the rest of what the server says does not have to be read.
    let unsaid = script.steps.iter().any(|step| matches!(step, Client(_)));
    assert!(!unsaid, "the client gave up early");
    result
}

#[test]
fn starttls_forgets_the_greeting_and_requests_protected_capabilities() {
    let mut script = Script::new([
        Says("* OK [CAPABILITY IMAP4rev1 ID SASL-IR AUTH=PLAIN] ready\r\n"),
        Client("T1 STARTTLS\r\n"),
        Says("* CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN\r\n* OK waiting\r\nT1 ok Begin TLS\r\n"),
        // The verified stream has a different capability set and no second greeting.
        Client("S1 CAPABILITY\r\n"),
        Says("* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\nS1 OK done\r\n"),
        Client("S2 AUTHENTICATE PLAIN\r\n"),
        Says("+ \r\n"),
        Client("AGFkYQBwdw==\r\n"),
        Says("S2 OK [CAPABILITY IMAP4rev1] signed in\r\n"),
    ]);
    crate::standard::incoming::imap(&mut &mut script).unwrap();
    let endpoint = Endpoint::new(Incoming::Upgraded(&mut script), "imap.163.com");
    Session::start(endpoint, "ada", "pw").unwrap();
    assert!(script.steps.is_empty());
}

#[test]
fn netease_sync_identifies_only_the_product_after_sign_in() {
    for host in ["imap.163.com", "imap.126.com", "IMAP.126.COM"] {
        let mut script = Script::new([
            Says("* OK [CAPABILITY IMAP4rev1] ready\r\n"),
            Client("S1 LOGIN \"ada@example.test\" \"pw\"\r\n"),
            Says("S1 OK signed in\r\n"),
            Client("S2 CAPABILITY\r\n"),
            Says("* CAPABILITY IMAP4rev1 iD IDLE\r\nS2 OK done\r\n"),
            Client("S3 ID (\"name\" \"Spoke\")\r\n"),
            Says("* ID (\"name\" \"server\")\r\nS3 OK accepted\r\n"),
            Client("S4 LIST \"\" \"*\"\r\n"),
            Says("* LIST () \"/\" INBOX\r\nS4 OK done\r\n"),
            Client("S5 STATUS \"INBOX\" (UIDVALIDITY MESSAGES UIDNEXT UNSEEN)\r\n"),
            Says("* STATUS INBOX (UIDVALIDITY 7 MESSAGES 0 UIDNEXT 1 UNSEEN 0)\r\nS5 OK done\r\n"),
            Client("S6 LOGOUT\r\n"),
            Says("* BYE bye\r\nS6 OK done\r\n"),
        ]);
        let endpoint = Endpoint::new(Incoming::Implicit(&mut script), host);
        let (page, coverage) =
            page(endpoint, "ada@example.test", "pw", "acct", None, 10, false).unwrap();
        assert!(page.cursor.is_some() && !coverage.limited);
        assert!(script.steps.is_empty());
    }
}

#[test]
fn id_requires_the_exact_tls_host_and_a_post_login_capability_atom() {
    let advertised = "S1 OK [CAPABILITY IMAP4rev1 ID] signed in\r\n";
    for (host, reply) in [
        ("imap.example.test", advertised),
        ("imap.163.com.example.test", advertised),
        ("fakeimap.126.com", advertised),
        ("other.imap.163.com", advertised),
        ("imap.126.com.", advertised),
        (
            "imap.163.com",
            "S1 OK [CAPABILITY IMAP4rev1 IDLE X-ID \"ID\"] ID\r\n",
        ),
        ("imap.126.com", "S1 OK [CAPABILITY IMAP4rev2] ready\r\n"),
    ] {
        let mut script = Script::new([
            Says("* OK [CAPABILITY IMAP4rev1 ID] imap.163.com ready\r\n"),
            Client("S1 LOGIN \"ada@163.com\" \"pw\"\r\n"),
            Says(reply),
            Client("S2 EXAMINE \"INBOX\"\r\n"),
            Says("* 0 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nS2 OK done\r\n"),
            Client("S3 LOGOUT\r\n"),
            Says("* BYE bye\r\nS3 OK done\r\n"),
        ]);
        let endpoint = Endpoint::new(Incoming::Implicit(&mut script), host);
        probe(endpoint, "ada@163.com", "pw").unwrap();
        assert!(script.steps.is_empty());
    }
}

#[test]
fn a_refused_id_does_not_trigger_a_retry_or_block_the_inbox() {
    for reply in [
        "S2 BAD unknown\r\n",
        "S2 NO refused\r\n",
        "* ID NIL\r\nS2 OK done\r\n",
    ] {
        let mut script = Script::new([
            Says("* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready\r\n"),
            Client("S1 AUTHENTICATE PLAIN AGFkYQBwdw==\r\n"),
            Says("S1 OK [CAPABILITY IMAP4rev1 ID] signed in\r\n"),
            Client("S2 ID (\"name\" \"Spoke\")\r\n"),
            Says(reply),
            Client("S3 EXAMINE \"INBOX\"\r\n"),
            Says("* 0 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nS3 OK done\r\n"),
            Client("S4 LOGOUT\r\n"),
            Says("* BYE bye\r\nS4 OK done\r\n"),
        ]);
        let endpoint = Endpoint::new(Incoming::Implicit(&mut script), "imap.126.com");
        probe(endpoint, "ada", "pw").unwrap();
        assert!(script.steps.is_empty());
    }
}

#[test]
fn failed_login_or_broken_id_exchange_stops_before_mailbox_access() {
    for (login, error) in [(false, Error::Unauthorized), (true, Error::Protocol)] {
        let mut steps = vec![
            Says("* OK [CAPABILITY IMAP4rev1 ID] ready\r\n"),
            Client("S1 LOGIN \"ada\" \"pw\"\r\n"),
        ];
        if login {
            steps.extend([
                Says("S1 OK [CAPABILITY IMAP4rev1 ID] signed in\r\n"),
                Client("S2 ID (\"name\" \"Spoke\")\r\n"),
                Says("S9 OK wrong tag\r\n"),
            ]);
        } else {
            steps.push(Says("S1 NO [CAPABILITY IMAP4rev1 ID] denied\r\n"));
        }
        let mut script = Script::new(steps);
        let endpoint = Endpoint::new(Incoming::Implicit(&mut script), "imap.163.com");
        assert_eq!(probe(endpoint, "ada", "pw"), Err(error));
        assert!(script.steps.is_empty());
    }
}

#[test]
fn starttls_requires_a_valid_greeting_and_the_matching_tagged_success() {
    for greeting in [
        "* PREAUTH done\r\n",
        "* BYE\r\n",
        "* OKAY\r\n",
        "* OK\n",
        "* OK \0\r\n",
        "",
    ] {
        let mut script = Script::new([Says(greeting)]);
        assert!(crate::standard::incoming::imap(&mut &mut script).is_err());
    }
    for reply in [
        "T1 NO try LOGIN instead\r\n",
        "T1 BAD unavailable\r\n",
        "S1 OK ready\r\n",
        "t1 OK ready\r\n",
        "T1 OKAY\r\n",
        "T1 OK\n",
        "+ continue\r\n",
        "* BYE bye\r\nT1 OK ready\r\n",
        "* OK ready\r\n",
        "T1 OK\r\n* PREAUTH injected\r\n",
    ] {
        let mut script = Script::new([
            Says("* OK server\r\n"),
            Client("T1 STARTTLS\r\n"),
            Says(reply),
        ]);
        script.chunk = usize::MAX;
        assert!(crate::standard::incoming::imap(&mut &mut script).is_err());
    }
}

#[test]
fn a_probe_opens_the_inbox_read_only_and_signs_out() {
    let mut script = Script::new([
        Says("* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready\r\n"),
        Client("S1 AUTHENTICATE PLAIN AGFkYQBwdw==\r\n"),
        Says("* CAPABILITY IMAP4rev1 MOVE\r\nS1 OK signed in\r\n"),
        Client("S2 EXAMINE \"INBOX\"\r\n"),
        Says("* 3 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nS2 OK [READ-ONLY] done\r\n"),
        Client("S3 LOGOUT\r\n"),
        Says("* BYE see you\r\nS3 OK done\r\n"),
    ]);
    probe(&mut script, "ada", "pw").unwrap();
    assert!(script.steps.is_empty());
}

#[test]
fn credentials_wait_for_the_server_if_it_cannot_take_them_at_once() {
    let steps = [
        Says("* OK hello\r\n"),
        Client("S1 CAPABILITY\r\n"),
        Says("* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\nS1 OK done\r\n"),
        Client("S2 AUTHENTICATE PLAIN\r\n"),
        Says("+ \r\n"),
        Client("AGFkYQBww6TDnw==\r\n"),
        Says("S2 OK [CAPABILITY IMAP4rev1] signed in\r\n"),
    ];
    assert_eq!(start("ada", "päß", steps), Ok(()));
}

#[test]
fn login_is_used_only_without_plain_and_quotes_or_counts_its_arguments() {
    let steps = [
        Says("* OK [CAPABILITY IMAP4rev1] hello\r\n"),
        Client("S1 LOGIN \"ada\" \"p\\\"w\\\\\"\r\n"),
        Says("S1 OK signed in\r\n"),
        Client("S2 CAPABILITY\r\n"),
        Says("* CAPABILITY IMAP4rev1\r\nS2 OK done\r\n"),
    ];
    assert_eq!(start("ada", r#"p"w\"#, steps), Ok(()));
    let steps = [
        Says("* OK [CAPABILITY IMAP4rev1] hello\r\n"),
        Client("S1 LOGIN \"ada\" {3}\r\n"),
        Says("+\r\n"),
        Client("p\u{e9}\r\n"),
        Says("S1 OK [CAPABILITY IMAP4rev1] signed in\r\n"),
    ];
    assert_eq!(start("ada", "p\u{e9}", steps), Ok(()));
}

#[test]
fn credentials_are_never_sent_to_a_server_that_does_not_want_them() {
    for (greeting, error) in [
        (
            "* OK [CAPABILITY IMAP4rev1 LOGINDISABLED] hi\r\n",
            Error::Unsupported,
        ),
        (
            "* OK [CAPABILITY IMAP4 AUTH=PLAIN] hi\r\n",
            Error::Unsupported,
        ),
        ("* PREAUTH [CAPABILITY IMAP4rev1] hi\r\n", Error::Protocol),
        ("* BYE too many connections\r\n", Error::Server),
        ("HTTP/1.1 400 Bad Request\r\n", Error::Protocol),
        ("", Error::Offline),
    ] {
        assert_eq!(
            start("ada", "pw", [Says(greeting)]),
            Err(error),
            "{greeting}"
        );
    }
    for (user, secret) in [("", "pw"), ("ada", ""), ("a\r\nb", "pw"), ("ada", "p\0w")] {
        assert_eq!(start(user, secret, []), Err(Error::Invalid));
    }
}

#[test]
fn a_failed_sign_in_says_whether_the_password_is_to_blame() {
    for (answer, error) in [
        ("S1 NO wrong\r\n", Error::Unauthorized),
        (
            "S1 NO [AUTHENTICATIONFAILED] wrong\r\n",
            Error::Unauthorized,
        ),
        ("S1 NO [ALERT] use an app password\r\n", Error::Unauthorized),
        ("S1 NO [UNAVAILABLE] later\r\n", Error::Server),
        ("S1 NO [CONTACTADMIN] blocked\r\n", Error::Forbidden),
        (
            "S1 NO [LIMIT] slow down\r\n",
            Error::RateLimited { retry_after: 60 },
        ),
        ("S1 BAD what\r\n", Error::Protocol),
        ("* BYE going down\r\n", Error::Server),
        ("S9 OK someone else\r\n", Error::Protocol),
    ] {
        let steps = [
            Says("* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] hi\r\n"),
            Client("S1 AUTHENTICATE PLAIN AGFkYQBwdw==\r\n"),
            Says(answer),
        ];
        assert_eq!(start("ada", "pw", steps), Err(error), "{answer}");
    }
}
