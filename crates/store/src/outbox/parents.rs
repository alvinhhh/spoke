//! What a reply has to say about the message it answers.
//!
//! Another client can move or delete that message while the reply is being written or waits to be
//! sent, and its ID can then name another one. So its headers are copied while it is known to be
//! there, and stay with the draft until that is sent or discarded.
use super::*;

/// Drafts that can still be sent. Their own rows are not read, because the state of a draft is stored
/// behind its text and files.
const OPEN: &str = "SELECT id FROM drafts WHERE id NOT IN (SELECT draft FROM retired)
    UNION ALL SELECT id FROM outbox WHERE state<>'submitted'";

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Headers {
    pub internet_id: String,
    in_reply_to: String,
    references: Vec<String>,
}

/// Copies the headers if the message still is where the draft was started. This happens only once,
/// because later its ID may name another message. A tombstone needs none.
pub(super) fn capture(db: &Connection, draft: &str) -> Result<()> {
    let payload = db
        .prepare_cached(
            "SELECT m.payload FROM origins o JOIN messages m ON m.uid=o.parent AND m.tid=o.tid
            WHERE o.id=?1 AND NOT EXISTS(SELECT 1 FROM reply_parents WHERE draft=o.id)
            AND NOT EXISTS(SELECT 1 FROM drafts WHERE id=o.id AND conflict=3)",
        )?
        .query_row([draft], |r| r.get::<_, String>(0))
        .optional()?;
    let Some(Ok(headers)) = payload.map(|text| parse::<Headers>(&text)) else {
        return Ok(());
    };
    db.execute(
        "INSERT INTO reply_parents(draft,internet_id,in_reply_to,ancestors) VALUES(?1,?2,?3,?4)",
        params![
            draft,
            headers.internet_id,
            headers.in_reply_to,
            json(&headers.references)?
        ],
    )?;
    Ok(())
}

/// The parent of a claimed draft. Once its headers are known, its ID is only returned while that
/// still names the same message.
pub(super) fn find(
    db: &Connection,
    draft: &str,
    parent: Option<String>,
) -> Result<(Option<String>, Option<Headers>)> {
    if parent.is_none() {
        return Ok((None, None));
    }
    capture(db, draft)?;
    let row = db
        .prepare_cached(
            "SELECT internet_id,in_reply_to,ancestors FROM reply_parents WHERE draft=?1",
        )?
        .query_row([draft], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))
        })
        .optional()?;
    let Some((internet_id, in_reply_to, references)) = row else {
        return Ok((parent, None));
    };
    let headers = Headers {
        internet_id,
        in_reply_to,
        references: parse(&references)?,
    };
    let parent = db
        .prepare_cached("SELECT uid FROM messages WHERE uid=?1 AND internet_id=?2")?
        .query_row(params![parent, headers.internet_id], |r| r.get(0))
        .optional()?;
    Ok((parent, Some(headers)))
}

/// Lets the local copy of a sent reply name its parent too, which may not be here to look up.
pub(super) fn cite(db: &Connection, job: &Delivery) -> Result<()> {
    if let Some(headers) = &job.headers {
        db.execute(
            "UPDATE messages SET payload=json_set(payload,'$.inReplyTo',?1) WHERE uid='smtp-copy:'||?2",
            [&headers.internet_id, &job.internet_id],
        )?;
    }
    Ok(())
}

pub(super) fn forget(db: &Connection, draft: &str) -> Result<()> {
    db.execute("DELETE FROM reply_parents WHERE draft=?1", [draft])?;
    Ok(())
}

/// Runs once per open, after `recover::adopt` has retired the tombstones. A reply that was opened but
/// never saved is gone by now. One that an older build left behind has no headers yet.
pub(super) fn recover(db: &Connection) -> Result<()> {
    db.execute(
        &format!("DELETE FROM reply_parents WHERE draft NOT IN ({OPEN})"),
        [],
    )?;
    let drafts = db
        .prepare(&format!(
            "SELECT id FROM origins WHERE parent IS NOT NULL
            AND id NOT IN (SELECT draft FROM reply_parents) AND id IN ({OPEN})"
        ))?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drafts.iter().try_for_each(|draft| capture(db, draft))
}

impl Mailbox {
    /// The message that a claimed reply answers, with the headers that the reply repeats and nothing
    /// else. It may be gone by now, so it has no ID here. `Conflict` if its headers are unknown.
    pub fn parent(&self, job: &Delivery) -> Result<Option<Message>> {
        if job.generation != self.generation
            || self.sender(&job.draft)? != job.sender
            // A revoked draft can still be compared or removed. Authorization
            // to write is checked separately from the reply's stored identity.
            || (self.canonical_sender(&job.sender).is_err()
                && self.sender_options(Some(&job.draft.id))?.previous_sender.as_deref() != Some(&job.sender))
        {
            return Err(Error::WrongAccount);
        }
        match (&job.draft.thread_id, &job.headers) {
            (Some(thread), Some(headers)) => Ok(Some(Message {
                account_id: self.account.id.clone(),
                thread_id: thread.clone(),
                internet_id: headers.internet_id.clone(),
                in_reply_to: headers.in_reply_to.clone(),
                references: headers.references.clone(),
                ..Message::default()
            })),
            (Some(_), None) if job.parent.is_some() => Err(Error::Conflict),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_model::{Page, Provider};

    const ME: &str = "alex@northwind.example";
    const UID: &str = "imap:SU5CT1g:1:2";
    const MOVED: &str = "imap:QXJjaGl2ZQ:2:94";
    /// The first message of the conversation, and the one that is answered.
    const START: &str = "start@paper.example";
    const OFFER: &str = "offer@paper.example";
    const OTHER: &str = "sale@shop.example";

    /// What `Store::open` does to a mailbox.
    fn reopen(m: &Mailbox) {
        crate::apply_schema(&m.db).unwrap();
        migrate_and_recover(&m.db, &m.account).unwrap();
    }
    fn mailbox(provider: Provider) -> Mailbox {
        let mut m = Mailbox {
            checkpoints: None,
            account: Account {
                id: "work".into(),
                provider,
                email: ME.into(),
                name: "Alex Morgan".into(),
                aliases: vec![],
                signature: String::new(),
                sample: false,
            },
            generation: "owner".into(),
            db: Connection::open_in_memory().unwrap(),
        };
        reopen(&m);
        sync(&mut m, vec![mail(UID, OFFER, &[START])], &[]);
        m
    }
    fn mail(uid: &str, internet_id: &str, earlier: &[&str]) -> Message {
        Message {
            account_id: "work".into(),
            id: uid.into(),
            internet_id: internet_id.into(),
            in_reply_to: earlier.last().copied().unwrap_or_default().into(),
            references: earlier.iter().map(|id| id.to_string()).collect(),
            from: "maya@paper.example".into(),
            to: vec![ME.into()],
            folder: "inbox".into(),
            at: 50,
            ..Message::default()
        }
    }
    fn sync(m: &mut Mailbox, messages: Vec<Message>, removed: &[&str]) {
        let page = Page {
            messages,
            removed: removed.iter().map(|id| id.to_string()).collect(),
            ..Page::default()
        };
        m.apply(&page, None).unwrap();
    }
    fn reply(id: &str) -> Draft {
        Draft {
            id: id.into(),
            account_id: "work".into(),
            thread_id: Some(START.into()),
            to: "maya@paper.example".into(),
            subject: "Re: Offer".into(),
            body: "Agreed.".into(),
            revision: 1,
            ..Draft::default()
        }
    }
    /// Starts a reply to the message at `UID`, like `compose::compose`.
    fn start(m: &Mailbox, id: &str) -> Draft {
        let d = reply(id);
        m.origin(&d, ME, Some(UID), 100).unwrap();
        d
    }
    fn send(m: &mut Mailbox, d: &Draft, now: i64) -> Delivery {
        m.queue(d, now - 10).unwrap();
        m.claim(now).unwrap().unwrap()
    }
    /// What the reply says about its parent.
    fn offer() -> Option<Message> {
        Some(Message {
            account_id: "work".into(),
            thread_id: START.into(),
            internet_id: OFFER.into(),
            in_reply_to: START.into(),
            references: vec![START.into()],
            ..Message::default()
        })
    }
    fn kept(m: &Mailbox) -> Vec<String> {
        m.db.prepare("SELECT draft FROM reply_parents ORDER BY draft")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_reply_names_its_parent_whatever_becomes_of_that() {
        type Event = fn(&mut Mailbox);
        let events: [(Option<&str>, Event); 6] = [
            (Some(UID), |_| {}),
            // Another conversation claims the same message.
            (Some(UID), |m| {
                let moved = Message {
                    thread_id: "other".into(),
                    ..mail(UID, OFFER, &[START])
                };
                sync(m, vec![moved], &[]);
            }),
            // Another client deletes it, or moves it to another folder.
            (None, |m| sync(m, vec![], &[UID])),
            (None, |m| {
                sync(m, vec![mail(MOVED, OFFER, &[START])], &[UID]);
            }),
            // Its ID names something else, which can belong to the same conversation.
            (None, |m| sync(m, vec![mail(UID, OTHER, &[])], &[])),
            (None, |m| sync(m, vec![mail(UID, OTHER, &[START])], &[])),
        ];
        for provider in [Provider::Imap, Provider::Pop3] {
            for (event, (place, happen)) in events.iter().enumerate() {
                for moment in 0..4 {
                    let about = format!("{provider:?}, event {event} at {moment}");
                    let mut m = mailbox(provider);
                    let at = |m: &mut Mailbox, now| {
                        if now == moment {
                            happen(m);
                        }
                        // An editor does not outlive the app, so a reply has to be saved first.
                        if now > 0 {
                            reopen(m);
                        }
                    };
                    let d = start(&m, "d");
                    at(&mut m, 0);
                    m.save(&d, 110).unwrap();
                    at(&mut m, 1);
                    m.queue(&d, 120).unwrap();
                    at(&mut m, 2);
                    let job = m.claim(130).unwrap().unwrap();
                    m.settle(&job, SendOutcome::Retry { at: 500 }).unwrap();
                    at(&mut m, 3);
                    let job = m.claim(500).unwrap().unwrap();
                    assert_eq!(m.parent(&job), Ok(offer()), "{about}");
                    assert_eq!(job.parent.as_deref(), *place, "{about}");

                    m.settle(&job, SendOutcome::Submitted).unwrap();
                    let copy = m.message(&format!("smtp-copy:{}", job.internet_id));
                    assert_eq!(copy.unwrap().in_reply_to, OFFER, "{about}");
                }
            }
        }
    }

    #[test]
    fn the_local_sent_copy_names_a_parent_that_is_gone() {
        let mut m = mailbox(Provider::Imap);
        let d = start(&m, "d");
        sync(&mut m, vec![mail(UID, OTHER, &[])], &[]);
        let job = send(&mut m, &d, 130);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        let copy = m.message(&format!("smtp-copy:{}", job.internet_id));
        assert_eq!(copy.unwrap().in_reply_to, OFFER);
    }

    #[test]
    fn a_draft_copied_to_the_provider_again_keeps_its_parent() {
        for provider in [Provider::Gmail, Provider::Graph] {
            let mut m = mailbox(provider);
            let d = start(&m, "d");
            m.save(&d, 100).unwrap();
            let upload = |m: &mut Mailbox, now, outcome: DraftOutcome<'_>| {
                let job = m.claim_draft(now).unwrap().unwrap();
                assert_eq!(job.delivery.draft.id, "d");
                assert_eq!(m.parent(&job.delivery), Ok(offer()));
                m.settle_draft(&job, outcome, now + 1).unwrap();
            };
            upload(&mut m, 110, DraftOutcome::Saved("first"));
            sync(&mut m, vec![], &[UID]);
            let d = Draft {
                body: "Agreed, thanks.".into(),
                revision: 2,
                ..d
            };
            m.save(&d, 120).unwrap();
            upload(&mut m, 130, DraftOutcome::Conflict);
            m.keep_local("d").unwrap();
            // Nobody knows what became of the second copy, and it never turns up.
            upload(&mut m, 140, DraftOutcome::Unknown);
            upload(&mut m, 9000, DraftOutcome::Missing);
            m.retry_draft("d").unwrap();
            upload(&mut m, 9010, DraftOutcome::Saved("third"));

            // It is still looked for, but only to delete it.
            let cleanup = m.claim_draft(9020).unwrap().unwrap();
            assert!(cleanup.discard && cleanup.delivery.headers.is_none());
            for _ in 0..2 {
                assert_eq!(kept(&m), ["d"]);
                reopen(&m);
            }
            m.queue_if_current(&d, 9090, Some(d.revision), true)
                .unwrap();
            let job = m.claim(9100).unwrap().unwrap();
            assert_eq!(m.parent(&job), Ok(offer()));
        }
    }

    #[test]
    fn headers_are_kept_no_longer_than_the_draft() {
        // Drafts of these accounts leave nothing behind.
        let mut m = mailbox(Provider::Imap);
        start(&m, "closed");
        m.discard("closed").unwrap();
        assert!(kept(&m).is_empty());
        start(&m, "crashed");
        reopen(&m);
        assert!(kept(&m).is_empty());

        let d = start(&m, "d");
        let job = send(&mut m, &d, 130);
        m.settle(&job, SendOutcome::Failed).unwrap();
        m.cancel("d").unwrap();
        let job = send(&mut m, &d, 200);
        m.settle(&job, SendOutcome::Unknown).unwrap();
        reopen(&m);
        m.abandon("d", &job.internet_id, true).unwrap();
        assert_eq!(kept(&m), ["d"]);
        m.discard("d").unwrap();
        assert!(kept(&m).is_empty());

        // The provider's own copy settles a send too.
        let d = start(&m, "found");
        let job = send(&mut m, &d, 300);
        m.settle(&job, SendOutcome::Unknown).unwrap();
        let copy = Message {
            from: ME.into(),
            folder: "sent".into(),
            ..mail("imap:U2VudA:3:42", &job.internet_id, &[START, OFFER])
        };
        sync(&mut m, vec![copy], &[]);
        assert!(m.outbox().unwrap().is_empty() && kept(&m).is_empty());

        // A tombstone waits until the provider has deleted its copy.
        for sent in [false, true] {
            let mut m = mailbox(Provider::Graph);
            let d = start(&m, "d");
            m.save(&d, 100).unwrap();
            let job = m.claim_draft(110).unwrap().unwrap();
            m.settle_draft(&job, DraftOutcome::Saved("r"), 111).unwrap();
            assert_eq!(kept(&m), ["d"]);
            if sent {
                let job = send(&mut m, &d, 130);
                m.settle(&job, SendOutcome::Submitted).unwrap();
            } else {
                m.discard("d").unwrap();
            }
            recover(&m.db).unwrap();
            assert!(kept(&m).is_empty(), "sent {sent}");
            reopen(&m);
            assert!(kept(&m).is_empty(), "sent {sent}");
            assert!(m.claim_draft(9000).unwrap().unwrap().discard);
        }
    }

    #[test]
    fn drafts_of_older_builds_get_their_headers_at_the_next_open() {
        let mut m = mailbox(Provider::Imap);
        start(&m, "closed");
        let d = start(&m, "sent");
        let job = send(&mut m, &d, 130);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        let queued = start(&m, "queued");
        m.queue(&queued, 200).unwrap();
        let saved = start(&m, "saved");
        m.save(&saved, 200).unwrap();
        // Without the headers nothing shows that a message is the one that was answered.
        let missing = reply("missing");
        m.origin(&missing, ME, Some(MOVED), 200).unwrap();
        let elsewhere = Draft {
            thread_id: Some("other".into()),
            ..reply("elsewhere")
        };
        m.origin(&elsewhere, ME, Some(UID), 200).unwrap();
        for d in [&missing, &elsewhere] {
            m.save(d, 200).unwrap();
        }
        m.db.execute_batch("DROP TABLE reply_parents").unwrap();

        reopen(&m);
        assert_eq!(kept(&m), ["queued", "saved"]);
        sync(&mut m, vec![], &[UID]);
        let job = m.claim(210).unwrap().unwrap();
        assert_eq!(job.draft, queued);
        assert_eq!(m.parent(&job), Ok(offer()));
        let job = send(&mut m, &saved, 300);
        assert_eq!(m.parent(&job), Ok(offer()));
        for (d, place) in [(missing, MOVED), (elsewhere, UID)] {
            let job = send(&mut m, &d, 400);
            assert_eq!(m.parent(&job), Err(Error::Conflict));
            assert_eq!(job.parent.as_deref(), Some(place));
        }
    }

    #[test]
    fn only_a_claim_of_this_mailbox_sender_and_draft_gets_the_headers() {
        type Change = fn(&mut Mailbox, &mut Delivery);
        let changes: [Change; 6] = [
            |m, _| m.generation = "later".into(),
            |m, _| m.account.email = "new@northwind.example".into(),
            |_, job| job.sender = "new@northwind.example".into(),
            |_, job| job.draft.account_id = "personal".into(),
            |_, job| job.draft.thread_id = Some("other".into()),
            |_, job| job.draft.id = "another".into(),
        ];
        for (index, change) in changes.iter().enumerate() {
            let mut m = mailbox(Provider::Imap);
            let d = start(&m, "d");
            let mut job = send(&mut m, &d, 130);
            assert_eq!(m.parent(&job), Ok(offer()));
            change(&mut m, &mut job);
            assert_eq!(m.parent(&job), Err(Error::WrongAccount), "{index}");
        }
    }

    #[test]
    fn a_reply_starts_with_its_headers_or_not_at_all() {
        let m = mailbox(Provider::Imap);
        m.db.commit_hook(Some(|| true)).unwrap();
        let failed = m.origin(&reply("d"), ME, Some(UID), 100);
        assert_eq!(failed, Err(Error::Storage));
        m.db.commit_hook(None::<fn() -> bool>).unwrap();
        assert!(kept(&m).is_empty());
        start(&m, "d");
        assert_eq!(kept(&m), ["d"]);
    }
}
