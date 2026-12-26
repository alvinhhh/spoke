//! Runs once per open, before anything can claim work.
use super::*;
use spoke_model::Provider;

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
    restore_reply_headers(db, account)?;
    evidence::restore_reply_times(db, account)?;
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

// Older mailboxes retained the provider draft reference but not the wire ID
// seen in Sent. Only the immutable item of that confirmed send can supply it.
fn restore_reply_headers(db: &Connection, account: &Account) -> Result<()> {
    if db.execute(
        "INSERT OR IGNORE INTO settings(k,v) VALUES('reply-headers-v1','true')",
        [],
    )? == 0
    {
        return Ok(());
    }
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM reminders WHERE state='active')
        OR EXISTS(SELECT 1 FROM drafts) OR EXISTS(SELECT 1 FROM outbox WHERE state<>'submitted')",
        [],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO reply_headers(message_row,wire)
        SELECT message_row,wire FROM cached_reply_headers",
        [],
    )?;
    if account.provider == Provider::Gmail && !account.sample {
        // The prior build already verified a Sent copy. Time and thread can
        // narrow the candidates, but only Gmail can verify the original ID.
        db.execute(
            "INSERT OR IGNORE INTO reply_header_checks(internet_id,uid)
             SELECT a.internet_id,m.uid FROM reminders r JOIN attempts a ON r.parent=a.internet_id
             JOIN draft_copy_refs c USING(internet_id)
             JOIN messages m ON m.tid=a.tid AND m.sent_at=a.sent_at
             WHERE r.state='active' AND a.confirmed=1 AND m.internet_id<>a.internet_id
             AND m.folder NOT IN ('drafts','spam','trash')
             AND (m.folder='sent' OR EXISTS (SELECT 1 FROM json_each(m.labels) WHERE value='SENT'))
             AND NOT EXISTS(SELECT 1 FROM reply_aliases w WHERE w.internet_id=a.internet_id)",
            [],
        )?;
    }
    if account.provider != Provider::Graph {
        return Ok(());
    }
    let mut active = db.prepare(
        "SELECT a.internet_id,a.tid,a.sent_at,c.remote,c.sender
         FROM reminders r JOIN attempts a ON r.parent=a.internet_id
         JOIN draft_copy_refs c ON a.internet_id=c.internet_id
         WHERE r.state='active' AND a.confirmed=1 AND c.remote IS NOT NULL
             AND a.tid IS NOT NULL AND a.sent_at IS NOT NULL",
    )?;
    let mut rows = active.query([])?;
    while let Some(row) = rows.next()? {
        let Some(uid) = drafts::graph_item(&row.get::<_, String>(3)?) else {
            continue;
        };
        let tid: String = row.get(1)?;
        let payload: Option<String> = db.query_row(
            "SELECT payload FROM messages WHERE uid=?1 AND tid=?2 AND sent_at=?3 AND folder NOT IN ('drafts','trash','spam')",
            params![uid, tid, row.get::<_, i64>(2)?], |r| r.get(0),
        ).optional()?;
        let Some(m) = payload.and_then(|p| parse::<Message>(&p).ok()) else {
            continue;
        };
        // A confirmed Graph item keeps its immutable ID when moved to Archive.
        if m.id == uid
            && m.account_id == account.id
            && !m.labels.iter().any(|l| l.eq_ignore_ascii_case("draft"))
            && address::addresses(&m.from) == [row.get::<_, String>(4)?.to_ascii_lowercase()]
            && let Some(a) = evidence::attempt(db, &row.get::<_, String>(0)?)?
        {
            evidence::remember_wire_id(db, &a, &m.internet_id)?;
            evidence::revisit(db, account.provider, &tid)?;
        }
    }
    Ok(())
}

/// One read of a pre-upgrade Gmail item. Never grants a delivery claim.
pub struct ReplyHeaderCheck {
    pub uid: String,
    pub original: String,
    pub wire: String,
    pub sender: String,
    generation: String,
}

impl Mailbox {
    /// Reserve at most one candidate per sync, after foreground changes.
    /// If the process exits or the read fails the item can be checked later.
    pub fn next_reply_check(&mut self, now: i64) -> Result<Option<ReplyHeaderCheck>> {
        if self.account.provider != Provider::Gmail || self.account.sample {
            return Ok(None);
        }
        let tx = self.db.transaction()?;
        let check = tx
            .query_row(
                "SELECT q.uid,q.internet_id,m.internet_id,c.sender
             FROM reply_header_checks q JOIN draft_copy_refs c USING(internet_id)
             JOIN reminders r ON r.parent=q.internet_id JOIN messages m ON m.uid=q.uid
             WHERE q.retry_at<=?1 AND r.state='active' ORDER BY q.retry_at LIMIT 1",
                [now],
                |r| {
                    Ok(ReplyHeaderCheck {
                        uid: r.get(0)?,
                        original: r.get(1)?,
                        wire: r.get(2)?,
                        sender: r.get(3)?,
                        generation: self.generation.clone(),
                    })
                },
            )
            .optional()?;
        if let Some(item) = &check {
            tx.execute(
                "UPDATE reply_header_checks SET retry_at=?1 WHERE uid=?2 AND internet_id=?3",
                params![now.saturating_add(300), item.uid, item.original],
            )?;
        }
        tx.commit()?;
        Ok(check)
    }

    pub fn resolve_reply_check(&mut self, item: &ReplyHeaderCheck, verified: bool) -> Result<()> {
        if self.account.provider != Provider::Gmail || item.generation != self.generation {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.transaction()?;
        let pending = tx.execute(
            "DELETE FROM reply_header_checks WHERE uid=?1 AND internet_id=?2",
            params![item.uid, item.original],
        )?;
        if verified
            && pending == 1
            && let Some(tid) = tx
                .query_row(
                    "SELECT r.tid FROM reminders r JOIN draft_copy_refs c ON c.internet_id=r.parent
                 JOIN messages m ON m.uid=?1 AND m.internet_id=?2
                 WHERE r.state='active' AND r.parent=?3 AND c.sender=?4",
                    params![item.uid, item.wire, item.original, item.sender],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            && let Some(a) = evidence::attempt(&tx, &item.original)?
        {
            evidence::remember_wire_id(&tx, &a, &item.wire)?;
            evidence::revisit(&tx, Provider::Gmail, &tid)?;
        }
        Ok(tx.commit()?)
    }
}
