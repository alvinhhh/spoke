//! What went out under which Message-ID, and who answered it. Mail arrives in any order: a reply
//! may be cached before its send is settled, and long before the Sent copy.
use super::*;

const DOMAIN: &str = "@spoke.invalid";

pub(super) struct Attempt {
    pub internet_id: String,
    pub draft: String,
    /// The newest draft revision with exactly this content.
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

/// Remembers what a Message-ID stands for. Queueing the same content again keeps what is known.
pub(super) fn prepare(db: &Connection, internet_id: &str, d: &Draft, own: &[String]) -> Result<()> {
    // Everyone a reply may come from.
    let people = [&d.to, &d.cc, &d.bcc]
        .into_iter()
        .flat_map(|field| address::addresses(field))
        .filter(|a| !own.contains(a))
        .collect::<Vec<_>>();
    db.execute(
        "INSERT INTO attempts(internet_id,draft,revision,tid,participants,remind_at) VALUES(?1,?2,?3,?4,?5,?6)
        ON CONFLICT(internet_id) DO UPDATE SET remind_at=excluded.remind_at,retry_at=0",
        params![
            internet_id,
            d.id,
            d.revision,
            d.thread_id,
            json(&people)?,
            d.remind_at
        ],
    )?;
    Ok(())
}

pub(super) fn attempt(db: &Connection, internet_id: &str) -> Result<Option<Attempt>> {
    if !internet_id.ends_with(DOMAIN) {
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
    if matches!(m.folder.as_str(), "drafts" | "spam" | "trash") {
        return Ok(());
    }
    if address::own(account, &m.from).is_none() {
        return answer(db, m);
    }
    sent_copy(db, m)
}
/// Our own message under a Message-ID we sent. Not only in Sent: mail to oneself is filed in the
/// inbox, and Sent copies get moved.
pub(super) fn sent_copy(db: &Connection, m: &Message) -> Result<()> {
    let draft = m.labels.iter().any(|l| l.eq_ignore_ascii_case("draft"));
    match attempt(db, &m.internet_id)? {
        Some(a) if a.started.is_some() && !draft => deliver(db, &a, Some((&m.thread_id, m.at))),
        _ => Ok(()),
    }
}

/// Records that this exact message went out. `copy` is the thread and time of the provider's copy.
/// Safe to repeat, and leaves a later edit of the draft alone.
pub(super) fn deliver(db: &Connection, a: &Attempt, copy: Option<(&str, i64)>) -> Result<()> {
    let (tid, at) = copy.unwrap_or((
        a.tid.as_deref().unwrap_or(&a.internet_id),
        a.sent_at.or(a.started).unwrap_or(0),
    ));
    db.execute(
        "UPDATE attempts SET tid=?1,sent_at=?2,confirmed=?3,claim=NULL WHERE internet_id=?4",
        params![tid, at, copy.is_some() || a.confirmed, a.internet_id],
    )?;
    // No row matches when the user has taken the message back or queued a newer version.
    if db.execute(
        "UPDATE outbox SET state='submitted',payload='' WHERE internet_id=?1 AND state<>'submitted'",
        [&a.internet_id],
    )? > 0
    {
        drafts::bury(db, &a.draft)?;
    }
    // One reminder per draft. It follows the newest version that went out.
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE draft=?1 AND revision>?2 AND sent_at IS NOT NULL)",
        params![a.draft, a.revision],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let Some(due) = a.remind_at else {
        db.execute(
            "DELETE FROM reminders WHERE draft=?1 AND parent<>?2",
            params![a.draft, a.internet_id],
        )?;
        return Ok(());
    };
    // Without headers a reply is matched by time. Decide again once the provider's clock is known.
    let recheck = copy.is_some() && !a.confirmed && !a.replied;
    db.execute(
        "INSERT INTO reminders(draft,tid,parent,sent_at,due,participants,state) VALUES(?1,?2,?3,?4,?5,?6,'active')
        ON CONFLICT(draft) DO UPDATE SET tid=excluded.tid,parent=excluded.parent,sent_at=excluded.sent_at,due=excluded.due,participants=excluded.participants,
        state=CASE WHEN reminders.parent<>excluded.parent OR (reminders.state='answered' AND ?7) THEN 'active' ELSE reminders.state END",
        params![a.draft, tid, a.internet_id, at, due, json(&a.participants)?, recheck],
    )?;
    if a.replied {
        db.execute(
            "UPDATE reminders SET state='answered' WHERE draft=?1 AND state='active'",
            [&a.draft],
        )?;
    }
    revisit(db, tid)
}

/// Offers the cached messages of a thread to its reminders again.
pub(super) fn revisit(db: &Connection, tid: &str) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM reminders WHERE tid=?1 AND state='active')",
        [tid],
        |r| r.get(0),
    )? {
        return Ok(());
    }
    let mut stmt = db.prepare_cached(
        "SELECT payload FROM messages WHERE tid=?1 AND folder NOT IN ('sent','drafts','spam','trash')",
    )?;
    let mut rows = stmt.query([tid])?;
    while let Some(row) = rows.next()? {
        answer(db, &parse(&row.get::<_, String>(0)?)?)?;
    }
    Ok(())
}

/// A reply comes from someone the message was sent to. Its headers name the message whatever the
/// clocks say. Only a reply without any headers is matched by thread and time.
fn answer(db: &Connection, m: &Message) -> Result<()> {
    let senders = address::addresses(&m.from);
    let intended = |people: &[String]| senders.iter().any(|s| people.contains(s));
    let headers = std::iter::once(&m.in_reply_to)
        .chain(&m.references)
        .filter(|id| !id.is_empty());
    let mut bare = true;
    for id in headers {
        bare = false;
        let Some(a) = attempt(db, id)?.filter(|a| intended(&a.participants)) else {
            continue;
        };
        db.execute("UPDATE attempts SET replied=1 WHERE internet_id=?1", [id])?;
        db.execute(
            "UPDATE reminders SET state='answered' WHERE draft=?1 AND state='active' AND (parent=?2 OR sent_at<=?3)",
            params![a.draft, id, m.at],
        )?;
    }
    if bare {
        let mut stmt = db.prepare_cached(
            "SELECT draft,participants FROM reminders WHERE tid=?1 AND state='active' AND sent_at<=?2",
        )?;
        let waiting = stmt
            .query_map(params![m.thread_id, m.at], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (draft, people) in waiting {
            if intended(&parse::<Vec<String>>(&people)?) {
                db.execute(
                    "UPDATE reminders SET state='answered' WHERE draft=?1",
                    [draft],
                )?;
            }
        }
    }
    Ok(())
}
