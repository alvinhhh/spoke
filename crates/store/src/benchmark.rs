//! Backfill diagnostics for the synthetic benchmark. Nothing here runs in a
//! normal build or changes the writer's checkpoint policy.
use crate::Mailbox;
use std::{cell::Cell, time::Instant};

thread_local! {
    // Each call applies one page synchronously on its own calling thread.
    static PAGE: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

pub(super) fn record(start: Instant, commit: Instant) {
    let end = Instant::now();
    PAGE.set(Some((
        (commit - start).as_nanos() as u64,
        (end - commit).as_nanos() as u64,
    )));
}

impl Mailbox {
    /// Take the timing once, on the writer thread, before releasing the store.
    /// NOOP observes frame counts without asking SQLite to write a checkpoint.
    pub fn take_page_timing(&self) -> Option<serde_json::Value> {
        let (prepare, transaction) = PAGE.take()?;
        // Older SQLite versions treat an unrecognized mode as PASSIVE.
        let frames: Option<(u32, u32)> = if rusqlite::version_number() >= 3_051_003 {
            self.db
                .query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                })
                .ok()
                .and_then(|(busy, log, copied)| {
                    (busy == 0 && copied <= log).then_some((log, copied))
                })
        } else {
            None
        };
        let threshold: Option<u32> = self
            .db
            .query_row("PRAGMA wal_autocheckpoint", [], |row| row.get(0))
            .ok();
        Some(serde_json::json!({
            "prepareNs": prepare, "transactionNs": transaction,
            "walFrames": frames.map(|(n, _)| n), "walCopied": frames.map(|(_, n)| n),
            "automaticAt": threshold
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use spoke_model::{Account, Provider};

    #[test]
    fn sampling_the_writer_neither_runs_a_checkpoint_nor_changes_its_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[83; 32]).unwrap();
        let account = Account {
            id: "m".into(),
            provider: Provider::Gmail,
            name: "Sam".into(),
            email: "sam@studio.example".into(),
            aliases: vec![],
            sample: true,
            signature: String::new(),
        };
        store.register(account).unwrap();
        let mailbox = store.mailbox("m").unwrap();
        mailbox
            .db
            .execute_batch(
                "PRAGMA wal_autocheckpoint=1300; PRAGMA wal_checkpoint(TRUNCATE);
                                   CREATE TABLE benchmark_probe (v TEXT);",
            )
            .unwrap();
        let sample = || {
            let start = Instant::now();
            record(start, start);
            let value = mailbox.take_page_timing().unwrap();
            assert!(mailbox.take_page_timing().is_none());
            value
        };
        for _ in 0..2 {
            let timing = sample();
            assert_eq!(timing["automaticAt"], 1300);
            assert!(timing["walFrames"].as_u64().unwrap() > 0);
            assert_eq!(timing["walCopied"], 0);
        }
        mailbox
            .db
            .execute_batch("PRAGMA wal_checkpoint(PASSIVE)")
            .unwrap();
        let timing = sample();
        assert_eq!(timing["walFrames"], timing["walCopied"]);
    }
}
