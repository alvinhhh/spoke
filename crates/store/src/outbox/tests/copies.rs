use super::*;

#[test]
fn sending_a_recovered_copy_holds_the_scheduled_original_for_review() {
    let mut m = mailbox();
    let mut original = draft("original", "Monday");
    original.send_at = Some(86_400);
    compose(&m, &original);
    let scheduled = m.queue(&original, 100).unwrap();
    let copy = m.recover_draft(original.clone(), ME, 101).unwrap();
    assert_eq!(copy.send_at, None);
    m.queue(&copy, 102).unwrap();
    let job = m.claim(112).unwrap().unwrap();
    assert_eq!(job.draft, copy);
    assert!(m.may_submit(&job, 113).unwrap());
    m.settle(&job, SendOutcome::Submitted).unwrap();

    assert_eq!(
        m.send_state(&original.id, &scheduled.ticket).unwrap(),
        "failed"
    );
    reopen(&m);
    assert!(m.claim(86_400).unwrap().is_none());
    let warnings = m.earlier_sends().unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].draft_id, original.id);
    assert_eq!(warnings[0].internet_id, job.internet_id);
    assert!(warnings[0].unchanged);
    assert_eq!(m.cancel(&original.id).unwrap(), original);
    assert_eq!(m.queue(&original, 86_401), Err(Error::Uncertain));

    let revised = edited(&original, "Tuesday");
    m.queue(&revised, 86_402).unwrap();
    let next = m.claim(86_412).unwrap().unwrap();
    assert_eq!(next.draft, revised);
    assert!(m.may_submit(&next, 86_413).unwrap());
    assert!(!m.earlier_sends().unwrap()[0].unchanged);
}

#[test]
fn delivery_reaches_ancestors_descendants_and_siblings_across_discard() {
    for winner in 0..3 {
        let mut m = mailbox();
        let root = draft("root", "Monday");
        compose(&m, &root);
        let parent = m.recover_draft(root.clone(), ME, 101).unwrap();
        let left = m.recover_draft(parent.clone(), ME, 102).unwrap();
        let right = m.recover_draft(parent.clone(), ME, 103).unwrap();
        m.discard(&parent.id).unwrap();
        reopen(&m);
        let family = [root, left, right];
        for (i, d) in family.iter().enumerate() {
            m.queue(d, if i == winner { 110 } else { 115 }).unwrap();
        }
        let job = m.claim(120).unwrap().unwrap();
        assert_eq!(job.draft, family[winner]);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        let waiting = m.outbox().unwrap();
        assert_eq!(waiting.len(), 2);
        assert!(waiting.iter().all(|o| o.state == "failed"));
        let warnings = m.earlier_sends().unwrap();
        assert_eq!(warnings.len(), 2);
        for pending in waiting {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.draft_id == pending.draft_id && w.unchanged)
            );
        }
        assert!(m.claim(125).unwrap().is_none());
    }
}

#[test]
fn sending_an_edited_copy_leaves_the_original_eligible() {
    let mut m = mailbox();
    let mut original = draft("original", "Monday");
    original.send_at = Some(200);
    compose(&m, &original);
    m.queue(&original, 110).unwrap();
    let mut edit = original.clone();
    edit.cc = "lee@paper.example".into();
    let copy = m.recover_draft(edit, ME, 111).unwrap();
    m.queue(&copy, 112).unwrap();
    let first = m.claim(122).unwrap().unwrap();
    assert_eq!(first.draft, copy);
    m.settle(&first, SendOutcome::Submitted).unwrap();
    let next = m.claim(200).unwrap().unwrap();
    assert_eq!(next.draft, original);
    assert!(m.may_submit(&next, 201).unwrap());
}

#[test]
fn a_live_or_uncertain_copy_does_not_block_an_independent_message() {
    for uncertain in [false, true] {
        let mut m = mailbox();
        let original = draft("original", "Monday");
        compose(&m, &original);
        let copy = m.recover_draft(original.clone(), ME, 101).unwrap();
        let separate = draft("separate", "Monday");
        compose(&m, &separate);
        m.queue(&copy, 102).unwrap();
        let waiting = m.queue(&original, 103).unwrap();
        m.queue(&separate, 104).unwrap();
        let first = m.claim(112).unwrap().unwrap();
        assert!(m.may_submit(&first, 112).unwrap());
        if uncertain {
            m.settle(&first, SendOutcome::Unknown).unwrap();
            reopen(&m);
        }
        let other = m.claim(114).unwrap().unwrap();
        assert_eq!(other.draft, separate);
        assert!(other.earlier_submissions.is_empty());
        assert!(m.may_submit(&other, 114).unwrap());
        m.settle(&other, SendOutcome::Submitted).unwrap();
        assert_eq!(
            m.send_state(&original.id, &waiting.ticket).unwrap(),
            "failed"
        );
        if !uncertain {
            m.settle(&first, SendOutcome::Unknown).unwrap();
        }
        m.abandon(&copy.id, &first.internet_id, true).unwrap();
        m.queue(&copy, 120).unwrap();
        let retry = m.claim(130).unwrap().unwrap();
        assert_eq!(retry.internet_id, first.internet_id);
        assert!(retry.earlier_submissions.is_empty());
        assert!(m.may_submit(&retry, 131).unwrap());
    }
}

#[test]
fn late_sibling_proof_stops_preflight_and_automatic_retry() {
    for preflight in [Some(141), Some(141 + LEASE), None] {
        let mut m = mailbox();
        let root = draft("root", "Monday");
        compose(&m, &root);
        let first = m.recover_draft(root.clone(), ME, 101).unwrap();
        let second = m.recover_draft(root, ME, 102).unwrap();
        m.set("gmailHistory", &"42").unwrap();
        m.queue(&first, 110).unwrap();
        let original = m.claim(120).unwrap().unwrap();
        m.settle(&original, SendOutcome::Unknown).unwrap();
        m.abandon(&first.id, &original.internet_id, true).unwrap();
        m.discard(&first.id).unwrap();
        m.set("gmailHistory", &"99").unwrap();
        let waiting = m.queue(&second, 130).unwrap();
        let job = m.claim(140).unwrap().unwrap();
        assert_eq!(
            job.earlier_submissions,
            [(original.internet_id.clone(), ME.to_owned(), 120)]
        );
        assert_eq!(job.history_before(&original.internet_id), Some("42"));
        assert!(m.confirm_sent(&original.internet_id).unwrap());
        if let Some(now) = preflight {
            assert!(!m.may_submit(&job, now).unwrap());
            assert_eq!(m.send_state(&second.id, &waiting.ticket).unwrap(), "failed");
        } else {
            m.settle(&job, SendOutcome::Retry { at: 150 }).unwrap();
        }
        let now = preflight.unwrap_or(150).max(150);
        assert!(m.claim(now).unwrap().is_none());
        assert_eq!(m.send_state(&second.id, &waiting.ticket).unwrap(), "failed");
        assert_eq!(m.cancel(&second.id).unwrap(), second);
        assert_eq!(m.queue(&second, now + 1), Err(Error::Uncertain));
    }
}

#[test]
fn withdrawing_an_uncertain_copy_cannot_release_an_earlier_schedule() {
    for provider in [
        Provider::Gmail,
        Provider::Graph,
        Provider::Pop3,
        Provider::Imap,
    ] {
        let mut m = mailbox();
        m.account.provider = provider;
        let original = Draft {
            send_at: Some(86_400),
            ..draft("original", "Monday")
        };
        compose(&m, &original);
        let waiting = m.queue(&original, 100).unwrap();
        let copy = m.recover_draft(original.clone(), ME, 101).unwrap();
        m.queue(&copy, 102).unwrap();
        let first = m.claim(112).unwrap().unwrap();
        assert!(m.may_submit(&first, 113).unwrap());
        m.settle(&first, SendOutcome::Unknown).unwrap();
        m.abandon(&copy.id, &first.internet_id, true).unwrap();
        reopen(&m);
        assert!(m.claim(86_400).unwrap().is_none(), "{provider:?}");
        assert_eq!(
            m.send_state(&original.id, &waiting.ticket).unwrap(),
            "failed"
        );
        assert_eq!(m.cancel(&original.id).unwrap(), original);
        let changed = edited(&original, "Tuesday");
        m.queue(&changed, 86_401).unwrap();
        let next = m.claim(86_411).unwrap().unwrap();
        assert_eq!(next.draft, changed);
        assert!(m.may_submit(&next, 86_412).unwrap());
    }
}
