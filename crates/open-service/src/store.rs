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
    Event { first: Option<i64>, expires: i64 },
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

    pub fn init(db: Connection) -> rusqlite::Result<Self> {
        db.busy_timeout(Duration::from_millis(500))?;
        db.execute_batch(
            "PRAGMA journal_mode = DELETE;
             PRAGMA secure_delete = ON;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS events (
                 id BLOB PRIMARY KEY CHECK(length(id) = 32),
                 first_load INTEGER,
                 expires INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS expiry ON events(expires);",
        )?;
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
                        "SELECT first_load, expires FROM events WHERE id = ?1 AND expires > ?2",
                        params![id, now],
                        |r| {
                            Ok(Outcome::Event {
                                first: r.get(0)?,
                                expires: r.get(1)?,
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
                    "UPDATE events SET first_load = ?2
                     WHERE id = ?1 AND first_load IS NULL AND expires > ?2",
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
                expires
            }
        );
        store.apply(Load, id, expires).unwrap();
        assert_eq!(store.apply(Status, id, expires).unwrap(), Missing);
        let loaded: bool = store
            .db
            .query_row("SELECT first_load IS NOT NULL FROM events", [], |r| {
                r.get(0)
            })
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
                expires: 100 + TTL
            }
        );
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
                    expires: 10 + TTL
                }
            );
            let mut stmt = store.db.prepare("SELECT * FROM events").unwrap();
            assert_eq!(stmt.column_names(), ["id", "first_load", "expires"]);
            assert_eq!(stmt.query_row([], |r| r.get::<_, Id>(0)).unwrap(), id);
        }
        fs::set_permissions(file, Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open(dir.path()).is_err());
    }
}
