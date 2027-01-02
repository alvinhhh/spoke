//! Outbox, drafts and reminders in memory: rows of older builds, every outcome a worker can report,
//! and every order in which mail can arrive. `model.rs` adds random histories.
use super::*;
use spoke_model::{Account, Page, Provider};

mod copies;
mod model;
mod rename;
mod reschedule;
mod separate;

const ME: &str = "studio@northwind.example";
const MAYA: &str = "maya@paper.example";

/// What `Store::open` does to a mailbox.
fn reopen(m: &Mailbox) {
    crate::apply_schema(&m.db).unwrap();
    migrate_and_recover(&m.db, &m.account).unwrap();
}
fn over(db: Connection, sample: bool) -> Mailbox {
    let m = Mailbox {
        checkpoints: None,
        account: Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: "alex@northwind.example".into(),
            name: "Alex Morgan".into(),
            aliases: vec![ME.into()],
            signature: String::new(),
            sample,
        },
        generation: "owner".into(),
        db,
    };
    reopen(&m);
    m
}
fn mailbox() -> Mailbox {
    over(Connection::open_in_memory().unwrap(), false)
}
fn draft(id: &str, body: &str) -> Draft {
    Draft {
        id: id.into(),
        account_id: "work".into(),
        to: MAYA.into(),
        subject: "Quote".into(),
        body: body.into(),
        revision: 1,
        ..Draft::default()
    }
}
fn edited(d: &Draft, body: &str) -> Draft {
    Draft {
        revision: d.revision + 1,
        body: body.into(),
        ..d.clone()
    }
}
/// Saves a new draft at 100.
fn compose(m: &Mailbox, d: &Draft) {
    m.origin(d, ME, None, 100).unwrap();
    m.save(d, 100).unwrap();
}
fn receive(m: &mut Mailbox, message: Message) {
    let page = Page {
        messages: vec![message],
        ..Page::default()
    };
    m.apply(&page, None).unwrap();
}
/// The state of a reminder.
fn state(m: &Mailbox, draft: &str) -> Option<String> {
    let sql = "SELECT state FROM reminders WHERE draft=?1";
    m.db.query_row(sql, [draft], |r| r.get(0))
        .optional()
        .unwrap()
}

#[test]
fn new_sends_use_the_public_domain_and_keep_their_identity_across_restarts() {
    let mut m = mailbox();
    let d = draft("fresh", "A short note");
    compose(&m, &d);
    m.queue(&d, 101).unwrap();
    reopen(&m);
    let job = m.claim(120).unwrap().unwrap();
    let nonce = job.internet_id.strip_suffix("@spoke.alvinhua.ng").unwrap();
    assert_eq!(nonce.len(), 32);
    assert!(nonce.bytes().all(|ch| ch.is_ascii_hexdigit()));
    assert!(!nonce.contains(&d.id));
    assert_ne!(job.internet_id, evidence::message_id());
    assert!(evidence::generated("prior@spoke.invalid"));
    assert!(!evidence::generated("other@spoke.alvinhua.ng"));
    assert!(!evidence::generated(&format!("{nonce}@example.test")));
    let attempt = evidence::attempt(&m.db, &job.internet_id).unwrap().unwrap();
    assert_eq!(attempt.draft, d.id);
}

#[test]
fn undoing_a_send_keeps_the_last_checked_edit_safe_from_an_older_window() {
    let mut m = mailbox();
    let first = draft("checked", "First");
    compose(&m, &first);
    let scheduled = edited(&first, "Final");
    m.queue_if_current(&scheduled, 105, Some(first.revision), false)
        .unwrap();
    assert_eq!(m.cancel(&first.id), Ok(scheduled.clone()));

    let stale = edited(&edited(&first, "Late"), "Even later");
    assert_eq!(m.save(&stale, 108), Err(Error::Conflict));
    assert_eq!(m.queue(&stale, 109), Err(Error::Conflict));
    assert_eq!(m.discard(&first.id), Err(Error::Conflict));
    assert_eq!(m.drafts().unwrap(), std::slice::from_ref(&scheduled));
    m.queue_if_current(&scheduled, 110, Some(scheduled.revision), false)
        .unwrap();
    assert_eq!(m.claim(135).unwrap().unwrap().draft, scheduled);
}

#[test]
fn only_a_committed_checked_save_requires_a_base_for_later_edits() {
    let m = mailbox();
    let first = draft("checked", "First");
    let legacy = draft("older", "First");
    m.origin(&first, ME, None, 100).unwrap();
    m.save_if_current(&first, 101, Some(-1), true).unwrap();
    compose(&m, &legacy);

    let before = dump(&m.db);
    let changed = edited(&first, "Other window");
    assert_eq!(m.save(&changed, 102), Err(Error::Conflict));
    let later = edited(&legacy, "New text");
    assert_eq!(
        m.save_if_current(&later, 102, Some(0), true),
        Err(Error::Conflict)
    );
    // Simulate a failure after the draft upsert but before commit.
    m.db.execute_batch(
        "CREATE TEMP TRIGGER fail_guard BEFORE INSERT ON draft_revision_guards
         BEGIN SELECT RAISE(ABORT,'guard write failed'); END;",
    )
    .unwrap();
    assert_eq!(
        m.save_if_current(&later, 102, Some(legacy.revision), true),
        Err(Error::Storage)
    );
    m.db.execute_batch("DROP TRIGGER fail_guard").unwrap();
    assert_eq!(dump(&m.db), before);
    m.save(&later, 103).unwrap();
    assert_eq!(m.draft(&legacy.id).unwrap(), Some(later));
    m.save_if_current(&changed, 104, Some(first.revision), true)
        .unwrap();
    assert_eq!(m.draft(&first.id).unwrap(), Some(changed));
}

#[test]
fn sign_in_holds_preserve_rescheduling_and_never_mask_uncertain_delivery() {
    let mut m = mailbox();
    let letter = draft("one", "Pending");
    compose(&m, &letter);
    m.set("loginRequired", &true).unwrap();
    let queued = m.queue(&letter, 110).unwrap();
    assert!(queued.needs_sign_in);
    assert_eq!(
        m.outbox().unwrap().as_slice(),
        std::slice::from_ref(&queued)
    );
    let moved = m
        .reschedule_send(&letter.id, &queued.ticket, 250, 115)
        .unwrap();
    assert!(moved.needs_sign_in);
    assert_eq!(moved.due, 250);
    assert_ne!(queued.ticket, moved.ticket);
    reopen(&m);
    assert_eq!(m.outbox().unwrap().as_slice(), std::slice::from_ref(&moved));
    m.set("loginRequired", &false).unwrap();
    let resumed = m.outbox().unwrap().remove(0);
    assert!(!resumed.needs_sign_in);
    assert_eq!(resumed.ticket, moved.ticket);
    let attempt = m.claim(250).unwrap().unwrap();
    m.set("outgoingError", &"smtpLogin").unwrap();
    let sending = m.outbox().unwrap().remove(0);
    assert_eq!(sending.state, "sending");
    assert!(!sending.needs_sign_in);
    m.settle(&attempt, SendOutcome::Unknown).unwrap();
    let uncertain = m.outbox().unwrap().remove(0);
    assert_eq!(uncertain.state, "uncertain");
    assert!(!uncertain.needs_sign_in);
}

#[test]
fn recipient_preview_follows_the_exact_queued_copy() {
    let mut m = mailbox();
    let mut letter = draft("one", "Private body");
    letter.cc = "copy@example.com".into();
    letter.bcc = "blind@example.com".into();
    compose(&m, &letter);
    let queued = m.queue(&letter, 110).unwrap();
    assert_eq!(queued.to_preview, MAYA);
    assert_eq!(queued.from_preview, ME);
    assert_ne!(queued.from_preview, m.account.email);
    assert_eq!(
        m.outbox().unwrap().as_slice(),
        std::slice::from_ref(&queued)
    );
    let wire = serde_json::to_string(&queued).unwrap();
    assert!(!wire.contains("copy@") && !wire.contains("blind@") && !wire.contains(&letter.body));
    // A database created by an earlier client has no recipient projection.
    m.db.execute_batch("DROP TABLE outbox_recipients").unwrap();
    reopen(&m);
    reopen(&m);
    assert_eq!(m.outbox().unwrap()[0], queued);
    let moved = m
        .reschedule_send(&letter.id, &queued.ticket, 250, 115)
        .unwrap();
    assert_eq!(moved.to_preview, MAYA);
    assert_eq!(moved.from_preview, ME);
    assert_eq!(m.outbox().unwrap()[0], moved);
    assert_ne!(moved.ticket, queued.ticket);
    let restored = m
        .cancel_if_current(&letter.id, Some(&moved.ticket), None)
        .unwrap();
    assert_eq!(restored.bcc, letter.bcc);
    fn recipient_count(m: &Mailbox) -> i64 {
        m.db.query_row("SELECT count(*) FROM outbox_recipients", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    }
    assert_eq!(recipient_count(&m), 0);
    let mut next = edited(&restored, "New body");
    next.to = "next@example.com".into();
    m.save(&next, 120).unwrap();
    let again = m.queue(&next, 122).unwrap();
    assert_eq!(again.to_preview, next.to);
    assert_eq!(again.from_preview, ME);
    assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&again));
    let sent = m.claim(again.due).unwrap().unwrap();
    assert!(m.confirm_sent(&sent.internet_id).unwrap());
    reopen(&m);
    assert!(m.outbox().unwrap().is_empty());
    assert_eq!(recipient_count(&m), 0);
}

#[test]
fn outbox_sender_is_bound_to_the_attempt_without_guessing_missing_addresses() {
    let mut m = mailbox();
    let first = draft("one", "First message");
    let second = draft("two", "Second message");
    compose(&m, &first);
    m.origin(&second, &m.account.email, None, 100).unwrap();
    m.save(&second, 100).unwrap();
    let a = m.queue(&first, 110).unwrap();
    let b = m.queue(&second, 120).unwrap();
    assert_eq!(a.from_preview, ME);
    assert_eq!(b.from_preview, m.account.email);
    reopen(&m);
    assert_eq!(m.outbox().unwrap(), [a.clone(), b.clone()]);

    // Old attempts can have no sender. In particular the main account address
    // would be wrong for the first draft.
    m.db.execute(
        "DELETE FROM attempt_content WHERE internet_id=(SELECT internet_id FROM outbox WHERE id=?1)",
        [&first.id],
    )
    .unwrap();
    let items = m.outbox().unwrap();
    assert!(items[0].from_preview.is_empty());
    assert_eq!(items[1], b);
    let wire = serde_json::to_string(&items[0]).unwrap();
    assert!(!wire.contains("fromPreview"));
    assert_eq!(serde_json::from_str::<Outbox>(&wire).unwrap(), items[0]);
    let moved = m.reschedule_send(&first.id, &a.ticket, 250, 115).unwrap();
    assert!(moved.from_preview.is_empty());
    assert_eq!(m.outbox().unwrap(), [b, moved]);
}

#[test]
fn same_subject_messages_keep_their_own_recipients_across_restart() {
    let mut m = mailbox();
    let first = draft("one", "First message");
    let mut second = draft("two", "Second message");
    second.to = (0..28)
        .map(|i| format!("recipient{i}@example.com"))
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(first.subject, second.subject);
    compose(&m, &first);
    compose(&m, &second);
    let a = m.queue(&first, 110).unwrap();
    let b = m.queue(&second, 120).unwrap();
    assert_eq!(a.to_preview, MAYA);
    assert_eq!(b.to_preview, format!("{}…", &second.to[..500]));
    m.db.execute_batch("DROP TABLE outbox_recipients").unwrap();
    reopen(&m);
    assert_eq!(m.outbox().unwrap(), [a, b]);
    assert_eq!(m.claim(130).unwrap().unwrap().draft.to, first.to);
    assert_eq!(m.claim(130).unwrap().unwrap().draft.to, second.to);
}

/// Everything this module stores, row by row.
fn dump(db: &Connection) -> Vec<String> {
    let mut rows = Vec::new();
    for table in [
        "drafts",
        "draft_revision_guards",
        "origins",
        "outbox",
        "outbox_tickets",
        "outbox_recipients",
        "reminders",
        "attempts",
        "attempt_content",
        "sender_copies",
        "draft_recoveries",
        "discard_delivery",
        "discard_replies",
        "discarded_signatures",
        "reply_signatures",
        "reply_targets",
        "reply_parents",
        "draft_sources",
        "retired_senders",
        "draft_copies",
        "copy_reviews",
        "retired",
    ] {
        let mut stmt = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let width = stmt.column_count();
        let mut found = stmt.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let values = (0..width)
                .map(|i| row.get::<_, rusqlite::types::Value>(i).unwrap())
                .collect::<Vec<_>>();
            rows.push(format!("{table} {values:?}"));
        }
    }
    rows
}

mod older_builds {
    use super::*;

    #[test]
    fn a_reply_origin_from_before_parent_tracking_keeps_its_signature() {
        let mut m = mailbox();
        m.account.signature = "Alex\nStudio".into();
        let mut old = draft("legacy", "\n\n-- \nAlex\nStudio");
        old.thread_id = Some("quote".into());
        save(&m.db, &old, None, -1, 0);
        m.remember_reply_signatures().unwrap();
        m.account.signature = "New signature".into();
        reopen(&m);
        assert!(
            m.matches_reply_signature(&old.id, "Alex\r\nStudio")
                .unwrap()
        );
        assert!(
            !m.matches_reply_signature(&old.id, "Alex\nStudio\nP.S. Hi")
                .unwrap()
        );
    }

    // The statements those builds use. Some give values by position.
    fn save(db: &Connection, d: &Draft, remote: Option<&str>, synced: i64, conflict: i64) {
        db.execute(
            "INSERT INTO origins(id,tid,sender,parent,created) VALUES(?1,?2,?3,?4,?5)",
            params![
                d.id,
                d.thread_id,
                "Studio@Northwind.example",
                None::<String>,
                100
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO drafts(id,revision,payload,updated,synced) VALUES(?1,?2,?3,?4,-1)",
            params![d.id, d.revision, json(d).unwrap(), 100],
        )
        .unwrap();
        db.execute(
            "UPDATE drafts SET remote=?1,synced=?2,conflict=?3 WHERE id=?4",
            params![remote, synced, conflict, d.id],
        )
        .unwrap();
    }

    #[test]
    fn review_legacy_reply_without_rebinding_or_disclosing_unrelated_mail() {
        let mut m = mailbox();
        let mut d = draft("old", "Please confirm delivery");
        d.thread_id = Some("quote".into());
        save(&m.db, &d, None, -1, 0);
        reopen(&m);
        let mail = |id: &str, tid: &str, folder: &str, at: i64| Message {
            id: id.into(),
            thread_id: tid.into(),
            account_id: "work".into(),
            body: format!("Mail {id}"),
            from: MAYA.into(),
            to: vec![ME.into()],
            bcc: vec!["hidden@example.com".into()],
            folder: folder.into(),
            at,
            ..Message::default()
        };
        assert!(matches!(
            m.reply_conversation("quote", "old", None),
            Err(Error::Unavailable)
        ));
        for id in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "é"] {
            receive(&mut m, mail(id, "quote", "inbox", 101));
        }
        receive(&mut m, mail("hidden", "quote", "drafts", 104));
        receive(&mut m, mail("other", "elsewhere", "inbox", 103));
        let before = dump(&m.db);
        assert!(matches!(
            m.reply_source("quote", "old"),
            Err(Error::Unavailable)
        ));
        let (page, more) = m.reply_conversation("quote", "old", None).unwrap();
        assert!(more);
        let ids = |page: &[ReaderMessage]| {
            page.iter()
                .map(|r| r.message.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&page), ["é", "j", "i", "h", "g", "f", "e", "d"]);
        assert!(page.iter().all(|r| r.message.bcc.is_empty()));
        for uid in ["hidden", "other", "invalid", "", "  ", "a"] {
            assert!(matches!(
                m.reply_conversation("quote", "old", Some(uid)),
                Err(Error::Conflict)
            ));
        }
        assert!(matches!(
            m.reply_conversation("elsewhere", "old", None),
            Err(Error::Unavailable)
        ));
        assert_eq!(before, dump(&m.db));

        // New mail arriving above the cursor doesn't duplicate any old rows.
        receive(&mut m, mail("incoming", "quote", "inbox", 105));
        let (older, more) = m.reply_conversation("quote", "old", Some("d")).unwrap();
        assert!(!more);
        assert_eq!(ids(&older), ["c", "b", "a"]);
        assert!(matches!(
            m.reply_source("quote", "old"),
            Err(Error::Unavailable)
        ));
        assert_eq!(m.draft("old").unwrap().unwrap(), d);
        m.discard("old").unwrap();
        assert!(matches!(
            m.reply_conversation("quote", "old", None),
            Err(Error::Unavailable)
        ));
    }

    fn send(db: &Connection, d: &Draft, state: &str) {
        save(db, d, None, -1, 0);
        db.execute(
            "INSERT INTO outbox VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                d.id,
                d.thread_id,
                d.subject,
                120,
                state,
                format!("{}@spoke.invalid", d.id),
                json(d).unwrap(),
                100,
                "owner"
            ],
        )
        .unwrap();
    }
    fn remind(db: &Connection, draft: &str, tid: &str, parent: &str) {
        db.execute(
            "INSERT OR IGNORE INTO reminders VALUES(?1,?2,?3,?4,?5,?6,'active')",
            params![
                draft,
                tid,
                parent,
                120,
                900,
                r#"["Maya Chen <Maya@paper.example>"]"#
            ],
        )
        .unwrap();
    }
    fn cache(db: &Connection, m: &Message) {
        db.execute(
            "INSERT INTO messages(uid,tid,sent_at,internet_id,sender,subject,preview,folder,unread,starred,has_files,labels,payload)
            VALUES(?1,?2,?3,?4,?5,'','',?6,0,0,0,'',?7)",
            params![m.id, m.thread_id, m.at, m.internet_id, m.from, m.folder, json(m).unwrap()],
        )
        .unwrap();
    }

    #[test]
    fn are_adopted_once_without_losing_anything() {
        let db = Connection::open_in_memory().unwrap();
        let (tables, _) = include_str!("../schema.sql")
            .split_once("-- Only append.")
            .unwrap();
        db.execute_batch(tables).unwrap();
        let text = |id: &str| Draft {
            revision: 2,
            ..draft(id, id)
        };
        // Codes 1 and 2 stood for any failed or interrupted sync.
        save(&db, &text("failed-create"), None, -1, 1);
        save(&db, &text("failed-update"), Some("r2"), 1, 2);
        save(&db, &text("failed-delete"), Some("r3"), 2, 2);
        save(&db, &text("discarded"), Some("r4"), 1, 3);
        save(&db, &text("synced"), Some("r5"), 2, 0);
        send(&db, &text("queued"), "queued");
        send(&db, &text("sending"), "sending");
        send(&db, &text("failed"), "failed");
        let found = Draft {
            remind_at: Some(900),
            ..text("found")
        };
        send(&db, &found, "uncertain");
        cache(
            &db,
            &Message {
                account_id: "work".into(),
                id: "copy".into(),
                thread_id: "new".into(),
                internet_id: "found@spoke.invalid".into(),
                from: ME.into(),
                folder: "sent".into(),
                at: 130,
                ..Message::default()
            },
        );
        // The clocks disagree.
        let reply = |draft: &str, from: &str| Message {
            account_id: "work".into(),
            id: format!("reply-{draft}"),
            thread_id: draft.into(),
            from: from.into(),
            in_reply_to: format!("{draft}@spoke.invalid"),
            folder: "inbox".into(),
            at: 60,
            ..Message::default()
        };
        for (draft, from) in [("answered", MAYA), ("waiting", "other@example.org")] {
            remind(&db, draft, draft, &format!("{draft}@spoke.invalid"));
            cache(&db, &reply(draft, from));
        }
        remind(&db, "twin", "waiting", "waiting@spoke.invalid");

        let mut m = over(db, false);
        let adopted = m.outbox().unwrap();
        assert!(adopted.iter().all(|item| item.ticket.len() == 32));
        let once = dump(&m.db);
        reopen(&m);
        assert_eq!(m.outbox().unwrap(), adopted);
        assert_eq!(dump(&m.db), once, "opening again changed something");

        for id in ["failed-create", "failed-update", "synced"] {
            assert_eq!(m.draft(id).unwrap(), Some(text(id)));
        }
        for id in ["failed-delete", "discarded"] {
            assert_eq!(m.draft(id).unwrap(), None);
            assert_eq!(
                m.save(&edited(&text(id), "late"), 200),
                Err(Error::Conflict)
            );
        }
        assert!(m.conflicts().unwrap().is_empty());
        let states = |m: &Mailbox| {
            let rows = m.outbox().unwrap();
            rows.into_iter()
                .map(|o| (o.draft_id, o.state))
                .collect::<Vec<_>>()
        };
        let row = |id: &str, state: &str| (id.to_owned(), state.to_owned());
        assert_eq!(
            states(&m),
            [
                row("failed", "failed"),
                row("queued", "queued"),
                row("sending", "uncertain")
            ]
        );
        assert_eq!(state(&m, "found").as_deref(), Some("active"));
        assert_eq!(state(&m, "answered").as_deref(), Some("answered"));
        assert_eq!(state(&m, "waiting").as_deref(), Some("active"));
        assert_eq!(state(&m, "twin").as_deref(), Some("active"));

        let sent = m.claim(200).unwrap().unwrap();
        assert_eq!(sent.draft, text("queued"));
        assert!(m.claim(200).unwrap().is_none());
        assert_eq!(
            m.abandon("sending", "sending@spoke.invalid", true),
            Ok(text("sending"))
        );

        let mut jobs = Vec::new();
        while let Some(job) = m.claim_draft(2000).unwrap() {
            jobs.push((
                job.delivery.draft.id.clone(),
                job.remote.clone(),
                job.discard,
                job.reconcile && job.conclusive,
            ));
        }
        jobs.sort();
        let job = |id: &str, remote: Option<&str>, discard, lookup| {
            (id.to_owned(), remote.map(str::to_owned), discard, lookup)
        };
        assert_eq!(
            jobs,
            [
                job("discarded", Some("r4"), true, false),
                job("failed-create", None, false, true),
                job("failed-delete", Some("r3"), true, false),
                job("failed-update", Some("r2"), false, false),
                job("sending", None, false, false),
            ]
        );

        // Going back to an older build and forward again.
        save(&m.db, &text("later"), None, -1, 2);
        send(&m.db, &text("later-send"), "sending");
        remind(
            &m.db,
            "later-reply",
            "later-reply",
            "later-reply@spoke.invalid",
        );
        cache(&m.db, &reply("later-reply", MAYA));
        reopen(&m);
        assert_eq!(m.draft("later").unwrap(), Some(text("later")));
        assert!(states(&m).contains(&row("later-send", "uncertain")));
        assert_eq!(state(&m, "later-reply").as_deref(), Some("answered"));
    }
}

mod draft_sync {
    use super::*;

    #[track_caller]
    pub(super) fn queue_after_missing_review(m: &mut Mailbox, d: &Draft, now: i64) -> Outbox {
        let before = dump(&m.db);
        assert_eq!(m.queue(d, now), Err(Error::DraftMissing));
        assert_eq!(dump(&m.db), before);
        m.queue_if_current(d, now, Some(d.revision), true).unwrap()
    }

    fn job(m: &mut Mailbox, now: i64) -> DraftSync {
        m.claim_draft(now).unwrap().expect("nothing to sync")
    }
    fn trouble(m: &Mailbox) -> Vec<(String, String, i64)> {
        let rows = m.draft_troubles().unwrap();
        rows.into_iter()
            .map(|t| (t.draft_id, t.state, t.retry_at))
            .collect()
    }

    #[test]
    fn failures_wait_without_blocking_the_draft() {
        let mut m = mailbox();
        let d = draft("d", "one");
        compose(&m, &d);
        assert!(m.claim_draft(102).unwrap().is_none(), "still being typed");
        let mut now = 103;
        let mut pauses = Vec::new();
        for _ in 0..11 {
            let j = job(&mut m, now);
            assert!(m.claim_draft(now).unwrap().is_none(), "claimed twice");
            m.settle_draft(&j, DraftOutcome::Retry { at: 0 }, now)
                .unwrap();
            let rows = trouble(&m);
            let at = rows[0].2;
            assert_eq!(rows, [("d".into(), "retrying".into(), at)]);
            assert!(m.claim_draft(at - 1).unwrap().is_none());
            pauses.push(at - now);
            now = at;
        }
        assert_eq!(pauses, [5, 10, 20, 40, 80, 160, 320, 640, 900, 900, 900]);
        // The provider may ask for more.
        let j = job(&mut m, now);
        m.settle_draft(&j, DraftOutcome::Retry { at: now + 5000 }, now)
            .unwrap();
        assert!(m.claim_draft(now + 4999).unwrap().is_none());
        // The user need not wait.
        m.retry_draft("d").unwrap();
        let j = job(&mut m, now + 1);
        m.settle_draft(&j, DraftOutcome::Saved("r"), now + 1)
            .unwrap();
        assert!(trouble(&m).is_empty());
        assert!(m.claim_draft(now + 9999).unwrap().is_none());
    }

    #[test]
    fn a_rejected_revision_waits_for_an_edit_or_a_person() {
        let mut m = mailbox();
        let d = draft("d", "one");
        compose(&m, &d);
        let j = job(&mut m, 110);
        m.settle_draft(&j, DraftOutcome::Rejected, 110).unwrap();
        assert_eq!(trouble(&m)[0].1, "rejected");
        assert!(m.claim_draft(99_999).unwrap().is_none());
        m.retry_draft("d").unwrap();
        let j = job(&mut m, 200);
        m.settle_draft(&j, DraftOutcome::Rejected, 200).unwrap();
        m.save(&edited(&d, "two"), 300).unwrap();
        assert_eq!(job(&mut m, 400).delivery.draft.body, "two");
    }

    #[test]
    fn a_lost_first_upload_is_looked_up_until_the_answer_is_certain() {
        let mut m = mailbox();
        compose(&m, &draft("d", "one"));
        let first = job(&mut m, 110);
        assert!(!first.reconcile && !first.conclusive);
        m.settle_draft(&first, DraftOutcome::Unknown, 110).unwrap();
        let mut now = 115;
        let mut outcome = DraftOutcome::Unknown;
        while now < 110 + LEASE {
            assert_eq!(trouble(&m), [("d".into(), "unconfirmed".into(), now)]);
            let j = job(&mut m, now);
            assert!(j.reconcile && !j.conclusive);
            assert_eq!(j.delivery.internet_id, first.delivery.internet_id);
            // Looking does not start the wait again, and nobody can know better yet.
            m.settle_draft(&j, outcome, now).unwrap();
            outcome = DraftOutcome::Missing;
            now = trouble(&m)[0].2;
        }
        let j = job(&mut m, now);
        assert!(j.reconcile && j.conclusive);
        // It was found, but the update got no answer. That may be under way now.
        m.settle_draft(&j, DraftOutcome::Unknown, now).unwrap();
        m.retry_draft("d").unwrap();
        let j = job(&mut m, now + 1);
        assert!(j.reconcile && !j.conclusive);
        m.settle_draft(&j, DraftOutcome::Saved("r"), now + 1)
            .unwrap();
        assert!(trouble(&m).is_empty());
    }

    #[test]
    fn a_missing_copy_is_replaced_only_if_a_person_asks() {
        // Either the known copy is gone, or the first upload was never found.
        for known in [true, false] {
            for decision in ["upload again", "keep", "send", "discard"] {
                let about = format!("known {known}, {decision}");
                let mut m = mailbox();
                let one = draft("d", "one");
                compose(&m, &one);
                let first = job(&mut m, 110);
                let outcome = if known {
                    DraftOutcome::Saved("r")
                } else {
                    DraftOutcome::Unknown
                };
                m.settle_draft(&first, outcome, 110).unwrap();
                let d = edited(&one, "two");
                m.save(&d, 120).unwrap();
                let j = job(&mut m, 2000);
                assert_eq!((j.remote.is_some(), j.conclusive), (known, !known));
                m.settle_draft(&j, DraftOutcome::Missing, 2000).unwrap();

                // Editing does not replace the missing copy or approve sending.
                let d = edited(&d, "three");
                m.save(&d, 2100).unwrap();
                reopen(&m);
                let missing = [("d".to_owned(), "missing".to_owned(), 0)];
                assert_eq!(trouble(&m), missing, "{about}");
                assert!(m.conflicts().unwrap().is_empty());
                assert!(m.claim_draft(9000).unwrap().is_none(), "{about}");
                let queued = queue_after_missing_review(&mut m, &d, 9000);
                assert_eq!(queued.state, "queued");
                assert!(trouble(&m).is_empty(), "it is in the outbox");
                assert_eq!(m.cancel("d"), Ok(d.clone()));
                assert_eq!(trouble(&m), missing, "{about}");
                assert!(m.claim_draft(9000).unwrap().is_none(), "{about}");

                match decision {
                    "upload again" => m.retry_draft("d").unwrap(),
                    "keep" => assert_eq!(m.keep_local("d"), Ok(d.clone())),
                    "send" => {
                        queue_after_missing_review(&mut m, &d, 9000);
                        let send = m.claim(9010).unwrap().unwrap();
                        m.settle(&send, SendOutcome::Submitted).unwrap();
                    }
                    _ => m.discard("d").unwrap(),
                }
                reopen(&m);
                assert!(trouble(&m).is_empty(), "{about}");
                let found = std::iter::from_fn(|| m.claim_draft(9020).unwrap());
                let found = found.collect::<Vec<_>>();
                let again = matches!(decision, "upload again" | "keep");
                // Whoever asked is waiting for the upload, so that goes first.
                let first_is_upload = found.first().is_some_and(|j| !j.discard);
                assert_eq!(first_is_upload, again, "{about}");
                let (deletions, uploads) = found.into_iter().partition::<Vec<_>, _>(|j| j.discard);
                // The first upload may still turn up. A copy that is gone will not.
                assert_eq!(deletions.len(), usize::from(!known), "{about}");
                for j in &deletions {
                    assert!(j.conclusive && j.remote.is_none());
                    assert_eq!(j.delivery.internet_id, first.delivery.internet_id);
                    assert!(j.delivery.draft.body.is_empty(), "the text is gone");
                    assert!(j.wrote_draft(&one), "{about}");
                    m.settle_draft(j, DraftOutcome::Removed, 9021).unwrap();
                }
                assert_eq!(uploads.len(), usize::from(again), "{about}");
                for j in &uploads {
                    assert!(j.remote.is_none() && !j.reconcile);
                    assert_ne!(j.delivery.internet_id, first.delivery.internet_id);
                    assert_eq!(j.delivery.draft, d);
                    m.settle_draft(j, DraftOutcome::Saved("new"), 9021).unwrap();
                }
                assert!(m.claim_draft(99_999).unwrap().is_none(), "{about}");
                assert_eq!(m.drafts().unwrap().len(), usize::from(again));
            }
        }
    }

    #[test]
    fn a_copy_that_may_turn_up_late_is_looked_for_less_and_less() {
        let mut m = mailbox();
        compose(&m, &draft("d", "one"));
        let upload = job(&mut m, 110);
        m.settle_draft(&upload, DraftOutcome::Unknown, 110).unwrap();
        m.discard("d").unwrap();
        let mut age = LEASE;
        while let Some(j) = m.claim_draft(110 + age).unwrap() {
            assert!(j.discard && j.conclusive);
            m.settle_draft(&j, DraftOutcome::Missing, 110 + age)
                .unwrap();
            assert!(m.claim_draft(109 + 2 * age).unwrap().is_none());
            age *= 2;
        }
        // The last look was the first one after a week.
        let week = 7 * 86_400;
        assert!(age / 4 <= week && week < age / 2);
        let rows = dump(&m.db);
        assert!(rows.iter().all(|row| row.starts_with("retired")));
    }

    #[test]
    fn work_during_an_upload_is_kept() {
        let mut m = mailbox();
        let d = draft("d", "one");
        compose(&m, &d);
        let upload = job(&mut m, 110);
        m.save(&edited(&d, "two"), 111).unwrap();
        m.settle_draft(&upload, DraftOutcome::Saved("r1"), 112)
            .unwrap();
        let upload = job(&mut m, 120);
        assert_eq!(upload.delivery.draft.body, "two");
        assert_eq!(upload.remote.as_deref(), Some("r1"));
        // Sending does not wait for it.
        let queued = Draft {
            revision: 3,
            ..edited(&d, "three")
        };
        assert_eq!(m.queue(&queued, 121).unwrap().state, "queued");
        m.settle_draft(&upload, DraftOutcome::Saved("r2"), 122)
            .unwrap();
        assert!(m.claim_draft(500).unwrap().is_none(), "in the outbox");
        let send = m.claim(500).unwrap().unwrap();
        assert_eq!(send.draft, queued);
        m.settle(&send, SendOutcome::Submitted).unwrap();
        let cleanup = job(&mut m, 501);
        assert!(cleanup.discard);
        assert_eq!(cleanup.remote.as_deref(), Some("r2"));
        m.settle_draft(&cleanup, DraftOutcome::Removed, 502)
            .unwrap();
        assert!(m.claim_draft(9999).unwrap().is_none());
    }

    #[test]
    fn a_draft_discarded_during_its_first_upload_leaves_no_copy_behind() {
        for (outcome, copy) in [
            (DraftOutcome::Saved("r"), Some(Some("r"))),
            (DraftOutcome::Unknown, Some(None)),
            (DraftOutcome::Retry { at: 0 }, None),
            (DraftOutcome::Rejected, None),
            (DraftOutcome::Conflict, None),
            (DraftOutcome::Missing, None),
        ] {
            let mut m = mailbox();
            let d = draft("d", "one");
            compose(&m, &d);
            let upload = job(&mut m, 110);
            m.discard("d").unwrap();
            assert_eq!(m.draft("d").unwrap(), None);
            m.settle_draft(&upload, outcome, 111).unwrap();
            assert_eq!(m.save(&edited(&d, "late"), 112), Err(Error::Conflict));
            assert_eq!(m.origin(&d, ME, None, 112), Err(Error::Conflict));
            assert!(!m.has_unsent().unwrap());
            let next = m.claim_draft(2000).unwrap();
            assert_eq!(
                next.as_ref().map(|j| j.remote.as_deref()),
                copy,
                "{outcome:?}"
            );
            if let Some(j) = next {
                assert!(j.discard && j.reconcile == j.remote.is_none());
                assert!(j.delivery.draft.body.is_empty(), "the text is gone");
                m.settle_draft(&j, DraftOutcome::Removed, 2001).unwrap();
            }
            assert!(m.claim_draft(9999).unwrap().is_none());
        }
    }

    #[test]
    fn another_clients_edit_waits_for_a_decision() {
        for keep in [true, false] {
            let mut m = mailbox();
            let d = draft("d", "one");
            compose(&m, &d);
            let j = job(&mut m, 110);
            let old = j.delivery.internet_id.clone();
            m.settle_draft(&j, DraftOutcome::Saved("r"), 110).unwrap();
            let d = edited(&d, "two");
            m.save(&d, 120).unwrap();
            let j = job(&mut m, 130);
            m.settle_draft(&j, DraftOutcome::Conflict, 130).unwrap();
            assert_eq!(m.conflicts().unwrap(), ["d"]);
            assert_eq!(trouble(&m)[0].1, "conflict");
            // Writing goes on. Sending and syncing wait.
            let d = edited(&d, "three");
            m.save(&d, 140).unwrap();
            assert_eq!(m.queue(&d, 150), Err(Error::Conflict));
            assert_eq!(m.retry_draft("d"), Err(Error::Conflict));
            assert!(m.claim_draft(9999).unwrap().is_none());
            assert!(m.has_unsent().unwrap());
            if keep {
                assert_eq!(m.keep_local("d"), Ok(d.clone()));
                let j = job(&mut m, 160);
                assert_eq!((j.remote.as_deref(), j.reconcile), (None, false));
                assert_ne!(j.delivery.internet_id, old);
                assert_eq!(j.delivery.draft, d);
            } else {
                m.discard("d").unwrap();
                assert!(m.claim_draft(9999).unwrap().is_none(), "not ours to delete");
            }
            assert!(m.conflicts().unwrap().is_empty());
        }
    }

    #[test]
    fn an_owner_that_took_too_long_cannot_report() {
        let mut m = mailbox();
        compose(&m, &draft("d", "one"));
        let slow = job(&mut m, 110);
        assert!(m.claim_draft(110 + LEASE).unwrap().is_none());
        let next = job(&mut m, 111 + LEASE);
        assert!(next.reconcile);
        assert_eq!(
            m.settle_draft(&slow, DraftOutcome::Saved("lost"), 2000),
            Err(Error::Conflict)
        );
        m.settle_draft(&next, DraftOutcome::Saved("r"), 2000)
            .unwrap();
        m.discard("d").unwrap();
        assert_eq!(job(&mut m, 2001).remote.as_deref(), Some("r"));
    }

    #[test]
    fn only_what_was_written_is_our_own() {
        // As a provider returns it. `fingerprint.rs` covers the comparison itself.
        let returned = |d: &Draft| Draft {
            to: "lee@paper.example, maya@paper.example".into(),
            subject: d.subject.trim().into(),
            body: d.body.trim_end().replace('\n', "\r\n"),
            ..Draft::default()
        };
        let mut m = mailbox();
        let one = Draft {
            to: "\"Chen, Maya\" <Maya@paper.example>, Lee <lee@paper.example>".into(),
            subject: "Quote ".into(),
            ..draft("d", "one\n  line\n\n")
        };
        compose(&m, &one);
        let j = job(&mut m, 110);
        m.settle_draft(&j, DraftOutcome::Unknown, 110).unwrap();
        let two = edited(&one, "two");
        m.save(&two, 120).unwrap();
        reopen(&m);
        // The upload that was never answered, and the one that is about to start.
        let j = job(&mut m, 200);
        assert!(j.wrote_draft(&returned(&one)) && j.wrote_draft(&returned(&two)));
        assert!(!j.wrote_draft(&returned(&edited(&one, "one\nline"))));

        // What was saved last, however often its version changes.
        m.settle_draft(&j, DraftOutcome::Saved("r"), 201).unwrap();
        let three = edited(&two, "three");
        m.save(&three, 210).unwrap();
        let j = job(&mut m, 220);
        assert!(j.wrote_draft(&returned(&two)));
        assert!(!j.wrote_draft(&returned(&one)), "that one was replaced");
        // A refused request wrote nothing.
        m.settle_draft(&j, DraftOutcome::Rejected, 221).unwrap();
        m.discard("d").unwrap();
        let cleanup = job(&mut m, 230);
        assert!(cleanup.wrote_draft(&returned(&two)));
        assert!(!cleanup.wrote_draft(&returned(&three)));
        assert!(!cleanup.wrote_draft(&Draft::default()));
    }
}

/// IMAP and POP3 accounts. Their drafts have no copy that another client could send or change.
#[test]
fn drafts_of_standard_accounts_stay_here_and_are_sent_without_a_look_at_a_copy() {
    for provider in [Provider::Imap, Provider::Pop3] {
        for leftover in [false, true] {
            let mut m = mailbox();
            m.account.provider = provider;
            let d = draft("d", "one");
            compose(&m, &d);
            if leftover {
                // As if a build without this rule had uploaded it, and somebody else had changed it.
                m.db.execute_batch(
                    r#"UPDATE drafts SET remote='{"id":"7","revision":"8"}',synced=-3;
                    INSERT INTO draft_copies(draft,internet_id,doubt) VALUES('d','old@spoke.invalid',50);"#,
                )
                .unwrap();
            }
            assert!(m.claim_draft(9999).unwrap().is_none());
            m.save(&edited(&d, "two"), 200).unwrap();
            assert!(m.claim_draft(9999).unwrap().is_none());
            let d = edited(&edited(&d, "two"), "three");
            assert_eq!(m.queue(&d, 300).unwrap().state, "queued");
            // The server is busy, and then the connection breaks after the whole text was sent.
            for (now, outcome) in [
                (310, SendOutcome::Retry { at: 400 }),
                (400, SendOutcome::Unknown),
            ] {
                let job = m.claim(now).unwrap().unwrap();
                assert!(job.copy.is_none(), "{provider:?}");
                assert_eq!(job.draft, d);
                m.settle(&job, outcome).unwrap();
            }
            assert!(m.claim(99_999).unwrap().is_none(), "sent twice");
            let waiting = m.uncertain_sends().unwrap().remove(0);
            assert!(waiting.submitted, "it may have gone out");
            // The server filed it in Sent. With POP3 a person has to answer instead.
            receive(
                &mut m,
                Message {
                    account_id: "work".into(),
                    id: "1".into(),
                    thread_id: "t".into(),
                    internet_id: waiting.internet_id,
                    from: ME.into(),
                    folder: "sent".into(),
                    at: 401,
                    ..Message::default()
                },
            );
            assert!(m.outbox().unwrap().is_empty() && m.drafts().unwrap().is_empty());
            assert!(!m.has_unsent().unwrap());
            assert!(m.claim_draft(99_999).unwrap().is_none());
        }
    }
}

mod evidence_of_sending {
    use super::*;

    /// All orders in which `n` things can happen.
    fn orders(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![vec![]];
        }
        let shorter = orders(n - 1).into_iter();
        shorter
            .flat_map(|order| {
                (0..n).map(move |at| {
                    let mut order = order.clone();
                    order.insert(at, n - 1);
                    order
                })
            })
            .collect()
    }
    fn message(id: &str, tid: &str, from: &str, folder: &str, at: i64) -> Message {
        Message {
            account_id: "work".into(),
            id: id.into(),
            thread_id: tid.into(),
            internet_id: format!("{id}@paper.example"),
            from: from.into(),
            folder: folder.into(),
            at,
            ..Message::default()
        }
    }
    /// The provider's copy of a message that went out.
    fn copy(mid: &str, tid: &str, at: i64) -> Message {
        Message {
            internet_id: mid.into(),
            ..message(&format!("copy-{mid}"), tid, ME, "sent", at)
        }
    }
    fn reminding(id: &str) -> Draft {
        Draft {
            remind_at: Some(99_999),
            ..draft(id, id)
        }
    }
    /// Queues a draft and hands it to a worker.
    fn pick_up(m: &mut Mailbox, d: &Draft, now: i64) -> Delivery {
        assert_eq!(m.queue(d, now).unwrap().state, "queued");
        let job = m.claim(now + 10).unwrap().unwrap();
        assert_eq!(&job.draft, d);
        job
    }

    #[test]
    fn only_incoming_mail_from_a_shared_address_answers_the_reminder() {
        for provider in [Provider::Gmail, Provider::Graph] {
            let mut m = mailbox();
            m.account.provider = provider;
            if provider == Provider::Gmail {
                m.set_gmail_senders(&m.account.email, vec![MAYA.into()], 100)
                    .unwrap();
            }
            let id = "reminder";
            let draft = reminding(id);
            m.origin(&draft, ME, None, 1).unwrap();
            let job = pick_up(&mut m, &draft, 100);
            let mut shared = message("shared", "thread", MAYA, "inbox", 130);
            shared.labels = vec!["INBOX".into(), "SENT".into()];
            shared.in_reply_to = job.internet_id.clone();
            receive(&mut m, shared.clone());
            receive(&mut m, copy(&job.internet_id, "thread", 110));
            reopen(&m);
            let expected = if provider == Provider::Gmail {
                "active"
            } else {
                "answered"
            };
            assert_eq!(state(&m, id).as_deref(), Some(expected));
            shared.id = "answer".into();
            shared.internet_id = "answer@example.test".into();
            shared.labels.clear();
            receive(&mut m, shared);
            assert_eq!(state(&m, id).as_deref(), Some("answered"));
        }
    }

    #[test]
    fn imap_sent_from_a_recipient_is_neither_delivery_nor_an_answer() {
        for early in [false, true] {
            let mut m = mailbox();
            m.account.provider = Provider::Imap;
            let d = reminding("d");
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            m.settle(&job, SendOutcome::Unknown).unwrap();
            let mut foreign = copy(&job.internet_id, "t", 111);
            foreign.from = MAYA.into();
            foreign.id = "foreign".into();
            receive(&mut m, foreign);
            assert_eq!(m.uncertain_sends().unwrap().len(), 1);

            if !early {
                receive(&mut m, copy(&job.internet_id, "t", 111));
            }
            receive(&mut m, message("filed", "t", MAYA, "sent", 120));
            let mut filed = message("referencing", "t", MAYA, "sent", 125);
            filed.in_reply_to = job.internet_id.clone();
            receive(&mut m, filed);
            if early {
                receive(&mut m, copy(&job.internet_id, "t", 111));
            }
            assert_eq!(state(&m, "d").as_deref(), Some("active"));
            receive(&mut m, message("incoming", "t", MAYA, "inbox", 130));
            assert_eq!(state(&m, "d").as_deref(), Some("answered"));
        }
    }

    #[test]
    fn leads_to_the_same_result_in_every_order() {
        let mut m = mailbox();
        let mut case = 0;
        for outcome in [
            SendOutcome::Submitted,
            SendOutcome::Unknown,
            SendOutcome::Failed,
            SendOutcome::Retry { at: 0 },
        ] {
            // The provider's clock against ours, whether the thread existed, and the kind of reply.
            for skew in [-5000, 0, 5000] {
                for known_thread in [true, false] {
                    for reply in [None, Some("header"), Some("bare")] {
                        for order in orders(if reply.is_some() { 4 } else { 3 }) {
                            case += 1;
                            let about =
                                format!("{outcome:?} {skew} {known_thread} {reply:?} {order:?}");
                            let (id, tid) = (format!("d{case}"), format!("t{case}"));
                            let d = Draft {
                                thread_id: known_thread.then(|| tid.clone()),
                                ..reminding(&id)
                            };
                            m.origin(&d, ME, None, 10_000).unwrap();
                            let job = pick_up(&mut m, &d, 10_000);
                            let mid = job.internet_id.clone();
                            let sent_at = 10_011 + skew;
                            // Written before ours arrived, and it names no message.
                            let earlier =
                                message(&format!("e{case}"), &tid, MAYA, "inbox", sent_at - 5);
                            let mut answer =
                                message(&format!("a{case}"), &tid, MAYA, "inbox", sent_at + 5);
                            if reply == Some("header") {
                                answer.in_reply_to = mid.clone();
                            }
                            for event in &order {
                                match event {
                                    0 => m.settle(&job, outcome).unwrap(),
                                    1 => receive(&mut m, copy(&mid, &tid, sent_at)),
                                    2 => receive(&mut m, earlier.clone()),
                                    _ => receive(&mut m, answer.clone()),
                                }
                            }
                            let expected = Some(if reply.is_some() {
                                "answered"
                            } else {
                                "active"
                            });
                            assert_eq!(state(&m, &id).as_deref(), expected, "{about}");
                            assert!(m.outbox().unwrap().is_empty(), "{about}");
                            assert_eq!(m.draft(&id).unwrap(), None, "{about}");
                            // The whole mailbox is synced again.
                            receive(&mut m, copy(&mid, &tid, sent_at));
                            assert_eq!(state(&m, &id).as_deref(), expected, "{about}");
                        }
                    }
                }
            }
        }
        assert!(m.claim(1_000_000).unwrap().is_none(), "sent twice");
        reopen(&m);
        assert!(m.outbox().unwrap().is_empty());
    }

    fn send_reminder(m: &mut Mailbox, id: &str, tid: &str) -> String {
        let d = reminding(id);
        compose(m, &d);
        let job = pick_up(m, &d, 100);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        receive(m, copy(&job.internet_id, tid, 111));
        job.internet_id
    }

    #[test]
    fn a_qualifying_reply_retracts_an_alert_while_it_is_being_posted() {
        let mut m = mailbox();
        let mid = send_reminder(&mut m, "first", "conversation");
        assert!(!m.reminder_alert(100_000).unwrap().enabled);
        m.set_reminder_alerts(true).unwrap();
        assert!(m.reminder_alert(99_998).unwrap().id.is_none());
        let alert = m.reminder_alert(99_999).unwrap();
        assert!(alert.notify);
        let id = alert.id.unwrap();
        let revision = alert.revision.unwrap();
        assert_ne!(id, revision);
        receive(
            &mut m,
            message("other", "conversation", "else@paper.example", "inbox", 210),
        );
        assert_eq!(m.reminder_alert(100_000).unwrap().id.as_ref(), Some(&id));
        let mut answer = message("reply", "conversation", MAYA, "archive", 213);
        answer.in_reply_to = mid;
        receive(&mut m, answer);
        assert_eq!(state(&m, "first").as_deref(), Some("answered"));
        assert_eq!(
            m.acknowledge_reminder_alert(&id, &revision, 100_000),
            Err(Error::Conflict)
        );
        let after = m.reminder_alert(100_000).unwrap();
        assert!(after.enabled && !after.notify && after.id.is_none() && after.revision.is_none());
    }

    #[test]
    fn an_alert_is_retryable_until_accepted_and_remains_quiet_after_restart() {
        let mut m = mailbox();
        let mid = send_reminder(&mut m, "dont-emit-this-id", "conversation");
        m.set_reminder_alerts(true).unwrap();
        let first = m.reminder_alert(100_000).unwrap();
        let text = serde_json::to_string(&first).unwrap();
        for private in [
            MAYA,
            mid.as_str(),
            "dont-emit-this-id",
            "conversation",
            "\"due\"",
        ] {
            assert!(!text.contains(private));
        }
        assert!(first.notify);
        let id = first.id.unwrap();
        let rev = first.revision.unwrap();
        for token in [&id, &rev] {
            assert_eq!(token.len(), 32);
            assert!(
                token
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
        reopen(&m);
        m.set_reminder_alerts(true).unwrap();
        let retry = m.reminder_alert(100_001).unwrap();
        assert_eq!(retry.id.as_ref(), Some(&id));
        assert_eq!(retry.revision.as_ref(), Some(&rev));
        assert!(retry.notify);
        for _ in 0..2 {
            m.acknowledge_reminder_alert(&id, &rev, 100_001).unwrap();
        }
        reopen(&m);
        let delivered = m.reminder_alert(100_002).unwrap();
        assert_eq!(delivered.id.as_ref(), Some(&id));
        assert!(!delivered.notify);
        assert!(m.reminder_alert(99_998).unwrap().id.is_none());
        assert!(!m.reminder_alert(100_003).unwrap().notify);
    }

    #[test]
    fn new_alerts_replace_the_group_and_dismissing_one_does_not_repeat_the_others() {
        let mut m = mailbox();
        m.set_reminder_alerts(true).unwrap();
        send_reminder(&mut m, "a", "one");
        let first = m.reminder_alert(100_000).unwrap();
        let id = first.id.unwrap();
        let rev = first.revision.unwrap();
        m.acknowledge_reminder_alert(&id, &rev, 100_000).unwrap();
        send_reminder(&mut m, "b", "two");
        assert_eq!(
            m.acknowledge_reminder_alert(&id, &rev, 100_000),
            Err(Error::Conflict)
        );
        let both = m.reminder_alert(100_000).unwrap();
        assert_ne!(both.id.as_ref(), Some(&id));
        assert!(both.notify);
        m.dismiss("b").unwrap();
        let one = m.reminder_alert(100_000).unwrap();
        assert_ne!(one.revision, both.revision);
        assert!(one.id.is_some() && !one.notify);
        m.dismiss("a").unwrap();
        assert!(m.reminder_alert(100_000).unwrap().id.is_none());
    }

    #[test]
    fn disabling_alerts_clears_receipts_and_preserves_the_reminder() {
        let mut m = mailbox();
        send_reminder(&mut m, "a", "one");
        m.set_reminder_alerts(true).unwrap();
        let before = m.reminder_alert(100_000).unwrap();
        let (id, rev) = (before.id.unwrap(), before.revision.unwrap());
        m.set_reminder_alerts(false).unwrap();
        assert!(!m.reminder_alert(100_000).unwrap().enabled);
        assert_eq!(
            m.acknowledge_reminder_alert(&id, &rev, 100_000),
            Err(Error::Conflict)
        );
        assert_eq!(state(&m, "a").as_deref(), Some("active"));
        m.set_reminder_alerts(true).unwrap();
        let after = m.reminder_alert(100_000).unwrap();
        assert_ne!(after.id.as_ref(), Some(&id));
        assert!(after.notify);
        assert_eq!(
            m.acknowledge_reminder_alert(&id, &rev, 100_000),
            Err(Error::Conflict)
        );
    }

    #[test]
    fn counts_only_replies_from_people_it_was_sent_to() {
        type Change = fn(&mut Message, &str);
        let cases: [(&str, bool, Change); 18] = [
            ("header", true, |c, mid| c.in_reply_to = mid.into()),
            ("references", true, |c, mid| {
                c.references = vec!["old@paper.example".into(), mid.into()]
            }),
            ("another spelling", true, |c, mid| {
                c.in_reply_to = mid.into();
                c.from = "\"Chen, Maya\" <Maya@Paper.example>".into()
            }),
            ("copied person", true, |c, mid| {
                c.in_reply_to = mid.into();
                c.from = "lee@paper.example".into()
            }),
            ("archived", true, |c, mid| {
                c.in_reply_to = mid.into();
                c.folder = "archive".into()
            }),
            ("no headers", true, |_, _| {}),
            ("placeholder", false, |c, _| {
                c.labels.push("spoke:body-unavailable".into())
            }),
            ("placeholder with parent", true, |c, mid| {
                c.labels.push("spoke:body-unavailable".into());
                c.in_reply_to = mid.into()
            }),
            ("placeholder with reference", true, |c, mid| {
                c.labels.push("spoke:body-unavailable".into());
                c.references.push(mid.into())
            }),
            ("no headers, earlier", false, |c, _| c.at = 90),
            ("no headers, elsewhere", false, |c, _| c.thread_id.push('x')),
            ("another message", false, |c, _| {
                c.in_reply_to = "other@paper.example".into()
            }),
            ("stranger", false, |c, mid| {
                c.in_reply_to = mid.into();
                c.from = "maya@paper.example.org".into()
            }),
            ("stranger without headers", false, |c, _| {
                c.from = "\"maya@paper.example\" <x@example.org>".into()
            }),
            ("own message", false, |c, mid| {
                c.in_reply_to = mid.into();
                c.from = "Alex <ALEX@northwind.example>".into()
            }),
            ("spam", false, |c, mid| {
                c.in_reply_to = mid.into();
                c.folder = "spam".into()
            }),
            ("trash", false, |c, mid| {
                c.in_reply_to = mid.into();
                c.folder = "trash".into()
            }),
            ("draft", false, |c, mid| {
                c.in_reply_to = mid.into();
                c.folder = "drafts".into()
            }),
        ];
        let mut m = mailbox();
        // Whether the reply is synced after or before the send is known to have worked.
        for early in [false, true] {
            for (n, (name, answers, change)) in cases.iter().enumerate() {
                let id = format!("{early}-{n}");
                let d = Draft {
                    thread_id: Some(id.clone()),
                    to: format!("Maya Chen <{MAYA}>, alex@northwind.example"),
                    cc: "Lee@Paper.example".into(),
                    ..reminding(&id)
                };
                m.origin(&d, ME, None, 90).unwrap();
                let job = pick_up(&mut m, &d, 90);
                let mut reply = message(&format!("reply-{id}"), &id, MAYA, "inbox", 200);
                change(&mut reply, &job.internet_id);
                if early {
                    receive(&mut m, reply);
                    m.settle(&job, SendOutcome::Submitted).unwrap();
                } else {
                    m.settle(&job, SendOutcome::Submitted).unwrap();
                    receive(&mut m, reply);
                }
                let expected = Some(if *answers { "answered" } else { "active" });
                assert_eq!(state(&m, &id).as_deref(), expected, "{name}, {early}");
            }
        }
    }

    #[test]
    fn is_our_own_message_under_the_same_id() {
        type Change = fn(&mut Message);
        let cases: [(&str, bool, Change); 8] = [
            ("sent", true, |_| {}),
            ("another spelling", true, |c| {
                c.from = "Studio <STUDIO@northwind.example>".into()
            }),
            ("sent to oneself", true, |c| c.folder = "inbox".into()),
            ("archived", true, |c| c.folder = "archive".into()),
            ("draft folder", false, |c| c.folder = "drafts".into()),
            ("draft label", false, |c| c.labels = vec!["DRAFT".into()]),
            ("someone else", false, |c| c.from = MAYA.into()),
            ("another id", false, |c| {
                c.internet_id = "0123456789abcdef0123456789abcdef@spoke.invalid".into()
            }),
        ];
        let mut m = mailbox();
        for (n, (name, proof, change)) in cases.iter().enumerate() {
            let d = draft(&format!("d{n}"), name);
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            m.settle(&job, SendOutcome::Unknown).unwrap();
            let mut found = copy(&job.internet_id, "t", 120);
            change(&mut found);
            receive(&mut m, found);
            let waiting = m.uncertain_sends().unwrap();
            assert_eq!(waiting.is_empty(), *proof, "{name}");
            assert_eq!(m.confirm_sent(&job.internet_id), Ok(true), "{name}");
            assert!(m.outbox().unwrap().is_empty(), "{name}");
        }
        assert_eq!(m.confirm_sent("unknown@spoke.invalid"), Ok(false));
        assert_eq!(m.confirm_sent("q1@paper.example"), Ok(false));
    }

    #[test]
    fn cancelled_warning_scan_does_not_report_partial_success() {
        let mut m = mailbox();
        for id in ["one", "two", "three"] {
            let d = reminding(id);
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            m.settle(&job, SendOutcome::Failed).unwrap();
            m.cancel(id).unwrap();
            receive(&mut m, copy(&job.internet_id, id, 111));
        }
        let mut checks = 0;
        let stopped = m.earlier_sends_until(|| {
            checks += 1;
            checks == 3
        });
        assert_eq!(stopped, Err(Error::Cancelled));
        assert_eq!(checks, 3);
        let complete = m.earlier_sends().unwrap();
        assert_eq!(complete.len(), 3);
        assert!(complete.iter().all(|warning| warning.unchanged));
    }

    #[test]
    fn never_consumes_a_later_edit() {
        for outcome in [SendOutcome::Unknown, SendOutcome::Failed] {
            for proof_first in [true, false] {
                let mut m = mailbox();
                let first = reminding("d");
                compose(&m, &first);
                let job = pick_up(&mut m, &first, 100);
                m.settle(&job, outcome).unwrap();
                let mid = job.internet_id.clone();
                let back = if outcome == SendOutcome::Failed {
                    m.cancel("d")
                } else {
                    assert_eq!(m.cancel("d"), Err(Error::Uncertain));
                    assert_eq!(m.abandon("d", &mid, false), Err(Error::Uncertain));
                    assert_eq!(m.abandon("d", "other", true), Err(Error::Conflict));
                    m.abandon("d", &mid, true)
                };
                assert_eq!(back, Ok(first.clone()));
                assert!(m.claim(9999).unwrap().is_none(), "nothing goes by itself");
                assert!(m.earlier_sends().unwrap().is_empty());

                let second = edited(&first, "changed");
                if proof_first {
                    receive(&mut m, copy(&mid, "t", 111));
                    assert!(m.earlier_sends().unwrap()[0].unchanged);
                }
                m.save(&second, 200).unwrap();
                receive(&mut m, copy(&mid, "t", 111));
                assert_eq!(m.drafts().unwrap(), std::slice::from_ref(&second));
                assert_eq!(
                    m.earlier_sends().unwrap(),
                    [EarlierSend {
                        draft_id: "d".into(),
                        internet_id: mid.clone(),
                        sent_at: 111,
                        unchanged: false,
                    }]
                );
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                let mut reply = message("reply", "t", MAYA, "inbox", 130);
                reply.in_reply_to = mid.clone();
                receive(&mut m, reply);
                assert_eq!(state(&m, "d").as_deref(), Some("answered"));

                // The new version is another message with its own reminder.
                let job = pick_up(&mut m, &second, 300);
                assert_ne!(job.internet_id, mid);
                m.settle(&job, SendOutcome::Submitted).unwrap();
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                receive(&mut m, copy(&mid, "t", 111));
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
            }
        }
    }

    #[test]
    fn late_reply_only_answers_the_version_that_was_sent() {
        for (recipient, thread) in [(MAYA, "same"), ("lee@paper.example", "second")] {
            let mut m = mailbox();
            let first = reminding("d");
            compose(&m, &first);
            let old = pick_up(&mut m, &first, 100);
            m.settle(&old, SendOutcome::Unknown).unwrap();
            m.abandon("d", &old.internet_id, true).unwrap();
            let mut second = edited(&first, "changed");
            second.to = recipient.into();
            m.save(&second, 200).unwrap();
            receive(&mut m, copy(&old.internet_id, "same", 111));
            let new = pick_up(&mut m, &second, 300);
            m.settle(&new, SendOutcome::Submitted).unwrap();
            receive(&mut m, copy(&new.internet_id, thread, 311));
            reopen(&m);
            let mut late = message("late", "same", MAYA, "archive", 320);
            late.in_reply_to = old.internet_id;
            receive(&mut m, late);
            assert_eq!(state(&m, "d").as_deref(), Some("active"), "{recipient}");
            let mut reply = message("new", thread, recipient, "inbox", 321);
            reply.references.push(new.internet_id);
            receive(&mut m, reply);
            assert_eq!(state(&m, "d").as_deref(), Some("answered"));
        }
    }

    #[test]
    fn only_the_accepted_gmail_item_can_supply_a_rewritten_message_id() {
        for (cached, lookup) in [(false, false), (true, false), (true, true), (false, true)] {
            let mut m = mailbox();
            let d = reminding("d");
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            let wire = "replaced@mail.gmail.com";
            let mut item = copy(wire, "original", 115);
            item.id = "provider-1".into();
            let mut reply = message("answer", "other", MAYA, "inbox", 113);
            reply.in_reply_to = wire.into();
            receive(&mut m, reply);
            receive(
                &mut m,
                Message {
                    id: "different".into(),
                    ..item.clone()
                },
            );
            // The claimed item, but not a Sent copy from the approved address.
            receive(
                &mut m,
                Message {
                    from: "outside@example.com".into(),
                    ..item.clone()
                },
            );
            if cached {
                receive(&mut m, item.clone());
            }
            if lookup {
                m.settle(&job, SendOutcome::Unknown).unwrap();
                reopen(&m);
                assert!(
                    m.confirm_sent_item(&job.internet_id, Some(&item.id))
                        .unwrap()
                );
            } else {
                m.settle_delivery_with_item(&job, SendOutcome::Submitted, false, Some(&item.id))
                    .unwrap();
            }
            reopen(&m);
            if !cached {
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                receive(
                    &mut m,
                    Message {
                        folder: "archive".into(),
                        ..item.clone()
                    },
                );
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                receive(
                    &mut m,
                    Message {
                        folder: "inbox".into(),
                        labels: vec!["SENT".into()],
                        ..item
                    },
                );
            }
            assert_eq!(
                state(&m, "d").as_deref(),
                Some("answered"),
                "cached {cached}, lookup {lookup}"
            );
            assert!(m.claim(100_000).unwrap().is_none());
            assert!(m.outbox().unwrap().is_empty());
        }
    }

    #[test]
    fn keeps_the_same_message_from_going_out_twice() {
        let mut m = mailbox();
        let first = reminding("d");
        compose(&m, &first);
        let job = pick_up(&mut m, &first, 100);
        m.settle(&job, SendOutcome::Unknown).unwrap();
        m.abandon("d", &job.internet_id, true).unwrap();
        // Saved again without a change, and queued with another reminder.
        let same = Draft {
            revision: 2,
            remind_at: Some(5000),
            ..first.clone()
        };
        m.save(&same, 200).unwrap();
        let again = pick_up(&mut m, &same, 300);
        assert_eq!(again.internet_id, job.internet_id, "still the same message");
        m.settle(&again, SendOutcome::Failed).unwrap();
        m.cancel("d").unwrap();
        receive(&mut m, copy(&job.internet_id, "t", 111));
        assert_eq!(m.draft("d").unwrap(), Some(same.clone()));
        assert_eq!(m.queue(&same, 400).unwrap().state, "submitted");
        assert!(m.claim(9999).unwrap().is_none());
        assert!(m.outbox().unwrap().is_empty() && m.drafts().unwrap().is_empty());
        assert_eq!(m.reminders().unwrap()[0].due, 5000);
        assert_eq!(m.save(&edited(&same, "late"), 500), Err(Error::Conflict));
    }

    #[test]
    fn a_reminder_can_be_dropped_after_the_message_went_out() {
        let mut m = mailbox();
        let d = reminding("d");
        compose(&m, &d);
        let job = pick_up(&mut m, &d, 100);
        m.settle(&job, SendOutcome::Unknown).unwrap();
        m.abandon("d", &job.internet_id, true).unwrap();
        receive(&mut m, copy(&job.internet_id, "t", 111));
        assert_eq!(state(&m, "d").as_deref(), Some("active"));
        let plain = Draft {
            revision: 2,
            remind_at: None,
            ..d
        };
        assert_eq!(m.queue(&plain, 200).unwrap().state, "submitted");
        assert_eq!(state(&m, "d"), None);
    }

    #[test]
    fn replaying_a_delivered_draft_respects_later_and_done() {
        for (done, next, expected_due, expected_state) in [
            (false, 99_999, 150_000, "active"),
            (true, 99_999, 150_000, "dismissed"),
            (true, 200_000, 200_000, "active"),
        ] {
            let mut m = mailbox();
            let mut d = reminding("d");
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            m.settle(&job, SendOutcome::Unknown).unwrap();
            m.abandon("d", &job.internet_id, true).unwrap();
            receive(&mut m, copy(&job.internet_id, "t", 111));

            let change = |due, now| {
                let (at, version): (i64, Option<String>) =
                    m.db.query_row(
                        "SELECT due,version FROM active_follow_ups WHERE draft='d'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap();
                let revision = crate::follow_up::revision(
                    &m.generation,
                    "d",
                    &job.internet_id,
                    at,
                    version.as_deref(),
                );
                m.change_follow_up("t", "d", &revision, due, now).unwrap();
            };
            if done {
                change(Some(120_000), 120);
            }
            change(Some(150_000), 130);
            if done {
                change(None, 140);
            }
            m.expire_follow_ups(180).unwrap();
            reopen(&m);
            if d.remind_at != Some(next) {
                d.remind_at = Some(next);
                d.revision += 1;
                m.save(&d, 190).unwrap();
            }
            assert_eq!(m.queue(&d, 200).unwrap().state, "submitted");
            receive(&mut m, copy(&job.internet_id, "t", 111));
            reopen(&m);
            let reminders = m.reminders().unwrap();
            assert_eq!(reminders.len(), 1);
            assert_eq!(reminders[0].due, expected_due);
            assert_eq!(reminders[0].state, expected_state);
        }
    }

    #[test]
    fn a_new_date_on_a_delivered_draft_rearms_only_a_dismissed_reminder() {
        for (next, answered, expected) in [
            (99_999, false, "dismissed"),
            (200_000, false, "active"),
            (200_000, true, "answered"),
        ] {
            let mut m = mailbox();
            let d = reminding("d");
            compose(&m, &d);
            let job = pick_up(&mut m, &d, 100);
            m.settle(&job, SendOutcome::Unknown).unwrap();
            m.abandon("d", &job.internet_id, true).unwrap();
            receive(&mut m, copy(&job.internet_id, "t", 111));
            m.dismiss("d").unwrap();
            if answered {
                receive(
                    &mut m,
                    Message {
                        in_reply_to: job.internet_id.clone(),
                        ..message("actual", "t", MAYA, "inbox", 150)
                    },
                );
            }
            let rescheduled = Draft {
                revision: 2,
                remind_at: Some(next),
                ..d
            };
            assert_eq!(m.queue(&rescheduled, 200).unwrap().state, "submitted");
            assert!(m.claim(999_999).unwrap().is_none());
            receive(&mut m, copy(&job.internet_id, "t", 111));
            reopen(&m);
            assert_eq!(state(&m, "d").as_deref(), Some(expected));
            if expected == "active" {
                assert_eq!(m.reminders().unwrap()[0].due, next);
            }
        }
    }

    #[test]
    fn automatic_replies_never_cancel_waiting_even_when_ingested_before_sent() {
        for path in ["thread", "references", "in-reply-to"] {
            for early in [true, false] {
                let mut m = mailbox();
                let d = reminding("d");
                compose(&m, &d);
                let job = pick_up(&mut m, &d, 100);
                let mut reply = message(
                    "vacation",
                    if path == "thread" { "t" } else { "elsewhere" },
                    MAYA,
                    "inbox",
                    200,
                );
                reply.auto_submitted = true;
                match path {
                    "thread" => (),
                    "references" => reply.references.push(job.internet_id.clone()),
                    _ => reply.in_reply_to = job.internet_id.clone(),
                }
                if early {
                    receive(&mut m, reply.clone());
                }
                receive(&mut m, copy(&job.internet_id, "t", 111));
                if !early {
                    receive(&mut m, reply.clone());
                }
                // A later header-only refresh can omit Auto-Submitted,
                // including for an earlier message whose body was empty.
                let mut partial = reply.clone();
                partial.labels.push("spoke:body-unavailable".into());
                partial.auto_submitted = false;
                partial.revision = "2".into();
                receive(&mut m, partial);
                reopen(&m);
                receive(&mut m, copy(&job.internet_id, "t", 111));
                assert_eq!(
                    state(&m, "d").as_deref(),
                    Some("active"),
                    "{path} early={early}"
                );
                assert!(
                    !m.db
                        .query_row(
                            "SELECT replied FROM attempts WHERE internet_id=?1",
                            [&job.internet_id],
                            |row| row.get::<_, bool>(0)
                        )
                        .unwrap()
                );
                reply.auto_submitted = false;
                reply.id = "actual".into();
                reply.internet_id = "actual@paper.example".into();
                reply.at += 100;
                receive(&mut m, reply);
                reopen(&m);
                assert_eq!(
                    state(&m, "d").as_deref(),
                    Some("answered"),
                    "{path} early={early}"
                );
            }
        }
    }

    #[test]
    fn a_dismissed_reminder_stays_dismissed() {
        let mut m = mailbox();
        let d = reminding("d");
        compose(&m, &d);
        let job = pick_up(&mut m, &d, 100);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        m.dismiss("d").unwrap();
        receive(&mut m, copy(&job.internet_id, "t", 5000));
        reopen(&m);
        assert_eq!(state(&m, "d").as_deref(), Some("dismissed"));
    }
}

/// Another mail program changes, deletes or sends the copy that the provider holds of a draft.
mod another_client {
    use super::draft_sync::queue_after_missing_review;
    use super::*;

    const BOTH: [Provider; 2] = [Provider::Graph, Provider::Gmail];

    /// A version of the copy, as `online/delivery.rs` stores it.
    fn reference(p: Provider, version: u32) -> String {
        let (id, revision) = match p {
            Provider::Graph => ("item", format!("W/\"v{version}\"")),
            _ => ("draft", format!("message {version}")),
        };
        serde_json::json!({"id":id,"revision":revision}).to_string()
    }
    /// The same version in a feed.
    fn listed(p: Provider, version: u32, mid: &str, d: &Draft) -> Message {
        let (id, revision) = match p {
            Provider::Graph => ("item".into(), format!("v{version}")),
            _ => (format!("message {version}"), (1000 + version).to_string()),
        };
        Message {
            account_id: "work".into(),
            id,
            revision,
            thread_id: "t".into(),
            internet_id: mid.into(),
            from: ME.into(),
            to: vec![d.to.clone()],
            bcc: vec![d.bcc.clone()],
            subject: d.subject.clone(),
            body: d.body.clone(),
            folder: "drafts".into(),
            at: 5000 + i64::from(version),
            ..Message::default()
        }
    }
    /// The copy after that program has sent it. Graph keeps the item. Gmail makes another message.
    fn sent(p: Provider, mid: &str, d: &Draft) -> Message {
        Message {
            folder: "sent".into(),
            ..listed(p, 9, mid, d)
        }
    }
    fn first() -> Draft {
        Draft {
            bcc: "lee@paper.example".into(),
            remind_at: Some(99_999),
            ..draft("d", "one")
        }
    }
    /// Uploads the draft as version 1. Returns the Message-ID of the copy too.
    fn synced(p: Provider) -> (Mailbox, Draft, String) {
        let mut m = mailbox();
        m.account.provider = p;
        let d = first();
        compose(&m, &d);
        let j = m.claim_draft(110).unwrap().unwrap();
        assert!(!j.check);
        m.settle_draft(&j, DraftOutcome::Saved(&reference(p, 1)), 110)
            .unwrap();
        (m, d, j.delivery.internet_id)
    }
    fn troubles(m: &Mailbox) -> Vec<String> {
        let rows = m.draft_troubles().unwrap();
        rows.into_iter().map(|t| t.state).collect()
    }
    fn waiting(m: &Mailbox) -> Vec<String> {
        let rows = m.outbox().unwrap();
        rows.into_iter().map(|o| o.state).collect()
    }
    /// The feed shows a version that nobody here has written.
    fn suspect(m: &mut Mailbox, mid: &str, version: u32) {
        let theirs = edited(&first(), "their text");
        let p = m.account.provider;
        receive(m, listed(p, version, mid, &theirs));
    }

    fn saved_thread_reply(p: Provider) -> (Mailbox, Draft, Message, DraftSync) {
        let mut m = mailbox();
        m.account.provider = p;
        let parent = Message {
            account_id: "work".into(),
            id: "parent".into(),
            thread_id: "t".into(),
            internet_id: "opening@paper.example".into(),
            at: 90,
            from: MAYA.into(),
            to: vec![ME.into()],
            folder: "inbox".into(),
            ..Message::default()
        };
        receive(&mut m, parent.clone());
        let d = Draft {
            thread_id: Some("t".into()),
            ..first()
        };
        m.start_reply(&d, ME, &parent, false, false, 100).unwrap();
        m.save(&d, 101).unwrap();
        let upload = m.claim_draft(110).unwrap().unwrap();
        (m, d, parent, upload)
    }

    #[test]
    fn a_deferred_reply_preserves_only_a_definite_prior_refusal() {
        for refused in [true, false] {
            let (mut m, d, parent, upload) = saved_thread_reply(Provider::Gmail);
            m.settle_draft(
                &upload,
                DraftOutcome::Saved(&reference(Provider::Gmail, 1)),
                111,
            )
            .unwrap();
            m.queue(&d, 120).unwrap();
            let first = m.claim(130).unwrap().unwrap();
            if refused {
                m.settle(&first, SendOutcome::Failed).unwrap();
                m.cancel(&d.id).unwrap();
            } else {
                m.settle(&first, SendOutcome::Unknown).unwrap();
                m.abandon(&d.id, &first.internet_id, true).unwrap();
            }
            m.queue(&d, 140).unwrap();
            let next = m.claim(150).unwrap().unwrap();
            assert_eq!(next.internet_id, first.internet_id);
            m.continue_preflight(&next, &next.internet_id, &Default::default(), 151)
                .unwrap();
            assert!(m.claim(165).unwrap().is_none());
            let retry = m.claim(166).unwrap().unwrap();
            assert_eq!(retry.previous_attempt(), Some(130));
            assert!(m.may_submit(&retry, 167).unwrap());
            m.settle(&retry, SendOutcome::Failed).unwrap();
            m.cancel(&d.id).unwrap();
            let fresh = Draft {
                id: "new".into(),
                ..d.clone()
            };
            assert_eq!(
                m.start_reply(&fresh, ME, &parent, false, true, 170)
                    .unwrap(),
                refused.then_some(d)
            );
        }
    }

    #[test]
    fn an_interrupted_upload_does_not_block_offline_reply_editing() {
        for p in BOTH {
            let (m, d, parent, _) = saved_thread_reply(p);
            reopen(&m);
            assert_eq!(troubles(&m), ["unconfirmed"]);
            let opened = m.open_thread_draft("t", &d.id, d.revision, true).unwrap();
            assert_eq!(opened.draft, d);
            let candidate = Draft {
                id: "new".into(),
                ..d.clone()
            };
            assert_eq!(
                m.start_reply(&candidate, ME, &parent, false, true, 120)
                    .unwrap(),
                Some(d.clone())
            );
            let later = edited(&d, "I will be there at 5.");
            m.save_if_current(&later, 125, Some(d.revision), false)
                .unwrap();
            assert_eq!(m.draft(&d.id).unwrap(), Some(later));
        }
    }

    #[test]
    fn a_second_match_under_review_never_makes_a_clean_reply_unique() {
        for p in BOTH {
            let (mut m, d, parent, upload) = saved_thread_reply(p);
            m.settle_draft(&upload, DraftOutcome::Saved(&reference(p, 1)), 111)
                .unwrap();
            suspect(&mut m, &upload.delivery.internet_id, 2);
            let clean = Draft {
                id: "clean".into(),
                ..d.clone()
            };
            m.start_reply(&clean, ME, &parent, false, false, 112)
                .unwrap();
            m.save(&clean, 113).unwrap();
            let fresh = Draft {
                id: "new".into(),
                ..d.clone()
            };
            assert!(
                m.start_reply(&fresh, ME, &parent, false, true, 120)
                    .unwrap()
                    .is_none()
            );
            assert!(matches!(
                m.open_thread_draft("t", &clean.id, clean.revision, true),
                Err(Error::Conflict)
            ));
            assert_eq!(
                m.open_thread_draft("t", &clean.id, clean.revision, false)
                    .unwrap()
                    .draft,
                clean
            );
        }
    }

    #[test]
    fn an_unconfirmed_remote_edit_blocks_both_reply_shortcuts_until_checked() {
        for p in BOTH {
            let (mut m, d, parent, upload) = saved_thread_reply(p);
            m.settle_draft(&upload, DraftOutcome::Saved(&reference(p, 1)), 111)
                .unwrap();
            let open = |m: &Mailbox| m.open_thread_draft("t", &d.id, d.revision, true);
            assert!(open(&m).unwrap().current_parent.is_some());

            suspect(&mut m, &upload.delivery.internet_id, 2);
            assert_eq!(troubles(&m), ["unconfirmed"]);
            assert!(matches!(open(&m), Err(Error::Conflict)));
            let candidate = Draft {
                id: "new".into(),
                ..d.clone()
            };
            assert!(
                m.start_reply(&candidate, ME, &parent, false, true, 120)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(m.draft(&d.id).unwrap(), Some(d.clone()));

            let check = m.claim_draft(130).unwrap().unwrap();
            assert!(check.check);
            m.settle_draft(&check, DraftOutcome::Saved(&reference(p, 2)), 131)
                .unwrap();
            assert_eq!(open(&m).unwrap().draft, d);
            assert_eq!(
                m.start_reply(&candidate, ME, &parent, false, true, 132)
                    .unwrap(),
                Some(d)
            );
        }
    }

    #[test]
    fn an_older_gmail_lookup_preserves_newer_mail_and_only_settles_verified_content() {
        for case in [
            "same",
            "edited",
            "draft",
            "wrong sender",
            "not sent",
            "different file",
        ] {
            let (mut m, d, mid) = synced(Provider::Gmail);
            m.queue(&d, 120).unwrap();
            let missing = m.claim(130).unwrap().unwrap();
            m.settle(&missing, SendOutcome::Missing).unwrap();
            m.abandon(&d.id, &missing.internet_id, true).unwrap();
            queue_after_missing_review(&mut m, &d, 140);
            let job = m.claim(150).unwrap().unwrap();
            let mut proof = sent(Provider::Gmail, "rewritten@paper.example", &d);
            proof.labels.push("SENT".into());
            if case == "edited" {
                proof.body.push_str(" (edited elsewhere)");
            }
            if case == "different file" {
                proof.attachments.push(spoke_model::Attachment {
                    name: "quote.txt".into(),
                    mime: "text/plain".into(),
                    data: "YQ==".into(),
                });
            }
            let mut newer = Message {
                revision: "1010".into(),
                folder: "archive".into(),
                labels: vec!["project".into()],
                starred: true,
                ..proof.clone()
            };
            match case {
                "draft" => proof.labels.push("DRAFT".into()),
                "wrong sender" => newer.from = MAYA.into(),
                "different file" => newer.attachments[0].data = "Yg==".into(),
                "not sent" => {
                    proof.folder = "archive".into();
                    proof.labels.clear();
                }
                _ => {}
            }
            receive(&mut m, newer);
            let cached = m.message(&proof.id).unwrap();
            assert!(m.settle_found_copy(&job, &mid, &proof).unwrap().is_empty());
            assert_eq!(m.message(&proof.id).unwrap(), cached);
            let attempt = evidence::attempt(&m.db, &mid).unwrap().unwrap();
            assert_eq!(
                attempt.sent_at,
                matches!(case, "same" | "edited").then_some(proof.at),
                "{case}"
            );
            reopen(&m);
            if case == "same" {
                assert!(waiting(&m).is_empty());
                assert!(m.draft(&d.id).unwrap().is_none());
            } else {
                assert_eq!(waiting(&m), ["uncertain"], "{case}");
                assert_eq!(m.draft(&d.id).unwrap(), Some(d));
            }
            assert!(m.claim(9999).unwrap().is_none(), "{case}");
        }
    }

    #[test]
    fn finding_a_sent_child_review_matches_feed_discovery() {
        for p in BOTH {
            for discovery in ["lookup", "feed", "feed during preflight"] {
                let mut m = mailbox();
                m.account.provider = p;
                let original = first();
                compose(&m, &original);
                m.queue(&original, 100).unwrap();
                let child = m
                    .recover_draft(edited(&original, "new text"), ME, 101)
                    .unwrap();
                let upload = m.claim_draft(110).unwrap().unwrap();
                assert_eq!(upload.delivery.draft.id, child.id);
                let mid = &upload.delivery.internet_id;
                m.settle_draft(&upload, DraftOutcome::Saved(&reference(p, 1)), 111)
                    .unwrap();
                let message = sent(p, mid, &child);
                if discovery == "feed" {
                    receive(&mut m, message);
                } else {
                    let job = m.claim(121).unwrap().unwrap();
                    assert_eq!(job.draft.id, original.id);
                    if discovery == "lookup" {
                        m.settle_found_copy(&job, mid, &message).unwrap();
                    } else {
                        receive(&mut m, message);
                        assert!(!m.may_submit(&job, 122 + LEASE).unwrap());
                        assert!(!m.uncertain_sends().unwrap()[0].submitted);
                    }
                }
                reopen(&m);
                assert_eq!(waiting(&m), ["uncertain"], "{p:?} {discovery}");
                assert_eq!(m.cancel(&original.id), Err(Error::Uncertain));
                assert!(m.claim(9999).unwrap().is_none());
            }
        }
    }

    #[test]
    fn definitively_unwritten_child_cannot_block_the_original() {
        for p in BOTH {
            for outcome in [DraftOutcome::Rejected, DraftOutcome::Retry { at: 400 }] {
                for queued_first in [true, false] {
                    let mut m = mailbox();
                    m.account.provider = p;
                    let original = first();
                    compose(&m, &original);
                    if queued_first {
                        m.queue(&original, 100).unwrap();
                    }
                    let child = m
                        .recover_draft(edited(&original, "new text"), ME, 99)
                        .unwrap();
                    let upload = m.claim_draft(110).unwrap().unwrap();
                    assert_eq!(upload.delivery.draft.id, child.id);
                    if !queued_first {
                        m.queue(&original, 111).unwrap();
                    }
                    m.discard(&child.id).unwrap();
                    m.settle_draft(&upload, outcome, 112).unwrap();
                    reopen(&m);
                    let send = m.claim(130).unwrap().unwrap();
                    assert_eq!(send.draft.id, original.id);
                    assert!(
                        send.missing_copies.is_empty(),
                        "{p:?} queued={queued_first}"
                    );
                    assert!(m.may_submit(&send, 131).unwrap());
                }
            }
        }
    }

    #[test]
    fn only_a_version_we_cannot_account_for_is_looked_at() {
        type Change = fn(&mut Message);
        let cases: [(&str, u32, bool, Change); 11] = [
            ("our version", 1, false, |_| {}),
            ("our version, no hidden recipients", 1, false, |m| {
                m.bcc.clear()
            }),
            ("our version, not loaded", 1, false, |m| {
                m.body.clear();
                m.labels = vec!["spoke:body-unavailable".into()]
            }),
            ("our text, processed again", 2, false, |m| {
                m.body = "one\r\n".into()
            }),
            ("no hidden recipients", 2, true, |m| m.bcc.clear()),
            ("another text", 2, true, |m| m.body = "their text".into()),
            ("not loaded", 2, true, |m| {
                m.labels = vec!["spoke:body-unavailable".into()]
            }),
            ("a file", 2, true, |m| {
                m.attachments = vec![spoke_model::Attachment {
                    name: "a.txt".into(),
                    mime: "text/plain".into(),
                    data: "YWJj".into(),
                }]
            }),
            ("thrown away", 1, true, |m| m.folder = "trash".into()),
            ("filed elsewhere", 1, true, |m| m.folder = "archive".into()),
            ("not a draft of ours", 2, false, |m| {
                m.internet_id = "other@paper.example".into();
                m.id = "another item".into()
            }),
        ];
        for p in BOTH {
            for (name, version, look, change) in cases {
                for queued in [false, true] {
                    let about = format!("{p:?}, {name}, queued {queued}");
                    let (mut m, d, mid) = synced(p);
                    if queued {
                        m.queue(&d, 200).unwrap();
                    }
                    let mut message = listed(p, version, &mid, &d);
                    change(&mut message);
                    receive(&mut m, message.clone());
                    // An unknown version is no proof of anything, so nothing is held yet.
                    assert!(m.conflicts().unwrap().is_empty(), "{about}");
                    assert_eq!(waiting(&m), vec!["queued"; usize::from(queued)], "{about}");
                    let shown = if look && !queued { 1 } else { 0 };
                    assert_eq!(troubles(&m), vec!["unconfirmed"; shown], "{about}");
                    let job = m.claim_draft(300).unwrap();
                    assert_eq!(job.is_some(), look, "{about}");
                    let Some(job) = job else { continue };
                    assert!(job.check && !job.discard && !job.reconcile, "{about}");
                    assert_eq!(job.remote, Some(reference(p, 1)));
                    assert!(job.wrote_draft(&d));
                    assert!(m.claim_draft(300).unwrap().is_none(), "looked at twice");
                    // It was nothing. The feed repeats itself, but we know that version by now.
                    m.settle_draft(&job, DraftOutcome::Saved(&reference(p, 2)), 301)
                        .unwrap();
                    assert!(troubles(&m).is_empty(), "{about}");
                    receive(&mut m, listed(p, 2, &mid, &edited(&d, "whatever")));
                    assert!(m.claim_draft(9999).unwrap().is_none(), "{about}");
                }
            }
        }
    }

    #[test]
    fn a_look_that_fails_leaves_everything_as_it_was() {
        let (mut m, d, mid) = synced(Provider::Graph);
        suspect(&mut m, &mid, 2);
        let mut now = 200;
        for outcome in [
            DraftOutcome::Retry { at: 0 },
            DraftOutcome::Unknown,
            DraftOutcome::Rejected,
            DraftOutcome::Retry { at: 1000 },
        ] {
            let job = m.claim_draft(now).unwrap().unwrap();
            assert!(job.check && !job.reconcile, "{outcome:?}");
            m.settle_draft(&job, outcome, now).unwrap();
            let open = m.draft_troubles().unwrap().remove(0);
            assert_eq!(open.state, "unconfirmed", "{outcome:?}");
            assert!(open.retry_at > now && m.claim_draft(open.retry_at - 1).unwrap().is_none());
            now = open.retry_at;
        }
        assert_eq!(now, 1000);
        // Whoever was looking is gone. Nothing was written, so there is no doubt about that.
        m.claim_draft(now).unwrap().unwrap();
        reopen(&m);
        let job = m.claim_draft(now).unwrap().unwrap();
        assert!(job.check && !job.reconcile);
        assert_eq!(job.remote, Some(reference(Provider::Graph, 1)));
        // Work goes on meanwhile, and the next upload continues from the version that was seen.
        let second = edited(&d, "two");
        m.save(&second, now + 1).unwrap();
        m.settle_draft(
            &job,
            DraftOutcome::Saved(&reference(Provider::Graph, 2)),
            now + 2,
        )
        .unwrap();
        let upload = m.claim_draft(now + 10).unwrap().unwrap();
        assert_eq!((upload.check, &upload.delivery.draft), (false, &second));
        assert_eq!(upload.remote, Some(reference(Provider::Graph, 2)));
        assert!(upload.wrote_draft(&d) && upload.wrote_draft(&second));
    }

    #[test]
    fn a_change_or_a_loss_that_is_found_stops_what_is_waiting() {
        for queued in [false, true] {
            for (outcome, trouble, held) in [
                (DraftOutcome::Conflict, "conflict", "failed"),
                (DraftOutcome::Missing, "missing", "uncertain"),
            ] {
                let about = format!("{outcome:?}, queued {queued}");
                let (mut m, d, mid) = synced(Provider::Gmail);
                let conflict = outcome == DraftOutcome::Conflict;
                if queued {
                    m.queue(&d, 120).unwrap();
                }
                suspect(&mut m, &mid, 2);
                let job = m.claim_draft(125).unwrap().unwrap();
                m.settle_draft(&job, outcome, 126).unwrap();
                reopen(&m);
                assert!(m.claim(99_999).unwrap().is_none(), "{about}");
                assert!(m.claim_draft(99_999).unwrap().is_none(), "{about}");
                if queued {
                    assert_eq!(waiting(&m), [held], "{about}");
                    let back = if conflict {
                        m.cancel("d")
                    } else {
                        let open = m.uncertain_sends().unwrap().remove(0);
                        assert!(!open.submitted, "it never left");
                        assert_eq!(m.confirm_sent(&open.internet_id), Ok(false));
                        m.abandon("d", &open.internet_id, true)
                    };
                    assert_eq!(back, Ok(d.clone()), "{about}");
                }
                assert_eq!(troubles(&m), [trouble], "{about}");
                assert_eq!(m.drafts().unwrap(), std::slice::from_ref(&d));
                // Now it is up to the user. A conflict needs a choice between the versions.
                let queued = if conflict {
                    assert_eq!(m.queue(&d, 200), Err(Error::Conflict));
                    assert_eq!(m.keep_local("d"), Ok(d.clone()));
                    m.queue(&d, 200).unwrap()
                } else {
                    queue_after_missing_review(&mut m, &d, 200)
                };
                assert_eq!(queued.state, "queued", "{about}");
                let send = m.claim(210).unwrap().unwrap();
                assert!(send.copy.is_none(), "nobody holds this version, {about}");
                // The other client can send the old version even after we keep ours.
                assert_eq!(send.missing_copies.len(), 1, "{about}");
                let previous = &send.missing_copies[0];
                assert_eq!(previous.internet_id, mid, "{about}");
                assert_eq!(previous.item.as_deref(), Some("draft"), "{about}");
                assert_eq!(previous.sender, ME, "{about}");
                m.settle(&send, SendOutcome::Submitted).unwrap();
                assert!(waiting(&m).is_empty() && m.drafts().unwrap().is_empty());
                assert!(m.claim_draft(99_999).unwrap().is_none(), "{about}");
            }
        }
    }

    #[test]
    fn a_reply_written_by_an_older_build_still_matches_across_threads() {
        for long_chain in [false, true] {
            let (mut m, draft, _) = synced(Provider::Graph);
            m.queue(&draft, 200).unwrap();
            let wire = "different@provider.example";
            let mut reply = Message {
                account_id: "work".into(),
                id: "received".into(),
                thread_id: "another".into(),
                internet_id: "received@paper.example".into(),
                from: MAYA.into(),
                folder: "inbox".into(),
                at: 6060,
                ..Message::default()
            };
            if long_chain {
                reply.references = vec!["other@provider.example".into(); 200];
            }
            reply.references.push(wire.into());
            // A previous writer puts the headers in the payload but knows
            // nothing about the reply index. Start with a partial envelope.
            m.db.execute("INSERT INTO messages(uid,tid,sent_at,internet_id,sender,subject,preview,folder,unread,starred,has_files,labels,payload)
                VALUES(?1,?2,?3,?4,?5,'','','inbox',1,0,0,'[]','{}')",
                params![reply.id,reply.thread_id,reply.at,reply.internet_id,reply.from]).unwrap();
            m.db.execute(
                "UPDATE messages SET payload=?1 WHERE uid=?2",
                params![json(&reply).unwrap(), reply.id],
            )
            .unwrap();
            let rows: i64 =
                m.db.query_row("SELECT count(*) FROM reply_headers", [], |r| r.get(0))
                    .unwrap();
            assert_eq!(rows, 1);
            reopen(&m);
            receive(&mut m, sent(Provider::Graph, wire, &draft));
            assert_eq!(state(&m, "d").as_deref(), Some("answered"));
        }
    }

    #[test]
    fn old_gmail_copies_need_fresh_provider_proof_and_never_a_new_send() {
        for verified in [false, true] {
            let p = Provider::Gmail;
            let (mut m, d, mid) = synced(p);
            m.queue(&d, 200).unwrap();
            let mut copy = sent(p, &mid, &d);
            receive(&mut m, copy.clone());
            // Before upgrade a Sent lookup had confirmed this draft, but the
            // cache stored the wire ID without its original-header evidence.
            copy.internet_id = "different@google.example".into();
            receive(&mut m, copy.clone());
            m.db.execute_batch(
                "DELETE FROM reply_aliases; DELETE FROM settings WHERE k='reply-headers-v1';",
            )
            .unwrap();
            receive(
                &mut m,
                Message {
                    account_id: "work".into(),
                    id: "incoming".into(),
                    thread_id: "other".into(),
                    in_reply_to: copy.internet_id.clone(),
                    from: MAYA.into(),
                    folder: "inbox".into(),
                    at: 5040,
                    ..Message::default()
                },
            );
            reopen(&m);
            assert_eq!(state(&m, "d").as_deref(), Some("active"));
            let first = m.next_reply_check(6000).unwrap().unwrap();
            assert_eq!(first.uid, copy.id);
            assert_eq!(first.original, mid);
            assert_eq!(first.wire, copy.internet_id);
            assert_eq!(first.sender, ME);
            reopen(&m);
            assert!(m.next_reply_check(6001).unwrap().is_none());
            let mut other_mailbox = mailbox();
            other_mailbox.generation = "unrelated".into();
            assert_eq!(
                other_mailbox.resolve_reply_check(&first, true),
                Err(Error::WrongAccount)
            );
            let second = m.next_reply_check(6300).unwrap().unwrap();
            m.resolve_reply_check(&second, verified).unwrap();
            reopen(&m);
            assert_eq!(
                state(&m, "d").as_deref(),
                Some(if verified { "answered" } else { "active" })
            );
            assert!(m.next_reply_check(90000).unwrap().is_none());
            assert!(m.claim(90000).unwrap().is_none());
        }
    }

    #[test]
    fn a_second_copy_keeps_done_undo_and_the_delivered_alert() {
        for (sent_at, undo) in [(111, true), (120, true), (120, false)] {
            let (mut m, draft, _) = synced(Provider::Graph);
            m.set_reminder_alerts(true).unwrap();
            m.queue(&draft, 100).unwrap();
            let job = m.claim(110).unwrap().unwrap();
            let first = Message {
                at: 111,
                ..sent(Provider::Graph, "other-client@paper.example", &draft)
            };
            receive(&mut m, first.clone());
            let now = draft.remind_at.unwrap();
            let alert = m.reminder_alert(now).unwrap();
            assert!(alert.notify);
            m.acknowledge_reminder_alert(&alert.id.unwrap(), &alert.revision.unwrap(), now)
                .unwrap();
            let item = m.thread_follow_ups("t").unwrap().pop().unwrap();
            let done = m
                .change_follow_up("t", &draft.id, &item.revision, None, now)
                .unwrap();
            assert!(m.reminder_alert(now).unwrap().id.is_none());
            if !undo {
                m.expire_follow_ups(now + 31).unwrap();
            }
            m.settle(&job, SendOutcome::Submitted).unwrap();
            let second = Message {
                id: "submitted".into(),
                thread_id: "second".into(),
                at: sent_at,
                ..sent(Provider::Graph, &job.internet_id, &draft)
            };
            receive(&mut m, second.clone());
            assert!(
                m.reminder_alert(now + if undo { 4 } else { 32 })
                    .unwrap()
                    .id
                    .is_none(),
                "another Sent copy undid Done"
            );
            if undo {
                let restored = m.undo_follow_up(&done.receipt.unwrap(), now + 5).unwrap();
                if sent_at > 111 {
                    assert_eq!(restored.thread_id, "second");
                }
                let alert = m.reminder_alert(now + 5).unwrap();
                assert!(alert.id.is_some() && !alert.notify);
            }
            let current = m.reminders().unwrap().pop().unwrap().thread_id;
            for copy in [first, second] {
                receive(&mut m, copy);
                assert_eq!(m.reminders().unwrap().pop().unwrap().thread_id, current);
                assert!(!m.reminder_alert(now + 35).unwrap().notify);
            }
        }
    }

    #[test]
    fn the_same_answer_counts_when_an_identical_sent_copy_is_confirmed_later() {
        for answer_at in [117, 125] {
            let (mut m, draft, _) = synced(Provider::Graph);
            m.queue(&draft, 100).unwrap();
            let job = m.claim(110).unwrap().unwrap();
            let wire = "other-client@paper.example";
            let mut other = sent(Provider::Graph, wire, &draft);
            other.at = 111;
            receive(&mut m, other);
            let reply = Message {
                account_id: "work".into(),
                id: "answer".into(),
                thread_id: "other".into(),
                in_reply_to: wire.into(),
                from: MAYA.into(),
                folder: "inbox".into(),
                at: answer_at,
                ..Message::default()
            };
            receive(&mut m, reply);
            assert_eq!(state(&m, "d").as_deref(), Some("answered"));
            m.settle(&job, SendOutcome::Submitted).unwrap();
            let own_copy = Message {
                id: "submitted".into(),
                thread_id: "second".into(),
                at: 120,
                ..sent(Provider::Graph, &job.internet_id, &draft)
            };
            receive(&mut m, own_copy);
            reopen(&m);
            let expected = if answer_at >= 120 {
                "answered"
            } else {
                "active"
            };
            assert_eq!(
                state(&m, "d").as_deref(),
                Some(expected),
                "reply at {answer_at}"
            );
        }
    }

    #[test]
    fn follow_up_recognizes_a_verified_graph_message_id_after_restart() {
        for (reply_first, other_thread, upgrade, via_references) in [
            (true, false, false, false),
            (false, true, false, true),
            (true, true, false, false),
            (true, true, false, true),
            (false, true, true, false),
            (true, true, true, true),
        ] {
            let (mut m, d, _) = synced(Provider::Graph);
            m.queue(&d, 200).unwrap();
            let wire = "provider-123@paper.example";
            let reply = Message {
                account_id: "work".into(),
                id: "reply".into(),
                thread_id: if other_thread { "other" } else { "t" }.into(),
                internet_id: "reply@paper.example".into(),
                in_reply_to: if via_references { "" } else { wire }.into(),
                references: if via_references {
                    vec!["topic@example.com".into(), wire.into()]
                } else {
                    vec![]
                },
                from: MAYA.into(),
                folder: "archive".into(),
                at: 4000, // Headers take precedence over clock skew.
                ..Message::default()
            };
            if reply_first {
                receive(&mut m, reply.clone());
            }
            receive(&mut m, sent(Provider::Graph, wire, &d));
            if upgrade {
                if !reply_first {
                    let mut archived = sent(Provider::Graph, wire, &d);
                    archived.folder = "archive".into();
                    receive(&mut m, archived);
                }
                // Earlier versions had the provider reference and cached mail, but no
                // wire aliases or index of replies that arrived in another thread.
                m.db.execute_batch(
                    "DROP TABLE reply_aliases; DROP TABLE IF EXISTS reply_headers;
                    DELETE FROM settings WHERE k='reply-headers-v1';
                    UPDATE reminders SET state='active'; UPDATE attempts SET replied=0;",
                )
                .unwrap();
            }
            reopen(&m);
            reopen(&m);
            if !reply_first {
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                receive(
                    &mut m,
                    Message {
                        from: "stranger@paper.example".into(),
                        id: "unrelated".into(),
                        ..reply.clone()
                    },
                );
                assert_eq!(state(&m, "d").as_deref(), Some("active"));
                receive(&mut m, reply);
            }
            assert_eq!(
                state(&m, "d").as_deref(),
                Some("answered"),
                "reply first: {reply_first}, other thread: {other_thread}, upgrade: {upgrade}, references: {via_references}"
            );
            assert!(m.outbox().unwrap().is_empty());
        }
    }

    #[test]
    fn approval_for_a_missing_copy_does_not_cover_a_later_edit() {
        let (mut m, reviewed, mid) = synced(Provider::Graph);
        suspect(&mut m, &mid, 2);
        let check = m.claim_draft(125).unwrap().unwrap();
        m.settle_draft(&check, DraftOutcome::Missing, 126).unwrap();
        assert_eq!(troubles(&m), ["missing"]);

        let changed = edited(&reviewed, "two");
        let expected = Some(reviewed.revision);
        let before = dump(&m.db);
        assert_eq!(
            m.queue_if_current(&changed, 130, expected, true),
            Err(Error::DraftMissing)
        );
        assert_eq!(dump(&m.db), before);

        m.save(&changed, 140).unwrap();
        let after = dump(&m.db);
        assert_eq!(
            m.queue_if_current(&reviewed, 150, expected, true),
            Err(Error::Conflict)
        );
        assert_eq!(dump(&m.db), after);
        queue_after_missing_review(&mut m, &changed, 160);
        assert_eq!(m.claim(170).unwrap().unwrap().draft, changed);
    }

    #[test]
    fn replacement_after_a_refused_upload_can_be_saved_again() {
        for provider in BOTH {
            for retry in [false, true] {
                for keep in [false, true] {
                    let mut m = mailbox();
                    m.account.provider = provider;
                    let d = first();
                    compose(&m, &d);
                    let pending = m.claim_draft(110).unwrap().unwrap();
                    m.queue(&d, 120).unwrap();
                    let send = m.claim(130).unwrap().unwrap();
                    assert!(send.copy.is_some());
                    m.settle(&send, SendOutcome::Missing).unwrap();
                    let outcome = if retry {
                        DraftOutcome::Retry { at: 200 }
                    } else {
                        DraftOutcome::Rejected
                    };
                    m.settle_draft(&pending, outcome, 131).unwrap();
                    m.abandon(&d.id, &send.internet_id, true).unwrap();
                    reopen(&m);
                    if keep {
                        assert_eq!(m.keep_local(&d.id).unwrap(), d);
                    } else {
                        m.retry_draft(&d.id).unwrap();
                    }
                    let upload = m.claim_draft(140).unwrap().unwrap();
                    assert_ne!(upload.delivery.internet_id, pending.delivery.internet_id);
                    assert_eq!(upload.delivery.draft, d);
                    m.settle_draft(&upload, DraftOutcome::Saved(&reference(provider, 2)), 141)
                        .unwrap();
                    assert!(troubles(&m).is_empty());
                    // The first upload definitively wrote no copy.
                    m.queue(&d, 142).unwrap();
                    let next = m.claim(152).unwrap().unwrap();
                    assert!(next.missing_copies.is_empty());
                }
            }
        }
    }

    #[test]
    fn replacement_after_a_source_hold_needs_its_own_send_approval() {
        for provider in BOTH {
            let (mut m, d, mid) = synced(provider);
            suspect(&mut m, &mid, 2);
            let check = m.claim_draft(125).unwrap().unwrap();
            m.settle_draft(&check, DraftOutcome::Missing, 126).unwrap();
            let copy = m.recover_draft(d, ME, 127).unwrap();
            m.queue(&copy, 130).unwrap();
            let send = m.claim(140).unwrap().unwrap();
            assert!(
                send.missing_copies
                    .iter()
                    .any(|c| c.check_source && c.internet_id == mid)
            );
            m.hold_missing_source(&send, &mid, 141).unwrap();
            m.abandon(&copy.id, &send.internet_id, true).unwrap();
            let changed = edited(&copy, "two");
            m.save(&changed, 150).unwrap();
            reopen(&m);
            assert_eq!(
                m.queue_if_current(&copy, 159, Some(copy.revision), true),
                Err(Error::Conflict)
            );
            queue_after_missing_review(&mut m, &changed, 160);
            assert_eq!(m.claim(170).unwrap().unwrap().draft, changed);
        }
    }

    #[test]
    fn taking_back_a_timed_out_send_does_not_approve_a_new_version() {
        for provider in BOTH {
            let (mut m, d, mid) = synced(provider);
            suspect(&mut m, &mid, 2);
            let check = m.claim_draft(125).unwrap().unwrap();
            m.settle_draft(&check, DraftOutcome::Missing, 126).unwrap();
            m.retry_draft(&d.id).unwrap();
            let upload = m.claim_draft(127).unwrap().unwrap();
            let replacement = r#"{"id":"replacement","revision":"1"}"#;
            m.settle_draft(&upload, DraftOutcome::Saved(replacement), 128)
                .unwrap();
            assert!(troubles(&m).is_empty());
            queue_after_missing_review(&mut m, &d, 140);
            let send = m.claim(150).unwrap().unwrap();
            m.settle(&send, SendOutcome::Unknown).unwrap();
            let returned = m.abandon(&d.id, &send.internet_id, true).unwrap();
            let changed = edited(&returned, "two");
            m.save(&changed, 160).unwrap();
            let before = dump(&m.db);
            assert_eq!(m.queue(&changed, 170), Err(Error::DraftMissing));
            assert_eq!(dump(&m.db), before);
            queue_after_missing_review(&mut m, &changed, 175);
            assert_eq!(m.claim(185).unwrap().unwrap().draft, changed);
        }
    }

    #[test]
    fn replacing_a_missing_copy_is_no_approval_to_send() {
        for p in BOTH {
            for (known, keep, uploaded) in (0..8).map(|n| (n & 1 > 0, n & 2 > 0, n & 4 > 0)) {
                let about = format!("{p:?}, known {known}, keep {keep}, uploaded {uploaded}");
                let (mut m, d, mid) = if known {
                    let (mut m, d, mid) = synced(p);
                    suspect(&mut m, &mid, 2);
                    (m, d, mid)
                } else {
                    let mut m = mailbox();
                    m.account.provider = p;
                    let d = first();
                    compose(&m, &d);
                    let upload = m.claim_draft(110).unwrap().unwrap();
                    m.settle_draft(&upload, DraftOutcome::Unknown, 110).unwrap();
                    (m, d, upload.delivery.internet_id)
                };
                let lookup = m.claim_draft(5000).unwrap().unwrap();
                assert_eq!((lookup.check, lookup.conclusive), (known, !known));
                m.settle_draft(&lookup, DraftOutcome::Missing, 5000)
                    .unwrap();
                assert_eq!(troubles(&m), ["missing"], "{about}");

                if keep {
                    assert_eq!(m.keep_local("d"), Ok(d.clone()), "{about}");
                } else {
                    m.retry_draft("d").unwrap();
                }
                if uploaded {
                    let job = m.claim_draft(5010).unwrap().unwrap();
                    assert!(!job.discard && !job.reconcile && job.remote.is_none());
                    assert_ne!(job.delivery.internet_id, mid, "{about}");
                    let replacement = r#"{"id":"replacement","revision":"1"}"#;
                    m.settle_draft(&job, DraftOutcome::Saved(replacement), 5011)
                        .unwrap();
                }
                reopen(&m);
                assert!(troubles(&m).is_empty(), "{about}");

                // An approval names the saved revision, and nothing else counts as one.
                let before = dump(&m.db);
                for (expected, approved) in [(Some(d.revision), false), (None, true)] {
                    assert_eq!(
                        m.queue_if_current(&d, 5020, expected, approved),
                        Err(Error::DraftMissing),
                        "{about}"
                    );
                    assert_eq!(dump(&m.db), before, "{about}");
                }
                let queued = queue_after_missing_review(&mut m, &d, 5020);
                assert_eq!(queued.state, "queued", "{about}");

                // It covered that send, not another one or a later edit.
                assert_eq!(m.cancel("d"), Ok(d.clone()));
                assert_eq!(m.queue(&d, 5021), Err(Error::DraftMissing), "{about}");
                let changed = edited(&d, "two");
                m.save(&changed, 5022).unwrap();
                queue_after_missing_review(&mut m, &changed, 5023);
                let send = m.claim(5040).unwrap().unwrap();
                assert_eq!(send.draft, changed, "{about}");
                assert_eq!(send.copy.is_some(), uploaded, "{about}");
                // Sent is still searched for the copy that was lost.
                let lost = send.missing_copies.iter().map(|c| &c.internet_id);
                assert_eq!(lost.collect::<Vec<_>>(), [&mid], "{about}");
            }
        }
    }

    #[test]
    fn what_it_has_sent_does_not_go_out_again() {
        for p in BOTH {
            for state in ["editor", "queued", "uncertain", "failed"] {
                for text in ["the same", "outdated", "changed", "not loaded"] {
                    for renamed in [false, true] {
                        if renamed && p == Provider::Gmail {
                            // Nothing in the feed connects that message with the draft.
                            continue;
                        }
                        let about = format!("{p:?}, {state}, {text}, renamed {renamed}");
                        let (mut m, mut d, mid) = synced(p);
                        let wire = if renamed { "new@paper.example" } else { &mid };
                        let mut copy = sent(p, wire, &d);
                        match text {
                            "outdated" => {
                                d = edited(&d, "two");
                                m.save(&d, 111).unwrap();
                            }
                            "changed" => copy.body.push_str("\n-- \nSent from my phone"),
                            "not loaded" => copy.labels = vec!["spoke:body-unavailable".into()],
                            _ => {}
                        }
                        if state != "editor" {
                            m.queue(&d, 120).unwrap();
                        }
                        if matches!(state, "uncertain" | "failed") {
                            let job = m.claim(130).unwrap().unwrap();
                            let unknown = state == "uncertain";
                            let outcome = [SendOutcome::Failed, SendOutcome::Unknown];
                            m.settle(&job, outcome[usize::from(unknown)]).unwrap();
                        }
                        receive(&mut m, copy.clone());
                        assert!(m.claim(99_999).unwrap().is_none(), "sent twice, {about}");
                        if text == "not loaded" {
                            // Later the feed has the rest of it.
                            assert_ne!(waiting(&m), ["queued"], "{about}");
                            assert_eq!(m.draft("d").unwrap().as_ref(), Some(&d));
                            copy.labels.clear();
                            receive(&mut m, copy.clone());
                        }

                        let same = matches!(text, "the same" | "not loaded");
                        // Graph moved the draft itself to Sent. Gmail may still have the draft.
                        let queue_after_review = |m: &mut Mailbox| {
                            if p == Provider::Graph {
                                queue_after_missing_review(m, &d, 200)
                            } else {
                                m.queue(&d, 200).unwrap()
                            }
                        };
                        if same && state == "editor" {
                            // Nobody asked for it to be sent from here, so it is only marked.
                            assert_eq!(m.drafts().unwrap(), std::slice::from_ref(&d));
                            assert!(m.earlier_sends().unwrap()[0].unchanged, "{about}");
                            assert!(m.reminders().unwrap().is_empty());
                            assert_eq!(queue_after_review(&mut m).state, "submitted");
                        }
                        if same {
                            assert!(waiting(&m).is_empty(), "{about}");
                            assert_eq!(m.draft("d").unwrap(), None, "{about}");
                            // The reminder waits for an answer to what did go out.
                            assert_eq!(super::state(&m, "d").as_deref(), Some("active"));
                            receive(
                                &mut m,
                                Message {
                                    account_id: "work".into(),
                                    id: "reply".into(),
                                    thread_id: "t".into(),
                                    internet_id: "reply@paper.example".into(),
                                    in_reply_to: wire.into(),
                                    from: MAYA.into(),
                                    folder: "inbox".into(),
                                    at: 6000,
                                    ..Message::default()
                                },
                            );
                            assert_eq!(super::state(&m, "d").as_deref(), Some("answered"));
                        } else {
                            // The user has to know, and nothing they wrote is lost.
                            let earlier = m.earlier_sends().unwrap();
                            assert_eq!(earlier.len(), 1, "{about}");
                            assert_eq!(earlier[0].internet_id, mid);
                            assert!(!earlier[0].unchanged && earlier[0].sent_at == copy.at);
                            assert_eq!(m.draft("d").unwrap().as_ref(), Some(&d), "{about}");
                            let back = match state {
                                "editor" => m.draft("d").map(Option::unwrap),
                                "failed" => m.cancel("d"),
                                _ => {
                                    assert_eq!(waiting(&m), ["uncertain"], "{about}");
                                    let open = m.uncertain_sends().unwrap().remove(0);
                                    assert_eq!(open.submitted, state == "uncertain");
                                    m.abandon("d", &open.internet_id, true)
                                }
                            };
                            assert_eq!(back.as_ref(), Ok(&d), "{about}");
                            // Told once. The feed may repeat itself after they decided.
                            assert_eq!(queue_after_review(&mut m).state, "queued");
                            receive(&mut m, copy.clone());
                            reopen(&m);
                            let send = m.claim(210).unwrap().expect(&about);
                            assert_eq!(send.draft, d);
                            m.settle(&send, SendOutcome::Submitted).unwrap();
                        }
                        // With Graph the copy is the message in Sent now, which is not ours to delete.
                        let cleanup = m.claim_draft(99_999).unwrap();
                        assert_eq!(cleanup.is_some(), p == Provider::Gmail, "{about}");
                        if let Some(j) = cleanup {
                            assert!(j.discard && j.remote == Some(reference(p, 1)));
                            m.settle_draft(&j, DraftOutcome::Removed, 99_999).unwrap();
                        }
                        assert!(m.claim_draft(199_999).unwrap().is_none(), "{about}");
                        assert!(!m.has_unsent().unwrap());
                    }
                }
            }
        }
    }

    #[test]
    fn only_our_own_mail_in_sent_shows_that_it_was_sent() {
        type Change = fn(&mut Message);
        let cases: [(&str, bool, Change); 9] = [
            ("sent", true, |_| {}),
            ("to oneself", true, |m| {
                m.folder = "inbox".into();
                m.labels = vec!["INBOX".into(), "SENT".into()]
            }),
            ("still a draft", false, |m| m.labels = vec!["DRAFT".into()]),
            ("in drafts", false, |m| m.folder = "drafts".into()),
            ("in the trash", false, |m| m.folder = "trash".into()),
            ("spam", false, |m| m.folder = "spam".into()),
            ("filed elsewhere", false, |m| m.folder = "archive".into()),
            ("in the inbox", false, |m| m.folder = "inbox".into()),
            ("somebody else", false, |m| m.from = MAYA.into()),
        ];
        for p in BOTH {
            for (name, proof, change) in cases {
                // Outside of Gmail a label is any word the user has chosen.
                let proof = proof && (p == Provider::Gmail || name != "to oneself");
                let (mut m, d, mid) = synced(p);
                m.queue(&d, 120).unwrap();
                let mut copy = sent(p, &mid, &d);
                change(&mut copy);
                receive(&mut m, copy);
                assert_eq!(waiting(&m).is_empty(), proof, "{p:?}, {name}");
                assert!(m.earlier_sends().unwrap().is_empty(), "{p:?}, {name}");
                // Whatever it is, somebody looks before the message goes out.
                let job = m.claim(130).unwrap();
                assert_eq!(job.is_none(), proof, "{p:?}, {name}");
                assert!(job.is_none_or(|j| j.copy.is_some()));
            }
        }
    }

    #[test]
    fn a_look_before_sending_can_hold_the_message() {
        for p in BOTH {
            for conflict in [false, true] {
                let about = format!("{p:?}, conflict {conflict}");
                let (mut m, d, mid) = synced(p);
                let d = edited(&d, "two");
                m.queue(&d, 120).unwrap();
                let job = m.claim(130).unwrap().unwrap();
                let copy = job.copy.as_ref().unwrap();
                assert_eq!(copy.internet_id, mid);
                assert_ne!(job.internet_id, mid, "a lookup must tell them apart");
                assert_eq!(copy.remote, Some(reference(p, 1)));
                // The copy may be older than what goes out now.
                assert!(copy.wrote_draft(&first()));
                assert!(!copy.wrote_draft(&edited(&d, "their text")));
                let outcome = if conflict {
                    SendOutcome::Conflict
                } else {
                    SendOutcome::Missing
                };
                m.settle(&job, outcome).unwrap();
                for _ in 0..2 {
                    assert_eq!(waiting(&m), [if conflict { "failed" } else { "uncertain" }]);
                    assert_eq!(m.draft("d").unwrap().as_ref(), Some(&d), "{about}");
                    assert!(m.claim(99_999).unwrap().is_none(), "{about}");
                    assert!(m.claim_draft(99_999).unwrap().is_none(), "{about}");
                    reopen(&m);
                }
                assert_eq!(m.conflicts().unwrap().len(), usize::from(conflict));
                assert_eq!(m.uncertain_sends().unwrap().len(), usize::from(!conflict));
                assert!(m.uncertain_sends().unwrap().iter().all(|u| !u.submitted));
                assert_eq!(m.confirm_sent(&job.internet_id), Ok(false), "{about}");
                if conflict {
                    assert_eq!(m.cancel("d"), Ok(d.clone()));
                    assert_eq!(troubles(&m), ["conflict"]);
                    continue;
                }
                // The Sent feed was only a little late. Exchange has given it another Message-ID.
                let wire = if p == Provider::Graph {
                    "new@paper.example"
                } else {
                    &mid
                };
                receive(&mut m, sent(p, wire, &d));
                assert!(waiting(&m).is_empty(), "{about}");
                assert_eq!(m.draft("d").unwrap(), None);
                assert!(m.claim_draft(99_999).unwrap().is_none(), "nothing is left");
            }
        }
    }

    #[test]
    fn recovering_an_older_mailbox_without_copy_references_still_requires_review() {
        for p in BOTH {
            let (mut m, d, mid) = synced(p);
            let copy = m.recover_draft(d.clone(), ME, 116).unwrap();
            m.queue(&d, 120).unwrap();
            let lost = m.claim(130).unwrap().unwrap();
            m.settle(&lost, SendOutcome::Missing).unwrap();
            m.abandon("d", &lost.internet_id, true).unwrap();
            m.discard("d").unwrap();
            // Older versions saved attempts and draft lineage, but no lookup details.
            m.db.execute("DELETE FROM draft_copy_refs", []).unwrap();
            reopen(&m);
            m.queue(&copy, 140).unwrap();
            let replacement = m.claim(150).unwrap().unwrap();
            let candidate = replacement
                .missing_copies
                .iter()
                .find(|c| c.internet_id == mid)
                .unwrap();
            assert!(candidate.check_source);
            assert!(candidate.item.is_none());
            m.hold_missing_source(&replacement, &mid, 151).unwrap();
            reopen(&m);
            assert!(!m.may_submit(&replacement, 152).unwrap());
            let open = m.uncertain_sends().unwrap();
            assert_eq!(open.len(), 1);
            assert!(!open[0].submitted);
            assert_eq!(open[0].internet_id, replacement.internet_id);
        }
    }

    #[test]
    fn an_attempt_before_the_look_still_counts_as_one() {
        let (mut m, d, _) = synced(Provider::Graph);
        m.queue(&d, 120).unwrap();
        let lost = m.claim(130).unwrap().unwrap();
        m.settle(&lost, SendOutcome::Retry { at: 200 }).unwrap();
        let job = m.claim(200).unwrap().unwrap();
        m.settle(&job, SendOutcome::Missing).unwrap();
        let open = m.uncertain_sends().unwrap().remove(0);
        assert_eq!((open.submitted, open.attempted_at), (true, 130));
        // The Message-ID stays, in case that one did get through.
        m.abandon("d", &open.internet_id, true).unwrap();
        queue_after_missing_review(&mut m, &d, 300);
        let again = m.claim(310).unwrap().unwrap();
        assert_eq!(again.internet_id, lost.internet_id);
    }

    #[test]
    fn what_is_found_out_during_a_request_counts_afterwards() {
        for p in BOTH {
            for (text, held) in [("one", false), ("their text", true)] {
                for (outcome, left) in [
                    (SendOutcome::Retry { at: 0 }, "uncertain"),
                    (SendOutcome::Unknown, "uncertain"),
                    (SendOutcome::Failed, "failed"),
                ] {
                    let about = format!("{p:?}, {text}, {outcome:?}");
                    let (mut m, d, mid) = synced(p);
                    m.queue(&d, 120).unwrap();
                    let job = m.claim(130).unwrap().unwrap();
                    // A search shows the Sent message.
                    receive(&mut m, sent(p, &mid, &edited(&d, text)));
                    let result = m.settle(&job, outcome);
                    if !held {
                        assert_eq!(result, Err(Error::Conflict), "it is settled, {about}");
                        assert!(waiting(&m).is_empty(), "{about}");
                        continue;
                    }
                    result.unwrap();
                    if p == Provider::Gmail && left == "uncertain" {
                        // There the draft itself may be left. The next look tells.
                        let next = m.claim(99_999).unwrap();
                        assert!(next.is_none_or(|j| j.copy.is_some()), "{about}");
                        continue;
                    }
                    assert_eq!(waiting(&m), [left], "{about}");
                    assert!(m.claim(99_999).unwrap().is_none(), "{about}");
                }
            }
        }
    }

    #[test]
    fn a_copy_that_was_never_confirmed_can_be_sent_too() {
        for text in ["one", "their text"] {
            for given_up in [false, true] {
                let about = format!("{text}, given up {given_up}");
                let mut m = mailbox();
                let d = first();
                compose(&m, &d);
                let upload = m.claim_draft(110).unwrap().unwrap();
                m.settle_draft(&upload, DraftOutcome::Unknown, 110).unwrap();
                if given_up {
                    let lookup = m.claim_draft(5000).unwrap().unwrap();
                    m.settle_draft(&lookup, DraftOutcome::Missing, 5000)
                        .unwrap();
                    queue_after_missing_review(&mut m, &d, 5001);
                } else {
                    m.queue(&d, 5001).unwrap();
                }
                let mid = upload.delivery.internet_id;
                receive(&mut m, sent(Provider::Gmail, &mid, &edited(&d, text)));
                assert!(m.claim(99_999).unwrap().is_none(), "{about}");
                let left = if text == "one" { 0 } else { 1 };
                assert_eq!(waiting(&m), vec!["uncertain"; left], "{about}");
                assert_eq!(m.earlier_sends().unwrap().len(), left, "{about}");
                // It was found, so nobody has to look for it any longer.
                assert!(m.claim_draft(99_999).unwrap().is_none(), "{about}");
            }
        }
    }

    #[test]
    fn it_can_send_the_old_copy_after_there_is_a_new_one() {
        let (mut m, d, old) = synced(Provider::Gmail);
        suspect(&mut m, &old, 2);
        let job = m.claim_draft(200).unwrap().unwrap();
        m.settle_draft(&job, DraftOutcome::Missing, 200).unwrap();
        m.retry_draft("d").unwrap();
        let job = m.claim_draft(210).unwrap().unwrap();
        assert_ne!(job.delivery.internet_id, old);
        let second = reference(Provider::Gmail, 5);
        m.settle_draft(&job, DraftOutcome::Saved(&second), 211)
            .unwrap();
        queue_after_missing_review(&mut m, &d, 220);
        receive(&mut m, sent(Provider::Gmail, &old, &d));
        assert!(waiting(&m).is_empty() && m.draft("d").unwrap().is_none());
        // The new copy is a leftover now.
        let cleanup = m.claim_draft(300).unwrap().unwrap();
        assert!(cleanup.discard && cleanup.remote == Some(second));
    }

    #[test]
    fn proof_is_preferred_to_an_attempt_that_was_given_up() {
        let (mut m, d, mid) = synced(Provider::Gmail);
        m.queue(&d, 120).unwrap();
        let job = m.claim(130).unwrap().unwrap();
        m.settle(&job, SendOutcome::Unknown).unwrap();
        m.abandon("d", &job.internet_id, true).unwrap();
        receive(&mut m, sent(Provider::Gmail, &mid, &d));
        // Both are about exactly this text, but only one of them is known to have gone out.
        assert_eq!(m.queue(&d, 200).unwrap().state, "submitted");
        assert!(m.claim(99_999).unwrap().is_none());
    }

    #[test]
    fn a_draft_conflict_after_pickup_stops_only_an_unauthorized_send() {
        for p in BOTH {
            for authorized in [false, true] {
                let (mut m, mut d, mid) = synced(p);
                let old = m.queue(&d, 120).unwrap();
                let moved = m.reschedule_send("d", &old.ticket, 150, 121).unwrap();
                d.send_at = Some(150);
                let job = m.claim(150).unwrap().unwrap();
                assert_eq!(
                    m.cancel_if_current("d", Some(&moved.ticket), None),
                    Err(Error::Uncertain)
                );
                assert!(m.reschedule_send("d", &moved.ticket, 200, 151).is_err());
                if authorized {
                    assert!(m.may_submit(&job, 152).unwrap());
                }
                suspect(&mut m, &mid, 2);
                let check = m.claim_draft(153).unwrap().unwrap();
                m.settle_draft(&check, DraftOutcome::Conflict, 154).unwrap();
                assert!(!m.may_submit(&job, 155).unwrap());
                reopen(&m);
                assert!(m.claim(200).unwrap().is_none());
                if authorized {
                    assert_eq!(waiting(&m), ["uncertain"]);
                    assert_eq!(m.cancel("d"), Err(Error::Uncertain));
                    assert!(m.confirm_sent(&job.internet_id).unwrap());
                    assert!(m.outbox().unwrap().is_empty());
                    continue;
                }
                assert_eq!(waiting(&m), ["failed"]);
                assert!(!m.confirm_sent(&job.internet_id).unwrap());
                assert_eq!(
                    m.cancel_if_current("d", Some(&old.ticket), None),
                    Err(Error::Conflict)
                );
                let back = m.cancel_if_current("d", Some(&moved.ticket), None).unwrap();
                assert_eq!(back, d);
                m.keep_local("d").unwrap();
                let edit = edited(&back, "new text");
                m.save(&edit, 201).unwrap();
                reopen(&m);
                assert_eq!(m.drafts().unwrap(), [edit]);
                assert!(!m.may_submit(&job, 202).unwrap());
                assert!(m.claim(9999).unwrap().is_none());
            }
        }
    }

    #[test]
    fn a_conflict_that_an_older_build_left_in_the_queue_does_not_go_out() {
        let (mut m, d, _) = synced(Provider::Gmail);
        m.queue(&d, 120).unwrap();
        m.db.execute("UPDATE drafts SET conflict=4", []).unwrap();
        reopen(&m);
        assert_eq!(waiting(&m), ["failed"]);
        assert!(m.claim(99_999).unwrap().is_none());
        assert_eq!(m.cancel("d"), Ok(d.clone()));
        assert_eq!(m.keep_local("d"), Ok(d));
    }
}

mod send_claims {
    use super::*;

    fn queued(m: &mut Mailbox, d: &Draft) -> Delivery {
        compose(m, d);
        m.queue(d, 100).unwrap();
        m.claim(110).unwrap().unwrap()
    }

    #[test]
    fn delivery_wakeup_follows_the_next_eligible_ticket() {
        let mut m = mailbox();
        assert_eq!(m.next_send_at().unwrap(), None);
        for id in ["a", "b"] {
            let d = draft(id, id);
            compose(&m, &d);
            m.queue(&d, 100).unwrap();
        }
        assert_eq!(m.next_send_at().unwrap(), Some(110));
        let first = m.claim(110).unwrap().unwrap();
        m.settle(&first, SendOutcome::Retry { at: 220 }).unwrap();
        assert_eq!(m.next_send_at().unwrap(), Some(110));
        let other = m.claim(110).unwrap().unwrap();
        assert_ne!(first.internet_id, other.internet_id);
        assert_eq!(m.next_send_at().unwrap(), Some(220));
        m.settle(&other, SendOutcome::Unknown).unwrap();
        reopen(&m);
        assert_eq!(m.next_send_at().unwrap(), Some(220));
        assert!(m.claim(219).unwrap().is_none());
        let retry = m.claim(220).unwrap().unwrap();
        assert_eq!(retry.internet_id, first.internet_id);
        m.settle(&retry, SendOutcome::Submitted).unwrap();
        assert_eq!(m.next_send_at().unwrap(), None);
    }

    #[test]
    fn an_expired_preflight_yields_the_schedule_only_to_a_fresh_claim() {
        for swept in [false, true] {
            let mut m = mailbox();
            let mut d = draft("d", "one");
            d.send_at = Some(110);
            let slow = queued(&mut m, &d);
            let now = 111 + LEASE;
            if swept {
                assert!(m.claim(now).unwrap().is_none());
            }
            assert!(!m.may_submit(&slow, now).unwrap());
            assert_eq!(m.outbox().unwrap()[0].state, "queued");
            assert_eq!(m.settle(&slow, SendOutcome::Failed), Err(Error::Conflict));
            let next = m.claim(now).unwrap().unwrap();
            assert_eq!(next.internet_id, slow.internet_id);
            assert_eq!(next.previous_attempt(), None);
            assert!(!m.may_submit(&slow, now + 1).unwrap());
            assert!(m.may_submit(&next, now + 1).unwrap());
            m.settle(&next, SendOutcome::Submitted).unwrap();
            assert!(m.claim(9999).unwrap().is_none());
        }
    }

    #[test]
    fn a_clock_correction_after_a_lease_sweep_keeps_preflight_retryable() {
        let mut m = mailbox();
        let slow = queued(&mut m, &draft("d", "one"));
        assert!(m.claim(111 + LEASE).unwrap().is_none());
        assert!(!m.may_submit(&slow, 110 + LEASE).unwrap());
        assert_eq!(m.outbox().unwrap()[0].state, "queued");
        let fresh = m.claim(111 + LEASE).unwrap().unwrap();
        assert!(!m.may_submit(&slow, 112 + LEASE).unwrap());
        assert!(m.may_submit(&fresh, 112 + LEASE).unwrap());
    }

    #[test]
    fn a_preflight_page_returning_late_saves_its_progress_with_the_retry() {
        let mut m = mailbox();
        let job = queued(&mut m, &draft("d", "one"));
        let checked = spoke_model::SentProgress {
            checked: vec!["page-one".into()],
            unresolved: vec!["look-again".into()],
        };
        let now = 111 + LEASE;
        m.continue_preflight(&job, &job.internet_id, &checked, now)
            .unwrap();
        reopen(&m);
        assert!(m.claim(now + 14).unwrap().is_none());
        let next = m.claim(now + 15).unwrap().unwrap();
        assert_eq!(next.checked_for(&job.internet_id), Some(&checked));
        assert!(!m.may_submit(&job, now + 16).unwrap());
        assert!(m.may_submit(&next, now + 16).unwrap());
    }

    #[test]
    fn expiry_cannot_requeue_a_send_already_cleared_for_submission() {
        let mut m = mailbox();
        let job = queued(&mut m, &draft("d", "one"));
        assert!(m.may_submit(&job, 110 + LEASE).unwrap());
        assert!(!m.may_submit(&job, 111 + LEASE).unwrap());
        assert!(m.claim(111 + LEASE).unwrap().is_none());
        assert!(!m.may_submit(&job, 112 + LEASE).unwrap());
        assert_eq!(m.uncertain_sends().unwrap()[0].attempted_at, 110);
        assert!(m.claim(9999).unwrap().is_none());
        m.settle(&job, SendOutcome::Submitted).unwrap();
        assert!(m.outbox().unwrap().is_empty());
    }

    #[test]
    fn a_withdrawn_expired_claim_cannot_revive_its_schedule() {
        let mut m = mailbox();
        let job = queued(&mut m, &draft("d", "one"));
        assert!(m.claim(111 + LEASE).unwrap().is_none());
        m.abandon("d", &job.internet_id, true).unwrap();
        assert!(!m.may_submit(&job, 112 + LEASE).unwrap());
        assert!(m.outbox().unwrap().is_empty());
        assert!(m.claim(9999).unwrap().is_none());
    }

    #[test]
    fn reports_count_only_while_the_claim_does() {
        let mut m = mailbox();
        let slow = queued(&mut m, &draft("d", "one"));
        assert!(m.claim(110 + LEASE).unwrap().is_none());
        assert_eq!(m.outbox().unwrap()[0].state, "sending");
        assert!(m.claim(111 + LEASE).unwrap().is_none(), "sent twice");
        assert_eq!(m.outbox().unwrap()[0].state, "uncertain");
        // Nobody has decided yet, and its owner still knows better.
        m.settle(&slow, SendOutcome::Retry { at: 2000 }).unwrap();
        assert!(m.claim(1999).unwrap().is_none());
        let next = m.claim(2000).unwrap().unwrap();
        assert_eq!(next.internet_id, slow.internet_id);
        for outcome in [
            SendOutcome::Failed,
            SendOutcome::Unknown,
            SendOutcome::Retry { at: 0 },
        ] {
            assert_eq!(m.settle(&slow, outcome), Err(Error::Conflict));
        }
        assert_eq!(m.outbox().unwrap()[0].state, "sending");
        // Proof counts whoever brings it, and nothing that comes later undoes it.
        m.settle(&slow, SendOutcome::Submitted).unwrap();
        m.settle(&next, SendOutcome::Failed).unwrap();
        assert!(m.outbox().unwrap().is_empty());
        assert!(m.claim(9999).unwrap().is_none());
    }

    #[test]
    fn after_reopening_only_proof_is_accepted() {
        let mut m = mailbox();
        let lost = queued(&mut m, &draft("d", "one"));
        reopen(&m);
        assert_eq!(m.uncertain_sends().unwrap()[0].attempted_at, 110);
        // Its owner is gone, so a report cannot come from it.
        for outcome in [
            SendOutcome::Retry { at: 0 },
            SendOutcome::Failed,
            SendOutcome::Unknown,
        ] {
            assert_eq!(m.settle(&lost, outcome), Err(Error::Conflict));
        }
        assert_eq!(m.uncertain_sends().unwrap().len(), 1);
        assert!(m.claim(99_999).unwrap().is_none());
        assert_eq!(m.confirm_sent(&lost.internet_id), Ok(true));
        assert!(m.outbox().unwrap().is_empty());
    }

    #[test]
    fn an_interrupted_sample_send_goes_again() {
        let mut m = over(Connection::open_in_memory().unwrap(), true);
        let lost = queued(&mut m, &draft("d", "one"));
        reopen(&m);
        assert_eq!(m.outbox().unwrap()[0].state, "queued");
        let again = m.claim(120).unwrap().unwrap();
        assert_eq!(again.internet_id, lost.internet_id);
        // The same without a restart.
        let again = m.claim(121 + LEASE).unwrap().unwrap();
        m.settle(&again, SendOutcome::Submitted).unwrap();
        assert!(m.outbox().unwrap().is_empty());
        assert!(m.claim_draft(9999).unwrap().is_none());
    }

    #[test]
    fn one_slow_message_does_not_hold_up_the_others() {
        let mut m = mailbox();
        let first = queued(&mut m, &draft("a", "one"));
        m.settle(&first, SendOutcome::Retry { at: 500 }).unwrap();
        let second = queued(&mut m, &draft("b", "two"));
        assert_eq!(second.draft.id, "b");
        m.settle(&second, SendOutcome::Failed).unwrap();
        assert!(m.claim(499).unwrap().is_none());
        assert_eq!(m.claim(500).unwrap().unwrap().draft.id, "a");
        // A refused message can be taken back and changed.
        let back = m.cancel("b").unwrap();
        m.save(&edited(&back, "better"), 600).unwrap();
    }
}

mod atomicity {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    /// Refuses the commit first, as a full disk or a crash would, and that must change nothing.
    /// Then does it, in exactly one transaction.
    fn once<T>(m: &mut Mailbox, act: impl Fn(&mut Mailbox) -> Result<T>) -> T {
        let before = dump(&m.db);
        m.db.commit_hook(Some(|| true)).unwrap();
        assert_eq!(act(m).err(), Some(Error::Storage));
        assert_eq!(dump(&m.db), before);
        let commits = Arc::new(AtomicU32::new(0));
        let counter = commits.clone();
        let count = move || {
            counter.fetch_add(1, Ordering::Relaxed);
            false
        };
        m.db.commit_hook(Some(count)).unwrap();
        let result = act(m).unwrap();
        m.db.commit_hook(None::<fn() -> bool>).unwrap();
        assert_eq!(commits.load(Ordering::Relaxed), 1);
        result
    }

    #[test]
    fn every_operation_happens_completely_or_not_at_all() {
        let mut m = mailbox();
        let first = Draft {
            remind_at: Some(5000),
            ..draft("d", "one")
        };
        once(&mut m, |m| m.origin(&first, ME, None, 100));
        once(&mut m, |m| m.save(&first, 100));
        let upload = once(&mut m, |m| m.claim_draft(110)).unwrap();
        once(&mut m, |m| {
            m.settle_draft(&upload, DraftOutcome::Saved("r"), 111)
        });
        once(&mut m, |m| m.queue(&first, 120));
        let lost = once(&mut m, |m| m.claim(130)).unwrap();
        // Recovery itself may be interrupted as well.
        once(&mut m, |m| migrate_and_recover(&m.db, &m.account));
        let mid = lost.internet_id.as_str();
        assert_eq!(m.uncertain_sends().unwrap()[0].internet_id, mid);
        once(&mut m, |m| m.abandon("d", mid, true));

        let second = edited(&first, "two");
        once(&mut m, |m| m.save(&second, 140));
        let upload = once(&mut m, |m| m.claim_draft(150)).unwrap();
        once(&mut m, |m| {
            m.settle_draft(&upload, DraftOutcome::Conflict, 151)
        });
        once(&mut m, |m| m.keep_local("d"));
        let upload = once(&mut m, |m| m.claim_draft(160)).unwrap();
        once(&mut m, |m| {
            m.settle_draft(&upload, DraftOutcome::Unknown, 161)
        });
        once(&mut m, |m| m.retry_draft("d"));
        once(&mut m, |m| m.queue(&second, 170));
        once(&mut m, |m| m.cancel("d"));
        once(&mut m, |m| m.queue(&second, 180));
        let send = once(&mut m, |m| m.claim(190)).unwrap();
        once(&mut m, |m| m.confirm_sent(mid));
        once(&mut m, |m| m.settle(&send, SendOutcome::Submitted));
        assert!(m.outbox().unwrap().is_empty());
        assert_eq!(state(&m, "d").as_deref(), Some("active"));
        let reply = Page {
            messages: vec![Message {
                account_id: "work".into(),
                id: "reply".into(),
                thread_id: "t".into(),
                internet_id: "reply@paper.example".into(),
                from: MAYA.into(),
                in_reply_to: send.internet_id.clone(),
                folder: "inbox".into(),
                at: 200,
                ..Message::default()
            }],
            ..Page::default()
        };
        once(&mut m, |m| m.apply(&reply, None));
        assert_eq!(state(&m, "d").as_deref(), Some("answered"));
        let cleanup = once(&mut m, |m| m.claim_draft(5000)).unwrap();
        assert!(cleanup.discard);
        once(&mut m, |m| {
            m.settle_draft(&cleanup, DraftOutcome::Removed, 5001)
        });

        // A first upload that never turns up.
        compose(&m, &draft("e", "three"));
        let upload = once(&mut m, |m| m.claim_draft(5010)).unwrap();
        once(&mut m, |m| {
            m.settle_draft(&upload, DraftOutcome::Unknown, 5011)
        });
        let lookup = once(&mut m, |m| m.claim_draft(9000)).unwrap();
        once(&mut m, |m| {
            m.settle_draft(&lookup, DraftOutcome::Missing, 9001)
        });
        once(&mut m, |m| m.retry_draft("e"));
        once(&mut m, |m| m.discard("e"));
        let lookup = once(&mut m, |m| m.claim_draft(9010)).unwrap();
        assert_eq!(lookup.delivery.internet_id, upload.delivery.internet_id);
        once(&mut m, |m| {
            m.settle_draft(&lookup, DraftOutcome::Missing, 9011)
        });
        assert!(m.drafts().unwrap().is_empty());
    }
}

#[test]
fn interrupted_recovery_rolls_back_and_a_discard_forgets_the_stamp() {
    let mut m = mailbox();
    let original = draft("local-source", "Hello");
    compose(&m, &original);
    let intent = "1c88f9582a1844c394f7ffe690d72eb5";
    let recover = |m: &Mailbox| m.recover_draft_once(original.clone(), ME, 107, Some(intent));
    let before = dump(&m.db);
    m.db.execute_batch(
        "CREATE TEMP TRIGGER reject_recovery BEFORE INSERT ON draft_recoveries
        BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    assert!(recover(&m).is_err());
    assert_eq!(before, dump(&m.db));
    m.db.execute_batch("DROP TRIGGER reject_recovery;").unwrap();
    let copy = recover(&m).unwrap();
    assert_eq!(recover(&m).unwrap(), copy);
    m.discard(&copy.id).unwrap();
    let scrubbed: bool =
        m.db.query_row(
            "SELECT stamp IS NULL FROM draft_recoveries WHERE request=?1",
            [intent],
            |r| r.get(0),
        )
        .unwrap();
    assert!(scrubbed);
    assert!(matches!(recover(&m), Err(Error::Conflict)));
}

#[test]
fn a_pending_provider_deletion_or_edit_scrubs_the_recovery_receipt() {
    for discard in [true, false] {
        let mut m = mailbox();
        let original = draft("source", "My original");
        compose(&m, &original);
        let intent = "0123456789abcdef0123456789abcdef";
        let recover = |m: &Mailbox| m.recover_draft_once(original.clone(), ME, 107, Some(intent));
        let mut copy = recover(&m).unwrap();
        let receipt = |m: &Mailbox| {
            m.db.query_row(
                "SELECT d.conflict,r.stamp IS NULL FROM draft_recoveries r
                 JOIN drafts d ON d.id=r.copy WHERE request=?1",
                [intent],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )
            .unwrap()
        };
        assert_eq!(receipt(&m), (0, false));
        if discard {
            m.db.execute(
                "UPDATE drafts SET remote=?1,synced=revision WHERE id=?2",
                params![r#"{"id":"server-copy","revision":"2"}"#, copy.id],
            )
            .unwrap();
            m.discard(&copy.id).unwrap();
            assert_eq!(receipt(&m), (3, true));
        } else {
            copy.revision += 1;
            copy.body = "A new edit".into();
            m.save(&copy, 108).unwrap();
            assert_eq!(receipt(&m), (0, true));
        }
        assert!(matches!(recover(&m), Err(Error::Conflict)));
    }
}

#[test]
fn footer_follows_mailbox_until_disabled_for_a_draft() {
    let mut m = mailbox();
    let d = draft("receipt", "Please confirm.");
    compose(&m, &d);
    let mut choice = m.tracking_settings(Some(&d.id)).unwrap();
    choice.receipt = true;
    m.choose_tracking(&d.id, &choice).unwrap();
    let mut defaults = m.tracking_settings(None).unwrap();
    defaults.spoke_footer = false;
    m.configure_tracking(&defaults).unwrap();
    let inherited = m.tracking_settings(Some(&d.id)).unwrap();
    assert!(inherited.receipt && !inherited.spoke_footer);
    m.choose_tracking(&d.id, &inherited).unwrap();
    defaults.spoke_footer = true;
    m.configure_tracking(&defaults).unwrap();
    let explicit = m.tracking_settings(Some(&d.id)).unwrap();
    assert!(explicit.receipt && !explicit.spoke_footer);
    m.discard(&d.id).unwrap();
    reopen(&m);
    // Save a detached copy after a second editor deleted the source.
    let recovered = m.recover_draft(d, ME, 131).unwrap();
    let saved = m.tracking_settings(Some(&recovered.id)).unwrap();
    assert!(!saved.pixel && !saved.receipt && !saved.spoke_footer);
}

#[test]
fn footer_switched_back_on_is_an_explicit_choice() {
    let mut m = mailbox();
    let d = draft("intent", "One message.");
    compose(&m, &d);
    let mut choice = m.tracking_settings(None).unwrap();
    for enabled in [false, true] {
        choice.spoke_footer = enabled;
        m.choose_tracking(&d.id, &choice).unwrap();
    }
    choice.spoke_footer = false;
    m.configure_tracking(&choice).unwrap();
    assert!(m.tracking_settings(Some(&d.id)).unwrap().spoke_footer);
    assert!(!m.tracking_settings(None).unwrap().spoke_footer);
}

#[test]
fn footer_opt_out_survives_detaching_without_restoring_receipts() {
    let mut m = mailbox();
    let d = draft("detached", "Save my edits.");
    compose(&m, &d);
    let mut choice = m.tracking_settings(Some(&d.id)).unwrap();
    choice.spoke_footer = false;
    choice.receipt = true;
    m.choose_tracking(&d.id, &choice).unwrap();
    m.discard(&d.id).unwrap();
    reopen(&m);
    let copy = m.recover_draft(d, ME, 125).unwrap();
    let result = m.tracking_settings(Some(&copy.id)).unwrap();
    assert!(!result.spoke_footer && !result.pixel && !result.receipt);
}

#[test]
fn footer_only_draft_override_survives_discard_and_undo_in_both_directions() {
    for requested in [true, false] {
        let mut m = mailbox();
        let d = draft("discard", "Keep this setting.");
        let mut defaults = m.tracking_settings(None).unwrap();
        defaults.spoke_footer = !requested;
        m.configure_tracking(&defaults).unwrap();
        compose(&m, &d);
        let mut choice = m.tracking_settings(Some(&d.id)).unwrap();
        choice.spoke_footer = requested;
        m.choose_tracking(&d.id, &choice).unwrap();
        m.discard(&d.id).unwrap();
        reopen(&m);
        let copy = m
            .recover_with_options(
                d,
                ME,
                118,
                Some("98765432101234567890123456789012"),
                None,
                true,
            )
            .unwrap();
        let restored = m.tracking_settings(Some(&copy.id)).unwrap();
        assert_eq!(restored.spoke_footer, requested);
        assert!(!restored.pixel && !restored.receipt);
    }
}

#[test]
fn discard_permissions_expire_and_rollback_with_the_draft() {
    for age in [0, 86_401, -3_600] {
        let mut m = mailbox();
        let draft = draft("edited", "A draft, never queued");
        compose(&m, &draft);
        let selected = tracking::Settings {
            origin: Some("https://images.example.org".to_owned()),
            pixel: true,
            receipt: true,
            spoke_footer: false,
        };
        m.configure_tracking(&selected).unwrap();
        let choice: tracking::RestoreDelivery = serde_json::from_value(serde_json::json!({
            "origin": selected.origin, "accountId": "work", "sample": false,
            "pixel": true, "receipt": true
        }))
        .unwrap();
        m.discard(&draft.id).unwrap();
        let delivery_count = |m: &Mailbox| {
            m.db.query_row("SELECT count(*) FROM discard_delivery", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(delivery_count(&m), 1);
        m.db.execute(
            "UPDATE discard_delivery SET discarded_at=unixepoch()-?1",
            [age],
        )
        .unwrap();
        let recover = |key: &str| {
            m.recover_with_options(draft.clone(), ME, 107, Some(key), Some(&choice), false)
        };
        let key = "11111111111111111111111111111111";
        m.db.execute_batch(
            "CREATE TEMP TRIGGER interrupt_undo BEFORE INSERT ON draft_recoveries
             BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
        )
        .unwrap();
        assert!(recover(key).is_err());
        assert_eq!(delivery_count(&m), 1);
        assert!(m.drafts().unwrap().is_empty());
        m.db.execute_batch("DROP TRIGGER interrupt_undo;").unwrap();
        let copy = recover(key).unwrap();
        let result = m.tracking_settings(Some(&copy.id)).unwrap();
        assert_eq!((result.pixel, result.receipt), (age == 0, age == 0));
        // Check before reopen. Startup cleanup would otherwise hide an
        // unconsumed permission after the system clock moved backwards.
        assert_eq!(delivery_count(&m), 0, "age {age}");
        reopen(&m);
        assert_eq!(delivery_count(&m), 0);
        assert_eq!(recover(key).unwrap(), copy);
        // The first completed Undo consumed the right to restore these
        // options. Another local editor cannot turn them on with a new id.
        let other = recover("22222222222222222222222222222222").unwrap();
        let result = m.tracking_settings(Some(&other.id)).unwrap();
        assert!(!result.pixel && !result.receipt);
    }
}

fn discarded_reply() -> (Mailbox, Draft, Message) {
    let mut m = mailbox();
    m.db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let parent = Message {
        account_id: "work".into(),
        id: "p1".into(),
        thread_id: "quote".into(),
        internet_id: "original@paper.example".into(),
        at: 90,
        from: MAYA.into(),
        to: vec![ME.into()],
        body: "Original quote".into(),
        folder: "inbox".into(),
        ..Message::default()
    };
    receive(&mut m, parent.clone());
    let mut d = draft("discarded", "Hold this price.");
    d.thread_id = Some(parent.thread_id.clone());
    d.send_at = Some(1_000);
    d.remind_at = Some(2_000);
    m.start_reply(&d, ME, &parent, true, false, 100).unwrap();
    m.save(&d, 101).unwrap();
    m.discard(&d.id).unwrap();
    (m, d, parent)
}

#[test]
fn undo_discard_never_guesses_a_missing_or_replaced_reply_parent() {
    for change in [
        "removed",
        "reused",
        "new thread",
        "edited",
        "wrong account",
        "draft",
        "expired",
        "future",
    ] {
        let (m, mut d, mut parent) = discarded_reply();
        match change {
            "removed" => {
                m.db.execute("DELETE FROM messages WHERE uid='p1'", [])
                    .unwrap();
            }
            "expired" | "future" => {
                let age = if change == "expired" { 86_401 } else { -3_600 };
                m.db.execute(
                    "UPDATE discard_delivery SET discarded_at=unixepoch()-?1",
                    [age],
                )
                .unwrap();
            }
            _ => {
                match change {
                    "reused" => parent.internet_id = "replacement@paper.example".into(),
                    "new thread" => {
                        parent.thread_id = "unrelated".into();
                        d.thread_id = Some(parent.thread_id.clone());
                    }
                    "edited" => parent.body.push_str(" (withdrawn)"),
                    "wrong account" => parent.account_id = "personal".into(),
                    "draft" => parent.folder = "drafts".into(),
                    _ => unreachable!(),
                }
                m.db.execute(
                    "UPDATE messages SET tid=?1,folder=?2,payload=?3 WHERE uid='p1'",
                    params![parent.thread_id, parent.folder, json(&parent).unwrap()],
                )
                .unwrap();
            }
        }
        let copy = m
            .recover_with_options(
                d.clone(),
                ME,
                107,
                Some("33333333333333333333333333333333"),
                None,
                true,
            )
            .unwrap();
        assert!(copy.thread_id.is_none(), "{change}");
        assert!(m.was_detached_reply(&copy.id).unwrap(), "{change}");
        assert_eq!(copy.body, d.body);
        assert!(copy.send_at.is_none() && copy.remind_at.is_none());
        assert!(m.reply_source("quote", &copy.id).is_err());
        assert_eq!(m.sender(&copy).unwrap(), ME);
        assert!(!m.db.query_row("SELECT EXISTS(SELECT 1 FROM discard_delivery) OR EXISTS(SELECT 1 FROM discard_replies)
            OR EXISTS(SELECT 1 FROM discarded_signatures)
            OR EXISTS(SELECT 1 FROM reply_parents) OR EXISTS(SELECT 1 FROM reply_targets)",[],|r| r.get::<_,bool>(0)).unwrap(),"{change}");
    }
}

#[test]
fn undo_discard_survives_a_move_and_rolls_back_all_reply_metadata_together() {
    let (m, d, mut parent) = discarded_reply();
    parent.id = "moved".into();
    parent.folder = "archive".into();
    parent.starred = true;
    m.db.execute(
        "UPDATE messages SET uid=?1,folder=?2,starred=1,payload=?3 WHERE uid='p1'",
        params![parent.id, parent.folder, json(&parent).unwrap()],
    )
    .unwrap();
    let before = dump(&m.db);
    m.db.execute_batch(
        "CREATE TEMP TRIGGER interrupt_undo BEFORE INSERT ON draft_recoveries
        BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
    )
    .unwrap();
    let recover = |key: &str, sender: &str| {
        m.recover_with_options(d.clone(), sender, 107, Some(key), None, true)
    };
    let first = "33333333333333333333333333333333";
    assert!(recover(first, ME).is_err());
    assert_eq!(dump(&m.db), before);
    m.db.execute_batch("DROP TRIGGER interrupt_undo;").unwrap();
    assert!(matches!(
        recover(first, &m.account.email),
        Err(Error::WrongAccount)
    ));
    assert_eq!(dump(&m.db), before);
    let copy = recover(first, ME).unwrap();
    let (restored, newer) = m.reply_source("quote", &copy.id).unwrap();
    assert_eq!(restored.id, parent.id);
    assert_eq!(newer, 0);
    assert_eq!(recover(first, ME).unwrap(), copy);
    let second = recover("44444444444444444444444444444444", ME).unwrap();
    assert!(second.thread_id.is_none());
    assert_eq!(m.reply_source("quote", &copy.id).unwrap().0.id, parent.id);
    assert!(!m.db.query_row("SELECT EXISTS(SELECT 1 FROM discard_delivery) OR EXISTS(SELECT 1 FROM discard_replies)",[],|r| r.get::<_,bool>(0)).unwrap());
}
