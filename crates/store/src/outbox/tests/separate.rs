use super::*;
use crate::tracking::{SPOKE_ORIGIN, Settings};
use std::collections::BTreeSet;

fn message(m: &Mailbox) -> Draft {
    let mut d = draft("note", "Stop by at 5.");
    d.to = r#""Lee, Ivy" <Ivy@example.org>; Pat@example.net"#.into();
    d.remind_at = Some(900);
    m.new_composition(&d, ME, 100).unwrap();
    m.save(&d, 100).unwrap();
    d
}

fn separate(m: &mut Mailbox, d: &Draft) -> Result<Outbox> {
    m.queue_separately(d, 101, QueueOptions::default(), 2, &Settings::default())
}

#[test]
fn only_new_mail_and_the_exact_confirmed_choices_are_accepted() -> Result<()> {
    let mut m = mailbox();
    let mut d = message(&m);
    assert_eq!(
        m.queue_separately(&d, 101, QueueOptions::default(), 3, &Settings::default()),
        Err(Error::Invalid)
    );
    assert_eq!(
        m.queue_separately(
            &d,
            101,
            QueueOptions::default(),
            2,
            &Settings {
                spoke_footer: false,
                ..Settings::default()
            }
        ),
        Err(Error::DeliveryChanged)
    );
    d.revision += 1;
    d.bcc = MAYA.into();
    assert_eq!(separate(&mut m, &d), Err(Error::Invalid));
    d.cc = std::mem::take(&mut d.bcc);
    assert_eq!(separate(&mut m, &d), Err(Error::Invalid));
    d.cc.clear();
    for invalid in [
        "ivy@example.org, IVY@example.org",
        "a@example.org,b",
        "x@example.org, ",
        "x@example.org",
        "\"No end <a@example.org>, b@example.org",
    ] {
        d.to = invalid.into();
        assert_eq!(separate(&mut m, &d), Err(Error::Invalid));
    }
    d.id = "forward".into();
    d.to = "a@example.org,b@example.org".into();
    compose(&m, &d);
    assert_eq!(separate(&mut m, &d), Err(Error::Invalid));
    assert!(m.outbox()?.is_empty());
    assert_eq!(m.draft("note")?.unwrap().revision, 1);
    Ok(())
}

#[test]
fn original_ticket_undoes_or_reschedules_the_whole_send_before_pickup() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let batch = separate(&mut m, &d)?;
    assert_eq!(batch.separate_count, Some(2));
    assert_eq!(m.outbox()?, vec![batch.clone()]);
    assert_eq!(m.next_send_at()?, Some(111));
    assert!(m.claim(110)?.is_none());
    reopen(&m);
    let rescheduled = m.reschedule_send(&d.id, &batch.ticket, 440, 102)?;
    assert_eq!(rescheduled.separate_count, Some(2));
    assert_eq!(m.send_state(&d.id, &batch.ticket)?, "withdrawn");
    assert!(m.claim(439)?.is_none());
    let back = m.cancel_if_current(&d.id, Some(&rescheduled.ticket), None)?;
    assert_eq!(back.to, d.to);
    assert_eq!(back.send_at, Some(440));
    assert!(m.claim(441)?.is_none());
    // The same draft can be sent normally only after a new, explicit choice.
    assert!(m.was_separate(&back.id)?);
    assert_eq!(m.queue(&back, 442), Err(Error::GroupConfirmationRequired));
    let ordinary = m.queue_with_options(
        &back,
        442,
        QueueOptions {
            expected_revision: Some(back.revision),
            acknowledge_group: true,
            ..QueueOptions::default()
        },
    )?;
    assert!(ordinary.separate_count.is_none());
    let send = m.claim(452)?.unwrap();
    assert!(!send.is_separate());
    assert_eq!(send.draft.to, d.to);
    assert!(m.may_submit(&send, 452)?);
    Ok(())
}

#[test]
fn one_undo_ticket_becomes_distinct_deliveries_and_never_a_group_send() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let prefs = Settings {
        origin: Some(SPOKE_ORIGIN.into()),
        pixel: true,
        receipt: true,
        spoke_footer: false,
    };
    m.configure_tracking(&prefs)?;
    let batch = m.queue_separately(&d, 101, QueueOptions::default(), 2, &prefs)?;
    let interrupted = m.claim(112)?.unwrap();
    assert!(!m.may_submit(&interrupted, 112)?);
    assert_eq!(
        m.settle(&interrupted, SendOutcome::Submitted),
        Err(Error::Invalid)
    );
    assert!(m.cancel(&d.id).is_err());
    reopen(&m);
    let group = m.claim(113)?.unwrap();
    assert!(!m.expand_separate(&interrupted, 113)?);
    assert!(group.is_separate());
    assert!(!m.may_submit(&group, 113)?);
    m.configure_tracking(&Settings {
        pixel: false,
        receipt: false,
        spoke_footer: true,
        ..prefs.clone()
    })?;
    assert!(m.expand_separate(&group, 114)?);
    assert!(!m.expand_separate(&group, 114)?);
    assert!(m.draft(&d.id)?.is_none());
    assert_eq!(m.save(&d, 115), Err(Error::Conflict));
    assert_eq!(m.send_state(&d.id, &batch.ticket)?, "sending");
    assert_eq!(m.outbox()?.len(), 2);
    assert!(m.cancel(&d.id).is_err());
    reopen(&m);
    let mut people = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for i in 0..2 {
        let child = m.claim(116)?.unwrap();
        assert!(!child.is_separate());
        assert_ne!(child.internet_id, group.internet_id);
        assert!(ids.insert(child.internet_id.clone()));
        assert!(people.insert(child.draft.to.clone()));
        assert!(child.draft.cc.is_empty() && child.draft.bcc.is_empty());
        assert_eq!(child.sender, ME);
        assert_eq!(child.draft.remind_at, Some(900));
        assert_eq!(child.draft.body, d.body);
        let choices = m.delivery_settings(&child, 116)?;
        assert!(choices.pixel && choices.receipt && !choices.spoke_footer);
        assert!(m.may_submit(&child, 116)?);
        m.settle(&child, SendOutcome::Submitted)?;
        assert_eq!(
            m.send_state(&d.id, &batch.ticket)?,
            if i == 0 { "sending" } else { "submitted" }
        );
    }
    assert_eq!(people, d.to.split("; ").map(String::from).collect());
    assert!(m.claim(117)?.is_none());
    assert_eq!(
        m.db.query_row("SELECT count(*) FROM reminders WHERE due=900", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    Ok(())
}

#[test]
fn rollback_of_the_second_copy_leaves_one_recoverable_ticket() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    separate(&mut m, &d)?;
    let parent = m.claim(112)?.unwrap();
    m.db.execute_batch(
        "CREATE TEMP TRIGGER disk_full BEFORE INSERT ON separate_copies
        WHEN EXISTS(SELECT 1 FROM separate_copies) BEGIN SELECT RAISE(ABORT,'disk full'); END;",
    )?;
    assert_eq!(m.expand_separate(&parent, 112), Err(Error::Storage));
    assert_eq!(m.outbox()?.len(), 1);
    assert_eq!(m.outbox()?[0].draft_id, d.id);
    m.db.execute_batch("DROP TRIGGER disk_full")?;
    reopen(&m);
    let retry = m.claim(113)?.unwrap();
    assert!(m.expand_separate(&retry, 113)?);
    assert_eq!(m.outbox()?.len(), 2);
    Ok(())
}

#[test]
fn lost_response_on_one_copy_cannot_repeat_or_block_the_other() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let batch = separate(&mut m, &d)?;
    let job = m.claim(112)?.unwrap();
    assert!(m.expand_separate(&job, 112)?);
    let first = m.claim(113)?.unwrap();
    assert!(m.may_submit(&first, 113)?);
    m.settle(&first, SendOutcome::Unknown)?;
    reopen(&m);
    let second = m.claim(114)?.unwrap();
    assert_ne!(first.draft.to, second.draft.to);
    m.settle(&second, SendOutcome::Retry { at: 115 })?;
    let retry = m.claim(115)?.unwrap();
    assert_eq!(second.internet_id, retry.internet_id);
    m.settle(&retry, SendOutcome::Submitted)?;
    assert_eq!(m.send_state(&d.id, &batch.ticket)?, "uncertain");
    assert!(m.claim(9999)?.is_none());
    assert_eq!(m.outbox()?.len(), 1);
    Ok(())
}

#[test]
fn recorded_provider_removal_survives_sleep_and_a_restart_before_expansion() -> Result<()> {
    for restart in [false, true] {
        let mut m = mailbox();
        let d = message(&m);
        let remote = m.claim_draft(105)?.unwrap();
        m.settle_draft(&remote, DraftOutcome::Saved("r"), 106)?;
        let batch =
            m.queue_separately(&d, 107, QueueOptions::default(), 2, &Settings::default())?;
        let mut original = m.claim(117)?.unwrap();
        assert!(original.copy.is_some());
        assert!(!m.expand_separate(&original, 117)?);
        assert!(m.may_separate(&original, 118)?);
        assert!(m.confirm_separate_removal(&mut original)?);
        if restart {
            reopen(&m);
        } else {
            assert!(!m.expand_separate(&original, 117 + LEASE + 1)?);
        }
        let after = m.claim(117 + LEASE + 2)?.unwrap();
        assert!(after.copy.is_none());
        assert!(m.expand_separate(&after, 117 + LEASE + 2)?);
        assert_eq!(m.outbox()?.len(), 2);
        assert_eq!(m.send_state(&d.id, &batch.ticket)?, "sending");
    }
    Ok(())
}

#[test]
fn an_active_or_unconfirmed_upload_never_allows_the_group_to_be_split() -> Result<()> {
    for result in [DraftOutcome::Saved("r"), DraftOutcome::Unknown] {
        let mut m = mailbox();
        let d = message(&m);
        let uploading = m.claim_draft(104)?.unwrap();
        m.queue_separately(&d, 105, QueueOptions::default(), 2, &Settings::default())?;
        let mut due = m.claim(115)?.unwrap();
        assert!(!m.may_separate(&due, 115)?);
        assert_eq!(m.outbox()?.len(), 1);
        assert!(!m.confirm_separate_removal(&mut due)?);
        m.settle_draft(&uploading, result, 116)?;
        let next = m.claim(119)?.unwrap();
        assert!(next.copy.is_some());
        assert!(!m.expand_separate(&next, 119)?);
        assert_eq!(m.outbox()?.len(), 1);
    }
    Ok(())
}

#[test]
fn losing_the_provider_draft_mid_check_cannot_be_approved_by_a_restart() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let upload = m.claim_draft(104)?.unwrap();
    m.settle_draft(&upload, DraftOutcome::Unknown, 105)?;
    m.queue_separately(&d, 106, QueueOptions::default(), 2, &Settings::default())?;
    let first = m.claim(116)?.unwrap();
    assert!(first.copy.is_some());
    drafts::lose(&m.db, &d.id, 117)?;
    reopen(&m);
    assert!(m.claim(118)?.is_none());
    assert_eq!(m.uncertain_sends()?.len(), 1);
    assert!(!m.expand_separate(&first, 119)?);
    Ok(())
}

#[test]
fn sleep_during_the_provider_lookup_does_not_restore_an_old_review() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let upload = m.claim_draft(104)?.unwrap();
    m.settle_draft(&upload, DraftOutcome::Unknown, 105)?;
    m.queue_separately(&d, 106, QueueOptions::default(), 2, &Settings::default())?;
    let first = m.claim(116)?.unwrap();
    m.settle(&first, SendOutcome::Missing)?;
    m.abandon(&d.id, &first.internet_id, true)?;
    let reviewed = QueueOptions {
        acknowledge_missing: true,
        expected_revision: Some(d.revision),
        ..QueueOptions::default()
    };
    m.queue_separately(&d, 120, reviewed, 2, &Settings::default())?;
    let mut due = m.claim(130)?.unwrap();
    due.checked_separate_sources();
    assert!(m.begin_group_lookup(&mut due, 130)?);
    let wake = 131 + LEASE;
    assert!(due.accept_group_absence());
    assert!(!m.expand_separate(&due, wake)?);
    let next = m.claim(wake + 1)?.unwrap();
    assert!(!next.copy.as_ref().unwrap().reviewed_missing);
    assert!(!m.expand_separate(&next, wake + 1)?);
    assert_eq!(m.outbox()?.len(), 1);
    Ok(())
}

#[test]
fn a_late_sighting_cannot_invalidate_a_newer_claim_or_review() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let upload = m.claim_draft(104)?.unwrap();
    m.settle_draft(&upload, DraftOutcome::Unknown, 105)?;
    m.queue_separately(&d, 106, QueueOptions::default(), 2, &Settings::default())?;
    let first = m.claim(116)?.unwrap();
    m.settle(&first, SendOutcome::Missing)?;
    m.abandon(&d.id, &first.internet_id, true)?;
    let reviewed = QueueOptions {
        acknowledge_missing: true,
        expected_revision: Some(d.revision),
        ..QueueOptions::default()
    };
    m.queue_separately(&d, 120, reviewed, 2, &Settings::default())?;
    let mut stale = m.claim(130)?.unwrap();
    stale.checked_separate_sources();
    let later = 131 + LEASE;
    let mut current = m.claim(later)?.unwrap();
    current.checked_separate_sources();
    assert!(!m.begin_group_lookup(&mut stale, later)?);
    assert!(m.may_separate(&current, later)?);
    assert!(m.begin_group_lookup(&mut current, later)?);
    assert!(!m.expand_separate(&current, later)?);
    assert!(m.confirm_separate_removal(&mut current)?);
    assert!(m.expand_separate(&current, later)?);
    assert_eq!(m.outbox()?.len(), 2);
    Ok(())
}

#[test]
fn a_late_provider_draft_is_still_cleaned_up_after_review_and_expansion() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let upload = m.claim_draft(104)?.unwrap();
    m.settle_draft(&upload, DraftOutcome::Unknown, 105)?;
    m.queue_separately(&d, 106, QueueOptions::default(), 2, &Settings::default())?;
    let first = m.claim(116)?.unwrap();
    assert!(first.copy.is_some());
    m.settle(&first, SendOutcome::Missing)?;
    m.abandon(&d.id, &first.internet_id, true)?;
    let reviewed = QueueOptions {
        acknowledge_missing: true,
        expected_revision: Some(d.revision),
        ..QueueOptions::default()
    };
    m.queue_separately(&d, 120, reviewed, 2, &Settings::default())?;
    let mut group = m.claim(130)?.unwrap();
    assert!(
        group
            .copy
            .as_ref()
            .is_some_and(|copy| copy.reviewed_missing)
    );
    group.checked_separate_sources();
    assert!(!group.accept_group_absence());
    assert!(m.begin_group_lookup(&mut group, 131)?);
    assert!(!m.expand_separate(&group, 131)?);
    assert!(group.accept_group_absence());
    assert!(!group.accept_group_absence());
    assert!(m.expand_separate(&group, 131)?);
    assert!(m.draft(&d.id)?.is_none());
    assert_eq!(m.outbox()?.len(), 2);
    let cleanup = m
        .claim_draft(132)?
        .expect("keep checking for the lost upload");
    assert!(cleanup.discard && cleanup.reconcile);
    assert_eq!(cleanup.delivery.internet_id, upload.delivery.internet_id);
    assert!(cleanup.delivery.draft.to.is_empty());
    assert!(cleanup.delivery.draft.body.is_empty());
    Ok(())
}

#[test]
fn old_selectors_cannot_send_separately_scheduled_mail_as_a_group() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    separate(&mut m, &d)?;
    let old_count: i64 = m.db.query_row(
        "SELECT count(*) FROM outbox WHERE owner=?1 AND state='queued' AND due<=500",
        [&m.generation],
        |r| r.get(0),
    )?;
    assert_eq!(old_count, 0);
    assert_eq!(m.next_send_at()?, Some(111));
    Ok(())
}

#[test]
fn identical_recovery_cannot_submit_the_whole_group_before_or_after_separation() -> Result<()> {
    for split_first in [false, true] {
        let mut m = mailbox();
        let mut d = draft("family", "The address has changed.");
        d.to = "kim@example.test, jo@example.test".into();
        let sender = m.account.email.clone();
        m.new_composition(&d, &sender, 100)?;
        m.save(&d, 100)?;
        separate(&mut m, &d)?;
        if split_first {
            let parent = m.claim(112)?.unwrap();
            assert!(m.expand_separate(&parent, 112)?);
            reopen(&m);
        }
        let copy = m.recover_draft(d.clone(), &sender, 113)?;
        assert_eq!(m.queue(&copy, 114), Err(Error::Uncertain));
        if !split_first {
            let parent = m.claim(115)?.unwrap();
            assert!(m.expand_separate(&parent, 115)?);
        }
        assert_eq!(m.queue(&copy, 116), Err(Error::Uncertain));
        let next = edited(&copy, "A different invitation.");
        assert_eq!(m.queue(&next, 117), Err(Error::GroupConfirmationRequired));
        m.save(&next, 117)?;
        assert_eq!(
            m.queue_with_options(
                &next,
                118,
                QueueOptions {
                    expected_revision: Some(next.revision),
                    acknowledge_group: true,
                    ..QueueOptions::default()
                }
            )?
            .draft_id,
            next.id
        );
    }
    Ok(())
}

#[test]
fn recovery_after_separation_keeps_the_alias_and_the_footer_opt_out() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let settings = Settings {
        spoke_footer: false,
        receipt: true,
        ..Default::default()
    };
    m.choose_tracking(&d.id, &settings)?;
    m.queue_separately(&d, 101, QueueOptions::default(), 2, &settings)?;
    let parent = m.claim(112)?.unwrap();
    assert!(m.expand_separate(&parent, 112)?);
    reopen(&m);
    assert_eq!(
        m.recover_draft(d.clone(), &m.account.email, 113),
        Err(Error::WrongAccount)
    );
    let copy = m.recover_draft(edited(&d, "A correction"), ME, 114)?;
    assert_eq!(m.sender(&copy)?, ME);
    let choices = m.tracking_settings(Some(&copy.id))?;
    assert!(!choices.spoke_footer && !choices.pixel && !choices.receipt);
    Ok(())
}

#[test]
fn only_the_current_pickup_can_record_deletion_after_a_lease_expires() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let remote = m.claim_draft(104)?.unwrap();
    m.settle_draft(&remote, DraftOutcome::Saved("copy"), 105)?;
    m.queue_separately(&d, 106, QueueOptions::default(), 2, &Settings::default())?;
    let mut original = m.claim(116)?.unwrap();
    assert!(m.may_separate(&original, 117)?);
    let later = 116 + LEASE + 1;
    let mut picked = m.claim(later)?.unwrap();
    assert!(picked.is_separate() && picked.copy.is_some());
    assert!(!m.confirm_separate_removal(&mut original)?);
    assert!(!m.expand_separate(&original, later)?);
    assert!(m.may_separate(&picked, later)?);
    assert!(m.confirm_separate_removal(&mut picked)?);
    assert!(m.expand_separate(&picked, later)?);
    assert_eq!(m.outbox()?.len(), 2);
    Ok(())
}

#[test]
fn a_restored_group_cannot_be_sent_by_a_plain_shortcut() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let batch = separate(&mut m, &d)?;
    let back = m.cancel_if_current(&d.id, Some(&batch.ticket), None)?;
    reopen(&m);
    assert_eq!(m.queue(&back, 112), Err(Error::GroupConfirmationRequired));
    assert_eq!(
        m.queue_with_options(
            &back,
            112,
            QueueOptions {
                acknowledge_group: true,
                ..QueueOptions::default()
            }
        ),
        Err(Error::GroupConfirmationRequired)
    );
    assert!(m.outbox()?.is_empty());
    let narrowed = Draft {
        to: "pat@example.net".into(),
        ..edited(&back, &back.body)
    };
    assert!(m.queue(&narrowed, 113).is_ok());
    Ok(())
}

#[test]
fn undo_of_a_stale_discard_never_adds_a_footer_after_expansion() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let prefs = Settings {
        spoke_footer: false,
        ..Settings::default()
    };
    m.choose_tracking(&d.id, &prefs)?;
    m.queue_separately(&d, 101, QueueOptions::default(), 2, &prefs)?;
    let picked = m.claim(112)?.unwrap();
    assert!(m.expand_separate(&picked, 112)?);
    m.discard(&d.id)?;
    let recovered = m.recover_with_options(
        d,
        ME,
        118,
        Some("98765432101234567890123456789012"),
        None,
        true,
    )?;
    assert!(!m.tracking_settings(Some(&recovered.id))?.spoke_footer);
    Ok(())
}

#[test]
fn a_stale_group_editor_cannot_send_an_identical_individual_copy() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    separate(&mut m, &d)?;
    let parent = m.claim(112)?.unwrap();
    assert!(m.expand_separate(&parent, 112)?);
    let copy = m.recover_draft(d, ME, 113)?;
    let one = Draft {
        to: "pat@example.net".into(),
        ..edited(&copy, &copy.body)
    };
    assert_eq!(m.queue(&one, 114), Err(Error::Uncertain));
    Ok(())
}

#[test]
fn prior_to_expansion_a_pending_copy_also_blocks_a_duplicate() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let batch = separate(&mut m, &d)?;
    let copy = m.recover_draft(d.clone(), ME, 105)?;
    let one = Draft {
        to: "ivy@example.org".into(),
        ..edited(&copy, &copy.body)
    };
    assert_eq!(m.queue(&one, 106), Err(Error::Uncertain));
    m.cancel_if_current(&d.id, Some(&batch.ticket), None)?;
    assert!(m.queue(&one, 107).is_ok());
    Ok(())
}

#[test]
fn an_unsent_recovery_does_not_permanently_block_the_original() -> Result<()> {
    let mut m = mailbox();
    let d = message(&m);
    let copy = m.recover_draft(edited(&d, "Another version."), ME, 101)?;
    let group = separate(&mut m, &d)?;
    assert!(m.was_separate(&copy.id)?);
    assert!(m.was_separate(&d.id)?);
    assert_eq!(m.queue(&copy, 103), Err(Error::GroupConfirmationRequired));
    let back = m.cancel_if_current(&d.id, Some(&group.ticket), None)?;
    let new_to = Draft {
        to: "lee@example.net; pat@example.net".into(),
        ..edited(&back, &back.body)
    };
    assert_eq!(
        m.queue_with_options(
            &new_to,
            104,
            QueueOptions {
                acknowledge_group: true,
                expected_revision: Some(back.revision),
                ..QueueOptions::default()
            }
        ),
        Err(Error::GroupConfirmationRequired)
    );
    assert_eq!(m.draft(&d.id)?.unwrap(), back);
    Ok(())
}
