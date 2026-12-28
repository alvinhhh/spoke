use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};

pub type Id = [u8; 32];
pub const TTL: i64 = 14 * 24 * 60 * 60;
const CAPACITY: i64 = 100_000;

pub enum Action {
    Register,
    Status,
    Revoke,
    Load,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done,
    Missing,
    Event {
        first: Option<i64>,
        last: Option<i64>,
        expires: i64,
    },
    Limited,
    Full,
}

struct Budget {
    start: Instant,
    count: u32,
}

impl Budget {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            count: 0,
        }
    }

    fn take(&mut self, seconds: u64, limit: u32) -> bool {
        if self.start.elapsed() >= Duration::from_secs(seconds) {
            *self = Self::new();
        }
        if self.count >= limit {
            return false;
        }
        self.count += 1;
        true
    }
}

pub struct Store {
    db: Connection,
    requests: Budget,
    creates: Budget,
}

impl Store {
    #[cfg(unix)]
    pub fn open(dir: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        use rusqlite::OpenFlags;
        use std::fs::{OpenOptions, symlink_metadata};
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        let parent = symlink_metadata(dir)?;
        if !parent.is_dir() || parent.mode() & 0o077 != 0 {
            return Err("expected a private data directory".into());
        }
        // SQLite NOFOLLOW rejects symlinked ancestors such as macOS /var.
        let path = dir.canonicalize()?.join("events.sqlite3");
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let file = symlink_metadata(&path)?;
        if !file.is_file() || file.nlink() != 1 || file.mode() & 0o077 != 0 {
            return Err("expected a private database file".into());
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        Ok(Self::init(Connection::open_with_flags(path, flags)?)?)
    }

    #[cfg(not(unix))]
    pub fn open(_: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        Err("private storage requires Unix file permissions".into())
    }

    pub fn init(mut db: Connection) -> rusqlite::Result<Self> {
        db.busy_timeout(Duration::from_millis(500))?;
        db.execute_batch(
            "PRAGMA journal_mode = DELETE;
             PRAGMA secure_delete = ON;
             PRAGMA temp_store = MEMORY;",
        )?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                 id BLOB PRIMARY KEY CHECK(length(id) = 32),
                 first_load INTEGER,
                 expires INTEGER NOT NULL,
                 last_load INTEGER
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS expiry ON events(expires);",
        )?;
        let has_last_load = tx
            .prepare("SELECT 1 FROM pragma_table_info('events') WHERE name = 'last_load'")?
            .exists([])?;
        if !has_last_load {
            tx.execute_batch(
                "ALTER TABLE events ADD COLUMN last_load INTEGER;
                 UPDATE events SET last_load = first_load;",
            )?;
        }
        tx.commit()?;
        Ok(Self {
            db,
            requests: Budget::new(),
            creates: Budget::new(),
        })
    }

    pub fn cleanup(&self, now: i64) -> rusqlite::Result<usize> {
        self.db
            .execute("DELETE FROM events WHERE expires <= ?1", [now])
    }

    pub fn apply(&mut self, action: Action, id: Id, now: i64) -> rusqlite::Result<Outcome> {
        if !self.requests.take(1, 256) {
            return Ok(Outcome::Limited);
        }
        match action {
            Action::Register => {
                let tx = self
                    .db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if tx
                    .prepare("SELECT 1 FROM events WHERE id = ?1 AND expires > ?2")?
                    .exists(params![id, now])?
                {
                    return Ok(Outcome::Done);
                }
                if !self.creates.take(60, 60) {
                    return Ok(Outcome::Limited);
                }
                tx.execute("DELETE FROM events WHERE expires <= ?1", [now])?;
                if tx.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0))?
                    >= CAPACITY
                {
                    return Ok(Outcome::Full);
                }
                tx.execute(
                    "INSERT INTO events(id, expires) VALUES (?1, ?2)",
                    params![id, now + TTL],
                )?;
                tx.commit()?;
            }
            Action::Status => {
                return Ok(self
                    .db
                    .query_row(
                        "SELECT first_load, COALESCE(last_load, first_load), expires
                         FROM events WHERE id = ?1 AND expires > ?2",
                        params![id, now],
                        |r| {
                            Ok(Outcome::Event {
                                first: r.get(0)?,
                                last: r.get(1)?,
                                expires: r.get(2)?,
                            })
                        },
                    )
                    .optional()?
                    .unwrap_or(Outcome::Missing));
            }
            Action::Revoke => {
                self.db.execute("DELETE FROM events WHERE id = ?1", [id])?;
            }
            Action::Load => {
                self.db.execute(
                    "UPDATE events SET first_load = COALESCE(first_load, ?2),
                         last_load = MAX(COALESCE(last_load, first_load, ?2), ?2)
                     WHERE id = ?1 AND expires > ?2",
                    params![id, now],
                )?;
            }
        }
        Ok(Outcome::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Outcome::*, *};

    #[test]
    fn hard_expiry_is_independent_of_cleanup_and_retries() {
        let mut store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let id = [1; 32];
        let expires = 100 + TTL;
        assert_eq!(store.apply(Register, id, 100).unwrap(), Done);
        assert_eq!(store.apply(Register, id, 101).unwrap(), Done);
        assert_eq!(
            store.apply(Status, id, expires - 1).unwrap(),
            Event {
                first: None,
                last: None,
                expires
            }
        );
        store.apply(Load, id, expires).unwrap();
        assert_eq!(store.apply(Status, id, expires).unwrap(), Missing);
        let loaded: bool = store
            .db
            .query_row(
                "SELECT first_load IS NOT NULL OR last_load IS NOT NULL FROM events",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!loaded);
        assert_eq!(store.cleanup(expires).unwrap(), 1);
        assert_eq!(store.cleanup(expires).unwrap(), 0);
    }

    #[test]
    fn capacity_reclaims_expired_rows_without_evicting_live_ones() {
        let mut store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        store
            .db
            .execute(
                "WITH RECURSIVE ids(n) AS (
                VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n < ?1
             )
             INSERT INTO events(id, expires)
             SELECT CAST(printf('%032d', n) AS BLOB), 100 + n FROM ids",
                [CAPACITY],
            )
            .unwrap();
        let id = [7; 32];
        assert_eq!(store.apply(Register, id, 100).unwrap(), Full);
        assert_eq!(store.apply(Status, id, 100).unwrap(), Missing);
        assert_eq!(store.apply(Register, id, 101).unwrap(), Done);
        assert_eq!(store.apply(Register, [8; 32], 101).unwrap(), Full);
        assert_eq!(store.apply(Register, id, 101).unwrap(), Done);
    }

    #[test]
    fn limits_preserve_existing_events() {
        let mut store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        for i in 0..60 {
            assert_eq!(store.apply(Register, [i; 32], 100).unwrap(), Done);
        }
        assert_eq!(store.apply(Register, [60; 32], 100).unwrap(), Limited);
        assert_eq!(store.apply(Register, [0; 32], 101).unwrap(), Done);
        store.requests.count = 256;
        assert_eq!(store.apply(Load, [0; 32], 102).unwrap(), Limited);
        store.requests = Budget::new();
        assert_eq!(
            store.apply(Status, [0; 32], 103).unwrap(),
            Event {
                first: None,
                last: None,
                expires: 100 + TTL
            }
        );
    }

    #[test]
    fn repeated_loads_preserve_first_expiry_and_latest_time() {
        let mut store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let id = [9; 32];
        store.apply(Register, id, 100).unwrap();
        for time in [105, 110, 107, 110] {
            store.apply(Load, id, time).unwrap();
        }
        store.apply(Register, id, 111).unwrap();
        let loaded = Event {
            first: Some(105),
            last: Some(110),
            expires: 100 + TTL,
        };
        assert_eq!(store.apply(Status, id, 111).unwrap(), loaded);
        store.requests.count = 256;
        assert_eq!(store.apply(Load, id, 112).unwrap(), Limited);
        store.requests = Budget::new();
        assert_eq!(store.apply(Status, id, 113).unwrap(), loaded);
        store.apply(Load, id, 100 + TTL).unwrap();
        assert_eq!(store.apply(Status, id, 100 + TTL).unwrap(), Missing);
        assert_eq!(
            store
                .db
                .query_row("SELECT first_load, last_load FROM events", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })
                .unwrap(),
            (105, 110)
        );
        store.apply(Register, id, 100 + TTL).unwrap();
        assert_eq!(
            store.apply(Status, id, 100 + TTL).unwrap(),
            Event {
                first: None,
                last: None,
                expires: 100 + 2 * TTL,
            }
        );
        store.apply(Revoke, id, 101 + TTL).unwrap();
        store.apply(Load, id, 102 + TTL).unwrap();
        assert_eq!(store.apply(Status, id, 102 + TTL).unwrap(), Missing);
        store.apply(Register, id, 103 + TTL).unwrap();
        assert_eq!(
            store.apply(Status, id, 103 + TTL).unwrap(),
            Event {
                first: None,
                last: None,
                expires: 103 + 2 * TTL,
            }
        );
    }

    #[test]
    fn simultaneous_connections_keep_latest_load_and_do_not_undo_revocation() {
        use std::sync::Barrier;
        use std::thread;

        let file = tempfile::NamedTempFile::new().unwrap();
        let mut store = Store::init(Connection::open(file.path()).unwrap()).unwrap();
        let id = [6; 32];
        store.apply(Register, id, 100).unwrap();
        store.apply(Load, id, 101).unwrap();
        let mut connections = (0..8)
            .map(|_| Store::init(Connection::open(file.path()).unwrap()).unwrap())
            .collect::<Vec<_>>();
        for revoke in [false, true] {
            let barrier = Barrier::new(connections.len());
            thread::scope(|scope| {
                for (i, db) in connections.iter_mut().enumerate() {
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        let action = if revoke && i == 0 { Revoke } else { Load };
                        assert_eq!(db.apply(action, id, 102 + i as i64).unwrap(), Done);
                    });
                }
            });
            assert_eq!(
                store.apply(Status, id, 110).unwrap(),
                if revoke {
                    Missing
                } else {
                    Event {
                        first: Some(101),
                        last: Some(109),
                        expires: 100 + TTL,
                    }
                }
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn legacy_file_migration_preserves_rows_and_survives_restart() {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
        let file = dir.path().join("events.sqlite3");
        let loaded = [4; 32];
        let unloaded = [5; 32];
        let expired = [6; 32];
        {
            let db = Connection::open(&file).unwrap();
            db.execute_batch(
                "CREATE TABLE events (
                     id BLOB PRIMARY KEY CHECK(length(id) = 32),
                     first_load INTEGER,
                     expires INTEGER NOT NULL
                 ) WITHOUT ROWID;",
            )
            .unwrap();
            for (id, first, expires) in [
                (loaded, Some(12), 10 + TTL),
                (unloaded, None, 10 + TTL),
                (expired, Some(2), 10),
            ] {
                db.execute(
                    "INSERT INTO events(id, first_load, expires) VALUES (?1, ?2, ?3)",
                    params![id, first, expires],
                )
                .unwrap();
            }
        }
        fs::set_permissions(file, Permissions::from_mode(0o600)).unwrap();
        {
            let mut store = Store::open(dir.path()).unwrap();
            assert_eq!(
                store.apply(Status, loaded, 20).unwrap(),
                Event {
                    first: Some(12),
                    last: Some(12),
                    expires: 10 + TTL,
                }
            );
            assert_eq!(
                store.apply(Status, unloaded, 20).unwrap(),
                Event {
                    first: None,
                    last: None,
                    expires: 10 + TTL,
                }
            );
            store.apply(Load, expired, 20).unwrap();
            assert_eq!(store.apply(Status, expired, 20).unwrap(), Missing);
            assert_eq!(
                store
                    .db
                    .query_row(
                        "SELECT first_load, last_load, expires FROM events WHERE id = ?1",
                        [expired],
                        |r| Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?
                        )),
                    )
                    .unwrap(),
                (2, 2, 10)
            );
            store.apply(Load, loaded, 25).unwrap();
        }
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store.apply(Status, loaded, 30).unwrap(),
            Event {
                first: Some(12),
                last: Some(25),
                expires: 10 + TTL,
            }
        );
        assert_eq!(store.cleanup(30).unwrap(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn private_restart_keeps_only_digest_and_times() {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(0o755)).unwrap();
        assert!(Store::open(dir.path()).is_err());
        fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
        let id = [3; 32];
        {
            let mut store = Store::open(dir.path()).unwrap();
            store.apply(Register, id, 10).unwrap();
            store.apply(Load, id, 12).unwrap();
        }
        let file = dir.path().join("events.sqlite3");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        {
            let mut store = Store::open(dir.path()).unwrap();
            store.apply(Load, id, 15).unwrap();
            store.apply(Register, id, 16).unwrap();
            assert_eq!(
                store.apply(Status, id, 17).unwrap(),
                Event {
                    first: Some(12),
                    last: Some(15),
                    expires: 10 + TTL
                }
            );
            let mut stmt = store.db.prepare("SELECT * FROM events").unwrap();
            assert_eq!(
                stmt.column_names(),
                ["id", "first_load", "expires", "last_load"]
            );
            assert_eq!(stmt.query_row([], |r| r.get::<_, Id>(0)).unwrap(), id);
        }
        fs::set_permissions(file, Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(dir.path()).is_err());
    }
}
