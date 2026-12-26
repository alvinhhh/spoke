use super::{Mailbox, RECENT, Result, params};
use crate::{FollowUp, ReaderMessage, outbox::address::strict, parse};
use serde::Serialize;
use spoke_model::Message;
use std::fmt;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactContext {
    pub name: String,
    pub email: String,
    pub recent: Vec<ContactThread>,
    pub follow_ups: Vec<FollowUp>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactThread {
    pub thread_id: String,
    pub subject: String,
    pub at: i64,
    pub unread: bool,
}

impl fmt::Debug for ContactContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContactContext")
            .field("recent_count", &self.recent.len())
            .field("follow_up_count", &self.follow_ups.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ContactThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContactThread").finish_non_exhaustive()
    }
}

const LIMIT: usize = 5;

// Gmail can label a message as Sent or Draft while it is in another folder.
// Keep both lookups as index seeks, including when checking the newest message.
const VISIBLE: &str = "WITH visible AS NOT MATERIALIZED (
    SELECT rowid AS rid,tid,uid,sent_at,payload,subject,
           folder='sent' OR (?1 AND EXISTS (
               SELECT 1 FROM json_each(labels) WHERE value='SENT')) AS sent
    FROM messages WHERE folder NOT IN ('drafts','spam','trash')
      AND NOT (?1 AND EXISTS (
          SELECT 1 FROM json_each(labels) WHERE value='DRAFT' COLLATE NOCASE))
)";

fn valid(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    email.len() <= 320
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && domain.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn sender(field: &str) -> Option<String> {
    let [email]: [String; 1] = strict(field)?.try_into().ok()?;
    valid(&email).then_some(email)
}

fn sent_to(to: &[String], email: &str) -> bool {
    to.iter()
        .filter_map(|field| strict(field))
        .flatten()
        .any(|address| address == email)
}

fn display_name(field: &str, name: &str, email: &str) -> String {
    let mut name = name.trim();
    if name.is_empty() {
        name = field
            .split_once('<')
            .map_or("", |(n, _)| n.trim().trim_matches('"'));
    }
    if name.is_empty() || name.contains(char::is_control) {
        email.to_owned()
    } else {
        name.to_owned()
    }
}

impl Mailbox {
    pub fn contact_context(&self, thread_id: &str) -> Result<Option<ContactContext>> {
        let tx = self.db.unchecked_transaction()?;
        let context = if let Some((name, email)) = self.correspondent(thread_id)? {
            let recent = self.contact_history(thread_id, &email)?;
            Some(ContactContext {
                name,
                email,
                recent,
                follow_ups: self.thread_follow_ups(thread_id)?,
            })
        } else {
            None
        };
        tx.commit()?;
        Ok(context)
    }

    fn correspondent(&self, thread: &str) -> Result<Option<(String, String)>> {
        if self.account.email.is_empty() {
            return Ok(None);
        }
        let mut statement = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT sent,json_extract(payload,CASE WHEN sent THEN '$.to' ELSE '$.from' END),
                    json_extract(payload,'$.senderName')
             FROM visible WHERE tid=?2 ORDER BY sent_at DESC,uid DESC"
        ))?;
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        let mut rows = statement.query(params![gmail, thread])?;
        let mut outgoing = None;
        let mut sent_only = true;
        while let Some(row) = rows.next()? {
            let sent = row.get::<_, bool>(0)?;
            let field = row.get::<_, Option<String>>(1)?.unwrap_or_default();
            if !sent {
                sent_only = false;
                if let Some(email) = sender(&field)
                    && self.own_address(&email).is_none()
                {
                    let name = row.get::<_, Option<String>>(2)?.unwrap_or_default();
                    return Ok(Some((display_name(&field, &name, &email), email)));
                }
            } else if sent_only && outgoing.is_none() {
                for to in serde_json::from_str::<Vec<String>>(&field).unwrap_or_default() {
                    let Some(addresses) = strict(&to) else {
                        continue;
                    };
                    if let Some(email) = addresses
                        .iter()
                        .find(|a| valid(a) && self.own_address(a).is_none())
                    {
                        // A display name belongs to this recipient only for a single mailbox.
                        let field = if addresses.len() == 1 { &to } else { "" };
                        outgoing = Some((display_name(field, "", email), email.clone()));
                        break;
                    }
                }
            }
        }
        Ok(if sent_only { outgoing } else { None })
    }

    pub(crate) fn contact_messages(
        &self,
        source_thread: &str,
        thread: &str,
        email: &str,
    ) -> Result<Vec<ReaderMessage>> {
        if source_thread == thread
            || self
                .correspondent(source_thread)?
                .is_none_or(|(_, address)| address != email)
        {
            return Ok(vec![]);
        }

        // History requires a visible newest message and at least one exact
        // match, which can be an earlier message in a group conversation.
        let mut statement = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT m.sent,m.payload FROM threads t
             JOIN visible n ON n.rid=t.newest JOIN visible m ON m.tid=t.tid
             WHERE t.tid=?2 AND t.trash=0 ORDER BY m.sent_at,m.uid"
        ))?;
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        let mut rows = statement.query(params![gmail, thread])?;
        let mut related = false;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let message: Message = parse(&row.get::<_, String>(1)?)?;
            if !related {
                related = if row.get::<_, bool>(0)? {
                    sent_to(&message.to, email)
                } else {
                    sender(&message.from).as_deref() == Some(email)
                };
            }
            messages.push(message);
        }
        if !related {
            return Ok(vec![]);
        }
        messages
            .into_iter()
            .map(|message| self.reader_message(message))
            .collect()
    }

    fn contact_history(&self, thread: &str, email: &str) -> Result<Vec<ContactThread>> {
        // FTS tokenizes punctuation and indexes names and Cc too. Use it only
        // to find candidate row IDs, then check the actual From or sent To.
        let expression = format!(r#"{{sender recipients}} : "{email}""#);
        let broad: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT rowid FROM search WHERE search MATCH ? LIMIT 1 OFFSET 128)",
            )?
            .query_row([&expression], |r| r.get(0))?;
        if broad {
            let recent = self.contact_matches(thread, email, &expression, true)?;
            if recent.len() == LIMIT {
                return Ok(recent);
            }
        }
        self.contact_matches(thread, email, &expression, false)
    }

    fn contact_matches(
        &self,
        thread: &str,
        email: &str,
        expression: &str,
        recent: bool,
    ) -> Result<Vec<ContactThread>> {
        // Reuse the inbox's bounded recent window for frequent correspondents.
        // Sort only keys. A large body must never enter the temporary sort.
        let (prefix, window, bounds) = if recent {
            (
                RECENT,
                "AND m.rowid IN (SELECT rid FROM candidates)",
                "AND rowid BETWEEN (SELECT min(rid) FROM candidates) AND (SELECT max(rid) FROM candidates)",
            )
        } else {
            ("", "", "")
        };
        let sql = format!(
            "{prefix} SELECT t.tid,t.sent_at,t.unread,t.newest,m.rowid
             FROM messages m INDEXED BY message_filter CROSS JOIN threads t ON t.tid=m.tid
             WHERE m.rowid IN (SELECT rowid FROM search WHERE search MATCH ?1 {bounds})
               {window} AND m.tid<>?2 AND t.trash=0 AND m.folder NOT IN ('drafts','spam','trash')
             ORDER BY t.sent_at DESC,t.tid"
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        let mut rows = statement.query(params![expression, thread])?;
        let mut details = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT m.sent,json_extract(m.payload,CASE WHEN m.sent THEN '$.to' ELSE '$.from' END),
                    n.subject FROM visible m JOIN visible n ON n.rid=?3 WHERE m.rid=?2"
        ))?;
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        let mut found: Vec<ContactThread> = Vec::new();
        while let Some(row) = rows.next()? {
            let thread_id: String = row.get(0)?;
            if found.last().is_some_and(|t| t.thread_id == thread_id) {
                continue;
            }
            let mut matches =
                details.query(params![gmail, row.get::<_, i64>(4)?, row.get::<_, i64>(3)?])?;
            let Some(detail) = matches.next()? else {
                continue;
            };
            let field = detail.get::<_, Option<String>>(1)?.unwrap_or_default();
            let exact = if detail.get::<_, bool>(0)? {
                sent_to(
                    &serde_json::from_str::<Vec<String>>(&field).unwrap_or_default(),
                    email,
                )
            } else {
                sender(&field).as_deref() == Some(email)
            };
            if exact {
                found.push(ContactThread {
                    thread_id,
                    subject: detail.get(2)?,
                    at: row.get(1)?,
                    unread: row.get(2)?,
                });
                if found.len() == LIMIT {
                    break;
                }
            }
        }
        Ok(found)
    }
}
