//! Associate saved replies with the message being answered. Flags, folders
//! and provider revision numbers can change without changing the message.
use super::*;
use sha2::{Digest, Sha256};

fn context(parent: &Message) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(json(&(
        &parent.internet_id,
        &parent.in_reply_to,
        &parent.references,
        &parent.sender_name,
        &parent.from,
        &parent.reply_to,
        &parent.to,
        &parent.cc,
        &parent.bcc,
        parent.at,
        &parent.subject,
        &parent.attachments,
    ))?);
    hash.update(parent.body.as_bytes());
    Ok(hash.finalize().into())
}

fn alternate_id(id: &str) -> Option<&str> {
    (!id.trim().is_empty()).then_some(id)
}

impl Mailbox {
    /// Keep the editor's version after a conflict. A newer message in the
    /// thread must not become the parent of the copy. A deleted or
    /// submitted draft is detached. A parent can move or disappear from cache.
    pub fn recover_draft(&self, mut draft: Draft, sender: &str, now: i64) -> Result<Draft> {
        if draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let sender = self.own_address(sender).ok_or(Error::WrongAccount)?;
        let tx = self.db.unchecked_transaction()?;
        let previous = draft.id.clone();
        let linked = match valid_origin(&tx, &draft) {
            Ok((bound, _)) => {
                if !bound.eq_ignore_ascii_case(sender) {
                    return Err(Error::WrongAccount);
                }
                !retired(&tx, &previous)?
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1 AND state='submitted')",
                        [&previous],
                        |r| r.get::<_, bool>(0),
                    )?
            }
            Err(Error::WrongAccount) if retired(&tx, &previous)? => false,
            Err(error) => return Err(error),
        };
        draft.id = random_id();
        draft.revision = 1;
        draft.send_at = None;
        draft.remind_at = None;
        if linked {
            tx.execute(
                "INSERT INTO origins(id,tid,sender,parent,created)
                 SELECT ?1,tid,sender,parent,?3 FROM origins WHERE id=?2",
                params![draft.id, previous, now],
            )?;
            tx.execute(
                "INSERT INTO reply_parents(draft,internet_id,in_reply_to,ancestors)
                 SELECT ?1,internet_id,in_reply_to,ancestors FROM reply_parents WHERE draft=?2",
                params![draft.id, previous],
            )?;
            tx.execute(
                "INSERT INTO reply_targets(draft,reply_all,context)
                 SELECT ?1,reply_all,context FROM reply_targets WHERE draft=?2",
                params![draft.id, previous],
            )?;
        } else {
            draft.thread_id = None;
            self.bind_origin(&tx, &draft, sender, None, now)?;
        }
        // Save these in the same transaction. A crash must not cause a
        // recovered draft to inherit a more permissive mailbox default.
        let choices = if linked {
            self.tracking_settings(Some(&previous))?
        } else {
            tracking::Settings {
                origin: self.tracking_settings(None)?.origin,
                ..Default::default()
            }
        };
        self.choose_tracking(&draft.id, &choices)?;
        store(&tx, &self.account, &draft, now)?;
        tx.commit()?;
        Ok(draft)
    }

    /// Read the exact message bound to this reply, even when the thread has
    /// since advanced. Never substitute the latest message for a missing one.
    pub fn reply_source(&self, tid: &str, draft: &str) -> Result<(Message, u32)> {
        self.resolve_reply(tid, draft, Ok)
    }

    /// Give an inline reader the same versioned file references as the thread.
    /// Get them in the transaction that resolved the original, including moves.
    pub fn reader_reply_source(
        &self,
        tid: &str,
        draft: &str,
    ) -> Result<(crate::ReaderMessage, u32)> {
        self.resolve_reply(tid, draft, |message| self.reader_message(message))
    }

    fn resolve_reply<T>(
        &self,
        tid: &str,
        draft: &str,
        view: impl FnOnce(Message) -> Result<T>,
    ) -> Result<(T, u32)> {
        let tx = self.db.unchecked_transaction()?;
        let (parent, internet_id, stamp, original_at) = tx
            .prepare_cached(
                "SELECT o.parent,p.internet_id,t.context,m.sent_at
                 FROM origins o JOIN reply_targets t ON t.draft=o.id
                 JOIN reply_parents p ON p.draft=o.id
                 LEFT JOIN messages m ON m.uid=o.parent AND m.tid=o.tid
                 WHERE o.tid=?1 AND o.id=?2 AND o.parent IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM retired WHERE draft=o.id)",
            )?
            .query_row(params![tid, draft], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })
            .optional()?
            .ok_or(Error::Unavailable)?;

        // Other clients' moves can arrive as a copy and a deletion, in either
        // order. Prefer the bound UID. Limit body reads for reused Message-IDs.
        const MAX_CANDIDATES: usize = 8;
        let mut candidates = tx.prepare_cached(
            "SELECT uid,sent_at FROM messages
             WHERE tid=?1 AND folder<>'drafts' AND (uid=?2 OR internet_id=?3)
             ORDER BY uid=?2 DESC,sent_at=?4 DESC,sent_at DESC,uid DESC LIMIT ?5",
        )?;
        let rows = candidates.query_map(
            params![
                tid,
                parent,
                alternate_id(&internet_id),
                original_at,
                MAX_CANDIDATES as i64 + 1
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        let mut source: Option<Message> = None;
        let mut copies = 0u32;
        let mut missing = Error::Unavailable;
        for (index, row) in rows.enumerate() {
            let (uid, at) = row?;
            // Only a copy at the same timestamp, ordered after the original,
            // could inflate the number of newer messages.
            if let Some(original) = &source
                && (at != original.at || uid <= original.id)
            {
                break;
            }
            if index == MAX_CANDIDATES {
                return Err(Error::Conflict);
            }
            let message = self.message(&uid)?;
            if message.account_id != self.account.id || message.thread_id != tid {
                return Err(Error::WrongAccount);
            }
            if context(&message)?.as_slice() != stamp.as_slice() {
                missing = Error::Conflict;
                continue;
            }
            if source.is_some() {
                copies += 1;
            } else {
                source = Some(message);
            }
        }
        let mut message = source.ok_or(missing)?;
        let newer = tx.query_row(
            "SELECT count(*) - ?4 FROM messages WHERE tid=?1 AND folder<>'drafts'
             AND (sent_at,uid)>(?2,?3)",
            params![tid, message.at, message.id, copies],
            |r| r.get::<_, u32>(0),
        )?;
        message.bcc.clear();
        for attachment in &mut message.attachments {
            attachment.data.clear();
        }
        Ok((view(message)?, newer))
    }

    /// Return exactly one editable match, or bind a fresh draft. When more
    /// than one version qualifies, leave them in Drafts for the user to pick.
    pub fn start_reply(
        &self,
        fresh: &Draft,
        sender: &str,
        parent: &Message,
        reply_all: bool,
        resume: bool,
        now: i64,
    ) -> Result<Option<Draft>> {
        if fresh.account_id != self.account.id
            || parent.account_id != self.account.id
            || fresh.thread_id.as_ref() != Some(&parent.thread_id)
        {
            return Err(Error::WrongAccount);
        }
        let sender = self.own_address(sender).ok_or(Error::WrongAccount)?;
        let stamp = context(parent)?;
        let tx = self.db.unchecked_transaction()?;
        if resume {
            let mut query = tx.prepare_cached(
                "SELECT d.id FROM origins o
                 JOIN reply_targets t ON t.draft=o.id
                 JOIN drafts d ON d.id=o.id
                 JOIN reply_parents p ON p.draft=o.id
                 WHERE o.tid=?1 AND (o.parent=?2 OR p.internet_id=?6)
                 AND o.sender=?3 AND t.reply_all=?4 AND t.context=?5
                 AND d.conflict=0
                 AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=o.id)
                 AND NOT EXISTS (SELECT 1 FROM retired r WHERE r.draft=o.id)
                 AND NOT EXISTS (SELECT 1 FROM reply_risks a WHERE a.draft=o.id)
                 LIMIT 2",
            )?;
            let ids = query
                .query_map(
                    params![
                        parent.thread_id,
                        parent.id,
                        sender,
                        reply_all,
                        stamp.as_slice(),
                        alternate_id(&parent.internet_id)
                    ],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if let [id] = ids.as_slice() {
                let saved = self.draft(id)?.ok_or(Error::Conflict)?;
                if saved.id != *id
                    || saved.account_id != fresh.account_id
                    || saved.thread_id != fresh.thread_id
                    || self.sender(&saved)? != sender
                {
                    return Err(Error::WrongAccount);
                }
                return Ok(Some(saved));
            }
        }
        self.bind_origin(&tx, fresh, sender, Some(&parent.id), now)?;
        tx.execute(
            "INSERT INTO reply_targets(draft,reply_all,context) VALUES(?1,?2,?3)",
            params![fresh.id, reply_all, stamp.as_slice()],
        )?;
        tx.commit()?;
        Ok(None)
    }
}
