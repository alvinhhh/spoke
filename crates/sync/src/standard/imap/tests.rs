//! Whole syncs against a server in memory, and exact conversations for the rest.
//! Nothing here opens a socket or uses a real account.
mod changes;
mod pagination;
mod server;
mod signin;
mod syncing;
mod wiring;

use super::{content::Place, *};
use crate::body_unavailable;
use server::{BASIC, Connection, Folder, MODERN, SECOND, Server, Shared, Trouble};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

fn shared(caps: &str) -> Shared {
    Rc::new(RefCell::new(Server::new(caps)))
}

fn id(name: &str, validity: u32, uid: u32) -> String {
    let name = name.into();
    Place {
        name,
        validity,
        uid,
    }
    .id()
}

/// A stream that must not be used.
struct Untouched;

impl Read for Untouched {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("nothing may be read");
    }
}

impl Write for Untouched {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        panic!("nothing may be written");
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How often tests with many similar cases repeat. Set `IMAP_SEEDS` for a longer run.
fn seeds() -> usize {
    std::env::var("IMAP_SEEDS").map_or(8, |n| n.parse().unwrap())
}

/// Repeatable numbers, so that a failure can be looked at again.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

/// Nothing that this client sends may delete mail, not even as a side effect.
fn assert_harmless(server: &Shared) {
    for command in &server.borrow().log {
        let upper = command.to_ascii_uppercase();
        let words: Vec<&str> = upper.split([' ', '(', ')']).collect();
        for word in [
            "EXPUNGE", "DELETE", "CLOSE", "COPY", "APPEND", "CREATE", "RENAME",
        ] {
            assert!(!words.contains(&word), "{command}");
        }
        assert!(!upper.contains("FLAGS (\\DELETED"), "{command}");
        assert!(!upper.contains("BODY["), "{command}");
    }
}

/// Stores pages the way the caller does.
#[derive(Clone, Default)]
struct Store {
    mail: BTreeMap<String, Message>,
    cursor: Option<String>,
    done: bool,
    /// Messages received so far, counting repeated ones.
    received: usize,
}

impl Store {
    fn apply(&mut self, page: Page) {
        for id in &page.removed {
            assert!(page.messages.iter().all(|m| &m.id != id), "{id}");
            self.mail.remove(id);
        }
        self.received += page.messages.len();
        for message in page.messages {
            assert_eq!(message.account_id, "acct");
            self.mail.insert(message.id.clone(), message);
        }
        assert!(page.next.is_some() != page.cursor.is_some());
        // The caller takes a repeated position for a sync that is stuck.
        assert!(page.next.is_none() || page.next != self.cursor);
        self.done = page.cursor.is_some();
        self.cursor = page.next.or(page.cursor);
    }

    fn call(&mut self, io: Connection, limit: u16, skip: bool) -> Result<(Vec<String>, Coverage)> {
        let (page, coverage) = page(io, "ada", "pw", "acct", self.cursor.as_deref(), limit, skip)?;
        let ids: Vec<String> = page.messages.iter().map(|m| m.id.clone()).collect();
        assert!(ids.len() <= limit.into());
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
        self.apply(page);
        Ok((ids, coverage))
    }

    /// Calls until everything was returned, and returns the number of calls.
    fn sync(&mut self, server: &Shared, limit: u16) -> usize {
        for calls in 1..500 {
            self.call(Connection::new(server), limit, false).unwrap();
            if self.done {
                return calls;
            }
        }
        panic!("the sync never ends");
    }

    /// Syncs often enough to notice every change, even if the server does not number
    /// them and only one folder is compared each time.
    fn settle(&mut self, server: &Shared) {
        let folders = server.borrow().folders.len();
        let numbered = server.borrow().has("CONDSTORE");
        for _ in 0..if numbered { 1 } else { folders + 1 } {
            self.sync(server, 100);
        }
    }

    fn subjects(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.mail.values().map(|m| m.subject.as_str()).collect();
        out.sort_unstable();
        out
    }
}

type State = (String, String, String, bool, bool, Vec<String>);

/// The mail on the server, in the form in which the client should have it.
fn expected(server: &Shared) -> BTreeMap<String, State> {
    let server = server.borrow();
    let mut out = BTreeMap::new();
    for folder in &server.folders {
        let title = match folder.name.as_str() {
            "INBOX" | "Sent" | "Archive" | "Trash" => folder.name.to_lowercase(),
            other => other.into(),
        };
        for mail in folder.mail.iter().filter(|m| !m.has("\\Deleted")) {
            let parsed = crate::parse_mime(&mail.raw).unwrap();
            let labels = mail.flags.iter().filter(|f| !f.starts_with('\\'));
            let state = (
                title.clone(),
                parsed.subject,
                parsed.body,
                !mail.has("\\Seen"),
                mail.has("\\Flagged"),
                labels.cloned().collect(),
            );
            out.insert(id(&folder.name, folder.validity, mail.uid), state);
        }
    }
    out
}

fn assert_same(store: &Store, server: &Shared) {
    let mail = store.mail.iter();
    let actual: BTreeMap<String, State> = mail
        .map(|(id, m)| {
            let state = (
                m.folder.clone(),
                m.subject.clone(),
                m.body.clone(),
                m.unread,
                m.starred,
                m.labels.clone(),
            );
            (id.clone(), state)
        })
        .collect();
    let expected = expected(server);
    let wrong = actual
        .iter()
        .filter(|(id, state)| expected.get(*id) != Some(state));
    let missing = expected.iter().filter(|(id, _)| !actual.contains_key(*id));
    let (wrong, missing): (Vec<_>, Vec<_>) = (wrong.collect(), missing.collect());
    assert!(
        wrong.is_empty() && missing.is_empty(),
        "wrong or left over: {wrong:?}, missing: {missing:?}"
    );
}
