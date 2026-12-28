//! All choices, event capabilities and results stay in the mailbox's SQLCipher
//! database. A settings change cannot turn on tracking for a queued message.
use super::*;
use serde::Deserialize;

mod activity;
pub use activity::OpenActivityRow;

pub const LIFETIME: i64 = 14 * 86_400;

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub origin: Option<String>,
    pub pixel: bool,
    pub receipt: bool,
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub event_id: String,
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

fn resolve(db: &Connection, draft: &str) -> Result<Settings> {
    let mut selected = defaults(db)?;
    let choice: Option<(Option<String>, bool)> = db
        .query_row(
            "SELECT origin, receipt FROM tracking_choices WHERE draft=?1",
            [draft],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((origin, receipt)) = choice {
        selected.pixel = origin.is_some() && origin == selected.origin;
        selected.receipt = receipt;
    }
    Ok(selected)
}

/// The delivery choices and optional reply binding share one expiration
/// and one use, even across restarts. Keep at most 1,024 recent discards.
pub(crate) fn remember_discard(db: &Connection, draft: &str) -> Result<()> {
    let choice = resolve(db, draft)?;
    if !choice.pixel
        && !choice.receipt
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reply_targets WHERE draft=?1)",
            [draft],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO discard_delivery(draft,pixel,receipt,discarded_at)
         SELECT id,?2,?3,unixepoch() FROM origins WHERE id=?1",
        params![draft, choice.pixel, choice.receipt],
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
    let (pixel, receipt) = db
        .query_row(
            "DELETE FROM discard_delivery WHERE draft=?1
             RETURNING pixel,receipt,discarded_at BETWEEN unixepoch()-86400 AND unixepoch()",
            [draft],
            |row| {
                let valid = row.get::<_, bool>(2)?;
                Ok((valid && row.get(0)?, valid && row.get(1)?))
            },
        )
        .optional()?
        .unwrap_or_default();
    let origin = defaults(db)?.origin;
    Ok(Settings {
        pixel: pixel
            && origin.is_some()
            && requested.is_some_and(|r| r.pixel && r.origin == origin),
        receipt: receipt && requested.is_some_and(|r| r.receipt),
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
        "INSERT INTO delivery_choices(internet_id,origin,receipt) VALUES (?1,?2,?3)
         ON CONFLICT(internet_id) DO UPDATE SET
             origin=CASE WHEN delivery_choices.origin=excluded.origin THEN excluded.origin END,
             receipt=excluded.receipt",
        params![internet_id, origin, selected.receipt],
    )?;
    Ok(())
}

fn event(row: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    Ok(Event {
        event_id: row.get(0)?,
        subject: row.get(1)?,
        origin: row.get(2)?,
        created_at: row.get(3)?,
        expires_at: row.get(4)?,
        first_load_at: row.get(5)?,
        state: row.get(6)?,
    })
}

const EVENTS: &str =
    "SELECT e.event,coalesce(o.subject,''),e.origin,e.created,e.expires,e.first_load,e.state
    FROM image_events e LEFT JOIN outbox o ON o.internet_id=e.internet_id";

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
             coalesce(e.state IN ('removing','revoked','missing'),0)
             FROM outbox o LEFT JOIN delivery_choices c ON c.internet_id=o.internet_id
             LEFT JOIN image_events e ON e.internet_id=o.internet_id WHERE o.id=?1",
                [draft],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((origin, receipt, blocked)) = captured {
            let service = defaults(&self.db)?.origin;
            return Ok(Settings {
                pixel: !blocked && origin.is_some() && origin == service,
                origin: service,
                receipt,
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

    pub fn choose_tracking(&self, draft: &str, selected: &Settings) -> Result<()> {
        if selected.origin != defaults(&self.db)?.origin {
            return Err(Error::Conflict);
        }
        if selected.pixel && selected.origin.is_none() {
            return Err(Error::Invalid);
        }
        if self.db.execute(
            "INSERT INTO tracking_choices(draft,origin,receipt)
             SELECT id,?2,?3 FROM origins WHERE id=?1
             AND NOT EXISTS(SELECT 1 FROM outbox WHERE id=?1)
             AND NOT EXISTS(SELECT 1 FROM retired WHERE draft=?1)
             ON CONFLICT(draft) DO UPDATE SET origin=excluded.origin,receipt=excluded.receipt",
            params![
                draft,
                selected.origin.as_deref().filter(|_| selected.pixel),
                selected.receipt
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
        let (origin, receipt) = self
            .db
            .query_row(
                "SELECT CASE WHEN e.state IN ('removing','revoked','missing') THEN NULL ELSE c.origin END,
                    coalesce(c.receipt,0) FROM outbox o
             LEFT JOIN image_events e ON e.internet_id=o.internet_id
             JOIN attempts a ON a.internet_id=o.internet_id AND a.claim=?3
             LEFT JOIN delivery_choices c ON c.internet_id=o.internet_id
             WHERE o.id=?1 AND o.internet_id=?2 AND o.state='sending'",
                params![job.draft.id, job.internet_id, job.claim],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let pixel =
            origin.is_some() && origin == defaults(&self.db)?.origin && !self.account.sample;
        Ok(Settings {
            origin,
            pixel,
            receipt,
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
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO image_events(event,internet_id,origin,capability,created,expires,state)
             VALUES(?1,?2,?3,?4,?5,?6,'unavailable')",
            params![random_id(),job.internet_id,origin,secret,now,now.saturating_add(LIFETIME)]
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
                expires,
            } if matches!(reference.state.as_str(), "active" | "missing") => {
                if first.is_some() != last.is_some()
                    || last < first
                    || last.is_some_and(|t| t >= expires.min(reference.expires_at))
                {
                    return Err(Error::Invalid);
                }
                latest = last;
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
            tx.execute("DELETE FROM image_activity WHERE event=?1", [event_id])?;
        } else if let Some(last) = latest {
            tx.execute(
                "INSERT INTO image_activity(event,last_load) VALUES(?1,?2)
                 ON CONFLICT(event) DO UPDATE SET last_load=max(coalesce(last_load,0),?2)",
                params![event_id, last],
            )?;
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
