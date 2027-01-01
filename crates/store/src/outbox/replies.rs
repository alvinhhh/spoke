//! Associate saved replies with the message being answered. Flags, folders
//! and provider revision numbers can change without changing the message.
use super::*;
use sha2::{Digest, Sha256};

fn signature_stamp(text: &str) -> [u8; 32] {
    Sha256::digest(text.trim().replace("\r\n", "\n").replace('\r', "\n")).into()
}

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

// Include the original thread and From in the fingerprint, so even a
// message subsequently moved into a different conversation cannot bind it.
fn discard_binding(tid: &str, sender: &str, stamp: &[u8]) -> Result<[u8; 32]> {
    Ok(Sha256::digest(json(&(tid, sender.to_ascii_lowercase(), stamp))?).into())
}

pub(super) fn remember_discard(db: &Connection, id: &str) -> Result<()> {
    let metadata = db
        .query_row(
            "SELECT o.tid,o.sender,t.context FROM origins o JOIN reply_targets t ON t.draft=o.id
         WHERE o.id=?1 AND o.tid IS NOT NULL AND o.parent IS NOT NULL",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((tid, sender, stamp)) = metadata {
        let binding = discard_binding(&tid, &sender, &stamp)?;
        // An earlier move from another client may have removed the original
        // UID. Keep only a unique candidate in that conversation. Undo still
        // checks the entire content fingerprint before using any headers.
        db.execute(
            "INSERT INTO discard_replies(draft,parent,reply_all,binding)
             SELECT o.id,m.uid,t.reply_all,?2 FROM origins o
             JOIN reply_targets t ON t.draft=o.id JOIN discard_delivery d ON d.draft=o.id
             JOIN reply_parents p ON p.draft=o.id
             JOIN messages m ON m.tid=o.tid AND m.uid=coalesce(
                 (SELECT uid FROM messages WHERE uid=o.parent),
                 (SELECT min(uid) FROM (SELECT uid FROM messages
                    WHERE internet_id=p.internet_id AND trim(p.internet_id)<>'' AND tid=o.tid
                    AND folder<>'drafts' LIMIT 2) HAVING count(*)=1))
             WHERE o.id=?1",
            params![id, binding.as_slice()],
        )?;
    }
    // Losing the parent must detach the reply but must not make it sendable.
    db.execute(
        "INSERT INTO discarded_signatures(draft,stamp)
         SELECT draft,stamp FROM reply_signatures JOIN discard_delivery USING(draft) WHERE draft=?1
         UNION SELECT id,X'' FROM origins JOIN discard_delivery ON draft=id WHERE id=?1 AND tid IS NOT NULL",
        [id],
    )?;
    Ok(())
}

struct DiscardedReply {
    parent: String,
    reply_all: bool,
    stamp: [u8; 32],
}

// Never select the newest message or trust the thread supplied by the editor.
// A missing, replaced or expired parent leaves the text as a standalone draft.
fn discarded_parent(
    db: &Connection,
    draft: &Draft,
    sender: &str,
) -> Result<Option<DiscardedReply>> {
    let Some(tid) = draft.thread_id.as_deref() else {
        return Ok(None);
    };
    let saved = db
        .query_row(
            "SELECT r.parent,r.reply_all,r.binding,m.payload FROM discard_replies r
         JOIN discard_delivery d ON d.draft=r.draft JOIN messages m ON m.uid=r.parent
         WHERE r.draft=?1 AND m.tid=?2 AND m.folder<>'drafts'
         AND d.discarded_at BETWEEN unixepoch()-86400 AND unixepoch()",
            params![draft.id, tid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((parent, reply_all, binding, payload)) = saved else {
        return Ok(None);
    };
    let Ok(message) = parse::<Message>(&payload) else {
        return Ok(None);
    };
    if message.id != parent
        || message.thread_id != tid
        || message.account_id != draft.account_id
        || message.folder == "drafts"
    {
        return Ok(None);
    }
    let stamp = context(&message)?;
    Ok(
        (discard_binding(tid, sender, &stamp)?.as_slice() == binding).then_some(DiscardedReply {
            parent,
            reply_all,
            stamp,
        }),
    )
}

fn alternate_id(id: &str) -> Option<&str> {
    (!id.trim().is_empty()).then_some(id)
}

fn for_review(mut message: Message) -> Message {
    message.bcc.clear();
    for attachment in &mut message.attachments {
        attachment.data.clear();
    }
    message
}

pub(super) fn copy_origin(
    tx: &Connection,
    previous: &str,
    id: &str,
    sender: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO origins(id,tid,sender,parent,created)
                 SELECT ?1,tid,?4,parent,?3 FROM origins WHERE id=?2",
        params![id, previous, now, sender],
    )?;
    tx.execute(
        "INSERT INTO reply_parents(draft,internet_id,in_reply_to,ancestors)
                 SELECT ?1,internet_id,in_reply_to,ancestors FROM reply_parents WHERE draft=?2",
        params![id, previous],
    )?;
    tx.execute(
        "INSERT INTO reply_targets(draft,reply_all,context)
                 SELECT ?1,reply_all,context FROM reply_targets WHERE draft=?2",
        params![id, previous],
    )?;
    tx.execute(
        "INSERT INTO reply_signatures(draft,stamp)
         SELECT ?1,stamp FROM reply_signatures WHERE draft=?2",
        params![id, previous],
    )?;
    Ok(())
}

impl Mailbox {
    /// A provider may change a revision on read, or keep it when replacing a file.
    /// Bind the action to the content, resolved envelope and exact file versions.
    /// At display time the reader has already fetched those versions.
    pub fn compose_version(
        &self,
        parent: &Message,
        files: Option<&[Option<crate::AttachmentInfo>]>,
        sent: bool,
        envelope: (&str, &str, &str),
    ) -> Result<String> {
        let loaded;
        let files = match files {
            Some(files) => files,
            None => {
                loaded = self.file_info(parent)?;
                &loaded
            }
        };
        let mut hash = Sha256::new();
        hash.update(context(parent)?);
        hash.update(json(&(
            &parent.account_id,
            &parent.thread_id,
            &parent.id,
            parent.labels.iter().any(|s| s == "spoke:body-unavailable"),
            // A different From choice can change Cc when a Sent copy
            // appears or disappears, even if the default envelope matches.
            sent,
            files,
            envelope,
        ))?);
        Ok(format!("{:x}", hash.finalize()))
    }

    pub fn was_detached_reply(&self, id: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reply_signatures WHERE draft=?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn matches_reply_signature(&self, id: &str, text: &str) -> Result<bool> {
        let signature = &self.account.signature;
        let stamp = signature_stamp(text);
        if !signature.is_empty() && stamp == signature_stamp(signature) {
            return Ok(true);
        }
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reply_signatures WHERE draft=?1 AND stamp=?2)",
            params![id, stamp],
            |row| row.get(0),
        )?)
    }

    // A signature menu may insert any default offered while a draft is
    // open. Record their fingerprints on change, outside the typing path.
    pub(crate) fn remember_reply_signatures(&self) -> Result<()> {
        let signature = self.account.signature.trim();
        if signature.is_empty() {
            return Ok(());
        }
        let stamp = signature_stamp(signature);
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO reply_signatures(draft,stamp)
             SELECT id,?1 FROM origins WHERE tid IS NOT NULL
             UNION SELECT draft,?1 FROM reply_signatures",
            [stamp],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO discarded_signatures(draft,stamp)
             SELECT draft,?1 FROM discard_replies UNION SELECT draft,?1 FROM discarded_signatures",
            [stamp],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Explicitly copy a saved draft after a send-as grant disappears. The
    /// original remains available. Approval, schedule and tracking never move.
    pub fn copy_from_primary(
        &self,
        id: &str,
        sender: &str,
        expected: i64,
        now: i64,
    ) -> Result<Draft> {
        let tx = self.db.unchecked_transaction()?;
        let options = self.sender_options(Some(id))?;
        if options
            .previous_sender
            .as_deref()
            .is_none_or(|old| !old.eq_ignore_ascii_case(sender))
        {
            return Err(Error::WrongAccount);
        }
        let mut d = self.draft(id)?.ok_or(Error::Unavailable)?;
        if d.revision != expected
            || d.id != id
            || d.account_id != self.account.id
            || !self.sender(&d)?.eq_ignore_ascii_case(sender)
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(Error::Conflict);
        }
        if senders::copy_already_sent(&tx, &d)?
            || tx.query_row("SELECT EXISTS(SELECT 1 FROM attempts WHERE draft=?1 AND revision=?2 AND sent_at IS NOT NULL)",
                params![id,expected],|r|r.get::<_,bool>(0))?
        {
            return Err(Error::Uncertain);
        }
        let previous: Option<String> = tx
            .query_row(
                "SELECT copy FROM sender_copies WHERE source=?1 AND revision=?2",
                params![id, expected],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(copy) = previous {
            let recovered = self.draft(&copy)?.ok_or(Error::Conflict)?;
            if recovered.revision != 1
                || self.sender(&recovered)? != self.account.email
                || tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
                    [&copy],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(Error::Conflict);
            }
            return Ok(recovered);
        }
        d.id = random_id();
        d.revision = 1;
        d.send_at = None;
        d.remind_at = None;
        copy_origin(&tx, id, &d.id, &self.account.email, now)?;
        self.choose_tracking(&d.id, &self.detached_choices(id)?)?;
        store(&tx, &self.account, &d, now)?;
        senders::link_copy(&tx, id, &d.id, now)?;
        tx.execute(
            "INSERT INTO sender_copies(source,revision,copy) VALUES(?1,?2,?3)",
            params![id, expected, d.id],
        )?;
        tx.commit()?;
        Ok(d)
    }

    /// Keep the editor's version after a conflict. A newer message in the
    /// thread must not become the parent of the copy. A deleted or
    /// submitted draft is detached. A parent can move or disappear from cache.
    pub fn recover_draft(&self, draft: Draft, sender: &str, now: i64) -> Result<Draft> {
        self.recover_draft_once(draft, sender, now, None)
    }

    /// Use one random ID for all attempts at the same recovery. A receipt
    /// never authorizes a write to an existing copy or a change of sender.
    pub fn recover_draft_once(
        &self,
        draft: Draft,
        sender: &str,
        now: i64,
        recovery_id: Option<&str>,
    ) -> Result<Draft> {
        self.recover_with_options(draft, sender, now, recovery_id, None, false)
    }

    /// Discard Undo can reattach a verified reply and restore its delivery
    /// choices atomically. Ordinary copies cannot claim a discarded parent.
    pub fn recover_with_options(
        &self,
        mut draft: Draft,
        sender: &str,
        now: i64,
        recovery_id: Option<&str>,
        restore: Option<&tracking::RestoreDelivery>,
        undo_discard: bool,
    ) -> Result<Draft> {
        if restore.is_some_and(|choice| {
            choice.account_id != self.account.id || choice.sample != self.account.sample
        }) {
            return Err(Error::WrongAccount);
        }
        if (undo_discard || restore.is_some()) && recovery_id.is_none() {
            return Err(Error::Invalid);
        }
        if recovery_id.is_some_and(|id| {
            id.len() != 32
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        }) {
            return Err(Error::Invalid);
        }
        if draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let tx = self.db.unchecked_transaction()?;
        let previous = draft.id.clone();
        if undo_discard
            && (!retired(&tx, &previous)?
                || tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1)",
                    [&previous],
                    |r| r.get::<_, bool>(0),
                )?)
        {
            return Err(Error::Conflict);
        }
        let gmail = !self.account.sample && self.account.provider == spoke_model::Provider::Gmail;
        let (bound, linked) = match valid_origin(&tx, &draft) {
            Ok((bound, _)) => {
                let attached = !retired(&tx, &previous)?
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM outbox WHERE id=?1 AND state='submitted')",
                        [&previous],
                        |r| r.get::<_, bool>(0),
                    )?;
                (bound, attached)
            }
            Err(Error::WrongAccount) if retired(&tx, &previous)? => {
                // A surviving editor can still have unsaved changes. Bind it
                // to the discarded identity even if other senders are valid.
                let bound = if gmail {
                    tx.query_row(
                        "SELECT sender FROM retired_senders WHERE draft=?1",
                        [&previous],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                    // Before sender choices, Gmail supported only the primary.
                    .unwrap_or_else(|| self.account.email.clone())
                } else {
                    self.canonical_sender(sender)?
                };
                (bound, false)
            }
            Err(error) => return Err(error),
        };
        if !bound.eq_ignore_ascii_case(sender) {
            return Err(Error::WrongAccount);
        }
        // Retain edits under a revoked identity, without granting permission
        // to send or silently switching the draft to another From.
        let sender = if gmail {
            bound
        } else {
            self.canonical_sender(sender)?
        };
        let prepare = |draft: &mut Draft, id: String, keep_thread: bool| {
            draft.id = id;
            draft.revision = 1;
            draft.send_at = None;
            draft.remind_at = None;
            if !keep_thread {
                draft.thread_id = None;
            }
        };
        let receipt = if let Some(id) = recovery_id {
            // Include the original id, revision, addresses, schedule and
            // attachment bytes. Do not make another in-memory copy of the files.
            let mut hash = Sha256::new();
            // Older requests keep their stamps. A retry cannot switch from
            // an ordinary copy to an explicit Undo or change delivery choices.
            if undo_discard {
                serde_json::to_writer(&mut hash, &(&draft, &sender, restore, true))?;
            } else if let Some(choice) = restore {
                serde_json::to_writer(&mut hash, &(&draft, &sender, choice))?;
            } else {
                serde_json::to_writer(&mut hash, &(&draft, &sender))?;
            }
            let stamp: [u8; 32] = hash.finalize().into();
            let found: Option<(String, Option<Vec<u8>>)> = tx
                .query_row(
                    "SELECT copy,stamp FROM draft_recoveries WHERE request=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((copy, prior)) = found {
                if prior.as_deref() != Some(&stamp)
                    || !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM drafts WHERE id=?1 AND revision=1 AND conflict=0
                         AND NOT EXISTS(SELECT 1 FROM outbox WHERE id=?1)
                         AND NOT EXISTS(SELECT 1 FROM retired WHERE draft=?1))",
                        [&copy], |r| r.get::<_,bool>(0),
                    )? {
                    return Err(Error::Conflict);
                }
                let saved = self.draft(&copy)?.ok_or(Error::Conflict)?;
                // The source may since have been sent or removed. The receipt
                // binds the original thread, and the copy has its own immutable
                // origin. It can only be detached or belong to that same thread.
                prepare(&mut draft, copy, saved.thread_id.is_some());
                if saved != draft || !self.sender(&saved)?.eq_ignore_ascii_case(&sender) {
                    return Err(Error::Conflict);
                }
                return Ok(saved);
            }
            Some((id, stamp))
        } else {
            None
        };
        let original = if undo_discard {
            discarded_parent(&tx, &draft, &sender)?
        } else {
            None
        };
        let was_reply = draft.thread_id.is_some();
        prepare(&mut draft, random_id(), linked || original.is_some());
        if linked {
            copy_origin(&tx, &previous, &draft.id, &sender, now)?;
        } else if let Some(original) = original {
            tx.execute(
                "INSERT INTO origins(id,tid,sender,parent,created) VALUES(?1,?2,?3,?4,?5)",
                params![draft.id, draft.thread_id, sender, original.parent, now],
            )?;
            parents::capture(&tx, &draft.id)?;
            tx.execute(
                "INSERT INTO reply_targets(draft,reply_all,context) VALUES(?1,?2,?3)",
                params![draft.id, original.reply_all, original.stamp.as_slice()],
            )?;
        } else {
            tx.execute(
                "INSERT INTO origins(id,tid,sender,parent,created) VALUES(?1,NULL,?2,NULL,?3)",
                params![draft.id, sender, now],
            )?;
        }
        if !linked {
            // Keep only the send guard. This never supplies or changes thread
            // headers, even when the parent can no longer be verified.
            tx.execute(
                "INSERT INTO reply_signatures(draft,stamp)
                 SELECT ?1,stamp FROM discarded_signatures WHERE draft=?2
                 UNION SELECT ?1,stamp FROM reply_signatures WHERE draft=?2
                 UNION SELECT ?1,X'' WHERE ?3",
                params![draft.id, previous, was_reply],
            )?;
        }
        if !self.account.sample {
            senders::link_copy(&tx, &previous, &draft.id, now)?;
        } else if separate::was_separate(&tx, &previous)? {
            // Samples skip provider copy relationships, but keep the same privacy choice.
            tx.execute(
                "INSERT OR IGNORE INTO separate_intent(draft) VALUES(?1)",
                [&draft.id],
            )?;
        }
        // Save these in the same transaction. A crash must not cause a
        // recovered draft to inherit a more permissive mailbox default.
        let choices = if undo_discard || restore.is_some() {
            if linked {
                return Err(Error::Conflict);
            }
            tracking::undo_delivery(&tx, &previous, restore)?
        } else if linked {
            self.tracking_settings(Some(&previous))?
        } else {
            self.detached_choices(&previous)?
        };
        self.choose_tracking(&draft.id, &choices)?;
        store(&tx, &self.account, &draft, now)?;
        if let Some((id, stamp)) = receipt {
            tx.execute(
                "INSERT INTO draft_recoveries(request,copy,stamp) VALUES(?1,?2,?3)",
                params![id, draft.id, stamp.as_slice()],
            )?;
        }
        tx.commit()?;
        Ok(draft)
    }

    /// Read the exact message bound to this reply, even when the thread has
    /// since advanced. Never substitute the latest message for a missing one.
    pub fn reply_source(&self, tid: &str, draft: &str) -> Result<(Message, u32)> {
        self.resolve_reply(tid, draft, Ok)
            .map(|(message, newer, _)| (message, newer))
    }

    /// Give an inline reader the same versioned file references as the thread.
    /// Get them in the transaction that resolved the original, including moves.
    pub fn reader_reply_source(
        &self,
        tid: &str,
        draft: &str,
    ) -> Result<(crate::ReaderMessage, u32, u32)> {
        self.resolve_reply(tid, draft, |message| self.reader_message(message))
    }

    fn resolve_reply<T>(
        &self,
        tid: &str,
        draft: &str,
        view: impl FnOnce(Message) -> Result<T>,
    ) -> Result<(T, u32, u32)> {
        let tx = self.db.unchecked_transaction()?;
        self.resolve_reply_in(&tx, tid, draft, view)
    }

    // Older drafts may be edited explicitly, but only a verified reply to the
    // latest message can skip review of its saved recipients.
    pub(crate) fn current_reply_parent(
        &self,
        tx: &Connection,
        tid: &str,
        draft: &str,
    ) -> Result<Option<Message>> {
        match self.resolve_reply_in(tx, tid, draft, Ok) {
            Ok((mail, 0, _)) => Ok(Some(mail)),
            Ok(_) | Err(Error::Unavailable | Error::Conflict) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn resolve_reply_in<T>(
        &self,
        tx: &Connection,
        tid: &str,
        draft: &str,
        view: impl FnOnce(Message) -> Result<T>,
    ) -> Result<(T, u32, u32)> {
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
        let mut copies = (0u32, 0u32);
        let mut missing = Error::Unavailable;
        for (index, row) in rows.enumerate() {
            let (uid, at) = row?;
            // Provider moves may leave a second UID on either side
            // of the original within the same timestamp.
            if let Some(original) = &source
                && at != original.at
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
            if let Some(original) = &source {
                if uid > original.id {
                    copies.0 += 1;
                } else {
                    copies.1 += 1;
                }
            } else {
                source = Some(message);
            }
        }
        let message = source.ok_or(missing)?;
        let (newer, earlier) = tx.query_row(
            "SELECT count(*) FILTER (WHERE (sent_at,uid)>(?2,?3)) - ?4,
                    count(*) FILTER (WHERE (sent_at,uid)<(?2,?3)) - ?5
             FROM messages WHERE tid=?1 AND folder<>'drafts'",
            params![tid, message.at, message.id, copies.0, copies.1],
            |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
        )?;
        Ok((view(for_review(message))?, newer, earlier))
    }

    /// An older draft can identify its conversation without identifying the
    /// exact original. Let the user inspect cached mail without rebinding it.
    pub(crate) fn reply_conversation(
        &self,
        tid: &str,
        draft: &str,
        before: Option<&str>,
    ) -> Result<(Vec<ReaderMessage>, bool)> {
        const PAGE: usize = 8;
        let tx = self.db.unchecked_transaction()?;
        let bound: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM origins o WHERE o.id=?1 AND o.tid=?2
             AND NOT EXISTS(SELECT 1 FROM retired r WHERE r.draft=o.id))",
            params![draft, tid],
            |row| row.get(0),
        )?;
        if !bound {
            return Err(Error::Unavailable);
        }

        // Seek within this conversation. New arrivals above the cursor must
        // not shift older messages onto a different page.
        let at = match before {
            Some(uid) if uid.trim().is_empty() => return Err(Error::Conflict),
            Some(uid) => tx
                .query_row(
                    "SELECT sent_at FROM messages WHERE uid=?1 AND tid=?2 AND folder<>'drafts'",
                    params![uid, tid],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(Error::Conflict)?,
            None => i64::MAX,
        };
        let mut stmt = tx.prepare_cached(
            "SELECT uid,sent_at,payload FROM messages
             WHERE tid=?1 AND folder<>'drafts' AND sent_at<=?2
             AND (?3 IS NULL OR (sent_at,uid)<(?2,?3))
             ORDER BY sent_at DESC,uid DESC LIMIT ?4",
        )?;
        let mut rows = stmt.query(params![tid, at, before, PAGE as i64 + 1])?;
        let mut messages = Vec::with_capacity(PAGE);
        while let Some(row) = rows.next()? {
            if messages.len() == PAGE {
                return Ok((messages, true));
            }
            let message: Message = parse(&row.get::<_, String>(2)?)?;
            if message.account_id != self.account.id || message.thread_id != tid {
                return Err(Error::WrongAccount);
            }
            if message.id.trim().is_empty()
                || message.id != row.get::<_, String>(0)?
                || message.at != row.get::<_, i64>(1)?
                || message.folder == "drafts"
            {
                return Err(Error::Conflict);
            }
            messages.push(self.reader_message(for_review(message))?);
        }
        if messages.is_empty() {
            return Err(if before.is_some() {
                Error::Conflict
            } else {
                Error::Unavailable
            });
        }
        Ok((messages, false))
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
        let sender = self.canonical_sender(sender)?;
        let stamp = context(parent)?;
        let tx = self.db.unchecked_transaction()?;
        if resume {
            let mut query = tx.prepare_cached(
                // Count every matching draft before checking whether the
                // provider copy of the only candidate is safe to resume.
                "SELECT d.id, d.conflict=0 AND d.synced>=-1 FROM origins o
                 JOIN reply_targets t ON t.draft=o.id
                 JOIN drafts d ON d.id=o.id
                 JOIN reply_parents p ON p.draft=o.id
                 WHERE o.tid=?1 AND (o.parent=?2 OR p.internet_id=?6)
                 AND o.sender=?3 COLLATE NOCASE AND t.reply_all=?4 AND t.context=?5
                 AND d.conflict<>3
                 AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=o.id)
                 AND NOT EXISTS (SELECT 1 FROM retired r WHERE r.draft=o.id)
                 AND NOT EXISTS (SELECT 1 FROM copy_risks a WHERE a.draft=o.id)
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
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if let [(id, true)] = ids.as_slice() {
                let saved = self.draft(id)?.ok_or(Error::Conflict)?;
                if saved.id != *id
                    || saved.account_id != fresh.account_id
                    || saved.thread_id != fresh.thread_id
                    || !self.sender(&saved)?.eq_ignore_ascii_case(&sender)
                {
                    return Err(Error::WrongAccount);
                }
                return Ok(Some(saved));
            }
        }
        self.bind_origin(&tx, fresh, &sender, Some(&parent.id), now)?;
        tx.execute(
            "INSERT INTO reply_targets(draft,reply_all,context) VALUES(?1,?2,?3)",
            params![fresh.id, reply_all, stamp.as_slice()],
        )?;
        tx.commit()?;
        Ok(None)
    }
}
