//! What went out under which Message-ID, and who answered it. Mail arrives in any order: a reply
//! may be cached before its send is settled, and long before the Sent copy.
//!
//! Another client can send the provider's copy of a draft. That goes out under the Message-ID of the
//! copy, and with any content.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use spoke_model::Provider;

const DOMAIN: &str = "@spoke.alvinhua.ng";

pub(super) struct Attempt {
    pub internet_id: String,
    pub draft: String,
    /// The newest draft revision with exactly this content. -1 if none is known to have it.
    pub revision: i64,
    tid: Option<String>,
    participants: Vec<String>,
    remind_at: Option<i64>,
    /// The latest pickup. A message that was never picked up cannot have been sent.
    pub started: Option<i64>,
    pub claim: Option<String>,
    pub sent_at: Option<i64>,
    /// The provider's own copy was seen, so `sent_at` is on the provider's clock.
    confirmed: bool,
    replied: bool,
}

pub(super) fn message_id() -> String {
    format!("{}{DOMAIN}", random_id())
}

/// Existing outbox tickets, draft copies and replies keep their original IDs.
/// Matching the shape only selects candidates. The stored attempt must also match.
pub(super) fn generated(id: &str) -> bool {
    id.ends_with("@spoke.invalid")
        || id
            .strip_suffix(DOMAIN)
            .is_some_and(|nonce| nonce.len() == 32 && nonce.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// A user can edit an uncertain draft, save it, and then undo the edit.
/// Reuse the identity of what is going out, even across those intermediate
/// revisions. Prefer proof of delivery to an attempt with no answer.
pub(super) fn previous(db: &Connection, draft: &Draft) -> Result<Option<String>> {
    let mut statement = db.prepare_cached(
        "SELECT a.internet_id, a.revision, c.content
         FROM attempts a
         LEFT JOIN attempt_content c USING(internet_id)
         LEFT JOIN origins o ON o.id = a.draft
         WHERE a.draft=?1 AND ((a.revision=?2 AND
                (c.sender IS NULL OR c.sender=o.sender COLLATE NOCASE)) OR
             (a.started IS NOT NULL AND (a.revision>=0 OR a.sent_at IS NOT NULL) AND c.sender=o.sender COLLATE NOCASE))
         ORDER BY a.sent_at IS NULL, (a.revision=?2) DESC, a.started DESC, a.internet_id",
    )?;
    let mut rows = statement.query(params![draft.id, draft.revision])?;
    let mut content = None;
    while let Some(row) = rows.next()? {
        if row.get::<_, i64>(1)? == draft.revision
            || row.get::<_, String>(2)? == *content.get_or_insert_with(|| fingerprint::of(draft))
        {
            return Ok(Some(row.get(0)?));
        }
    }
    Ok(None)
}

pub(super) fn sender(db: &Connection, internet_id: &str) -> Result<Option<String>> {
    Ok(db
        .prepare_cached("SELECT sender FROM attempt_content WHERE internet_id=?1")?
        .query_row([internet_id], |r| r.get(0))
        .optional()?)
}

/// Remembers what a Message-ID stands for. Queueing the same content again keeps what is known.
pub(super) fn prepare(db: &Connection, internet_id: &str, d: &Draft, own: &[String]) -> Result<()> {
    let sender: Option<String> = db
        .prepare_cached("SELECT sender FROM origins WHERE id=?1")?
        .query_row([&d.id], |row| row.get(0))
        .optional()?;
    // Everyone a reply may come from.
    let people = [&d.to, &d.cc, &d.bcc]
        .into_iter()
        .flat_map(|field| address::addresses(field))
        .filter(|a| !own.contains(a) && sender.as_ref().is_none_or(|s| !s.eq_ignore_ascii_case(a)))
        .collect::<Vec<_>>();
    db.execute(
        "INSERT INTO attempts(internet_id,draft,revision,tid,participants,remind_at) VALUES(?1,?2,?3,?4,?5,?6)
        ON CONFLICT(internet_id) DO UPDATE SET revision=excluded.revision,participants=excluded.participants,
        remind_at=excluded.remind_at,retry_at=0",
        params![
            internet_id,
            d.id,
            d.revision,
            d.thread_id,
            json(&people)?,
            d.remind_at
        ],
    )?;
    if let Some(sender) = sender {
        db.execute(
            "INSERT OR IGNORE INTO attempt_content(internet_id,sender,content) VALUES(?1,?2,?3)",
            params![internet_id, sender, fingerprint::of(d)],
        )?;
    }
    Ok(())
}

/// Another client may have sent the copy of this draft. Its Message-ID is remembered even if the
/// draft gets a new copy.
pub(super) fn expect(db: &Connection, draft: &str, now: i64) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO attempts(internet_id,draft,revision,tid,participants,started)
        SELECT s.internet_id,s.draft,-1,o.tid,'[]',?2 FROM draft_copies s JOIN origins o ON o.id=s.draft WHERE s.draft=?1",
        params![draft, now],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO gmail_send_history(internet_id,cursor)
         SELECT s.internet_id,h.cursor FROM draft_copies s JOIN gmail_draft_history h USING(draft)
         WHERE s.draft=?1",
        [draft],
    )?;
    db.execute(
        "INSERT INTO draft_copy_refs(internet_id,sender,created,remote)
         SELECT s.internet_id,o.sender,coalesce(c.checked,o.created),d.remote FROM draft_copies s
         JOIN drafts d ON s.draft=d.id JOIN origins o ON o.id=d.id
         LEFT JOIN draft_checks c ON c.draft=d.id WHERE d.id=?1
         ON CONFLICT(internet_id) DO UPDATE SET
            remote=coalesce(draft_copy_refs.remote,excluded.remote),
            created=max(draft_copy_refs.created,excluded.created)",
        [draft],
    )?;
    Ok(())
}

pub(super) fn attempt(db: &Connection, internet_id: &str) -> Result<Option<Attempt>> {
    if !generated(internet_id) {
        return Ok(None);
    }
    let row = db
        .prepare_cached(
            "SELECT internet_id,draft,revision,tid,participants,remind_at,started,claim,sent_at,confirmed,replied
            FROM attempts WHERE internet_id=?1",
        )?
        .query_row([internet_id], |r| {
            Ok((
                Attempt {
                    internet_id: r.get(0)?,
                    draft: r.get(1)?,
                    revision: r.get(2)?,
                    tid: r.get(3)?,
                    participants: vec![],
                    remind_at: r.get(5)?,
                    started: r.get(6)?,
                    claim: r.get(7)?,
                    sent_at: r.get(8)?,
                    confirmed: r.get(9)?,
                    replied: r.get(10)?,
                },
                r.get::<_, String>(4)?,
            ))
        })
        .optional()?;
    row.map(|(a, people)| {
        Ok(Attempt {
            participants: parse(&people)?,
            ..a
        })
    })
    .transpose()
}

pub(super) fn observe(db: &Connection, account: &Account, m: &Message) -> Result<()> {
    let primary = address::own(account, &m.from).is_some();
    let hidden = matches!(m.folder.as_str(), "drafts" | "spam" | "trash");
    // Gmail files mail to oneself in the inbox. Elsewhere the user may call a label anything.
    let labelled = account.provider == Provider::Gmail && m.labels.iter().any(|l| l == "SENT");
    let filed_sent = !hidden && !is_draft(m) && (m.folder == "sent" || labelled);
    let sent =
        filed_sent && (primary || matches!(account.provider, Provider::Gmail | Provider::Graph));
    let own = primary || sent;
    let ours = own || m.folder == "drafts" || generated(&m.internet_id);
    let copy = if ours && !drafts::local_only(account) {
        drafts::sighted(db, m, sent)?
    } else {
        None
    };
    if hidden {
        return Ok(());
    }
    if !own {
        return answer(db, m);
    }
    let Some(a) = attempt(db, copy.as_deref().unwrap_or(&m.internet_id))? else {
        if sent && copy.is_none() {
            match_item(db, account, m)?;
        }
        return Ok(());
    };
    if a.revision >= 0 {
        return sent_copy(db, account, &a, m);
    }
    // A later edit may have retired the live copy. Sent filing still
    // supplies evidence, but copy_sent must verify its original sender.
    if sent || (!a.confirmed && (primary || copy.is_some()) && a.sent_at.is_some()) {
        copy_sent(db, account, &a, m)?;
    }
    Ok(())
}
/// The feed and the submission result can arrive in either order. These
/// matches can only refine a successful send, never settle a pending one.
pub(super) fn bind_item(
    db: &Connection,
    account: &Account,
    internet_id: &str,
    provider_id: Option<&str>,
) -> Result<()> {
    let Some(uid) = provider_id.filter(|id| !id.is_empty() && id.len() <= 4096) else {
        return Ok(());
    };
    if account.provider.is_standard() {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO submission_items(uid,internet_id) VALUES(?1,?2)",
        params![uid, internet_id],
    )?;
    let cached: Option<String> = db
        .query_row("SELECT payload FROM messages WHERE uid=?1", [uid], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(m) = cached.and_then(|p| parse::<Message>(&p).ok())
        && m.account_id == account.id
        && m.id == uid
    {
        match_item(db, account, &m)?;
    }
    Ok(())
}

fn match_item(db: &Connection, account: &Account, m: &Message) -> Result<()> {
    if account.provider.is_standard()
        || generated(&m.internet_id)
        || matches!(m.folder.as_str(), "drafts" | "spam" | "trash")
        || !(m.folder == "sent"
            || account.provider == Provider::Gmail && m.labels.iter().any(|l| l == "SENT"))
    {
        return Ok(());
    }
    let matched: Option<String> = db
        .prepare_cached(
            "SELECT min(internet_id) FROM submission_items WHERE uid=?1 HAVING count(*)=1",
        )?
        .query_row([&m.id], |r| r.get(0))
        .optional()?;
    if let Some(id) = matched
        && let Some(a) = attempt(db, &id)?
        && a.revision >= 0
        && a.sent_at.is_some()
    {
        sent_copy(db, account, &a, m)?;
    }
    Ok(())
}

fn filed_in_sent(provider: Provider, m: &Message) -> bool {
    m.folder == "sent" || (provider == Provider::Gmail && m.labels.iter().any(|l| l == "SENT"))
}

fn is_draft(m: &Message) -> bool {
    m.labels.iter().any(|l| l.eq_ignore_ascii_case("draft"))
}
/// Our own message under a Message-ID we sent. Not only in Sent: mail to oneself is filed in the
/// inbox, and Sent copies get moved.
pub(super) fn sent_copy(
    db: &Connection,
    account: &Account,
    a: &Attempt,
    m: &Message,
) -> Result<()> {
    if a.started.is_none() || is_draft(m) {
        return Ok(());
    }
    let expected = sender(db, &a.internet_id)?;
    let own = address::own(account, &m.from).is_some();
    let bound = match expected {
        Some(sender) => address::addresses(&m.from) == [sender.to_ascii_lowercase()],
        None => own,
    };
    // A shared address can send mail to this mailbox as well.
    // Its From and a matching Message-ID alone prove nothing.
    let filed = filed_in_sent(account.provider, m);
    // Once we have evidence from the server, a later delivery to our
    // inbox (for example a list echo) cannot revise the send time.
    if bound && (filed || (own && !a.confirmed)) {
        remember_wire_id(db, a, &m.internet_id)?;
        deliver(db, account.provider, a, Some(m))?;
    }
    Ok(())
}
/// Another client sent the copy of a draft. It may have changed it first, and there may be a later
/// edit here. A waiting message is done only if exactly its content went out.
pub(super) fn copy_sent(
    db: &Connection,
    account: &Account,
    a: &Attempt,
    m: &Message,
) -> Result<()> {
    // The fallback lookup by Message-ID also runs after the original
    // draft has been replaced. It must bind the same exact From address
    // as a live copy, even when a primary address sent this message.
    let bound: Option<String> = db
        .prepare_cached("SELECT sender FROM draft_copy_refs WHERE internet_id=?1")?
        .query_row([&a.internet_id], |row| row.get(0))
        .optional()?;
    if bound.is_none_or(|sender| address::addresses(&m.from) != [sender.to_ascii_lowercase()]) {
        return Ok(());
    }
    remember_wire_id(db, a, &m.internet_id)?;
    let copy = Some(m);
    let actual = content(db, m)?;
    // A sender may have lost its grant and the old draft may have been
    // discarded. Record what actually went out, never what we last uploaded.
    if let Some(content) = &actual {
        db.execute(
            "INSERT INTO attempt_content(internet_id,sender,content)
            SELECT internet_id,sender,?2 FROM draft_copy_refs
            WHERE internet_id=?1
            ON CONFLICT(internet_id) DO UPDATE SET content=excluded.content WHERE ?3",
            params![
                a.internet_id,
                fingerprint::of(content),
                !content.bcc.is_empty()
            ],
        )?;
    }
    if a.sent_at.is_none() {
        checks::changed_copy(db, a)?;
    }
    let local = db
        .query_row(
            "SELECT payload,EXISTS(SELECT 1 FROM outbox WHERE id=?1) FROM drafts WHERE id=?1 AND conflict<>3",
            [&a.draft],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    let Some((payload, queued)) = local else {
        return deliver(db, account.provider, a, copy);
    };
    let mut d: Draft = parse(&payload)?;
    if actual.is_some_and(|c| fingerprint::known(&[fingerprint::of(&d)], &c)) {
        if !queued {
            // Nobody has asked for the reminder yet.
            d.remind_at = None;
        }
        prepare(db, &a.internet_id, &d, &address::all_own(account))?;
        filing::matched_copy(db, account.provider, &d, m)?;
        db.execute(
            "UPDATE outbox SET internet_id=?1 WHERE id=?2 AND state<>'submitted'",
            params![a.internet_id, d.id],
        )?;
        return match attempt(db, &a.internet_id)? {
            Some(a) => deliver(db, account.provider, &a, copy),
            None => Ok(()),
        };
    }
    if a.sent_at.is_none() {
        // Whoever queues it again has been told.
        db.execute(
            "UPDATE outbox SET state='uncertain' WHERE id=?1 AND state='queued'",
            [&d.id],
        )?;
    }
    db.execute(
        "UPDATE attempts SET tid=?1,sent_at=?2,confirmed=1 WHERE internet_id=?3",
        params![m.thread_id, m.at, a.internet_id],
    )?;
    hold_copies(db, &a.draft, &a.internet_id)
}
/// A cached message as the draft it was, to compare the two. `None` if parts of it are missing. Its
/// files have their own table.
pub(super) fn content(db: &Connection, m: &Message) -> Result<Option<Draft>> {
    if m.labels.iter().any(|l| l == "spoke:body-unavailable") {
        return Ok(None);
    }
    let mut attachments = m.attachments.clone();
    for (position, file) in attachments.iter_mut().enumerate() {
        let bytes: Option<Vec<u8>> = db
            .prepare_cached("SELECT data FROM files WHERE uid=?1 AND position=?2")?
            .query_row(params![m.id, position as i64], |r| r.get(0))
            .optional()?;
        let Some(bytes) = bytes else { return Ok(None) };
        file.data = STANDARD.encode(bytes);
    }
    Ok(Some(Draft {
        to: m.to.join(", "),
        cc: m.cc.join(", "),
        bcc: m.bcc.join(", "),
        subject: m.subject.clone(),
        body: m.body.clone(),
        attachments,
        ..Draft::default()
    }))
}

pub(super) fn hold_copies(db: &Connection, draft: &str, internet_id: &str) -> Result<()> {
    // Neither late confirmation nor withdrawing an uncertain send authorizes
    // another queued copy to go out, even after restart.
    db.execute(
        &format!(
            "UPDATE outbox SET state='failed' WHERE state='queued'
             AND id<>?1 AND id IN ({})
             AND EXISTS(SELECT 1 FROM attempt_content original JOIN attempt_content pending USING(content)
                         WHERE original.internet_id=?2 AND pending.internet_id=outbox.internet_id)",
            senders::family("?1")
        ),
        params![draft, internet_id],
    )?;
    Ok(())
}

/// Records that this exact message went out. `copy` is the thread and time of the provider's copy.
/// Safe to repeat, and leaves a later edit of the draft alone.
pub(super) fn deliver(
    db: &Connection,
    provider: Provider,
    a: &Attempt,
    copy: Option<&Message>,
) -> Result<()> {
    let (tid, at) = copy.map(|m| (m.thread_id.as_str(), m.at)).unwrap_or((
        a.tid.as_deref().unwrap_or(&a.internet_id),
        a.sent_at.or(a.started).unwrap_or(0),
    ));
    db.execute(
        "UPDATE attempts SET tid=?1,sent_at=?2,confirmed=?3,claim=NULL WHERE internet_id=?4",
        params![tid, at, copy.is_some() || a.confirmed, a.internet_id],
    )?;
    if copy.is_some_and(|m| filed_in_sent(provider, m)) {
        // A list echo can confirm delivery in another conversation.
        // Only Sent filing lets us discard the other candidates.
        db.execute(
            "DELETE FROM thread_reply_times WHERE parent=?1 AND tid<>?2",
            params![a.internet_id, tid],
        )?;
    }
    hold_copies(db, &a.draft, &a.internet_id)?;
    filing::submitted(db, provider, a)?;
    // No row matches when the user has taken the message back or queued a newer version.
    if db.execute(
        "UPDATE outbox SET state='submitted',payload='' WHERE internet_id=?1 AND state<>'submitted'",
        [&a.internet_id],
    )? > 0
    {
        drafts::bury(db, &a.draft)?;
    }
    // One reminder per draft. It follows the newest version that went out, and the last time it did.
    if db.query_row(
        // Prefer the provider clock over an estimate at the same time.
        // Equal copies must have one stable winner, independent of sync order.
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE draft=?1 AND sent_at IS NOT NULL
            AND (revision,sent_at,confirmed,internet_id) > (?2,?3,?4,?5))",
        params![
            a.draft,
            a.revision,
            at,
            copy.is_some() || a.confirmed,
            a.internet_id
        ],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let Some(due) = a.remind_at else {
        db.execute("DELETE FROM reminders WHERE draft=?1", [&a.draft])?;
        return Ok(());
    };
    // A second Sent item can move the reminder to a different conversation.
    // Keep the user's edit only when the revision, content and sender match.
    let equivalent: Option<String> = db
        .prepare_cached(
            "SELECT r.parent FROM reminders r
         JOIN attempts prev ON prev.internet_id=r.parent
         JOIN attempt_content original ON original.internet_id=r.parent
         JOIN attempt_content current ON current.internet_id=?2
         WHERE r.draft=?1 AND prev.draft=r.draft AND r.parent<>?2 AND prev.revision=?3
         AND r.due=?4 AND current.content=original.content
         AND current.sender=original.sender COLLATE NOCASE",
        )?
        .query_row(params![a.draft, a.internet_id, a.revision, due], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(previous) = &equivalent {
        db.execute(
            "UPDATE follow_up_edits SET parent=?1 WHERE draft=?2 AND parent=?3",
            params![a.internet_id, a.draft, previous],
        )?;
        crate::alerts::move_receipts(db, &a.draft, previous, &a.internet_id)?;
    }
    // Compare with the time of the send, not the order in which messages
    // arrived here. Sent metadata can change when a placeholder is filled.
    let recheck = copy.is_some()
        && !a.replied
        && (!a.confirmed || a.sent_at != Some(at) || a.tid.as_deref() != Some(tid));
    let answered = a.replied
        || db
            .prepare_cached(
                "SELECT 1 FROM thread_reply_times WHERE parent=?1 AND tid=?2 AND answered_at>=?3",
            )?
            .exists(params![a.internet_id, tid, at])?;
    db.execute(
        "INSERT INTO reminders(draft,tid,parent,sent_at,due,participants,state) VALUES(?1,?2,?3,?4,?5,?6,'active')
        ON CONFLICT(draft) DO UPDATE SET tid=excluded.tid,parent=excluded.parent,sent_at=excluded.sent_at,due=excluded.due,participants=excluded.participants,
        state=CASE WHEN ?8 AND reminders.state='dismissed' THEN 'dismissed'
                   WHEN reminders.parent<>excluded.parent OR (reminders.state='answered' AND ?7) THEN 'active'
                   ELSE reminders.state END",
        params![a.draft, tid, a.internet_id, at, due, json(&a.participants)?, recheck, equivalent.is_some()],
    )?;
    if answered {
        db.execute(
            "UPDATE reminders SET state='answered' WHERE draft=?1 AND state='active'",
            [&a.draft],
        )?;
    }
    revisit(db, provider, tid)
}

/// Older mailboxes have the answer state but no timestamp. Recover what
/// the cache still knows before a folder move or a provider deletion.
pub(super) fn restore_reply_times(db: &Connection, account: &Account) -> Result<()> {
    if db.execute(
        "INSERT OR IGNORE INTO settings(k,v) VALUES('thread-reply-times-v1','true')",
        [],
    )? == 0
    {
        return Ok(());
    }
    let mut stmt = db.prepare(
        "SELECT payload FROM messages WHERE tid IN (
            SELECT r.tid FROM reminders r JOIN attempts a ON a.internet_id=r.parent
            WHERE r.state IN ('active','answered') AND a.replied=0
         ) AND folder NOT IN ('sent','drafts','spam')
         ORDER BY folder='trash',sent_at ASC",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let m: Message = parse(&row.get::<_, String>(0)?)?;
        if address::own(account, &m.from).is_none()
            && !(account.provider == Provider::Gmail && m.labels.iter().any(|l| l == "SENT"))
        {
            if m.folder == "trash" {
                // Only recover evidence for a previously answered reminder.
                // Prefer visible replies, then the earliest qualifying time
                // in Trash. Never move a known answer forward from Trash.
                if !m.auto_submitted
                    && m.in_reply_to.is_empty()
                    && m.references.iter().all(String::is_empty)
                {
                    record_thread_reply(db, &m, &address::addresses(&m.from))?;
                }
            } else {
                answer(db, &m)?;
            }
        }
    }
    Ok(())
}

/// Include replies filed elsewhere when the provider split a conversation.
/// An explicit reference still has to match the participants in answer().
pub(super) fn revisit(db: &Connection, provider: Provider, tid: &str) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM reminders WHERE tid=?1 AND state='active')",
        [tid],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    // When the parent changes, an older copy may have the very same sender
    // and content. Replay its replies too. Only answer() decides equivalence.
    let mut stmt = db.prepare_cached(
        "WITH parents(id) AS (SELECT a.internet_id FROM reminders r
            JOIN attempts a ON a.draft=r.draft WHERE r.tid=?1 AND r.state='active'),
         wires(id) AS (SELECT id FROM parents UNION ALL SELECT wire FROM reply_aliases
             WHERE internet_id IN parents UNION ALL SELECT '*')
         SELECT payload FROM messages
         WHERE (tid=?1 OR rowid IN (SELECT message_row FROM reply_headers WHERE wire IN wires))
             AND folder NOT IN ('sent','drafts','spam','trash')",
    )?;
    let mut rows = stmt.query([tid])?;
    while let Some(row) = rows.next()? {
        let mail: Message = parse(&row.get::<_, String>(0)?)?;
        if provider == Provider::Gmail && mail.labels.iter().any(|label| label == "SENT") {
            continue;
        }
        answer(db, &mail)?;
    }
    Ok(())
}

// Only the verified Sent paths may add a mapping. Never infer it from an
// incoming message's headers, and keep Spoke's own IDs unambiguous.
pub(super) fn remember_wire_id(db: &Connection, a: &Attempt, wire: &str) -> Result<()> {
    if wire != a.internet_id && external_message_id(wire) {
        db.execute(
            "INSERT OR IGNORE INTO reply_aliases(wire,internet_id) VALUES(?1,?2)",
            params![wire, a.internet_id],
        )?;
    }
    Ok(())
}

fn external_message_id(id: &str) -> bool {
    id.len() <= 998
        && !generated(id)
        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
        && id.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

fn reply_parent(db: &Connection, id: &str) -> Result<Option<Attempt>> {
    if generated(id) {
        return attempt(db, id);
    }
    if !external_message_id(id) {
        return Ok(None);
    }
    // If the provider reused the same ID, neither reminder is safe to dismiss.
    let parent: Option<String> = db
        .prepare_cached(
            "SELECT min(internet_id) FROM reply_aliases WHERE wire=?1 HAVING count(*)=1",
        )?
        .query_row([id], |row| row.get(0))
        .optional()?;
    match parent {
        Some(key) => Ok(attempt(db, &key)?.filter(|a| a.confirmed)),
        None => Ok(None),
    }
}

/// A reply comes from someone the message was sent to. Its headers name the message whatever the
/// clocks say. Only a reply without any headers is matched by thread and time.
fn answer(db: &Connection, m: &Message) -> Result<()> {
    // A Sent item from an unconfigured address is not an incoming reply,
    // even when its filing alone cannot prove we sent it.
    if m.folder == "sent" || m.auto_submitted {
        return Ok(());
    }
    let senders = address::addresses(&m.from);
    let intended = |people: &[String]| senders.iter().any(|s| people.contains(s));
    let headers = std::iter::once(&m.in_reply_to)
        .chain(&m.references)
        .filter(|id| !id.is_empty());
    let mut bare = true;
    for id in headers {
        bare = false;
        let Some(a) = reply_parent(db, id)?.filter(|a| intended(&a.participants)) else {
            continue;
        };
        db.execute(
            "UPDATE attempts SET replied=1 WHERE internet_id=?1",
            [&a.internet_id],
        )?;
        db.execute(
            "DELETE FROM thread_reply_times WHERE parent=?1",
            [&a.internet_id],
        )?;
        // A recovered draft can be edited and sent again to different people.
        // Only equivalent copies from the same sender share one reminder.
        db.execute(
            "UPDATE reminders SET state='answered' WHERE draft=?1 AND state='active'
             AND (parent=?2 OR (sent_at<=?3 AND EXISTS (
                 SELECT 1 FROM attempt_content original JOIN attempt_content current
                 ON current.content=original.content AND current.sender=original.sender COLLATE NOCASE
                 WHERE original.internet_id=?2 AND current.internet_id=reminders.parent
             )))",
            params![a.draft, a.internet_id, m.at],
        )?;
    }
    if bare {
        record_thread_reply(db, m, &senders)?;
    }
    Ok(())
}

fn record_thread_reply(db: &Connection, m: &Message, senders: &[String]) -> Result<()> {
    // A metadata refresh can retain a previously complete message. For a
    // new placeholder the reply headers may simply not have arrived yet.
    if m.labels.iter().any(|l| l == "spoke:body-unavailable")
        && !db
            .prepare_cached("SELECT 1 FROM retained_content WHERE uid=?1")?
            .exists([&m.id])?
    {
        return Ok(());
    }
    // Until Sent arrives, even a reply to an existing thread can land in
    // a different conversation. Keep candidate times if the reply leaves
    // the cache. Only the matching thread can answer the reminder.
    let mut stmt = db.prepare_cached(
        "SELECT r.parent,r.participants FROM reminders r JOIN attempts a ON a.internet_id=r.parent
         WHERE r.tid=?1 AND r.state IN ('active','answered') AND a.replied=0
           AND (?2=0 OR (r.state='answered' AND r.sent_at<=?3 AND NOT EXISTS (
               SELECT 1 FROM thread_reply_times t WHERE t.parent=r.parent AND t.tid=r.tid
               AND t.answered_at>=r.sent_at)))
         UNION ALL
         SELECT a.internet_id,a.participants FROM attempts a JOIN outbox o USING(internet_id)
         WHERE ?2=0 AND a.started IS NOT NULL AND a.remind_at IS NOT NULL AND a.confirmed=0 AND a.replied=0
           AND ((a.sent_at IS NULL AND o.state IN ('sending','uncertain'))
             OR (a.tid<>?1 AND o.state='submitted' AND EXISTS (
                  SELECT 1 FROM reminders r WHERE r.draft=a.draft AND r.parent=a.internet_id AND r.state IN ('active','answered')
             )))",
    )?;
    let historical = m.folder == "trash";
    let waiting = stmt
        .query_map(params![m.thread_id, historical, m.at], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (parent, people) in waiting {
        let people: Vec<String> = parse(&people)?;
        if !senders.iter().any(|s| people.contains(s)) {
            continue;
        }
        // Even a reply earlier than our pickup can turn out to be later
        // than the provider's timestamp for the send.
        db.execute(
            "INSERT INTO thread_reply_times(parent,tid,answered_at) VALUES(?1,?2,?3)
             ON CONFLICT(parent,tid) DO UPDATE SET answered_at=excluded.answered_at
             WHERE answered_at<excluded.answered_at",
            params![parent, m.thread_id, m.at],
        )?;
        // Some SMTP servers never file a Sent copy. Keep at most 32
        // candidates, preserving the draft's thread through busy backfills.
        db.execute(
            "DELETE FROM thread_reply_times WHERE parent=?1 AND tid IN (
                 SELECT tid FROM thread_reply_times WHERE parent=?1
                 ORDER BY tid=(SELECT tid FROM attempts WHERE internet_id=?1) DESC,
                          answered_at DESC,tid LIMIT -1 OFFSET 32)",
            [&parent],
        )?;
        if !historical {
            db.execute(
                "UPDATE reminders SET state='answered' WHERE tid=?1 AND parent=?2 AND state='active' AND sent_at<=?3",
                params![m.thread_id, parent, m.at],
            )?;
        }
    }
    Ok(())
}
