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
    pub more: bool,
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
            #[cfg(any(windows, test))]
            checkpoints: None,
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
        page: std::ops::Range<usize>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Matches> {
        let mut matches = Matches {
            rows: vec![],
            more: false,
            incomplete: false,
            offline: false,
        };
        let filter = Filter::for_query(query)?;
        let limit = page
            .end
            .checked_add(1)
            .filter(|&n| n <= i64::MAX as usize && page.start <= page.end)
            .ok_or(Error::Invalid)?;
        let accounts = match id {
            Some(id) => vec![self.mailbox(id)?],
            None => self.boxes.values().collect(),
        };
        let mut snapshots = Vec::new();
        for &m in &accounts {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            // Hold each search snapshot through the global merge. The
            // message behind a match can change while another account loads.
            let tx = m.db.unchecked_transaction()?;
            let (partial, disconnected) = m.status()?;
            matches.incomplete |= partial;
            matches.offline |= disconnected;
            let mut rows = m.list_filtered(view, filter.as_ref(), clock, limit, cancel.clone())?;
            if let Some(filter) = &filter
                && let Some(search) = m.get::<serde_json::Value>("remoteSearch")?
                && search["query"].as_str() == Some(query)
            {
                // The provider page and this cursor commit together. Older
                // caches kept the coverage bit in a separate setting.
                let limited = match search["limited"].as_bool() {
                    Some(limited) => limited,
                    None => m.get::<bool>("searchLimited")?.unwrap_or(true),
                };
                matches.incomplete |= limited
                    || !search["next"].is_null()
                    || ["deferred", "retry"]
                        .iter()
                        .any(|&key| search[key].as_array().is_some_and(|ids| !ids.is_empty()));
                if partial && m.pending_search_hits()? {
                    let known: std::collections::BTreeSet<_> =
                        rows.iter().map(|row| &row.thread_id).collect();
                    matches.rows.extend(
                        m.provider_rows(filter, limit, cancel.clone())?
                            .into_iter()
                            .filter(|row| !known.contains(&row.thread_id)),
                    );
                }
            }
            matches.rows.append(&mut rows);
            if filter.is_some() {
                snapshots.push(tx);
            } else {
                tx.commit()?;
            }
        }
        matches.rows.sort_unstable_by(|a, b| {
            b.at.cmp(&a.at)
                .then_with(|| a.account_id.cmp(&b.account_id))
                .then_with(|| a.thread_id.cmp(&b.thread_id))
        });
        matches.more = matches.rows.len() > page.end;
        matches.rows.truncate(page.end);
        matches.rows.drain(..page.start.min(matches.rows.len()));
        if let Some(filter) = filter {
            for (m, tx) in accounts.into_iter().zip(snapshots) {
                if let Err(error) = m.add_excerpts(&mut matches.rows, &filter, &cancel) {
                    if matches!(error, Error::Cancelled)
                        || cancel.load(std::sync::atomic::Ordering::Acquire)
                    {
                        return Err(Error::Cancelled);
                    }
                    // Local passages are optional. Preserve the distinction
                    // between confirmed matches and missing-content results.
                    for row in &mut matches.rows {
                        if row.account_id == m.account.id
                            && !matches!(
                                row.search_match.as_ref().map(|m| m.field),
                                Some(MatchField::Provider)
                            )
                        {
                            row.search_match = None;
                        }
                    }
                }
                tx.commit()?;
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
    fn tokenizer_failure_preserves_results_and_does_not_swallow_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = store(&dir);
        let mail = spoke_model::Message {
            id: "note".into(),
            thread_id: "quote".into(),
            internet_id: "note@example.test".into(),
            account_id: "work".into(),
            body: "A local estimate".into(),
            folder: "inbox".into(),
            ..Default::default()
        };
        app.mailbox_mut("work")
            .unwrap()
            .apply(
                &spoke_model::Page {
                    messages: vec![mail],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let readers = app.inbox_readers().unwrap();
        let pages = readers.pages().unwrap();
        let search = |cancel| pages.list(None, View::Inbox, "estimate", 0, 0..10, cancel);
        let mut expected = search(Arc::default()).unwrap();
        assert!(expected.rows[0].search_match.take().is_some());
        pages
            .mailbox("work")
            .unwrap()
            .db
            .execute_batch("PRAGMA query_only=OFF; DROP TABLE temp.terms; PRAGMA query_only=ON;")
            .unwrap();
        let actual = search(Arc::default()).unwrap();
        assert_eq!(actual.rows, expected.rows);
        assert_eq!(actual.more, expected.more);
        assert_eq!(actual.incomplete, expected.incomplete);
        assert!(matches!(
            search(Arc::new(true.into())),
            Err(Error::Cancelled)
        ));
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
