//! Mailbox-local labels. Provider payloads, thread flags and the mutation queue
//! never contain these labels.
use super::{Error, Mailbox, Result, random_id};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spoke_model::Message;
use std::collections::BTreeSet;

mod preview;
#[cfg(test)]
mod tests;

const PAGE: usize = 100;
const MAX_RULES: i64 = 100;

// This predicate belongs inside the same messages subquery as the other
// filters, so two messages in one thread cannot satisfy different terms.
pub(crate) const LABEL_FILTER: &str =
    " AND (EXISTS (SELECT 1 FROM json_each(labels) WHERE value=? COLLATE NOCASE)
     OR messages.uid IN (SELECT uid FROM local_labels WHERE label_key=? AND excluded=0))";

pub(crate) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS label_rules (
            id TEXT PRIMARY KEY, label TEXT NOT NULL, enabled INTEGER NOT NULL,
            sender TEXT, domain TEXT, recipient TEXT, subject TEXT, has_attachment INTEGER
        );
        CREATE INDEX IF NOT EXISTS enabled_rules ON label_rules(enabled);
        CREATE TABLE IF NOT EXISTS local_labels (
            uid TEXT NOT NULL REFERENCES messages(uid) ON DELETE CASCADE ON UPDATE CASCADE,
            label_key TEXT NOT NULL, label TEXT NOT NULL, excluded INTEGER NOT NULL,
            receipt TEXT, applied_at INTEGER,
            PRIMARY KEY(uid, label_key)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS local_label_search ON local_labels(label_key,uid) WHERE excluded=0;
        CREATE INDEX IF NOT EXISTS local_label_undo ON local_labels(receipt) WHERE receipt IS NOT NULL;
        CREATE INDEX IF NOT EXISTS rule_timeline ON messages(sent_at DESC, uid DESC);

        -- Only track placeholders that replaced a complete message. Recovering
        -- one must not run newly enabled rules or reapply an undone label.
        CREATE TABLE IF NOT EXISTS label_replays (
            uid TEXT PRIMARY KEY REFERENCES messages(uid) ON DELETE CASCADE ON UPDATE CASCADE
        ) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS remember_label_replay AFTER UPDATE OF labels ON messages
        WHEN OLD.folder<>'drafts' AND OLD.labels<>NEW.labels
          AND EXISTS (SELECT 1 FROM json_each(NEW.labels) WHERE value='spoke:body-unavailable')
          AND NOT EXISTS (SELECT 1 FROM json_each(OLD.labels) WHERE value='spoke:body-unavailable')
        BEGIN
            INSERT INTO label_replays(uid) VALUES(NEW.uid) ON CONFLICT DO NOTHING;
        END;",
    )?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RulesCommand {
    List,
    Save {
        rule: Rule,
    },
    Delete {
        id: String,
    },
    Preview {
        rule: Rule,
    },
    Apply {
        rule: Rule,
        message_ids: Vec<String>,
    },
    Undo {
        receipt: String,
    },
    Labels {
        thread_id: String,
    },
    Remove {
        message_id: String,
        label: String,
    },
    Restore {
        message_id: String,
        label: String,
    },
    Cleanup {
        sender: String,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_attachment: Option<bool>,
}

fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(crate) fn address(input: &str) -> Result<String> {
    let s = input.trim();
    if s.len() > 320
        || !s.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !local.contains(['<', '>', ',', ';', '"'])
                && !local.contains(char::is_whitespace)
                && !local.contains(char::is_control)
                && valid_domain(domain)
        })
    {
        return Err(Error::Invalid);
    }
    Ok(s.to_ascii_lowercase())
}

fn label_name(input: &str) -> Result<&str> {
    let name = input.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || input.contains(char::is_control)
        || name.contains('"')
    {
        return Err(Error::Invalid);
    }
    Ok(name)
}

fn trimmed(field: Option<String>) -> Option<String> {
    field.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

impl Rule {
    fn checked(mut self) -> Result<Self> {
        self.label = label_name(&self.label)?.to_owned();
        self.sender = trimmed(self.sender).as_deref().map(address).transpose()?;
        self.recipient = trimmed(self.recipient)
            .as_deref()
            .map(address)
            .transpose()?;
        self.domain = trimmed(self.domain).map(|s| s.to_ascii_lowercase());
        self.subject = trimmed(self.subject);
        if self.domain.as_ref().is_some_and(|s| !valid_domain(s))
            || self
                .subject
                .as_ref()
                .is_some_and(|s| s.len() > 512 || s.contains(char::is_control))
            || (self.sender.is_some() && self.domain.is_some())
            || (self.sender.is_none()
                && self.domain.is_none()
                && self.recipient.is_none()
                && self.subject.is_none()
                && self.has_attachment.is_none())
        {
            return Err(Error::Invalid);
        }
        Ok(self)
    }

    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            label: row.get(1)?,
            enabled: row.get(2)?,
            sender: row.get(3)?,
            domain: row.get(4)?,
            recipient: row.get(5)?,
            subject: row.get(6)?,
            has_attachment: row.get(7)?,
        })
    }

    fn matches(
        &self,
        from: &str,
        to: &[String],
        cc: &[String],
        subject: &str,
        files: bool,
    ) -> bool {
        self.has_attachment.is_none_or(|required| files == required)
            && self
                .sender
                .as_ref()
                .is_none_or(|v| from.eq_ignore_ascii_case(v))
            && self.domain.as_ref().is_none_or(|v| {
                from.split_once('@').is_some_and(|(local, domain)| {
                    !local.is_empty() && domain.eq_ignore_ascii_case(v)
                })
            })
            && self
                .recipient
                .as_ref()
                .is_none_or(|v| to.iter().chain(cc).any(|s| s.eq_ignore_ascii_case(v)))
            && self
                .subject
                .as_ref()
                .is_none_or(|v| subject.to_lowercase().contains(&v.to_lowercase()))
    }
}

const RULE_COLUMNS: &str =
    "SELECT id,label,enabled,sender,domain,recipient,subject,has_attachment FROM label_rules";

/// Called during page ingestion for newly available messages. Repeated matches
/// leave both explicit removals and earlier bulk receipts intact.
pub(crate) fn observe(db: &Connection, mail: &Message) -> Result<()> {
    if mail.folder == "drafts" || mail.labels.iter().any(|s| s == "spoke:body-unavailable") {
        return Ok(());
    }
    if db
        .prepare_cached("DELETE FROM label_replays WHERE uid=?1")?
        .execute([&mail.id])?
        != 0
    {
        return Ok(());
    }
    let mut stmt = db.prepare_cached(
        "SELECT id,label,enabled,sender,domain,recipient,subject,has_attachment
         FROM label_rules WHERE enabled=1 ORDER BY id",
    )?;
    for item in stmt.query_map([], Rule::read)? {
        let rule = item?;
        if rule.matches(
            &mail.from,
            &mail.to,
            &mail.cc,
            &mail.subject,
            !mail.attachments.is_empty(),
        ) {
            db.prepare_cached(
                "INSERT INTO local_labels(uid,label_key,label,excluded) VALUES(?1,?2,?3,0)
                 ON CONFLICT(uid,label_key) DO NOTHING",
            )?
            .execute(params![mail.id, rule.label.to_lowercase(), rule.label])?;
        }
    }
    Ok(())
}

fn list(db: &Connection) -> Result<Value> {
    let rules = db
        .prepare_cached(&format!("{RULE_COLUMNS} ORDER BY label COLLATE NOCASE,id"))?
        .query_map([], Rule::read)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let suggestions = [
        ("Newsletters", "newsletter"),
        ("Receipts", "receipt"),
        ("Travel", "itinerary"),
    ]
    .map(|(label, subject)| Rule {
        label: label.to_owned(),
        subject: Some(subject.to_owned()),
        ..Rule::default()
    });
    // A receipt belongs only to labels it can still undo. Removing and
    // restoring an individual label makes that a new manual decision.
    let undo = db
        .prepare_cached(
            "SELECT receipt,label,count(*),applied_at FROM local_labels
         WHERE receipt IS NOT NULL GROUP BY receipt ORDER BY applied_at DESC,receipt",
        )?
        .query_map([], |r| {
            Ok(json!({
                "receipt":r.get::<_,String>(0)?, "label":r.get::<_,String>(1)?,
                "count":r.get::<_,i64>(2)?, "at":r.get::<_,i64>(3)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"rules":rules, "suggestions":suggestions, "undo":undo}))
}

fn save(db: &Connection, mut rule: Rule) -> Result<Value> {
    let new_rule = rule.id.is_none();
    if new_rule {
        let count: i64 = db.query_row("SELECT count(*) FROM label_rules", [], |r| r.get(0))?;
        if count >= MAX_RULES {
            return Err(Error::Invalid);
        }
        rule.id = Some(random_id());
    }
    let sql = if new_rule {
        "INSERT INTO label_rules(id,label,enabled,sender,domain,recipient,subject,has_attachment)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)"
    } else {
        "UPDATE label_rules SET label=?2,enabled=?3,sender=?4,domain=?5,recipient=?6,
         subject=?7,has_attachment=?8 WHERE id=?1"
    };
    if db.execute(
        sql,
        params![
            rule.id,
            rule.label,
            rule.enabled,
            rule.sender,
            rule.domain,
            rule.recipient,
            rule.subject,
            rule.has_attachment
        ],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(json!({"rule":rule}))
}

fn apply(db: &Connection, rule: Rule, ids: Vec<String>, now: i64) -> Result<Value> {
    if ids.is_empty() || ids.len() > PAGE || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
    {
        return Err(Error::Invalid);
    }
    // Never silently substitute new matches for the user's reviewed selection.
    let current = preview::labels(db, &rule)?;
    if ids
        .iter()
        .any(|id| !current.matches.iter().any(|m| &m.message_id == id))
    {
        return Err(Error::Conflict);
    }
    let receipt = random_id();
    let key = rule.label.to_lowercase();
    let mut stmt = db.prepare_cached(
        "INSERT INTO local_labels(uid,label_key,label,excluded,receipt,applied_at)
         VALUES(?1,?2,?3,0,?4,?5)",
    )?;
    for id in &ids {
        stmt.execute(params![id, key, rule.label, receipt, now])?;
    }
    Ok(json!({"count":ids.len(),"receipt":receipt}))
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct MessageLabels {
    message_id: String,
    labels: Vec<String>,
    exceptions: Vec<String>,
}

fn labels(db: &Connection, tid: &str) -> Result<Value> {
    let mut stmt = db.prepare_cached(
        "SELECT m.uid,l.label,l.excluded FROM messages m LEFT JOIN local_labels l ON l.uid=m.uid
         WHERE m.tid=?1 ORDER BY m.sent_at,m.uid,l.label_key",
    )?;
    let mut rows = stmt.query([tid])?;
    let mut messages = Vec::<MessageLabels>::new();
    while let Some(row) = rows.next()? {
        let id = row.get::<_, String>(0)?;
        if messages.last().is_none_or(|m| m.message_id != id) {
            messages.push(MessageLabels {
                message_id: id,
                ..MessageLabels::default()
            });
        }
        if let Some(label) = row.get::<_, Option<String>>(1)? {
            let message = messages.last_mut().ok_or(Error::Storage)?;
            if row.get::<_, bool>(2)? {
                message.exceptions.push(label);
            } else {
                message.labels.push(label);
            }
        }
    }
    Ok(json!({"messages":messages}))
}

fn set_exception(db: &Connection, id: &str, label: &str, excluded: bool) -> Result<Value> {
    let changed = db.execute(
        "UPDATE local_labels SET excluded=?3,receipt=NULL,applied_at=NULL
         WHERE uid=?1 AND label_key=?2 AND excluded<>?3",
        params![id, label_name(label)?.to_lowercase(), excluded],
    )?;
    Ok(json!({"changed":changed != 0}))
}

impl Mailbox {
    pub fn rules(&self, cmd: RulesCommand, now: i64) -> Result<Value> {
        use RulesCommand::*;
        let tx = self.db.unchecked_transaction()?;
        let result = match cmd {
            List => list(&tx)?,
            Save { rule } => save(&tx, rule.checked()?)?,
            Delete { id } => {
                let n = tx.execute("DELETE FROM label_rules WHERE id=?1", [id])?;
                json!({"deleted":n != 0})
            }
            Preview { rule } => serde_json::to_value(preview::labels(&tx, &rule.checked()?)?)?,
            Apply { rule, message_ids } => apply(&tx, rule.checked()?, message_ids, now)?,
            Undo { receipt } => {
                let count = tx.execute("DELETE FROM local_labels WHERE receipt=?1", [receipt])?;
                json!({"count":count})
            }
            Labels { thread_id } => labels(&tx, &thread_id)?,
            Remove { message_id, label } => set_exception(&tx, &message_id, &label, true)?,
            Restore { message_id, label } => set_exception(&tx, &message_id, &label, false)?,
            Cleanup { sender } => serde_json::to_value(preview::cleanup(&tx, &sender, now)?)?,
        };
        tx.commit()?;
        Ok(result)
    }

    /// Recheck these thread IDs immediately before a reviewed archive mutation.
    pub fn cleanup_candidates(&self, sender: &str, now: i64) -> Result<Vec<String>> {
        Ok(preview::cleanup(&self.db, sender, now)?
            .matches
            .into_iter()
            .map(|m| m.thread_id)
            .collect())
    }
}
