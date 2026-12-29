//! Device-local pairing storage. The caller must exclude the store directory
//! from backup and sync and open only one phone or desktop per vault.

use super::{Error, Mailbox, Owner, Result, Store, open_db};
use rand::TryRngCore;
use rusqlite::{Connection, ErrorCode, params, types::ValueRef};
use spoke_model::Provider;
use spoke_pair::{Journal, MAX_RECORD, SecretBytes, SecretStore, StoreError};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const SECRETS: &str = "pairing.db";
const JOURNAL: &str = "pairing-removals.db";
const RECORDS: [&str; 2] = ["pairing.desktop", "pairing.phone"];
const NOTES: [&str; 2] = ["pairing.desktop.removals", "pairing.phone.removals"];

pub struct Vault {
    pub secrets: Arc<dyn SecretStore>,
    pub journal: Arc<dyn Journal>,
}

impl Mailbox {
    /// A paired computer receives text outside the phone. Connected Gmail
    /// remains limited to models on the phone itself.
    pub fn allows_paired_replies(&self) -> bool {
        self.account.sample
            || matches!(
                self.account.provider,
                Provider::Graph | Provider::Imap | Provider::Pop3
            )
    }
}

impl Store {
    pub fn pairing_initialized(&self) -> Result<bool> {
        Ok(self.catalog.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='pairing')",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn pairing_enabled(&self) -> Result<bool> {
        Ok(self.pairing_initialized()?
            && self
                .catalog
                .query_row("SELECT enabled FROM pairing WHERE id=1", [], |r| {
                    r.get::<_, bool>(0)
                })?)
    }

    /// Set true only after reset and open succeeded. Set false before erase.
    pub fn set_pairing_enabled(&mut self, enabled: bool) -> Result<()> {
        if !enabled && !self.pairing_initialized()? {
            return Ok(());
        }
        let tx = self.catalog.transaction()?;
        if tx.execute(
            "UPDATE pairing SET enabled=?1 WHERE id=1 AND ready=1",
            [enabled],
        )? != 1
        {
            return Err(Error::Storage);
        }
        if !enabled {
            tx.execute_batch("DROP TABLE IF EXISTS pairing_permissions;")?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A replacement computer must never inherit access, even after a crash
    /// between updating the trust store and reopening the mailbox.
    pub fn clear_pairing_permissions(&self) -> Result<()> {
        self.catalog
            .execute_batch("DROP TABLE IF EXISTS pairing_permissions;")?;
        Ok(())
    }

    /// Consent belongs to one mailbox installation, even when the same account
    /// ID is reused later. No table is needed until the first grant.
    pub fn pairing_permission(&self, account: &str) -> Result<bool> {
        let m = self.mailbox(account)?;
        if !m.allows_paired_replies()
            || !self.pairing_enabled()?
            || !self.has_pairing_permissions()?
        {
            return Ok(false);
        }
        Ok(self.catalog.query_row(
            "SELECT EXISTS(SELECT 1 FROM pairing_permissions WHERE generation=?1)",
            [&m.generation],
            |r| r.get(0),
        )?)
    }

    fn has_pairing_permissions(&self) -> Result<bool> {
        Ok(self.catalog.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='pairing_permissions')",
            [],
            |r| r.get::<_, bool>(0),
        )?)
    }

    pub fn set_pairing_permission(&self, account: &str, enabled: bool) -> Result<()> {
        let mailbox = self.mailbox(account)?;
        if enabled {
            if !mailbox.allows_paired_replies() || !self.pairing_enabled()? {
                return Err(Error::Unavailable);
            }
            self.catalog.execute_batch(
                "CREATE TABLE IF NOT EXISTS pairing_permissions(
                    generation TEXT PRIMARY KEY REFERENCES accounts(generation) ON DELETE CASCADE
                ) STRICT;",
            )?;
            self.catalog.execute(
                "INSERT OR IGNORE INTO pairing_permissions VALUES(?1)",
                [&mailbox.generation],
            )?;
        } else if self.has_pairing_permissions()? {
            self.catalog.execute(
                "DELETE FROM pairing_permissions WHERE generation=?1",
                [&mailbox.generation],
            )?;
        }
        Ok(())
    }

    /// Call for the first time only on explicit opt-in. Commit the keys before
    /// creating either file so interrupted setup can resume with the same keys.
    pub fn pairing_vault(&mut self) -> Result<Vault> {
        // Only outstanding vault handles prevent a second vault. Inbox
        // snapshots also keep the directory locked, but never use these files.
        if Arc::get_mut(&mut self.vault_lease).is_none() {
            return Err(Error::Conflict);
        }
        let secrets = self.dir.join(SECRETS);
        let journal = self.dir.join(JOURNAL);
        if !self.pairing_initialized()? {
            for path in [&secrets, &journal] {
                if path.try_exists().map_err(|_| Error::Storage)? {
                    return Err(Error::Storage);
                }
            }
            let mut keys = Zeroizing::new([0u8; 64]);
            rand::rngs::OsRng
                .try_fill_bytes(keys.as_mut())
                .map_err(|_| Error::Storage)?;
            let tx = self.catalog.transaction()?;
            tx.execute_batch(
                "CREATE TABLE pairing(
                    id INTEGER PRIMARY KEY CHECK(id=1),
                    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
                    ready INTEGER NOT NULL CHECK(ready IN (0,1) AND ready>=enabled),
                    keys BLOB NOT NULL CHECK(length(keys)=64)
                ) STRICT;",
            )?;
            tx.execute("INSERT INTO pairing VALUES(1,0,0,?1)", [keys.as_slice()])?;
            tx.commit()?;
        }
        let (ready, keys) =
            self.catalog
                .query_row("SELECT ready,keys FROM pairing WHERE id=1", [], |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        Zeroizing::new(r.get::<_, Vec<u8>>(1)?),
                    ))
                })?;
        if keys.len() != 64 || keys[..32] == keys[32..] {
            return Err(Error::Storage);
        }
        let vault = Vault {
            secrets: self.open_pairing_db(&secrets, &keys[..32], RECORDS, ready)?,
            journal: self.open_pairing_db(&journal, &keys[32..], NOTES, ready)?,
        };
        if !ready {
            self.catalog
                .execute("UPDATE pairing SET ready=1 WHERE id=1", [])?;
        }
        Ok(vault)
    }

    fn open_pairing_db(
        &self,
        path: &Path,
        key: &[u8],
        names: [&'static str; 2],
        ready: bool,
    ) -> Result<Arc<Records>> {
        if ready && !path.is_file() {
            return Err(Error::Storage);
        }
        let mut db = open_db(path, key)?;
        // A committed removal must never depend on retaining a separate WAL.
        // EXTRA includes FULL and also syncs the directory after journal deletion.
        let mode: String = db.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        if mode != "delete" {
            return Err(Error::Storage);
        }
        db.execute_batch("PRAGMA synchronous=EXTRA; PRAGMA fullfsync=ON;")?;
        if !ready {
            let tx = db.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS records(name TEXT PRIMARY KEY, value BLOB) STRICT;",
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO records VALUES(?1,NULL),(?2,NULL)",
                names,
            )?;
            tx.commit()?;
        }
        // Keep a permanent row even when empty. Losing a row is a storage
        // failure, never an indication that a pending removal was completed.
        let count: i64 = db.query_row(
            "SELECT count(*) FROM records WHERE name IN (?1,?2)",
            names,
            |r| r.get(0),
        )?;
        if count != 2 {
            return Err(Error::Storage);
        }
        Ok(Arc::new(Records {
            names,
            db: Mutex::new(db),
            _lease: self.vault_lease.clone(),
            _owner: self._owner.clone(),
        }))
    }
}

type StorageResult<T> = std::result::Result<T, StoreError>;

struct Records {
    names: [&'static str; 2],
    db: Mutex<Connection>,
    _lease: Arc<()>,
    _owner: Arc<Owner>,
}

fn failure(error: rusqlite::Error) -> StoreError {
    match error.sqlite_error_code() {
        Some(
            ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::PermissionDenied
            | ErrorCode::ReadOnly,
        ) => StoreError::Locked,
        _ => StoreError::Failed,
    }
}

impl Records {
    fn read(&self, key: &str) -> StorageResult<Option<Vec<u8>>> {
        if !self.names.contains(&key) {
            return Err(StoreError::Failed);
        }
        self.db
            .lock()
            .map_err(|_| StoreError::Failed)?
            .query_row(
                "SELECT value FROM records WHERE name=?1",
                [key],
                |r| match r.get_ref(0)? {
                    ValueRef::Null => Ok(None),
                    ValueRef::Blob(bytes) if (1..=MAX_RECORD).contains(&bytes.len()) => {
                        Ok(Some(bytes.to_vec()))
                    }
                    _ => Err(rusqlite::Error::InvalidQuery),
                },
            )
            .map_err(failure)
    }

    fn write(&self, key: &str, value: Option<&[u8]>) -> StorageResult<()> {
        if !self.names.contains(&key)
            || value.is_some_and(|bytes| !(1..=MAX_RECORD).contains(&bytes.len()))
        {
            return Err(StoreError::Failed);
        }
        let changed = self
            .db
            .lock()
            .map_err(|_| StoreError::Failed)?
            .execute(
                "UPDATE records SET value=?1 WHERE name=?2",
                params![value, key],
            )
            .map_err(failure)?;
        if changed != 1 {
            return Err(StoreError::Failed);
        }
        Ok(())
    }
}

impl SecretStore for Records {
    fn load(&self, key: &str) -> StorageResult<Option<SecretBytes>> {
        self.read(key).map(|v| v.map(SecretBytes::new))
    }

    fn save(&self, key: &str, value: &SecretBytes) -> StorageResult<()> {
        self.write(key, Some(value.expose()))
    }

    fn remove(&self, key: &str) -> StorageResult<()> {
        self.write(key, None)
    }
}

impl Journal for Records {
    fn load(&self, key: &str) -> StorageResult<Option<Vec<u8>>> {
        self.read(key)
    }

    fn save(&self, key: &str, note: &[u8]) -> StorageResult<()> {
        self.write(key, Some(note))
    }

    fn remove(&self, key: &str) -> StorageResult<()> {
        self.write(key, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    const ROOT: [u8; 32] = [7; 32];
    const PRIVATE: &[u8] = b"synthetic device record kept private";
    const REMOVE_ALL: &[u8] = br#"{"version":1,"all":true,"removed":[]}"#;

    #[test]
    fn restart_finishes_an_interrupted_erase_before_loading_trust() {
        let dir = tempdir().unwrap();
        {
            let mut store = Store::open(dir.path(), &ROOT).unwrap();
            assert!(!store.pairing_enabled().unwrap());
            store.set_pairing_enabled(false).unwrap();
            assert!(!store.pairing_initialized().unwrap());
            let vault = store.pairing_vault().unwrap();
            assert!(matches!(store.pairing_vault(), Err(Error::Conflict)));
            store.set_pairing_enabled(true).unwrap();
            vault
                .secrets
                .save(RECORDS[0], &SecretBytes::new(PRIVATE.to_vec()))
                .unwrap();
            vault.journal.save(NOTES[0], REMOVE_ALL).unwrap();
            drop(store);
            assert!(matches!(
                Store::open(dir.path(), &ROOT),
                Err(Error::Conflict)
            ));
        }
        for entry in fs::read_dir(dir.path()).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            for plaintext in [PRIVATE, REMOVE_ALL] {
                assert!(!bytes.windows(plaintext.len()).any(|w| w == plaintext));
            }
        }
        let mut store = Store::open(dir.path(), &ROOT).unwrap();
        assert!(store.pairing_enabled().unwrap());
        let vault = store.pairing_vault().unwrap();
        assert_eq!(
            vault.secrets.load(RECORDS[0]).unwrap().unwrap().expose(),
            PRIVATE
        );
        assert_eq!(vault.journal.load(NOTES[0]).unwrap().unwrap(), REMOVE_ALL);
        // This opaque record cannot parse. The pending erase must run first.
        let _desktop =
            spoke_pair::Desktop::open(vault.secrets.clone(), vault.journal.clone(), "Test")
                .unwrap();
        assert!(vault.secrets.load(RECORDS[0]).unwrap().is_none());
        assert!(vault.journal.load(NOTES[0]).unwrap().is_none());
    }

    #[test]
    fn either_vault_handle_prevents_reopening_but_inbox_readers_do_not() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path(), &ROOT).unwrap();
        let readers = store.inbox_readers().unwrap();
        let first = store.pairing_vault().unwrap();
        drop(first.secrets);
        assert!(matches!(store.pairing_vault(), Err(Error::Conflict)));
        drop(first.journal);
        let second = store.pairing_vault().unwrap();
        drop(readers);
        drop(second.journal);
        assert!(matches!(store.pairing_vault(), Err(Error::Conflict)));
        drop(second.secrets);
        assert!(store.pairing_vault().is_ok());
    }

    #[test]
    fn lost_journal_is_never_recreated() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path(), &ROOT).unwrap();
        let vault = store.pairing_vault().unwrap();
        vault.journal.save(NOTES[1], REMOVE_ALL).unwrap();
        drop(vault);
        fs::remove_file(dir.path().join(JOURNAL)).unwrap();
        assert!(matches!(store.pairing_vault(), Err(Error::Storage)));
        assert!(!dir.path().join(JOURNAL).exists());
    }

    #[test]
    fn lock_blocks_secrets_but_not_removal_notes() {
        let dir = tempdir().unwrap();
        let mut store = Store::open(dir.path(), &ROOT).unwrap();
        let vault = store.pairing_vault().unwrap();
        let key = store
            .catalog
            .query_row("SELECT substr(keys,1,32) FROM pairing", [], |row| {
                Ok(Zeroizing::new(row.get::<_, Vec<u8>>(0)?))
            })
            .unwrap();
        let blocker = store
            .open_pairing_db(&store.dir.join(SECRETS), &key, RECORDS, true)
            .unwrap();
        let lock = blocker.db.lock().unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert!(matches!(
            vault.secrets.load(RECORDS[1]),
            Err(StoreError::Locked)
        ));
        vault.journal.save(NOTES[1], REMOVE_ALL).unwrap();
        lock.execute_batch("ROLLBACK").unwrap();
        assert_eq!(vault.journal.load(NOTES[1]).unwrap().unwrap(), REMOVE_ALL);
        assert!(vault.secrets.load(RECORDS[1]).unwrap().is_none());
        assert!(vault.secrets.remove(NOTES[1]).is_err());
        assert!(vault.journal.load(RECORDS[0]).is_err());
        assert!(vault.journal.save(NOTES[0], &[0; MAX_RECORD + 1]).is_err());
        lock.execute("DELETE FROM records WHERE name=?1", [RECORDS[1]])
            .unwrap();
        assert!(matches!(
            vault.secrets.load(RECORDS[1]),
            Err(StoreError::Failed)
        ));
    }
}
