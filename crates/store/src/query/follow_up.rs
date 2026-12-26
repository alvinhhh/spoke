use super::{Mailbox, ROWS, Result, Row, mail, params};
use crate::follow_up::{FollowUp, revision};

// A send may be represented by its local ID or the provider's replacement.
// Use the first visible To address only for an unambiguous Sent copy.
const RECIPIENT: &str = "(SELECT min(json_extract(s.payload,'$.to[0]'))
                 FROM messages s INDEXED BY internet
                 WHERE s.tid=f.tid AND f.parent<>''
                   AND s.internet_id IN (
                       SELECT f.parent UNION ALL
                       SELECT a.wire FROM reply_aliases a WHERE a.internet_id=f.parent
                       AND NOT EXISTS (SELECT 1 FROM reply_aliases b
                                       WHERE b.wire=a.wire AND b.internet_id<>a.internet_id)
                   )
                   AND s.folder NOT IN ('drafts','spam','trash')
                   AND (s.folder='sent' OR (? AND EXISTS (
                       SELECT 1 FROM json_each(s.labels) WHERE value='SENT')))
                   AND NOT EXISTS (SELECT 1 FROM json_each(s.labels) WHERE value='DRAFT' COLLATE NOCASE)
                 HAVING count(*)=1)";

impl Mailbox {
    fn read_follow_up(&self, row: &rusqlite::Row<'_>, base: usize) -> Result<FollowUp> {
        let draft_id: String = row.get(base)?;
        let parent: String = row.get(base + 1)?;
        let due = row.get(base + 2)?;
        let version: Option<String> = row.get(base + 3)?;
        Ok(FollowUp {
            revision: revision(
                &self.generation,
                &draft_id,
                &parent,
                due,
                version.as_deref(),
            ),
            draft_id,
            due,
            count: row.get(base + 4)?,
            recipient: row
                .get::<_, Option<String>>(base + 5)?
                .filter(|s| !s.trim().is_empty()),
        })
    }

    pub fn thread_follow_ups(&self, thread: &str) -> Result<Vec<FollowUp>> {
        let sql = format!(
            "SELECT f.draft,f.parent,f.due,f.version,count(*) OVER (),{RECIPIENT}
             FROM active_follow_ups f WHERE f.tid=? ORDER BY f.due,f.draft"
        );
        let mut stmt = self.db.prepare_cached(&sql)?;
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        let rows = stmt.query_and_then(params![gmail, thread], |r| self.read_follow_up(r, 0))?;
        rows.collect()
    }

    pub(super) fn list_follow_ups(&self, due_by: Option<i64>, limit: usize) -> Result<Vec<Row>> {
        let order = if due_by.is_some() {
            "t.sent_at DESC, t.tid"
        } else {
            "f.due, t.tid"
        };
        // Count all active reminders before applying the due cutoff. Only read
        // Sent payloads for the page, and leave ambiguous or missing copies blank.
        let sql = format!(
            "WITH ranked AS (
                SELECT tid,draft,parent,due,version,
                       row_number() OVER (PARTITION BY tid ORDER BY due,draft) AS pos,
                       count(*) OVER (PARTITION BY tid) AS active_count
                FROM active_follow_ups
             ), page AS MATERIALIZED (
                SELECT f.* FROM ranked f JOIN threads t ON t.tid=f.tid
                WHERE f.pos=1 AND f.due<=?
                ORDER BY {order} LIMIT ?
             )
             {ROWS}, f.draft,f.parent,f.due,f.version,f.active_count,
                {RECIPIENT}
             FROM page f JOIN threads t ON t.tid=f.tid JOIN messages m ON m.rowid=t.newest
             ORDER BY {order}"
        );
        let mut stmt = self.db.prepare_cached(&sql)?;
        let rows = stmt.query_and_then(
            params![
                due_by.unwrap_or(i64::MAX),
                limit as i64,
                mail::PREVIEW_VERSION,
                self.account.provider == spoke_model::Provider::Gmail,
            ],
            |r| -> Result<Row> {
                let mut row = self.read_row(r)?;
                row.follow_up = Some(self.read_follow_up(r, 14)?);
                Ok(row)
            },
        )?;
        rows.collect()
    }
}
