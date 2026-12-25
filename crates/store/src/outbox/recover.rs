//! Runs once per open, before anything can claim work.
use super::*;

/// Moves rows of builds that kept everything in `outbox`, `drafts` and `reminders` to the tables
/// added since. Finds nothing the next time.
pub(super) fn adopt(db: &Connection, account: &Account) -> Result<()> {
    // Conflict codes 1 and 2 covered every failed or interrupted sync, and deletes as well. Only a
    // delete was ever claimed for a draft without unsynced edits.
    db.execute_batch(
        "INSERT OR IGNORE INTO draft_copies(draft,internet_id,doubt)
            SELECT id,id||'@spoke.invalid',conflict IN (1,2) FROM drafts WHERE remote IS NOT NULL OR conflict IN (1,2);
        UPDATE drafts SET conflict=CASE WHEN coalesce(synced,-1)>=revision OR id IN (SELECT id FROM outbox WHERE state='submitted')
            THEN 3 ELSE 0 END WHERE conflict IN (1,2);
        INSERT OR IGNORE INTO retired(draft) SELECT id FROM drafts WHERE conflict=3;",
    )?;
    let sends = db
        .prepare(
            "SELECT o.internet_id,o.payload,CASE o.state WHEN 'queued' THEN NULL ELSE o.due END,coalesce(s.sender,'')
            FROM outbox o LEFT JOIN origins s ON s.id=o.id
            WHERE o.state<>'submitted' AND o.internet_id NOT IN (SELECT internet_id FROM attempts)",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (internet_id, payload, started, sender) in sends {
        let Ok(d) = parse::<Draft>(&payload) else {
            continue;
        };
        evidence::prepare(db, &internet_id, &d, &address::addresses(&sender))?;
        db.execute(
            "UPDATE attempts SET started=?1 WHERE internet_id=?2",
            params![started, internet_id],
        )?;
    }
    let reminders = db
        .prepare(
            "SELECT draft,participants,tid FROM reminders WHERE parent NOT IN (SELECT internet_id FROM attempts)",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (draft, people, tid) in reminders {
        // Names were stored along with addresses.
        let people = parse::<Vec<String>>(&people)
            .unwrap_or_default()
            .iter()
            .flat_map(|p| address::addresses(p))
            .collect::<Vec<_>>();
        db.execute(
            "UPDATE reminders SET participants=?1 WHERE draft=?2",
            params![json(&people)?, draft],
        )?;
        db.execute(
            "INSERT OR IGNORE INTO attempts(internet_id,draft,revision,tid,participants,remind_at,started,sent_at,replied)
            SELECT parent,draft,-1,tid,participants,due,sent_at,sent_at,state='answered' FROM reminders WHERE draft=?1",
            [draft],
        )?;
        evidence::revisit(db, account.provider, &tid)?;
    }
    // Sent copies that were cached but not recognised.
    let copies = db
        .prepare(
            "SELECT m.payload,s.sender FROM outbox o JOIN messages m ON m.internet_id=o.internet_id JOIN origins s ON s.id=o.id
            WHERE o.state IN ('queued','sending','uncertain','failed') AND m.folder NOT IN ('drafts','spam','trash')",
        )?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (payload, sender) in copies {
        let Ok(m) = parse::<Message>(&payload) else {
            continue;
        };
        if address::addresses(&m.from) == address::addresses(&sender)
            && let Some(a) = evidence::attempt(db, &m.internet_id)?
        {
            evidence::sent_copy(db, account, &a, &m)?;
        }
    }
    Ok(())
}
