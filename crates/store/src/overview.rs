//! Compact draft rows for navigation. Attachment bytes and body text only
//! cross the application boundary when the user opens one draft.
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
}

impl Mailbox {
    pub fn draft_rows(&self, limit: usize) -> Result<Vec<DraftRow>> {
        if !(1..=10_201).contains(&limit) {
            return Err(Error::Invalid);
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT id,updated,revision,substr(json_extract(payload,'$.subject'),1,500),
             substr(json_extract(payload,'$.to'),1,500),json_array_length(payload,'$.attachments')>0
             FROM drafts WHERE conflict<>3 AND id NOT IN (SELECT id FROM outbox)
             ORDER BY updated DESC,id LIMIT ?1",
        )?;
        Ok(stmt
            .query_map([limit as i64], |row| {
                Ok(DraftRow {
                    id: row.get(0)?,
                    account_id: self.account.id.clone(),
                    updated: row.get(1)?,
                    revision: row.get(2)?,
                    subject: row.get(3)?,
                    to: row.get(4)?,
                    has_attachments: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}
