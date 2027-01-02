//! One SQLCipher catalog under the OS-protected root key, one independently
//! keyed SQLCipher database per account. No plaintext sidecar search index.
pub mod achievements;
pub mod alerts;
#[cfg(feature = "benchmark")]
mod benchmark;
#[cfg(any(windows, test))]
mod checkpoint;
mod follow_up;
mod mail;
pub mod open_diagnostic;
mod operations;
mod outbox;
mod overview;
pub mod pairing;
mod primary;
mod query;
mod readers;
pub mod rules;
pub mod tracking;

pub use follow_up::{FollowUp, FollowUpChange};
pub use mail::{
    AttachmentInfo, InboxChanges, InboxDelivery, PictureContext, PictureLayout, PictureSource,
    ReaderMessage, Row,
};
pub use operations::Pending;
pub use outbox::{
    Delivery, DraftOutcome, DraftSync, DraftTrouble, EarlierSend, MissingCopy, Outbox,
    QueueOptions, Reminder, ReplyHeaderCheck, SendOutcome, SenderOptions, UncertainSend,
};
pub use overview::{DraftRow, OpenedThreadDraft, OtherReply};
pub use query::{
    ContactContext, ContactThread, Filter, MatchField, MatchRange, SearchField, SearchMatch, View,
};
use rand::TryRngCore;
pub use readers::{InboxRead, InboxReaders, Matches};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use spoke_model::Account;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(thiserror::Error, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    #[error("storage")]
    Storage,
    #[error("invalid")]
    Invalid,
    #[error("deliveryChanged")]
    DeliveryChanged,
    #[error("tooLarge")]
    TooLarge,
    #[error("unavailable")]
    Unavailable,
    #[error("conflict")]
    Conflict,
    #[error("wrongAccount")]
    WrongAccount,
    #[error("groupConfirmationRequired")]
    GroupConfirmationRequired,
    #[error("draftMissing")]
    DraftMissing,
    #[error("unsent")]
    Unsent,
    #[error("uncertain")]
    Uncertain,
    #[error("cancelled")]
    Cancelled,
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        open_diagnostic::database(&e);
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
            Self::Cancelled
        } else {
            Self::Storage
        }
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::Invalid
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn random_id() -> String {
    let mut bytes = [0; 16];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .expect("OS randomness unavailable");
    hex(&bytes)
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(&mut s, "{b:02x}").unwrap();
    }
    s
}
fn json(v: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(v)?)
}
fn parse<T: DeserializeOwned>(s: &str) -> Result<T> {
    Ok(serde_json::from_str(s)?)
}
fn open_db(path: &Path, key: &[u8]) -> Result<Connection> {
    connect(path, key, false)
}

fn keyed(path: &Path, key: &[u8], flags: rusqlite::OpenFlags) -> Result<Connection> {
    if key.len() != 32 {
        return Err(Error::Invalid);
    }
    // SQLite may otherwise follow a substituted database path. Sidecars also
    // live in the application-private directory and must not be symlinks.
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut component = path.as_os_str().to_owned();
        component.push(suffix);
        if let Ok(meta) = std::fs::symlink_metadata(component)
            && !meta.file_type().is_file()
        {
            return Err(Error::Storage);
        }
    }
    // SQLite can report that it is initialized while SQLCipher's extra
    // initialization is still running. Finish one open before any worker
    // issues PRAGMA key. No profile or key goes into this connection.
    static READY: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();
    (*READY.get_or_init(|| Connection::open_in_memory().map(drop).map_err(Error::from)))?;
    let db = Connection::open_with_flags(path, flags | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    let raw = Zeroizing::new(format!(
        "PRAGMA key=\"x'{}'\";",
        Zeroizing::new(hex(key)).as_str()
    ));
    db.execute_batch(&raw)?;
    let _: String = db.query_row("PRAGMA cipher_version", [], |row| row.get(0))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > 1 {
        return Err(Error::Unavailable);
    }
    Ok(db)
}

fn connect(path: &Path, key: &[u8], read_only: bool) -> Result<Connection> {
    use rusqlite::OpenFlags as Flags;
    let flags = if read_only {
        Flags::SQLITE_OPEN_READ_ONLY | Flags::SQLITE_OPEN_NO_MUTEX
    } else {
        Flags::default()
    };
    let db = keyed(path, key, flags)?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    if read_only {
        // Keep transient FTS results in memory. Never run migrations, change
        // journal mode or recover the outbox on a reader.
        db.execute_batch(
            "PRAGMA temp_store=MEMORY; PRAGMA trusted_schema=OFF; PRAGMA cache_size=-2048;
            CREATE VIRTUAL TABLE temp.terms USING fts3tokenize(unicode61, 'remove_diacritics=2');
            PRAGMA query_only=ON;",
        )?;
        return Ok(db);
    }
    db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;
        PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-8192; PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}

#[cfg(any(windows, test, feature = "benchmark"))]
fn wal_progress(db: &Connection) -> Option<(u32, u32)> {
    // Older SQLite versions treat an unrecognized mode as PASSIVE.
    if rusqlite::version_number() >= 3_051_003 {
        db.query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
            ))
        })
        .ok()
        .and_then(|(busy, log, copied)| (busy == 0 && copied <= log).then_some((log, copied)))
    } else {
        None
    }
}

fn apply_schema(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    db.execute_batch(include_str!("follow_up.sql"))?;
    tracking::install_footer(db)?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('recheck') WHERE name='failures')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute_batch("ALTER TABLE recheck ADD COLUMN failures INTEGER NOT NULL DEFAULT 0")?;
    }
    // Existing missing IDs retain their retry time and prior failures, but
    // carry no proof of a new delivery or an import-time attempt.
    for name in ["arrival", "import_attempts"] {
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('deferred_reads') WHERE name=?1)",
            [name],
            |r| r.get::<_, bool>(0),
        )? {
            db.execute_batch(&format!(
                "ALTER TABLE deferred_reads ADD COLUMN {name} INTEGER NOT NULL DEFAULT 0"
            ))?;
        }
    }
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS deferred_arrivals_due
         ON deferred_reads(retry_after,uid) WHERE arrival=1",
    )?;
    // A constant default leaves existing mail in place. Readers derive old
    // previews on demand until the message is next synced.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='preview_version')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute_batch(
            "ALTER TABLE messages ADD COLUMN preview_version INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    rules::install(db)?;
    db.execute_batch(
        // Older versions can still read this mailbox. Their UPSERT replaces
        // the preview without touching its version. Invalidate that stamp
        // so a later upgrade never treats the old text as a current preview.
        "CREATE TRIGGER IF NOT EXISTS invalidate_preview AFTER UPDATE OF preview ON messages
         WHEN new.preview_version<>0 AND new.preview_version=old.preview_version
         BEGIN
            UPDATE messages SET preview_version=0 WHERE rowid=new.rowid;
         END;
         CREATE TABLE IF NOT EXISTS missing_content (
         uid TEXT PRIMARY KEY REFERENCES messages(uid) ON DELETE CASCADE
    );
    INSERT OR IGNORE INTO recheck(uid) SELECT uid FROM missing_content;
    CREATE TABLE IF NOT EXISTS retained_content (
        uid TEXT PRIMARY KEY REFERENCES missing_content(uid) ON DELETE CASCADE ON UPDATE CASCADE
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS provider_matches (
        uid TEXT PRIMARY KEY REFERENCES missing_content(uid) ON DELETE CASCADE ON UPDATE CASCADE,
        revision TEXT NOT NULL
    );",
    )?;
    Ok(())
}

struct Owner(std::fs::File);

impl Owner {
    fn acquire(
        file: std::fs::File,
        waits: &[u64],
        mut sleep: impl FnMut(std::time::Duration),
    ) -> Result<Self> {
        let mut waits = waits.iter();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self(file)),
                Err(std::fs::TryLockError::WouldBlock) => {
                    let Some(&ms) = waits.next() else {
                        open_diagnostic::at(open_diagnostic::Step::InUse);
                        return Err(Error::Conflict);
                    };
                    sleep(std::time::Duration::from_millis(ms));
                }
                Err(std::fs::TryLockError::Error(_)) => return Err(Error::Storage),
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Release explicitly. A concurrent child process can briefly
        // hold a duplicate descriptor between fork and exec.
        let _ = self.0.unlock();
    }
}

pub struct Store {
    dir: PathBuf,
    catalog: Connection,
    // Drop readers before their writers so the final connection can
    // checkpoint and remove SQLite sidecars on an ordinary shutdown.
    readers: Option<InboxReaders>,
    boxes: BTreeMap<String, Mailbox>,
    // Sample mailboxes stay in the catalog but never enter `boxes`.
    connected_only: bool,
    vault_lease: std::sync::Arc<()>,
    // Drop this last. A concurrent opener must never run recovery against an active send.
    _owner: std::sync::Arc<Owner>,
}
pub struct Mailbox {
    pub account: Account,
    pub generation: String,
    // Join maintenance before closing the writer or unlinking the database.
    #[cfg(any(windows, test))]
    checkpoints: Option<checkpoint::Worker>,
    db: Connection,
}

impl Store {
    pub fn open(dir: &Path, root: &[u8; 32]) -> Result<Self> {
        Self::open_with(dir, root, false)
    }

    /// Open real mailboxes only. An older profile can hold sample mailboxes in
    /// the same catalog. Their rows, keys and files stay exactly as they are:
    /// their databases are never opened, migrated, recovered or required to
    /// exist, and no new sample can be registered through this store.
    pub fn open_connected(dir: &Path, root: &[u8; 32]) -> Result<Self> {
        Self::open_with(dir, root, true)
    }

    fn open_with(dir: &Path, root: &[u8; 32], connected_only: bool) -> Result<Self> {
        use open_diagnostic::{Step, at};
        at(Step::Directory);
        std::fs::create_dir_all(dir).map_err(|_| Error::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if dir
                .symlink_metadata()
                .map_err(|_| Error::Storage)?
                .file_type()
                .is_symlink()
            {
                return Err(Error::Storage);
            }
            if dir
                .metadata()
                .map_err(|_| Error::Storage)?
                .permissions()
                .mode()
                & 0o077
                != 0
            {
                // Only an application-owned subdirectory should have its mode changed.
                if !dir.join("accounts.db").exists()
                    && dir.read_dir().map_err(|_| Error::Storage)?.next().is_none()
                {
                    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                        .map_err(|_| Error::Storage)?;
                }
            }
        }
        // macOS exposes sandbox and temp directories through /var and /tmp
        // aliases. Resolve that parent before SQLite enforces NOFOLLOW.
        #[cfg(unix)]
        let canonical = dir.canonicalize().map_err(|_| Error::Storage)?;
        #[cfg(unix)]
        let dir = canonical.as_path();
        at(Step::LockFile);
        let lockfile = dir.join("mail.lock");
        if let Ok(meta) = lockfile.symlink_metadata()
            && !meta.file_type().is_file()
        {
            return Err(Error::Storage);
        }
        let owner = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lockfile)
            .map_err(|_| Error::Storage)?;
        // On Windows the OS may finish releasing locks after a terminated
        // process has exited. Wait only for ownership, before opening any DB.
        let waits: &[u64] = if cfg!(windows) {
            &[10, 20, 40, 80, 160]
        } else {
            &[]
        };
        let owner = Owner::acquire(owner, waits, std::thread::sleep)?;
        at(Step::Catalog);
        let catalog = open_db(&dir.join("accounts.db"), root)?;
        catalog.execute_batch("CREATE TABLE IF NOT EXISTS accounts (id TEXT PRIMARY KEY, generation TEXT NOT NULL UNIQUE, profile TEXT NOT NULL, secret BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS cleanup (generation TEXT PRIMARY KEY); PRAGMA user_version=1;")?;
        let mut store = Self {
            dir: dir.to_owned(),
            catalog,
            boxes: BTreeMap::new(),
            connected_only,
            readers: None,
            vault_lease: std::sync::Arc::new(()),
            _owner: std::sync::Arc::new(owner),
        };
        // Removal has already committed and discarded the mailbox key. A locked
        // leftover must not keep the other mailboxes and their drafts offline.
        store.cleanup(None)?;
        {
            let mut stmt = store
                .catalog
                .prepare("SELECT id,generation,profile,secret FROM accounts ORDER BY id")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let id: String = r.get(0)?;
                let generation: String = r.get(1)?;
                let account: Account = parse(&r.get::<_, String>(2)?)?;
                if id != account.id {
                    return Err(Error::Storage);
                }
                if connected_only && account.sample {
                    continue;
                }
                let key = Zeroizing::new(r.get::<_, Vec<u8>>(3)?);
                at(Step::Mailbox);
                let path = store.path(&generation)?;
                if !path.is_file() {
                    return Err(Error::Storage);
                }
                let db = open_db(&path, &key)?;
                at(Step::Schema);
                apply_schema(&db)?;
                at(Step::Recovery);
                outbox::migrate_and_recover(&db, &account)?;
                operations::moves::recover(&db, account.provider)?;
                store.boxes.insert(
                    id,
                    Mailbox {
                        account,
                        generation,
                        #[cfg(any(windows, test))]
                        checkpoints: checkpoint::Worker::attach(&db, &path, &key),
                        db,
                    },
                );
                at(Step::Catalog);
            }
        }
        at(Step::Recovery);
        for id in store.boxes.keys().cloned().collect::<Vec<_>>() {
            store.finish_primary(&id)?;
        }
        Ok(store)
    }
    fn path(&self, gen_id: &str) -> Result<PathBuf> {
        if gen_id.len() != 32 || !gen_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Storage);
        }
        Ok(self.dir.join(format!("{gen_id}.db")))
    }
    pub fn register(&mut self, account: Account) -> Result<()> {
        self.register_account(account, None)
    }

    /// A server mailbox must be usable as soon as its catalog entry is visible.
    pub fn register_server(&mut self, account: Account, settings: &impl Serialize) -> Result<()> {
        if account.sample || !account.provider.is_standard() {
            return Err(Error::WrongAccount);
        }
        self.register_account(account, Some(json(settings)?))
    }

    fn register_account(
        &mut self,
        account: Account,
        server_settings: Option<String>,
    ) -> Result<()> {
        if account.id.is_empty() || account.email.is_empty() {
            return Err(Error::Invalid);
        }
        if self.connected_only && account.sample {
            return Err(Error::Unavailable);
        }
        if let Some(old) = self.boxes.get(&account.id) {
            if old.account.provider != account.provider
                || !old.account.email.eq_ignore_ascii_case(&account.email)
                || old.account.sample != account.sample
            {
                return Err(Error::WrongAccount);
            }
            return Ok(());
        }
        // A hidden sample still owns its ID. Refuse before creating any file.
        if self.connected_only
            && self.catalog.query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1)",
                [&account.id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Error::WrongAccount);
        }
        let generation = random_id();
        let mut key = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng
            .try_fill_bytes(key.as_mut())
            .map_err(|_| Error::Storage)?;
        self.catalog
            .execute("INSERT INTO cleanup VALUES(?1)", [&generation])?;
        let path = self.path(&generation)?;
        let db = open_db(&path, key.as_slice())?;
        apply_schema(&db)?;
        outbox::migrate_and_recover(&db, &account)?;
        if let Some(settings) = server_settings {
            put_setting(&db, "serverSettings", &settings)?;
        }
        let pending = if let Some(readers) = &self.readers {
            let pair = readers::read_pair(&path, key.as_slice(), &account, &generation)?;
            Some((readers.update()?, pair))
        } else {
            None
        };
        let tx = self.catalog.transaction()?;
        tx.execute(
            "INSERT INTO accounts VALUES(?1,?2,?3,?4)",
            params![account.id, generation, json(&account)?, key.as_slice()],
        )?;
        tx.execute("DELETE FROM cleanup WHERE generation=?1", [&generation])?;
        tx.commit()?;
        if let Some((mut slots, pair)) = pending {
            slots.insert(pair);
        }
        self.boxes.insert(
            account.id.clone(),
            Mailbox {
                account,
                generation,
                #[cfg(any(windows, test))]
                checkpoints: checkpoint::Worker::attach(&db, &path, key.as_slice()),
                db,
            },
        );
        Ok(())
    }
    pub fn set_signature(&mut self, id: &str, text: &str) -> Result<Account> {
        if text.len() > 32_768 || text.contains('\0') {
            return Err(Error::Invalid);
        }
        let mailbox = self.mailbox(id)?;
        let mut account = mailbox.account.clone();
        account.signature = if text.trim().is_empty() {
            String::new()
        } else {
            text.replace("\r\n", "\n").replace('\r', "\n")
        };
        if mailbox.account.signature == account.signature {
            return Ok(account);
        }
        mailbox.remember_reply_signatures()?;
        let changed = self.catalog.execute(
            "UPDATE accounts SET profile=?1 WHERE id=?2",
            params![json(&account)?, id],
        )?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        self.mailbox_mut(id)?.account = account.clone();
        Ok(account)
    }
    pub fn remove(&mut self, id: &str, discard_unsent: bool) -> Result<()> {
        let m = self.mailbox(id)?;
        if !discard_unsent && m.has_unsent()? {
            return Err(Error::Unsent);
        }
        let readers = self
            .readers
            .as_ref()
            .map(InboxReaders::update)
            .transpose()?;
        let tx = self.catalog.transaction()?;
        tx.execute(
            "INSERT INTO cleanup SELECT generation FROM accounts WHERE id=?1",
            [id],
        )?;
        tx.execute("DELETE FROM accounts WHERE id=?1", [id])?;
        tx.commit()?;
        if let Some(mut slots) = readers {
            slots.remove(id);
        }
        let removed = self.boxes.remove(id).ok_or(Error::Storage)?.generation;
        self.catalog
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        self.cleanup(Some(&removed))
    }

    /// Keep failed removals in the journal. Report a file error to the caller
    /// removing that mailbox, while still retrying every independent entry.
    fn cleanup(&self, requested: Option<&str>) -> Result<()> {
        let entries = self
            .catalog
            .prepare("SELECT generation FROM cleanup")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut failed = false;
        for generation in entries {
            self.path(&generation)?;
            let mut blocked = false;
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let path = self.dir.join(format!("{generation}.db{suffix}"));
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => blocked = true,
                }
            }
            if blocked {
                failed |= requested == Some(generation.as_str());
            } else {
                self.catalog
                    .execute("DELETE FROM cleanup WHERE generation=?1", [generation])?;
            }
        }
        if failed { Err(Error::Storage) } else { Ok(()) }
    }
    pub fn mailbox(&self, id: &str) -> Result<&Mailbox> {
        self.boxes.get(id).ok_or(Error::WrongAccount)
    }
    pub fn mailbox_mut(&mut self, id: &str) -> Result<&mut Mailbox> {
        self.boxes.get_mut(id).ok_or(Error::WrongAccount)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Mailbox> {
        self.boxes.values()
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Mailbox> {
        self.boxes.values_mut()
    }
    pub fn accounts(&self) -> Vec<Account> {
        self.iter().map(|m| m.account.clone()).collect()
    }
}
// A successful poll often leaves flags such as offline unchanged. Don't
// dirty the encrypted database or sync its WAL just to write the same value.
fn put_setting(db: &Connection, key: &str, encoded: &str) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO settings(k,v) VALUES(?1,?2)
         ON CONFLICT(k) DO UPDATE SET v=excluded.v WHERE settings.v<>excluded.v",
    )?
    .execute(params![key, encoded])?;
    Ok(())
}

impl Mailbox {
    pub fn set<T: Serialize>(&self, k: &str, v: &T) -> Result<()> {
        put_setting(&self.db, k, &json(v)?)
    }
    pub fn get<T: DeserializeOwned>(&self, k: &str) -> Result<Option<T>> {
        self.db
            .query_row("SELECT v FROM settings WHERE k=?1", [k], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|v| parse(&v))
            .transpose()
    }
    pub fn clear(&self, k: &str) -> Result<()> {
        self.db.execute("DELETE FROM settings WHERE k=?1", [k])?;
        Ok(())
    }
    /// Only a complete refresh can qualify Inbox Zero. Keep its time for
    /// Accounts if a later attempt goes offline or has more pages to fetch.
    pub fn invalidate_refresh(&self) -> Result<()> {
        self.db.execute(
            "UPDATE OR REPLACE settings SET k='previousFullRefresh' WHERE k='lastFullRefresh'",
            [],
        )?;
        Ok(())
    }

    pub fn last_synced_at(&self, clock: i64) -> Result<Option<i64>> {
        if self.account.sample {
            return Ok(None);
        }
        let at = match self.get::<i64>("lastFullRefresh")? {
            Some(at) => Some(at),
            None => self.get("previousFullRefresh")?,
        };
        Ok(at.filter(|at| *at > 0 && *at <= clock))
    }

    /// Clear the incoming and SMTP pauses together once the replacement
    /// credential is in the system vault. Missing offline defaults to false.
    pub fn resume_servers(&self) -> Result<()> {
        self.db.execute(
            "DELETE FROM settings WHERE k IN (
                'offline','retryAfter','loginRequired','outgoingError','smtpFailures','smtpRetryAfter'
            )",
            [],
        )?;
        Ok(())
    }
    pub fn status(&self) -> Result<(bool, bool)> {
        Ok((
            self.get("incomplete")?.unwrap_or(!self.account.sample)
                || self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM missing_content) OR EXISTS(SELECT 1 FROM recheck)
                         OR EXISTS(SELECT 1 FROM deferred_reads) OR EXISTS(SELECT 1 FROM imap_moves)",
                    [],
                    |r| r.get::<_, bool>(0),
                )?,
            self.get("offline")?.unwrap_or(false),
        ))
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[test]
    fn delayed_release_allows_reopening_but_never_steals_a_live_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mail.lock");
        let open = || {
            std::fs::File::options()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)
                .unwrap()
        };
        let mut previous = Some(Owner::acquire(open(), &[], |_| panic!("uncontended")).unwrap());
        let mut slept = Vec::new();
        let current = Owner::acquire(open(), &[10, 20, 40], |wait| {
            slept.push(wait.as_millis());
            if slept.len() == 2 {
                drop(previous.take());
            }
        })
        .unwrap();
        assert_eq!(slept, [10, 20]);
        slept.clear();
        assert!(matches!(
            Owner::acquire(open(), &[10, 20], |wait| slept.push(wait.as_millis())),
            Err(Error::Conflict)
        ));
        assert_eq!(slept, [10, 20]);
        assert!(matches!(
            Owner::acquire(open(), &[], |_| panic!("no retry")),
            Err(Error::Conflict)
        ));
        drop(current);
        assert!(Owner::acquire(open(), &[10], |_| panic!("already released")).is_ok());
    }
}
