//! Read committed inbox data without waiting for a sync page to finish.
//! The two lanes share neither connections nor cancellation handlers. In
//! particular, an expensive full-text search can't block opening a thread.
use super::*;
use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool};

type Mailboxes = BTreeMap<String, Mailbox>;

#[derive(Clone)]
pub struct InboxReaders(Arc<Connections>);

struct Connections {
    pages: Mutex<Mailboxes>,
    threads: Mutex<Mailboxes>,
    // A clone may outlive Store. Don't let another process recover a database
    // while we still hold a connection to its previous generation.
    _owner: Arc<Owner>,
}

pub struct InboxRead<'a> {
    boxes: MutexGuard<'a, Mailboxes>,
}

pub struct Matches {
    pub rows: Vec<Row>,
    pub incomplete: bool,
    pub offline: bool,
}

impl Store {
    /// Only interactive clients need the extra database handles. Keep the
    /// handles out of recovery, schema upgrades and headless store tools.
    pub fn inbox_readers(&mut self) -> Result<InboxReaders> {
        if let Some(readers) = &self.readers {
            return Ok(readers.clone());
        }
        let readers = InboxReaders(Arc::new(Connections {
            pages: Mutex::default(),
            threads: Mutex::default(),
            _owner: self._owner.clone(),
        }));
        {
            let mut slots = readers.update()?;
            let mut lookup = self
                .catalog
                .prepare("SELECT secret FROM accounts WHERE id=?1 AND generation=?2")?;
            for (id, m) in &self.boxes {
                let key = Zeroizing::new(
                    lookup.query_row(params![id, m.generation], |r| r.get::<_, Vec<u8>>(0))?,
                );
                slots.insert(read_pair(
                    &self.path(&m.generation)?,
                    &key,
                    &m.account,
                    &m.generation,
                )?);
            }
        }
        self.readers = Some(readers.clone());
        Ok(readers)
    }
}

pub(super) fn read_pair(
    path: &Path,
    key: &[u8],
    account: &Account,
    generation: &str,
) -> Result<[Mailbox; 2]> {
    let open = || -> Result<Mailbox> {
        let db = connect(path, key, true)?;
        // The queries use only id and sample. Don't retain a second copy of
        // the profile, aliases or signature after an edit.
        let account = Account {
            id: account.id.clone(),
            sample: account.sample,
            provider: account.provider,
            email: String::new(),
            name: String::new(),
            signature: String::new(),
            aliases: vec![],
        };
        Ok(Mailbox {
            db,
            account,
            generation: generation.to_owned(),
        })
    };
    Ok([open()?, open()?])
}

impl InboxReaders {
    pub fn pages(&self) -> Result<InboxRead<'_>> {
        Ok(InboxRead {
            boxes: self.0.pages.lock().map_err(|_| Error::Storage)?,
        })
    }

    pub fn threads(&self) -> Result<InboxRead<'_>> {
        Ok(InboxRead {
            boxes: self.0.threads.lock().map_err(|_| Error::Storage)?,
        })
    }

    // Only registration and removal take both locks, always in this order.
    // Queries never take a writer lock. Removal drains reads before the
    // catalog commit and closes every handle before deleting a mailbox.
    pub(super) fn update(&self) -> Result<Update<'_>> {
        Ok(Update(self.pages()?, self.threads()?))
    }
}

pub(super) struct Update<'a>(InboxRead<'a>, InboxRead<'a>);

impl Update<'_> {
    pub(super) fn insert(&mut self, [page, thread]: [Mailbox; 2]) {
        self.0.boxes.insert(page.account.id.clone(), page);
        self.1.boxes.insert(thread.account.id.clone(), thread);
    }
    pub(super) fn remove(&mut self, id: &str) {
        self.0.boxes.remove(id);
        self.1.boxes.remove(id);
    }
}

impl InboxRead<'_> {
    fn mailbox(&self, id: &str) -> Result<&Mailbox> {
        self.boxes.get(id).ok_or(Error::WrongAccount)
    }

    pub fn thread(&self, id: &str, thread: &str) -> Result<Vec<ReaderMessage>> {
        let m = self.mailbox(id)?;
        // Payloads and file versions must describe the very same messages.
        let tx = m.db.unchecked_transaction()?;
        let messages = m.reader_thread(thread)?;
        tx.commit()?;
        Ok(messages)
    }

    pub fn reply_source(
        &self,
        id: &str,
        thread: &str,
        draft: &str,
    ) -> Result<(ReaderMessage, u32, u32)> {
        self.mailbox(id)?.reader_reply_source(thread, draft)
    }

    pub fn reply_conversation(
        &self,
        id: &str,
        thread: &str,
        draft: &str,
        before: Option<&str>,
    ) -> Result<(Vec<ReaderMessage>, bool)> {
        self.mailbox(id)?.reply_conversation(thread, draft, before)
    }

    pub fn list(
        &self,
        id: Option<&str>,
        view: View,
        query: &str,
        clock: i64,
        limit: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<Matches> {
        let mut matches = Matches {
            rows: vec![],
            incomplete: false,
            offline: false,
        };
        let mut append = |m: &Mailbox| -> Result<()> {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            // Keep coverage flags, remote continuation and search results
            // together. Release the snapshot before reading the next account.
            let tx = m.db.unchecked_transaction()?;
            let (partial, disconnected) = m.status()?;
            matches.incomplete |= partial;
            matches.offline |= disconnected;
            if !query.trim().is_empty()
                && let Some(search) = m.get::<serde_json::Value>("remoteSearch")?
                && search["query"].as_str() == Some(query)
            {
                // The provider page and this cursor commit together. Older
                // caches kept the coverage bit in a separate setting.
                let limited = match search["limited"].as_bool() {
                    Some(limited) => limited,
                    None => m.get::<bool>("searchLimited")?.unwrap_or(true),
                };
                matches.incomplete |= limited || !search["next"].is_null();
            }
            matches
                .rows
                .extend(m.list(view, query, clock, limit, cancel.clone())?);
            tx.commit()?;
            Ok(())
        };
        if let Some(id) = id {
            append(self.mailbox(id)?)?;
        } else {
            for m in self.boxes.values() {
                append(m)?;
            }
        }
        Ok(matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &tempfile::TempDir) -> Store {
        let mut store = Store::open(dir.path(), &[13; 32]).unwrap();
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        let account = accounts.into_iter().find(|a| a.id == "work").unwrap();
        store.register(account).unwrap();
        store
    }

    #[test]
    fn encrypted_views_see_committed_data_and_cannot_mutate_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(&dir);
        let readers = store.inbox_readers().unwrap();
        let writer = store.mailbox("work").unwrap();
        writer.set("marker", &1).unwrap();
        let pages = readers.pages().unwrap();
        let threads = readers.threads().unwrap();
        let page = pages.mailbox("work").unwrap();
        let thread = threads.mailbox("work").unwrap();
        for m in [page, thread] {
            assert_eq!(m.generation, writer.generation);
            assert_eq!(m.get::<i64>("marker").unwrap(), Some(1));
            assert!(m.db.is_readonly(rusqlite::MAIN_DB).unwrap());
            assert!(m.set("marker", &12).is_err());
        }

        let write = writer.db.unchecked_transaction().unwrap();
        writer.set("marker", &2).unwrap();
        let snapshot = page.db.unchecked_transaction().unwrap();
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(1));
        assert_eq!(thread.get::<i64>("marker").unwrap(), Some(1));
        write.commit().unwrap();
        assert_eq!(thread.get::<i64>("marker").unwrap(), Some(2));
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(1));
        snapshot.commit().unwrap();
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(2));
    }

    #[test]
    fn readers_hold_ownership_and_reopen_after_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = store(&dir);
        let readers = app.inbox_readers().unwrap();
        app.mailbox("work").unwrap().set("marker", &7).unwrap();
        drop(app);
        assert!(Store::open(dir.path(), &[13; 32]).is_err());
        drop(readers);
        let mut app = Store::open(dir.path(), &[13; 32]).unwrap();
        let readers = app.inbox_readers().unwrap();
        assert_eq!(
            readers
                .pages()
                .unwrap()
                .mailbox("work")
                .unwrap()
                .get::<i64>("marker")
                .unwrap(),
            Some(7)
        );
        let path = app.path(&app.mailbox("work").unwrap().generation).unwrap();
        app.remove("work", false).unwrap();
        assert!(!path.exists());
        assert!(matches!(
            readers.threads().unwrap().mailbox("work"),
            Err(Error::WrongAccount)
        ));
    }
}
