//! On Windows, copying a full WAL back to the database can hold the mail
//! writer for hundreds of milliseconds. Give SQLite a chance to do that work
//! between pages. The automatic checkpoint and FULL durability stay enabled.
use crate::keyed;
use rusqlite::{Connection, OpenFlags};
use std::{
    path::Path,
    sync::mpsc::{SyncSender, sync_channel},
    thread::{self, JoinHandle},
    time::Duration,
};

// Start at about 1.5 MiB with the bundled 4 KiB pages. Once the log
// reaches 3 MiB, retry even a small tail left behind a reader.
const BATCH: u32 = 384;
const SHORT_TAIL: u32 = 768;
// A checkpoint can take several sync pages to finish on Windows. Leave
// room for those pages before the mail writer has to do the work itself.
const WRITER_THRESHOLD: i32 = 2048;

fn needs_checkpoint(frames: u32, copied: u32) -> bool {
    // SQLite counts the whole log for automatic checkpoints. A reader
    // can keep a copied prefix alive while another page adds a short tail.
    let pending = frames.saturating_sub(copied);
    pending >= BATCH || (frames >= SHORT_TAIL && pending > 0)
}

enum Request {
    Page,
    #[cfg(test)]
    Barrier(SyncSender<()>),
}

pub(super) struct Worker {
    thread: Option<(SyncSender<Request>, JoinHandle<()>)>,
    #[cfg(any(test, feature = "benchmark"))]
    stats: std::sync::Arc<std::sync::Mutex<Observations>>,
}

#[cfg(any(test, feature = "benchmark"))]
#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Observations {
    complete: u64,
    partial: u64,
    busy: u64,
    failed: u64,
    elapsed_ns: u64,
    max_ns: u64,
    short_tail: u64,
}

#[cfg(any(test, feature = "benchmark"))]
impl Observations {
    fn record(&mut self, result: rusqlite::Result<(i32, i32, i32)>, elapsed: Duration) {
        match result {
            Ok((1, _, _)) => self.busy += 1,
            Ok((0, log, copied)) if copied >= 0 && log == copied => self.complete += 1,
            Ok((0, log, copied)) if copied >= 0 && log > copied => self.partial += 1,
            _ => self.failed += 1,
        }
        let ns = elapsed.as_nanos() as u64;
        self.elapsed_ns += ns;
        self.max_ns = self.max_ns.max(ns);
    }
}

fn connection(path: &Path, key: &[u8]) -> crate::Result<Connection> {
    // Never create a file or run migrations/recovery from a maintenance handle.
    let db = keyed(
        path,
        key,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;
         PRAGMA synchronous=FULL; PRAGMA cache_size=-1024;",
    )?;
    Ok(db)
}

impl Worker {
    // Failure to start just leaves the writer's ordinary policy in charge.
    pub(super) fn attach(writer: &Connection, path: &Path, key: &[u8]) -> Option<Self> {
        let worker = Self::start(path, key)?;
        // This is a connection setting. The catalog, maintenance handle and
        // writers without a worker retain SQLite's normal automatic policy.
        writer
            .pragma_update(None, "wal_autocheckpoint", WRITER_THRESHOLD)
            .ok()?;
        Some(worker)
    }

    fn start(path: &Path, key: &[u8]) -> Option<Self> {
        if rusqlite::version_number() < 3_051_003 {
            return None;
        }
        let db = connection(path, key).ok()?;
        #[cfg(any(test, feature = "benchmark"))]
        let stats = std::sync::Arc::new(std::sync::Mutex::new(Observations::default()));
        #[cfg(any(test, feature = "benchmark"))]
        let results = stats.clone();
        let (notify, pages) = sync_channel(1);
        let handle = thread::Builder::new()
            .name("mail-checkpoint".into())
            .spawn(move || {
                while let Ok(request) = pages.recv() {
                    match request {
                        Request::Page => {}
                        #[cfg(test)]
                        Request::Barrier(done) => {
                            let _ = done.send(());
                            continue;
                        }
                    }
                    let Some((frames, copied)) = crate::wal_progress(&db) else {
                        continue;
                    };
                    if needs_checkpoint(frames, copied) {
                        // PASSIVE does not wait on other writers or long-lived reads.
                        // A busy/partial checkpoint can be retried on the next page.
                        #[cfg(any(test, feature = "benchmark"))]
                        let start = std::time::Instant::now();
                        let outcome =
                            db.query_row("PRAGMA main.wal_checkpoint(PASSIVE)", [], |r| {
                                Ok((
                                    r.get::<_, i32>(0)?,
                                    r.get::<_, i32>(1)?,
                                    r.get::<_, i32>(2)?,
                                ))
                            });
                        #[cfg(any(test, feature = "benchmark"))]
                        {
                            let elapsed = start.elapsed();
                            if let Ok(mut batch) = results.lock() {
                                batch.record(outcome, elapsed);
                                if frames - copied < BATCH {
                                    batch.short_tail += 1;
                                }
                            }
                        }
                        #[cfg(not(any(test, feature = "benchmark")))]
                        let _ = outcome;
                    }
                }
            })
            .ok()?;
        Some(Self {
            thread: Some((notify, handle)),
            #[cfg(any(test, feature = "benchmark"))]
            stats,
        })
    }

    /// Completions since the last sample, including earlier pages. No lock
    /// held during a checkpoint is ever acquired on the foreground thread.
    #[cfg(any(test, feature = "benchmark"))]
    pub(super) fn take(&self) -> Option<Observations> {
        Some(std::mem::take(&mut *self.stats.lock().ok()?))
    }

    pub(super) fn page_committed(&self) {
        if let Some((notify, _)) = &self.thread {
            // A single outstanding wake-up covers all committed pages.
            let _ = notify.try_send(Request::Page);
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some((notify, handle)) = self.thread.take() {
            drop(notify);
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Account, Mailbox, Store, wal_progress};
    use spoke_model::Page;

    fn account() -> Account {
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        accounts.into_iter().find(|a| a.id == "work").unwrap()
    }

    // Keep below the ordinary automatic threshold, so only the worker can
    // account for a checkpoint. No sleeps or assumptions about the scheduler.
    fn fill(db: &Connection) {
        db.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE);
             CREATE TABLE pad(bytes BLOB);
             INSERT INTO pad VALUES(zeroblob(1900000));",
        )
        .unwrap();
        let (frames, copied) = wal_progress(db).unwrap();
        assert!((BATCH..1000).contains(&frames));
        assert_eq!(copied, 0);
    }

    fn apply_and_drain(writer: &mut Mailbox, cursor: &str) {
        writer
            .apply(&Page::default(), Some(("cursor", cursor)))
            .unwrap();
        drop(
            writer
                .checkpoints
                .take()
                .expect("expected a maintenance handle"),
        );
    }

    #[test]
    fn encrypted_page_is_checkpointed_without_changing_durability_or_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[72; 32]).unwrap();
        store.register(account()).unwrap();
        let writer = store.mailbox_mut("work").unwrap();
        fill(&writer.db);
        apply_and_drain(writer, "after-correction");
        let (frames, copied) = wal_progress(&writer.db).unwrap();
        assert_eq!(frames, copied);
        assert!(frames >= BATCH);
        for (sql, expected) in [
            ("PRAGMA synchronous", 2),
            ("PRAGMA wal_autocheckpoint", WRITER_THRESHOLD),
        ] {
            assert_eq!(
                writer
                    .db
                    .query_row(sql, [], |r| r.get::<_, i32>(0))
                    .unwrap(),
                expected
            );
        }
        let path = store
            .path(&store.mailbox("work").unwrap().generation)
            .unwrap();
        drop(store);
        assert!(Worker::start(&path, &[1; 32]).is_none());
        let mut reopened = Store::open(dir.path(), &[72; 32]).unwrap();
        let mailbox = reopened.mailbox_mut("work").unwrap();
        assert!(mailbox.checkpoints.is_some());
        assert_eq!(
            mailbox.get::<String>("cursor").unwrap().as_deref(),
            Some("after-correction")
        );
        mailbox
            .db
            .execute_batch("UPDATE pad SET bytes=zeroblob(1800000)")
            .unwrap();
        mailbox
            .apply(&Page::default(), Some(("cursor", "last-page")))
            .unwrap();
        reopened.remove("work", true).unwrap();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            assert!(!Path::new(&file).exists());
        }
        assert!(Worker::start(&path, &[72; 32]).is_none());
        assert!(!path.exists(), "maintenance must not recreate a mailbox");
    }

    fn read_connection(store: &Store) -> Connection {
        let path = store
            .path(&store.mailbox("work").unwrap().generation)
            .unwrap();
        let key = zeroize::Zeroizing::new(
            store
                .catalog
                .query_row("SELECT secret FROM accounts WHERE id='work'", [], |row| {
                    row.get::<_, Vec<u8>>(0)
                })
                .unwrap(),
        );
        crate::connect(&path, &key, true).unwrap()
    }

    #[test]
    fn failed_worker_start_keeps_the_original_writer_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let writer = Connection::open_in_memory().unwrap();
        writer
            .pragma_update(None, "wal_autocheckpoint", 1100)
            .unwrap();
        assert!(Worker::attach(&writer, &dir.path().join("missing.db"), &[42; 32]).is_none());
        let threshold: i32 = writer
            .query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0))
            .unwrap();
        assert_eq!(threshold, 1100);
    }

    #[test]
    fn maintenance_distinguishes_a_long_log_from_a_large_batch() {
        assert!(!needs_checkpoint(BATCH - 1, 0));
        assert!(needs_checkpoint(BATCH, 0));
        assert!(!needs_checkpoint(SHORT_TAIL - 1, SHORT_TAIL - 2));
        assert!(needs_checkpoint(SHORT_TAIL, SHORT_TAIL - 1));
        assert!(!needs_checkpoint(SHORT_TAIL, SHORT_TAIL));
        assert!(needs_checkpoint(900, 800));
        assert!(!needs_checkpoint(0, 0));
    }

    #[test]
    fn after_a_reader_leaves_the_worker_copies_even_a_short_tail() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[27; 32]).unwrap();
        store.register(account()).unwrap();
        let reader = read_connection(&store);
        let writer = store.mailbox_mut("work").unwrap();
        writer
            .db
            .execute_batch(
                "PRAGMA wal_checkpoint(TRUNCATE);
             CREATE TABLE pad(bytes BLOB);
             INSERT INTO pad VALUES(zeroblob(3200000));",
            )
            .unwrap();
        let old = reader.unchecked_transaction().unwrap();
        let length = || {
            old.query_row("SELECT length(bytes) FROM pad", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(length(), 3_200_000);
        writer.set("cursor", &"unfinished").unwrap();
        writer
            .db
            .execute_batch("PRAGMA wal_checkpoint(PASSIVE)")
            .unwrap();
        let (frames, copied) = wal_progress(&writer.db).unwrap();
        assert!((SHORT_TAIL..990).contains(&frames), "{frames}");
        assert!((1..BATCH).contains(&(frames - copied)));
        assert_eq!(length(), 3_200_000);
        old.commit().unwrap();
        writer
            .apply(&Page::default(), Some(("cursor", "last")))
            .unwrap();
        let worker = writer.checkpoints.as_ref().unwrap();
        let (done, ack) = sync_channel(1);
        worker
            .thread
            .as_ref()
            .unwrap()
            .0
            .send(Request::Barrier(done))
            .unwrap();
        ack.recv_timeout(Duration::from_secs(10)).unwrap();
        let batch = worker.take().unwrap();
        assert_eq!(batch.short_tail, 1);
        assert_eq!(batch.complete, 1);
        let (frames, copied) = wal_progress(&writer.db).unwrap();
        assert_eq!(frames, copied);
        assert!(frames < 1000);
    }

    #[test]
    fn a_reader_can_keep_its_snapshot_until_a_later_page_wakes_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[33; 32]).unwrap();
        store.register(account()).unwrap();
        let reader = read_connection(&store);
        let writer = store.mailbox_mut("work").unwrap();
        writer.set("cursor", &"first-page").unwrap();
        writer
            .db
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let old = reader.unchecked_transaction().unwrap();
        let read = || {
            old.query_row("SELECT v FROM settings WHERE k='cursor'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        let first = read();
        writer
            .db
            .execute_batch(
                "CREATE TABLE pad(bytes BLOB); INSERT INTO pad VALUES(zeroblob(1900000))",
            )
            .unwrap();
        // The barrier is a test-only marker. A checkpoint that finished
        // before the last commit says nothing about the final page.
        let finished = |writer: &Mailbox| {
            let worker = writer.checkpoints.as_ref().unwrap();
            let (done, ack) = sync_channel(1);
            worker
                .thread
                .as_ref()
                .unwrap()
                .0
                .send(Request::Barrier(done))
                .unwrap();
            ack.recv_timeout(Duration::from_secs(10)).unwrap();
            let batch = worker.take().unwrap();
            assert_eq!(batch.failed, 0);
            assert!(batch.elapsed_ns >= batch.max_ns);
            batch
        };
        for n in 0..64 {
            writer
                .apply(&Page::default(), Some(("cursor", &format!("batch-{n}"))))
                .unwrap();
        }
        let before = finished(writer);
        assert!(before.partial > 0);
        assert_eq!(before.complete, 0);
        assert_eq!(read(), first);
        let (frames, copied) = wal_progress(&writer.db).unwrap();
        assert!(frames - copied >= BATCH);
        old.commit().unwrap();
        writer
            .apply(&Page::default(), Some(("cursor", "third-page")))
            .unwrap();
        let after = finished(writer);
        assert_eq!(after.complete, 1);
        assert_eq!(after.partial, 0);
        let (frames, copied) = wal_progress(&writer.db).unwrap();
        assert_eq!(frames, copied);
        assert_eq!(
            writer.get::<String>("cursor").unwrap().as_deref(),
            Some("third-page")
        );
        writer
            .apply(&Page::default(), Some(("cursor", "last-write")))
            .unwrap();
        drop(reader);
        drop(store);
        let reopened = Store::open(dir.path(), &[33; 32]).unwrap();
        assert_eq!(
            reopened
                .mailbox("work")
                .unwrap()
                .get::<String>("cursor")
                .unwrap()
                .as_deref(),
            Some("last-write")
        );
    }
}
