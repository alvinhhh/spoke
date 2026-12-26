//! Navigation uses metadata. Only the visible Drafts page requests excerpts.
//! The full body and attachment bytes belong to openDraft.
use super::*;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DraftRow {
    pub id: String,
    pub account_id: String,
    pub updated: i64,
    pub revision: i64,
    pub subject: String,
    pub to: String,
    pub has_attachments: bool,
    pub has_cc: bool,
    pub has_bcc: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preview: String,
}

/// The saved reply and its verified context, read in the same snapshot.
pub struct OpenedThreadDraft {
    pub draft: spoke_model::Draft,
    pub current_parent: Option<spoke_model::Message>,
    pub reply_all: bool,
}

#[derive(Debug, Serialize, Copy, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OtherReply {
    Drafts,
    Outbox,
    Withdrawn,
    Uncertain,
}

impl Mailbox {
    /// A new editor must not hide an earlier delivery attempt. Prefer the
    /// warning with the greatest risk, without loading any draft text.
    pub fn other_reply(&self, tid: &str) -> Result<Option<OtherReply>> {
        let priority = self
            .db
            .prepare_cached(
                "SELECT max(CASE
                WHEN q.state IN ('sending','uncertain') THEN 4
                WHEN q.id IS NULL AND d.conflict<>3 AND EXISTS (
                    SELECT 1 FROM copy_risks a WHERE a.draft=o.id) THEN 3
                WHEN q.state IN ('queued','failed') THEN 2
                WHEN q.id IS NULL AND d.conflict<>3 THEN 1
                ELSE 0 END)
             FROM origins o LEFT JOIN drafts d ON d.id=o.id LEFT JOIN outbox q ON q.id=o.id
             WHERE o.tid=?1",
            )?
            .query_row([tid], |row| row.get::<_, Option<u8>>(0))?;
        Ok(match priority {
            Some(4) => Some(OtherReply::Uncertain),
            Some(3) => Some(OtherReply::Withdrawn),
            Some(2) => Some(OtherReply::Outbox),
            Some(1) => Some(OtherReply::Drafts),
            _ => None,
        })
    }

    /// Only reply drafts that can also be opened from the Drafts list.
    pub fn draft_thread(&self, draft: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT o.tid FROM origins o JOIN drafts d ON d.id=o.id
             WHERE o.id=?1 AND o.tid IS NOT NULL AND d.conflict<>3
             AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=d.id)",
            )?
            .query_row([draft], |r| r.get(0))
            .optional()?)
    }

    /// Only read the displayed revision, after paging the combined list.
    pub fn draft_preview(&self, row: &DraftRow) -> Result<String> {
        if row.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT substr(json_extract(payload,'$.body'),1,1024) FROM drafts
             WHERE id=?1 AND revision=?2 AND conflict<>3 AND id NOT IN (SELECT id FROM outbox)",
        )?;
        Ok(stmt
            .query_row(params![&row.id, row.revision], |r| {
                Ok(mail::draft_excerpt(&r.get::<_, String>(0)?))
            })
            .optional()?
            .unwrap_or_default())
    }

    /// An explicit selection from this thread. Never choose a different draft
    /// or create a new reply if the displayed revision is no longer available.
    pub fn open_thread_draft(
        &self,
        thread: &str,
        id: &str,
        revision: i64,
        require_single: bool,
    ) -> Result<OpenedThreadDraft> {
        if thread.is_empty() || id.is_empty() || revision < 0 {
            return Err(Error::Invalid);
        }
        let tx = self.db.unchecked_transaction()?;
        let (saved_revision, blocked, reply_all): (i64, bool, bool) = tx
            .query_row(
                // A change reported by the provider needs review. A missing
                // acknowledgment of our own write must not block offline edits.
                "SELECT d.revision, d.conflict<>0 OR d.synced<-1,
                        coalesce(t.reply_all,0)
                   FROM origins o JOIN drafts d ON d.id=o.id
                   LEFT JOIN reply_targets t ON t.draft=d.id
                  WHERE o.tid=?1 AND o.id=?2 AND d.conflict<>3
                    AND NOT EXISTS (SELECT 1 FROM retired r WHERE r.draft=d.id)",
                params![thread, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Unavailable)?;
        // A withdrawn copy or another delivery attempt on this thread needs
        // the same review as Reply. Leave that decision to Drafts and Outbox.
        if blocked
            || saved_revision != revision
            || self.other_reply(thread)? != Some(OtherReply::Drafts)
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            )?
            // A second draft may have appeared after the single-row preview.
            // Never guess which reply the person meant to open.
            || (require_single && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM origins o JOIN drafts d ON d.id=o.id
                                WHERE o.tid=?1 AND o.id<>?2 AND d.conflict<>3)",
                params![thread, id],
                |r| r.get::<_, bool>(0),
            )?)
        {
            return Err(Error::Conflict);
        }
        let draft = self.draft(id)?.ok_or(Error::Unavailable)?;
        if draft.id != id
            || draft.thread_id.as_deref() != Some(thread)
            || draft.account_id != self.account.id
        {
            return Err(Error::WrongAccount);
        }
        if draft.revision != revision {
            return Err(Error::Conflict);
        }
        let current_parent = self.current_reply_parent(&tx, thread, id)?;
        tx.commit()?;
        Ok(OpenedThreadDraft {
            draft,
            current_parent,
            reply_all,
        })
    }

    // Both lists project the same bounded metadata. Use the origins index to
    // select one conversation before sorting and paging, even in a large mailbox.
    const DRAFT_SUMMARY: &'static str =
        "SELECT d.id,d.updated,d.revision,substr(json_extract(d.payload,'$.subject'),1,500),
                substr(json_extract(d.payload,'$.to'),1,500),json_array_length(d.payload,'$.attachments')>0,
                coalesce(trim(json_extract(d.payload,'$.cc')),'')<>'',
                coalesce(trim(json_extract(d.payload,'$.bcc')),'')<>''
           FROM drafts d";

    pub fn thread_draft_rows(
        &self,
        thread: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<DraftRow>> {
        if thread.is_empty() || !(1..=201).contains(&limit) || offset > 10_000 {
            return Err(Error::Invalid);
        }
        let mut stmt = self.db.prepare_cached(&format!(
            "{} JOIN origins o ON o.id=d.id
             WHERE o.tid=?1 AND d.conflict<>3 AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=d.id)
             ORDER BY d.updated DESC,d.id LIMIT ?2 OFFSET ?3", Self::DRAFT_SUMMARY
        ))?;
        Ok(stmt
            .query_map(params![thread, limit as i64, offset as i64], |row| {
                self.draft_row(row)
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn draft_rows(&self, limit: usize) -> Result<Vec<DraftRow>> {
        if !(1..=10_201).contains(&limit) {
            return Err(Error::Invalid);
        }
        let mut stmt = self.db.prepare_cached(&format!(
            "{} WHERE d.conflict<>3 AND d.id NOT IN (SELECT id FROM outbox)
             ORDER BY d.updated DESC,d.id LIMIT ?1",
            Self::DRAFT_SUMMARY
        ))?;
        Ok(stmt
            .query_map([limit as i64], |row| self.draft_row(row))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn draft_row(&self, row: &rusqlite::Row<'_>) -> rusqlite::Result<DraftRow> {
        Ok(DraftRow {
            id: row.get(0)?,
            account_id: self.account.id.clone(),
            updated: row.get(1)?,
            revision: row.get(2)?,
            subject: row.get(3)?,
            to: row.get(4)?,
            has_attachments: row.get(5)?,
            has_cc: row.get(6)?,
            has_bcc: row.get(7)?,
            preview: String::new(),
        })
    }
}
