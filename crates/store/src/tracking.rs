//! All choices, event capabilities and results stay in the mailbox's SQLCipher
//! database. A settings change cannot turn on tracking for a queued message.
use super::*;
use serde::Deserialize;

mod activity;
pub use activity::OpenActivityRow;

pub const LIFETIME: i64 = 14 * 86_400;
pub const SPOKE_ORIGIN: &str = "https://spoke-open.alvinhua.ng";
const SPOKE_LIFETIME: i64 = 365 * 86_400;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub origin: Option<String>,
    pub pixel: bool,
    pub receipt: bool,
    #[serde(default = "footer_on")]
    pub spoke_footer: bool,
}

fn footer_on() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            origin: None,
            pixel: false,
            receipt: false,
            spoke_footer: true,
        }
    }
}

pub(crate) fn install_footer(db: &Connection) -> Result<()> {
    // Existing drafts can inherit a preference. Already queued mail must leave
    // the device with exactly the options it had when the sender queued it.
    for (table, definition) in [
        ("tracking_choices", "INTEGER"),
        ("discard_delivery", "INTEGER"),
        ("delivery_choices", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name='spoke_footer')",
            [table],
            |row| row.get::<_, bool>(0),
        )? {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN spoke_footer {definition}"
            ))?;
        }
    }
    Ok(())
}

/// The choices the user saw before discarding. They are an upper bound on
/// what Undo may restore, never a request to configure a tracking service.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreDelivery {
    pub account_id: String,
    pub sample: bool,
    origin: Option<String>,
    pixel: bool,
    receipt: bool,
    spoke_footer: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub event_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    pub recipient_count: u32,
    pub subject: String,
    pub origin: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub first_load_at: Option<i64>,
    pub state: String,
}

// Intentionally neither serializable nor printable. Only for the worker.
pub struct Grant {
    pub event: Event,
    pub secret: Zeroizing<String>,
}

pub enum Update {
    Registered,
    Loaded {
        first: Option<i64>,
        last: Option<i64>,
        source: Option<spoke_model::LoadSource>,
        expires: i64,
    },
    Missing,
    Removing,
    Removed,
}

fn defaults(db: &Connection) -> Result<Settings> {
    let saved: Option<String> = db
        .query_row("SELECT v FROM settings WHERE k='tracking'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(saved.as_deref().map(parse).transpose()?.unwrap_or_default())
}

// An inherited footer should not become permanent because a sender changed
// receipts. Keep an explicit opt-out even if the mailbox later enables it.
fn footer_override(
    db: &Connection,
    draft: &str,
    enabled: bool,
    mailbox: bool,
) -> Result<Option<bool>> {
    // A sender who turns the footer off and back on explicitly has made
    // a per-message choice, even if it now matches the account default.
    let explicit = !enabled || !mailbox || db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tracking_choices WHERE draft=?1 AND spoke_footer IS NOT NULL)",
        [draft],
        |r| r.get::<_, bool>(0),
    )?;
    Ok(explicit.then_some(enabled))
}

pub(crate) fn resolve(db: &Connection, draft: &str) -> Result<Settings> {
    let mut selected = defaults(db)?;
    let choice: Option<(Option<String>, bool, Option<bool>)> = db
        .query_row(
            "SELECT origin, receipt, spoke_footer FROM tracking_choices WHERE draft=?1",
            [draft],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((origin, receipt, footer)) = choice {
        selected.spoke_footer = footer.unwrap_or(selected.spoke_footer);
        selected.pixel = origin.is_some() && origin == selected.origin;
        selected.receipt = receipt;
    }
    Ok(selected)
}

/// The delivery choices and optional reply binding share one expiration
/// and one use, even across restarts. Keep at most 1,024 recent discards.
pub(crate) fn remember_discard(db: &Connection, draft: &str) -> Result<()> {
    let choice = resolve(db, draft)?;
    let footer = footer_override(db, draft, choice.spoke_footer, defaults(db)?.spoke_footer)?;
    if !choice.pixel
        && !choice.receipt
        && footer.is_none()
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reply_targets WHERE draft=?1)",
            [draft],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO discard_delivery(draft,pixel,receipt,discarded_at,spoke_footer)
         SELECT id,?2,?3,unixepoch(),?4 FROM origins WHERE id=?1",
        params![draft, choice.pixel, choice.receipt, footer],
    )?;
    db.execute(
        "DELETE FROM discard_delivery
         WHERE discarded_at NOT BETWEEN unixepoch()-86400 AND unixepoch() OR rowid <= (
         SELECT rowid FROM discard_delivery ORDER BY rowid DESC LIMIT 1 OFFSET 1024)",
        [],
    )?;
    Ok(())
}

/// Called inside the recovery transaction on the first copy only. A replay
/// checks the original request and leaves later delivery preferences alone.
pub(crate) fn undo_delivery(
    db: &Connection,
    draft: &str,
    requested: Option<&RestoreDelivery>,
) -> Result<Settings> {
    // Consume even an expired or future-dated permission. A later clock
    // adjustment must never make it available to another recovery.
    let (pixel, receipt, footer) = db
        .query_row(
            "DELETE FROM discard_delivery WHERE draft=?1
             RETURNING pixel,receipt,discarded_at BETWEEN unixepoch()-86400 AND unixepoch(),spoke_footer",
            [draft],
            |row| {
                let valid = row.get::<_, bool>(2)?;
                let footer = if valid { row.get::<_, Option<bool>>(3)? } else { None };
                Ok((valid && row.get(0)?, valid && row.get(1)?, footer))
            },
        )
        .optional()?
        .unwrap_or_default();
    let saved = defaults(db)?;
    let origin = saved.origin;
    Ok(Settings {
        pixel: pixel
            && origin.is_some()
            && requested.is_some_and(|r| r.pixel && r.origin == origin),
        receipt: receipt && requested.is_some_and(|r| r.receipt),
        spoke_footer: footer.unwrap_or(saved.spoke_footer)
            && requested.and_then(|r| r.spoke_footer).unwrap_or(true)
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM separate_history WHERE parent=?1 AND spoke_footer=0)",
                [draft],
                |row| row.get::<_, bool>(0),
            )?,
        origin,
    })
}

/// Part of the same transaction that durably queues the delivery.
pub(crate) fn capture(db: &Connection, draft: &str, internet_id: &str) -> Result<()> {
    let selected = resolve(db, draft)?;
    let origin = selected.origin.filter(|_| selected.pixel);
    // Requeueing the same content reuses its Message-ID. Never restore a
    // cleared image origin or switch services on that delivery. The receipt
    // request can still change independently in the editor.
    db.execute(
        "INSERT INTO delivery_choices(internet_id,origin,receipt,spoke_footer) VALUES (?1,?2,?3,?4)
         ON CONFLICT(internet_id) DO UPDATE SET
             origin=CASE WHEN delivery_choices.origin=excluded.origin THEN excluded.origin END,
             receipt=excluded.receipt,spoke_footer=excluded.spoke_footer",
        params![internet_id, origin, selected.receipt, selected.spoke_footer],
    )?;
    Ok(())
}

fn event(row: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    Ok(Event {
        event_id: row.get(0)?,
        recipient: row.get(7)?,
        recipient_count: row.get(8)?,
        subject: row.get(1)?,
        origin: row.get(2)?,
        created_at: row.get(3)?,
        expires_at: row.get(4)?,
        first_load_at: row.get(5)?,
        state: row.get(6)?,
    })
}

const EVENTS: &str =
    "SELECT e.event,coalesce(a.subject,o.subject,''),e.origin,e.created,e.expires,e.first_load,e.state,
            CASE WHEN a.recipient_count=1 THEN a.recipient END,coalesce(a.recipient_count,0)
    FROM image_events e LEFT JOIN outbox o ON o.internet_id=e.internet_id
    LEFT JOIN image_activity a ON a.event=e.event";

impl Mailbox {
    pub fn tracking_settings(&self, draft: Option<&str>) -> Result<Settings> {
        let Some(draft) = draft else {
            return defaults(&self.db);
        };
        if !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM origins WHERE id=?1)",
            [draft],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::Unavailable);
        }
        // An outbox row is bound to the options seen when it was queued.
        let captured = self
            .db
            .query_row(
                "SELECT c.origin,coalesce(c.receipt,0),
             coalesce(e.state IN ('removing','revoked','missing'),0),coalesce(c.spoke_footer,0)
             FROM outbox o LEFT JOIN delivery_choices c ON c.internet_id=o.internet_id
             LEFT JOIN image_events e ON e.internet_id=o.internet_id WHERE o.id=?1",
                [draft],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((origin, receipt, blocked, spoke_footer)) = captured {
            let service = defaults(&self.db)?.origin;
            return Ok(Settings {
                pixel: !blocked && origin.is_some() && origin == service,
                origin: service,
                receipt,
                spoke_footer,
            });
        }
        resolve(&self.db, draft)
    }

    pub fn configure_tracking(&mut self, settings: &Settings) -> Result<()> {
        if settings.pixel && settings.origin.is_none() {
            return Err(Error::Invalid);
        }
        let tx = self.db.transaction()?;
        if defaults(&tx)?.origin != settings.origin {
            // Disconnect is final for pending mail, even if the same service
            // is reconnected later. It doesn't change a receipt request.
            tx.execute(
                "UPDATE delivery_choices SET origin=NULL WHERE origin IS NOT NULL",
                [],
            )?;
            tx.execute(
                "UPDATE tracking_choices SET origin=NULL WHERE origin IS NOT NULL",
                [],
            )?;
            tx.execute("UPDATE discard_delivery SET pixel=0 WHERE pixel=1", [])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES('tracking',?1)",
            [json(settings)?],
        )?;
        Ok(tx.commit()?)
    }

    /// A detached copy has no permission to track anyone. Preserve a
    /// footer opt-out even if another editor already discarded its source.
    pub(crate) fn detached_choices(&self, source: &str) -> Result<Settings> {
        let mut saved = defaults(&self.db)?;
        saved.pixel = false;
        saved.receipt = false;
        if saved.spoke_footer {
            saved.spoke_footer = match self.tracking_settings(Some(source)) {
                Ok(s) => s.spoke_footer,
                Err(Error::Unavailable) => !self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM discard_delivery WHERE draft=?1
                     AND spoke_footer=0 AND discarded_at BETWEEN unixepoch()-86400 AND unixepoch())
                     OR EXISTS(SELECT 1 FROM separate_history WHERE parent=?1 AND spoke_footer=0)",
                    [source],
                    |r| r.get::<_, bool>(0),
                )?,
                Err(e) => return Err(e),
            };
        }
        Ok(saved)
    }

    pub fn choose_tracking(&self, draft: &str, selected: &Settings) -> Result<()> {
        let mailbox = defaults(&self.db)?;
        if selected.origin != mailbox.origin {
            return Err(Error::Conflict);
        }
        if selected.pixel && selected.origin.is_none() {
            return Err(Error::Invalid);
        }
        if self.db.execute(
            "INSERT INTO tracking_choices(draft,origin,receipt,spoke_footer)
             SELECT id,?2,?3,?4 FROM origins WHERE id=?1
             AND NOT EXISTS(SELECT 1 FROM outbox WHERE id=?1)
             AND NOT EXISTS(SELECT 1 FROM retired WHERE draft=?1)
             ON CONFLICT(draft) DO UPDATE SET origin=excluded.origin,receipt=excluded.receipt,spoke_footer=excluded.spoke_footer",
            params![
                draft,
                selected.origin.as_deref().filter(|_| selected.pixel),
                selected.receipt,
                footer_override(&self.db, draft, selected.spoke_footer, mailbox.spoke_footer)?
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn delivery_settings(&self, job: &Delivery, now: i64) -> Result<Settings> {
        if job.generation != self.generation || job.draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        self.prune_images(now)?;
        let (origin, receipt, spoke_footer) = self
            .db
            .query_row(
                "SELECT CASE WHEN e.state IN ('removing','revoked','missing') THEN NULL ELSE c.origin END,
                    coalesce(c.receipt,0),coalesce(c.spoke_footer,0) FROM outbox o
             LEFT JOIN image_events e ON e.internet_id=o.internet_id
             JOIN attempts a ON a.internet_id=o.internet_id AND a.claim=?3
             LEFT JOIN delivery_choices c ON c.internet_id=o.internet_id
             WHERE o.id=?1 AND o.internet_id=?2 AND o.state='sending'",
                params![job.draft.id, job.internet_id, job.claim],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let pixel =
            origin.is_some() && origin == defaults(&self.db)?.origin && !self.account.sample;
        Ok(Settings {
            origin,
            pixel,
            receipt,
            spoke_footer,
        })
    }

    /// Each delivery has one capability. Retrying an unconfirmed PUT reuses it.
    /// No status lookup or deletion can cause another registration.
    pub fn reserve_image(
        &self,
        job: &Delivery,
        origin: &str,
        secret: &str,
        now: i64,
    ) -> Result<(Grant, bool)> {
        let selection = self.delivery_settings(job, now)?;
        if !selection.pixel || selection.origin.as_deref() != Some(origin) || secret.len() != 43 {
            return Err(Error::Invalid);
        }
        let tx = self.db.unchecked_transaction()?;
        // Other implementations may expire sooner. Never lengthen an existing link on retry.
        let lifetime = if origin == SPOKE_ORIGIN {
            SPOKE_LIFETIME
        } else {
            LIFETIME
        };
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO image_events(event,internet_id,origin,capability,created,expires,state)
             VALUES(?1,?2,?3,?4,?5,?6,'unavailable')",
            params![random_id(),job.internet_id,origin,secret,now,now.saturating_add(lifetime)]
        )?==1;
        let id: String = tx.query_row(
            "SELECT event FROM image_events WHERE internet_id=?1",
            [&job.internet_id],
            |r| r.get(0),
        )?;
        if fresh {
            activity::remember(&tx, &id, &job.draft)?;
        }
        tx.commit()?;
        Ok((self.image_grant(&id, origin, now)?, fresh))
    }

    /// Expiry must not turn a retry into a fresh registration. Clear the
    /// captured origin before deleting the capability and status history.
    pub fn prune_images(&self, now: i64) -> Result<()> {
        if !self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM image_events WHERE expires<=?1)")?
            .query_row([now], |r| r.get::<_, bool>(0))?
        {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "UPDATE delivery_choices SET origin=NULL WHERE internet_id IN
             (SELECT internet_id FROM image_events WHERE expires<=?1)",
            [now],
        )?;
        tx.execute("DELETE FROM image_events WHERE expires<=?1", [now])?;
        tx.commit()?;
        Ok(())
    }

    pub fn image_events(&self, now: i64, offset: usize) -> Result<Vec<Event>> {
        self.prune_images(now)?;
        let mut stmt = self.db.prepare(&format!(
            "{EVENTS} ORDER BY e.created DESC,e.rowid DESC LIMIT 100 OFFSET ?1"
        ))?;
        Ok(stmt
            .query_map([i64::try_from(offset).map_err(|_| Error::Invalid)?], event)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn image_grant(&self, id: &str, origin: &str, now: i64) -> Result<Grant> {
        if self.account.sample {
            return Err(Error::Invalid);
        }
        self.prune_images(now)?;
        let event = self
            .db
            .query_row(
                &format!("{EVENTS} WHERE e.event=?1 AND e.origin=?2"),
                params![id, origin],
                event,
            )
            .optional()?
            .ok_or(Error::Unavailable)?;
        let secret = self
            .db
            .query_row(
                "SELECT capability FROM image_events WHERE event=?1",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )?
            .ok_or(Error::Unavailable)?;
        Ok(Grant {
            event,
            secret: Zeroizing::new(secret),
        })
    }

    /// "missing" is a status lookup result. Only a successful DELETE may
    /// clear the capability. A late GET can never override a pending delete.
    pub fn image_update(&self, grant: &Grant, now: i64, update: Update) -> Result<Event> {
        use Update::*;
        let reference = &grant.event;
        let event_id = &reference.event_id;
        let mut latest = None;
        let (next, first, expires) = match update {
            Registered if reference.state == "unavailable" => {
                ("reserved", None, reference.expires_at)
            }
            Missing if matches!(reference.state.as_str(), "active" | "missing") => {
                ("missing", None, reference.expires_at)
            }
            Loaded {
                first,
                last,
                source,
                expires,
            } if matches!(reference.state.as_str(), "active" | "missing") => {
                if first.is_some() != last.is_some()
                    || (source.is_some() && last.is_none())
                    || last < first
                    || last.is_some_and(|t| t >= expires.min(reference.expires_at))
                {
                    return Err(Error::Invalid);
                }
                latest = last.map(|time| (time, source));
                ("active", first, expires.min(reference.expires_at))
            }
            Removing if reference.state != "revoked" => ("removing", None, reference.expires_at),
            Removed if reference.state == "removing" => ("revoked", None, reference.expires_at),
            _ => return Err(Error::Conflict),
        };
        if expires <= now || first.is_some_and(|t| t < 0 || t >= expires) {
            return Err(Error::Invalid);
        }
        let tx = self.db.unchecked_transaction()?;
        if tx.execute(
            "UPDATE image_events SET state=?2,expires=min(expires,?3),
             first_load=CASE WHEN ?4 THEN NULL ELSE coalesce(first_load,?5) END,
             capability=CASE WHEN ?4 THEN NULL ELSE capability END
             WHERE event=?1 AND expires>?6 AND capability=?7 AND origin=?8 AND state=?9",
            params![
                event_id,
                next,
                expires,
                next == "revoked",
                first,
                now,
                grant.secret.as_str(),
                reference.origin,
                reference.state
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        if next == "revoked" {
            // Keep the local subject and audience until expiry so the sender
            // can still distinguish this copy from another with the same subject.
            tx.execute("DELETE FROM image_load_source WHERE event=?1", [event_id])?;
            tx.execute(
                "UPDATE image_activity SET last_load=NULL,checked_at=0 WHERE event=?1",
                [event_id],
            )?;
        } else if let Some((last, source)) = latest {
            tx.execute(
                "INSERT INTO image_activity(event,last_load) VALUES(?1,?2)
                 ON CONFLICT(event) DO UPDATE SET last_load=max(coalesce(last_load,0),?2)",
                params![event_id, last],
            )?;
            if let Some(source) = source {
                tx.execute(
                    "INSERT INTO image_load_source(event,loaded_at,source)
                     SELECT event,last_load,?3 FROM image_activity WHERE event=?1 AND last_load=?2
                     ON CONFLICT(event) DO UPDATE SET loaded_at=?2,source=?3
                     WHERE loaded_at<?2",
                    params![event_id, last, json(&source)?],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM image_load_source WHERE event=?1 AND loaded_at<?2",
                    params![event_id, last],
                )?;
            }
        }
        let updated = tx.query_row(&format!("{EVENTS} WHERE e.event=?1"), [event_id], event)?;
        tx.commit()?;
        Ok(updated)
    }
}

#[test]
fn uncertain_retry_keeps_the_image_expired_and_uses_the_edited_receipt() -> Result<()> {
    use spoke_model::{Draft, Provider};

    let mut m = Mailbox {
        db: Connection::open_in_memory()?,
        checkpoints: None,
        generation: "owner".into(),
        account: Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: "author@example.org".into(),
            name: "Author".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        },
    };
    crate::apply_schema(&m.db)?;
    crate::outbox::migrate_and_recover(&m.db, &m.account)?;
    let service = "https://images.example.org";
    let mut selected = Settings {
        origin: Some(service.into()),
        pixel: true,
        receipt: false,
        spoke_footer: false,
    };
    m.configure_tracking(&selected)?;
    let mut draft = Draft {
        id: "letter".into(),
        account_id: m.account.id.clone(),
        to: "recipient@example.org".into(),
        body: "Original".into(),
        revision: 1,
        ..Draft::default()
    };
    m.origin(&draft, &m.account.email, None, 100)?;
    m.queue(&draft, 100)?;
    let first = m.claim(110)?.unwrap();
    let (grant, _) = m.reserve_image(&first, service, &"a".repeat(43), 110)?;
    m.image_update(&grant, 111, Update::Registered)?;
    m.settle_delivery(&first, SendOutcome::Unknown, true)?;
    let expiry = grant.event.expires_at;
    m.prune_images(expiry)?;
    m.abandon(&draft.id, &first.internet_id, true)?;

    // An intervening edit followed by Undo returns to the same Message-ID.
    draft.revision += 1;
    draft.body = "Edited".into();
    m.save(&draft, expiry + 1)?;
    selected.receipt = true;
    m.choose_tracking(&draft.id, &selected)?;
    draft.revision += 1;
    draft.body = "Original".into();
    m.queue(&draft, expiry + 2)?;
    let queued = m.tracking_settings(Some(&draft.id))?;
    assert!(!queued.pixel && queued.receipt);
    let retry = m.claim(expiry + 12)?.unwrap();
    assert_eq!(retry.internet_id, first.internet_id);
    let options = m.delivery_settings(&retry, expiry + 12)?;
    assert!(!options.pixel && options.receipt);

    // New content can still use the draft's selection.
    m.settle(&retry, SendOutcome::Failed)?;
    m.cancel(&draft.id)?;
    draft.revision += 1;
    draft.body = "Replacement".into();
    m.queue(&draft, expiry + 13)?;
    let next = m.claim(expiry + 23)?.unwrap();
    assert_ne!(next.internet_id, first.internet_id);
    let options = m.delivery_settings(&next, expiry + 23)?;
    assert!(options.pixel && options.receipt);
    Ok(())
}

#[test]
fn upgrading_preserves_existing_queued_mail_and_inherits_defaults_for_edits() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE tracking_choices(draft TEXT);
                       CREATE TABLE discard_delivery(draft TEXT);
                       CREATE TABLE delivery_choices(internet_id TEXT);
                       INSERT INTO tracking_choices VALUES ('existing');
                       INSERT INTO discard_delivery VALUES ('discarded');
                       INSERT INTO delivery_choices VALUES ('queued');",
    )?;
    install_footer(&db)?;
    install_footer(&db)?;
    for table in ["tracking_choices", "discard_delivery"] {
        let setting: Option<bool> =
            db.query_row(&format!("SELECT spoke_footer FROM {table}"), [], |r| {
                r.get(0)
            })?;
        assert!(setting.is_none());
    }
    let queued: bool = db.query_row("SELECT spoke_footer FROM delivery_choices", [], |r| {
        r.get(0)
    })?;
    assert!(!queued);
    let saved: Settings =
        serde_json::from_str(r#"{"origin":null,"pixel":false,"receipt":false}"#).unwrap();
    assert!(saved == Settings::default());
    Ok(())
}
