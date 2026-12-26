use super::*;

const BOTH: [Provider; 2] = [Provider::Gmail, Provider::Graph];
const NEW: &str = "alex@studio.example";
const FIRST_PICKUP: i64 = 130;

fn requeue_after_rename(
    provider: Provider,
    revise: impl FnOnce(&Mailbox, Draft) -> Draft,
) -> (Delivery, Delivery) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = crate::Store::open(dir.path(), &[91; 32]).unwrap();
    let account = Account {
        provider,
        ..mailbox().account
    };
    let old = account.email.clone();
    store.register(account).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let d = draft("d", "one");
    m.origin(&d, &old, None, 100).unwrap();
    m.save(&d, 100).unwrap();
    m.queue(&d, 110).unwrap();

    // Use two pickups so the lookup must preserve the start of the original window.
    let first = m.claim(FIRST_PICKUP).unwrap().unwrap();
    assert_eq!(first.sender, old);
    m.settle(&first, SendOutcome::Retry { at: 150 }).unwrap();
    let retry = m.claim(150).unwrap().unwrap();
    assert_eq!(retry.internet_id, first.internet_id);
    m.settle(&retry, SendOutcome::Unknown).unwrap();
    let withdrawn = m.abandon(&d.id, &retry.internet_id, true).unwrap();

    store.change_primary("work", &old, NEW).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let next = revise(m, withdrawn);
    m.queue(&next, 220).unwrap();
    let replacement = m.claim(230).unwrap().unwrap();
    assert_eq!(replacement.draft, next);
    assert_eq!(replacement.sender, NEW);
    assert_ne!(replacement.internet_id, first.internet_id);
    assert_eq!(replacement.previous_attempt(), None);
    (first, replacement)
}

#[test]
fn reverted_edit_checks_the_submission_from_the_old_primary() {
    for provider in BOTH {
        let (first, replacement) = requeue_after_rename(provider, |m, d| {
            let changed = edited(&d, "two");
            m.save(&changed, 200).unwrap();
            let reverted = edited(&changed, &d.body);
            m.save(&reverted, 210).unwrap();
            reverted
        });
        assert_eq!(
            replacement.earlier_submissions,
            [(first.internet_id, first.sender, FIRST_PICKUP)]
        );
    }
}

#[test]
fn unchanged_revision_checks_the_submission_from_the_old_primary() {
    for provider in BOTH {
        let (first, replacement) = requeue_after_rename(provider, |_, d| d);
        assert_eq!(
            replacement.earlier_submissions,
            [(first.internet_id, first.sender, FIRST_PICKUP)]
        );
    }
}

#[test]
fn changed_body_does_not_match_the_submission_from_the_old_primary() {
    for provider in BOTH {
        let (_, replacement) = requeue_after_rename(provider, |m, d| {
            let changed = edited(&d, "two");
            m.save(&changed, 200).unwrap();
            changed
        });
        assert!(replacement.earlier_submissions.is_empty());
    }
}

#[test]
fn only_sent_filing_can_confirm_a_submission_from_the_previous_primary() {
    for provider in BOTH {
        let mut m = mailbox();
        m.account.provider = provider;
        let d = draft("d", "one");
        let old = m.account.email.clone();
        m.origin(&d, &old, None, 100).unwrap();
        m.save(&d, 100).unwrap();
        m.queue(&d, 110).unwrap();
        let first = m.claim(FIRST_PICKUP).unwrap().unwrap();
        m.settle(&first, SendOutcome::Unknown).unwrap();
        m.account.email = NEW.into();
        m.account.aliases.clear();

        for (folder, from) in [
            ("inbox", old.as_str()),
            ("sent", NEW),
            ("sent", old.as_str()),
        ] {
            let confirmed = from == old && folder == "sent";
            receive(
                &mut m,
                Message {
                    account_id: "work".into(),
                    id: format!("m-{folder}-{from}"),
                    thread_id: "proof".into(),
                    internet_id: first.internet_id.clone(),
                    from: from.into(),
                    folder: folder.into(),
                    at: 170,
                    ..Default::default()
                },
            );
            assert_eq!(
                m.uncertain_sends().unwrap().is_empty(),
                confirmed,
                "{provider:?} {folder} {from}"
            );
        }
    }
}
