use super::*;
use std::collections::BTreeSet;

/// Local projection. The public image URL and the secret used to check it
/// never enter the feed, nor does the list of blind-copy recipients.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenActivityRow {
    pub account_id: String,
    pub event_id: String,
    pub recipient: Option<String>,
    pub recipient_count: u32,
    pub subject: String,
    pub first_load_at: i64,
    pub last_load_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_load_source: Option<spoke_model::LoadSource>,
    pub sample: bool,
    pub thread_id: Option<String>,
}

pub(super) fn remember(db: &Connection, id: &str, d: &spoke_model::Draft) -> Result<()> {
    // The outbox drops its payload when delivery is confirmed. Keep only
    // what the sender needs to recognise this message until the link expires.
    let mut addresses = BTreeSet::new();
    let mut recipient = None;
    for (position, field) in [&d.to, &d.cc, &d.bcc].into_iter().enumerate() {
        let Some(addrs) = crate::outbox::address::strict(field) else {
            // Older drafts may predate strict address validation.
            recipient = None;
            addresses.clear();
            break;
        };
        if position == 0 {
            recipient = addrs.first().cloned();
        }
        addresses.extend(addrs);
    }
    db.execute(
        "INSERT INTO image_activity(event,recipient,recipient_count,subject) VALUES(?1,?2,?3,?4)",
        params![
            id,
            recipient.filter(|_| addresses.len() == 1),
            u32::try_from(addresses.len()).map_err(|_| Error::Invalid)?,
            d.subject
        ],
    )?;
    Ok(())
}

impl Mailbox {
    /// The mailbox default only affects new drafts. A sender may also
    /// choose the image for one message and leave that default off.
    pub fn activity_origin(&self, now: i64) -> Result<Option<String>> {
        let settings = defaults(&self.db)?;
        let Some(origin) = settings.origin else {
            return Ok(None);
        };
        let active = settings.pixel
            || (!self.account.sample
                && self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM image_events WHERE origin=?1 AND expires>?2
                AND state IN ('active','missing') AND capability IS NOT NULL)",
                    params![origin, now],
                    |row| row.get::<_, bool>(0),
                )?);
        Ok(active.then_some(origin))
    }

    pub fn image_activity(&self, origin: &str, now: i64) -> Result<Vec<OpenActivityRow>> {
        self.prune_images(now)?;
        let mut statement = self.db.prepare_cached(
            "SELECT e.event,a.recipient,coalesce(a.recipient_count,0),
                    coalesce(a.subject,o.subject,''),e.first_load,
                    max(e.first_load,coalesce(a.last_load,0)) AS latest,t.tid,s.source
             FROM image_events e
             LEFT JOIN image_activity a ON a.event=e.event
             LEFT JOIN image_load_source s ON s.event=e.event AND s.loaded_at=a.last_load
             LEFT JOIN outbox o ON o.internet_id=e.internet_id
             LEFT JOIN attempts p ON p.internet_id=e.internet_id
             LEFT JOIN threads t ON t.tid=coalesce(p.tid,o.tid) AND t.trash=0
             WHERE e.origin=?1 AND e.state IN ('active','missing') AND e.first_load IS NOT NULL
             ORDER BY latest DESC,e.event LIMIT 100",
        )?;
        Ok(statement
            .query_map([origin], |row| {
                Ok(OpenActivityRow {
                    account_id: self.account.id.clone(),
                    event_id: row.get(0)?,
                    recipient: row.get(1)?,
                    recipient_count: row.get(2)?,
                    subject: row.get(3)?,
                    first_load_at: row.get(4)?,
                    last_load_at: row.get(5)?,
                    sample: self.account.sample,
                    thread_id: row.get(6)?,
                    last_load_source: row
                        .get::<_, Option<String>>(7)?
                        .and_then(|s| parse(&s).ok()),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Check previously unobserved messages first, then rotate through
    /// existing ones. A slow or unreachable service must not starve older mail.
    pub fn image_checks(&self, origin: &str, now: i64, limit: usize) -> Result<Vec<(String, i64)>> {
        self.prune_images(now)?;
        let limit = i64::try_from(limit).map_err(|_| Error::Invalid)?;
        let mut statement = self.db.prepare_cached(
            "SELECT e.event,coalesce(a.checked_at,0) AS checked FROM image_events e
             LEFT JOIN image_activity a ON a.event=e.event
             WHERE e.origin=?1 AND e.state IN ('active','missing') AND e.capability IS NOT NULL
             ORDER BY checked,e.created DESC,e.rowid DESC LIMIT ?2",
        )?;
        Ok(statement
            .query_map(params![origin, limit], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_image_check(&self, grant: &Grant, millis: i64) -> Result<()> {
        if self.db.execute(
            "INSERT INTO image_activity(event,checked_at)
             SELECT event,?2 FROM image_events WHERE event=?1 AND state IN ('active','missing')
             AND capability=?3 AND origin=?4
             ON CONFLICT(event) DO UPDATE SET checked_at=excluded.checked_at",
            params![
                grant.event.event_id,
                millis,
                grant.secret.as_str(),
                grant.event.origin
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
