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
