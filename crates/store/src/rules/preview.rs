use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Match {
    pub message_id: String,
    pub thread_id: String,
    sender: String,
    subject: String,
    at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Preview {
    pub matches: Vec<Match>,
    has_more: bool,
}

impl Preview {
    fn first_page(mut matches: Vec<Match>) -> Self {
        let has_more = matches.len() > PAGE;
        matches.truncate(PAGE);
        Self { matches, has_more }
    }
}

fn read_match(row: &rusqlite::Row<'_>) -> rusqlite::Result<Match> {
    Ok(Match {
        message_id: row.get(0)?,
        thread_id: row.get(1)?,
        sender: row.get(2)?,
        subject: row.get(3)?,
        at: row.get(4)?,
    })
}

pub(super) fn labels(db: &Connection, rule: &Rule) -> Result<Preview> {
    // Seek in timeline order. Read addresses only, never hydrate bodies or files.
    let mut stmt = db.prepare_cached(
        "SELECT uid,tid,json_extract(payload,'$.from'),subject,sent_at,has_files,
                CASE WHEN ?3 THEN coalesce(json_extract(payload,'$.to'),'[]') END,
                CASE WHEN ?3 THEN coalesce(json_extract(payload,'$.cc'),'[]') END
         FROM messages m
         WHERE folder <> 'drafts' AND (?2 IS NULL OR has_files=?2)
           AND NOT EXISTS (SELECT 1 FROM local_labels l WHERE l.uid=m.uid AND l.label_key=?1)
           AND NOT EXISTS (SELECT 1 FROM missing_content c WHERE c.uid=m.uid)
         ORDER BY sent_at DESC,uid DESC",
    )?;
    let mut rows = stmt.query(params![
        rule.label.to_lowercase(),
        rule.has_attachment,
        rule.recipient.is_some()
    ])?;
    let mut matches = Vec::new();
    while let Some(row) = rows.next()? {
        let entry = read_match(row)?;
        let addresses = |i: usize| -> Result<Vec<String>> {
            Ok(row
                .get::<_, Option<String>>(i)?
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default())
        };
        if rule.matches(
            &entry.sender,
            &addresses(6)?,
            &addresses(7)?,
            &entry.subject,
            row.get(5)?,
        ) {
            matches.push(entry);
            if matches.len() > PAGE {
                break;
            }
        }
    }
    Ok(Preview::first_page(matches))
}

pub(super) fn cleanup(db: &Connection, sender: &str, now: i64) -> Result<Preview> {
    let sender = address(sender)?;
    let cutoff = now.saturating_sub(7 * 86_400);
    // Archive operates on the whole conversation. Check every member, even
    // provider drafts suppressed by the thread summary. sent_at=0 is unknown.
    let mut stmt = db.prepare_cached(
        "SELECT m.uid,t.tid,json_extract(m.payload,'$.from'),m.subject,t.sent_at
         FROM threads t JOIN messages m ON m.rowid=t.newest
         WHERE t.inbox=1 AND t.starred=0 AND t.snooze<=?1 AND t.sent_at<=?2
           AND json_extract(m.payload,'$.from')=?3 COLLATE NOCASE
           AND NOT EXISTS (
             SELECT 1 FROM messages s WHERE s.tid=t.tid AND (
               s.folder NOT IN ('inbox','archive') OR s.starred<>0 OR s.sent_at<=0 OR s.sent_at>?2
               OR coalesce(json_extract(s.payload,'$.from'),'')<>?3 COLLATE NOCASE
               OR EXISTS (SELECT 1 FROM recheck r WHERE r.uid=s.uid)
               OR EXISTS (SELECT 1 FROM imap_moves i WHERE i.uid=s.uid)
               OR EXISTS (SELECT 1 FROM missing_content c WHERE c.uid=s.uid)))
           AND NOT EXISTS (SELECT 1 FROM reminders r WHERE r.tid=t.tid
               AND (r.state='active' OR r.sent_at>?2 OR r.due>?2))
           AND t.tid NOT IN (SELECT json_extract(payload,'$.threadId') FROM drafts
               WHERE json_extract(payload,'$.threadId') IS NOT NULL)
           AND t.tid NOT IN (SELECT o.tid FROM drafts d JOIN origins o ON o.id=d.id
               WHERE o.tid IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM outbox o WHERE o.tid=t.tid)
         ORDER BY t.sent_at DESC,t.tid LIMIT ?4",
    )?;
    let matches = stmt
        .query_map(params![now, cutoff, sender, PAGE as i64 + 1], read_match)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Preview::first_page(matches))
}
