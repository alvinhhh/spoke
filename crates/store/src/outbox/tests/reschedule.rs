use super::*;

#[test]
fn rescheduling_and_reopening_keep_links_and_inline_photos_in_the_correct_revision() {
    use spoke_model::{Attachment, DraftFormat};
    let mut m = mailbox();
    let mut d = draft("poster", "Poster \u{fffc}");
    d.attachments.push(Attachment {
        name: "poster.png".into(),
        mime: "image/png".into(),
        data: "YQ==".into(),
    });
    d.formatting = vec![
        DraftFormat {
            start: 0,
            length: 6,
            link: Some("https://example.test/poster".into()),
            ..Default::default()
        },
        DraftFormat {
            start: 7,
            length: 1,
            image: Some(0),
            ..Default::default()
        },
    ];
    compose(&m, &d);
    let queued = m.queue(&d, 100).unwrap();
    let later = m.reschedule_send(&d.id, &queued.ticket, 200, 101).unwrap();
    reopen(&m);
    d.send_at = Some(200);
    let mut restored = m
        .cancel_if_current(&d.id, Some(&later.ticket), None)
        .unwrap();
    assert_eq!(restored, d);
    restored.formatting[0].link = Some("https://example.test/new".into());
    restored.revision += 1;
    m.queue_if_current(&restored, 105, Some(d.revision), false)
        .unwrap();
    reopen(&m);
    assert!(m.claim(199).unwrap().is_none());
    assert_eq!(m.claim(200).unwrap().unwrap().draft, restored);
}

#[test]
fn moving_a_send_invalidates_old_controls_and_restores_the_same_draft_after_restart() {
    let mut m = mailbox();
    let mut d = draft("d", "Keep this text.");
    d.cc = "cc@example.org".into();
    d.bcc = "hidden@example.org".into();
    d.attachments.push(spoke_model::Attachment {
        name: "quote.txt".into(),
        mime: "text/plain".into(),
        data: "YQ==".into(),
    });
    compose(&m, &d);
    let old = m.queue(&d, 100).unwrap();
    assert_eq!(
        m.reschedule_send("d", &old.ticket, 253_402_300_800, 101),
        Err(Error::Invalid)
    );
    let later = m
        .reschedule_send("d", &old.ticket, 253_402_300_799, 101)
        .unwrap();
    assert_ne!(old.ticket, later.ticket);
    assert_eq!(later.due, 253_402_300_799);
    assert_eq!(m.send_state("d", &old.ticket).unwrap(), "withdrawn");
    assert_eq!(
        m.reschedule_send("d", &old.ticket, 200, 102),
        Err(Error::Conflict)
    );
    assert_eq!(
        m.cancel_if_current("d", Some(&old.ticket), None),
        Err(Error::Conflict)
    );
    let earlier = m.reschedule_send("d", &later.ticket, 112, 102).unwrap();
    assert_ne!(earlier.ticket, later.ticket);
    assert!(!earlier.done_after_send);
    reopen(&m);
    assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&earlier));
    assert!(m.claim(111).unwrap().is_none());
    d.send_at = Some(112);
    assert_eq!(
        m.cancel_if_current("d", Some(&earlier.ticket), None),
        Ok(d.clone())
    );
    reopen(&m);
    assert_eq!(m.drafts().unwrap(), [d]);
    assert!(m.claim(112).unwrap().is_none());
}

#[test]
fn invalid_times_wrong_tickets_and_conflicts_leave_every_row_unchanged() {
    let mut m = mailbox();
    let mut d = draft("d", "one");
    d.remind_at = Some(500);
    compose(&m, &d);
    let q = m.queue(&d, 100).unwrap();
    let before = dump(&m.db);
    for until in [109, 500, 501] {
        assert_eq!(
            m.reschedule_send("d", &q.ticket, until, 100),
            Err(Error::Invalid)
        );
    }
    assert_eq!(
        m.reschedule_send("d", "wrong", 200, 100),
        Err(Error::Conflict)
    );
    assert_eq!(dump(&m.db), before);
    let moved = m.reschedule_send("d", &q.ticket, 499, 100).unwrap();
    m.db.execute("UPDATE drafts SET conflict=4", []).unwrap();
    let before = dump(&m.db);
    assert_eq!(
        m.reschedule_send("d", &moved.ticket, 200, 100),
        Err(Error::Conflict)
    );
    assert_eq!(dump(&m.db), before);
}

#[test]
fn a_live_claim_or_a_settled_send_cannot_be_moved() {
    for outcome in [
        SendOutcome::Unknown,
        SendOutcome::Submitted,
        SendOutcome::Failed,
    ] {
        let mut m = mailbox();
        let d = draft("d", "one");
        compose(&m, &d);
        let q = m.queue(&d, 100).unwrap();
        let job = m.claim(110).unwrap().unwrap();
        let before = dump(&m.db);
        assert!(m.reschedule_send("d", &q.ticket, 200, 111).is_err());
        assert_eq!(dump(&m.db), before);
        m.settle(&job, outcome).unwrap();
        let after = dump(&m.db);
        assert!(m.reschedule_send("d", &q.ticket, 200, 112).is_err());
        assert_eq!(dump(&m.db), after);
        assert!(m.claim(200).unwrap().is_none());
    }
}

#[test]
fn moving_a_retry_keeps_its_backoff_and_submission_history() {
    let mut m = mailbox();
    let d = draft("d", "one");
    compose(&m, &d);
    let q = m.queue(&d, 100).unwrap();
    let first = m.claim(110).unwrap().unwrap();
    m.settle(&first, SendOutcome::Retry { at: 300 }).unwrap();
    m.reschedule_send("d", &q.ticket, 200, 111).unwrap();
    assert!(m.claim(299).unwrap().is_none());
    let retry = m.claim(300).unwrap().unwrap();
    assert_eq!(retry.internet_id, first.internet_id);
    assert_eq!(retry.previous_attempt(), Some(110));
    m.settle(&retry, SendOutcome::Submitted).unwrap();
    assert!(m.claim(999).unwrap().is_none());
}
