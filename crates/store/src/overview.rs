//! Navigation uses metadata. Only visible draft lists request excerpts.
//! Copied addresses stay in the selected conversation or a single explicit Cc lookup.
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
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cc_preview: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bcc_preview: String,
}

// Keep the first 500 characters. Make truncation visible even when the row wraps.
pub(crate) fn address_preview(value: Option<String>) -> String {
    let mut text = value.unwrap_or_default();
    if text.trim().is_empty() {
        return String::new();
    }
    if let Some((end, _)) = text.char_indices().nth(500) {
        text.truncate(end);
        text.push('…');
    }
    text
}

/// The saved reply and its verified context, read in the same snapshot.
pub struct OpenedThreadDraft {
    pub draft: spoke_model::Draft,
    pub sender: String,
    pub preview: String,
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
    pub fn add_draft_preview(&self, row: &mut DraftRow, thread: Option<&str>) -> Result<()> {
        if row.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT substr(json_extract(payload,'$.body'),1,1024),
                    CASE WHEN ?3 IS NOT NULL THEN substr(json_extract(payload,'$.cc'),1,501) END,
                    CASE WHEN ?3 IS NOT NULL THEN substr(json_extract(payload,'$.bcc'),1,501) END
               FROM drafts d WHERE d.id=?1 AND d.revision=?2 AND d.conflict<>3
                AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=d.id)
                AND (?3 IS NULL OR EXISTS (SELECT 1 FROM origins o WHERE o.id=d.id AND o.tid=?3))",
        )?;
        (row.preview, row.cc_preview, row.bcc_preview) = stmt
            .query_row(params![&row.id, row.revision, thread], |r| {
                Ok((
                    mail::draft_excerpt(&r.get::<_, String>(0)?),
                    address_preview(r.get(1)?),
                    address_preview(r.get(2)?),
                ))
            })
            .optional()?
            .unwrap_or_default();
        Ok(())
    }

    /// Show Cc for one displayed revision. Keep Bcc, text and attachments out of the result.
    pub fn draft_cc_preview(&self, id: &str, revision: i64) -> Result<String> {
        if id.is_empty() || revision < 0 {
            return Err(Error::Invalid);
        }
        let cc = self
            .db
            .prepare_cached(
                "SELECT substr(json_extract(d.payload,'$.cc'),1,501)
               FROM drafts d WHERE d.id=?1 AND d.revision=?2 AND d.conflict<>3
                AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=d.id)
                AND NOT EXISTS (SELECT 1 FROM retired r WHERE r.draft=d.id)",
            )?
            .query_row(params![id, revision], |row| row.get(0))
            .optional()?
            .ok_or(Error::Conflict)?;
        let preview = address_preview(cc);
        if preview.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(preview)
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
        let sender = self.sender(&draft)?;
        tx.commit()?;
        Ok(OpenedThreadDraft {
            sender,
            preview: mail::draft_excerpt(&draft.body),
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
            cc_preview: String::new(),
            bcc_preview: String::new(),
        })
    }
}
