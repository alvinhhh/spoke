//! The outbox and drafts on disk: the process exits at every point where a request may be under
//! way, and another one opens the mailbox. What happens within one process is covered next to the
//! code, in `src/outbox/tests.rs`.
use spoke_model::{Account, Attachment, Draft, Message, Mutation, Page};
use spoke_store::{DraftOutcome, EarlierSend, Error, Mailbox, SendOutcome, Store};
use std::{path::Path, process};

const KEY: [u8; 32] = [42; 32];

fn setup(path: &Path, sample: bool) -> Store {
    let mut store = Store::open(path, &KEY).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
    for account in accounts {
        store.register(Account { sample, ..account }).unwrap();
    }
    store
}

/// Runs `write` in a process of its own, which exits without closing anything.
fn after_exit(sample: bool, write: impl FnOnce(&mut Mailbox)) -> (tempfile::TempDir, Store) {
    const CHILD: &str = "SPOKE_OUTBOX_CHILD_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        let mut store = setup(Path::new(&dir), sample);
        write(store.mailbox_mut("work").unwrap());
        process::exit(73);
    }
    let dir = tempfile::tempdir().unwrap();
    let status = process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73), "the child failed before its exit");
    let store = Store::open(dir.path(), &KEY).unwrap();
    (dir, store)
}

fn draft() -> Draft {
    Draft {
        id: "edit".into(),
        account_id: "work".into(),
        thread_id: Some("quote".into()),
        to: "Maya <maya@paper.example>".into(),
        subject: "Re: Revised quote".into(),
        body: "Can you hold the price?\n".into(),
        attachments: vec![Attachment {
            name: "note.txt".into(),
            mime: "text/plain".into(),
            data: "YWJj".into(),
        }],
        remind_at: Some(5000),
        revision: 1,
        ..Draft::default()
    }
}
fn edited(body: &str) -> Draft {
    Draft {
        body: body.into(),
        revision: 2,
        ..draft()
    }
}
fn compose(work: &Mailbox) {
    work.origin(&draft(), "Studio <STUDIO@northwind.example>", None, 100)
        .unwrap();
    work.save(&draft(), 100).unwrap();
}
/// Composes a draft that the provider holds as `r1`.
fn compose_synced(work: &mut Mailbox) {
    compose(work);
    let job = work.claim_draft(110).unwrap().unwrap();
    work.settle_draft(&job, DraftOutcome::Saved("r1"), 111)
        .unwrap();
}
/// Queues the draft and picks it up. Leaves the Message-ID in the settings.
fn pick_up(work: &mut Mailbox) -> spoke_store::Delivery {
    assert_eq!(work.queue(&draft(), 120).unwrap().state, "queued");
    let job = work.claim(130).unwrap().unwrap();
    work.set("mid", &job.internet_id).unwrap();
    job
}
fn mid(work: &Mailbox) -> String {
    work.get("mid").unwrap().unwrap()
}
fn sent(work: &Mailbox) -> Page {
    Page {
        messages: vec![Message {
            account_id: "work".into(),
            id: "copy".into(),
            thread_id: "quote".into(),
            internet_id: mid(work),
            from: "studio@northwind.example".into(),
            folder: "sent".into(),
            at: 131,
            ..Message::default()
        }],
        ..Page::default()
    }
}

#[test]
fn exit_during_the_first_upload_blocks_nothing() {
    let (dir, mut store) = after_exit(false, |work| {
        compose(work);
        let job = work.claim_draft(110).unwrap().unwrap();
        work.set("mid", &job.delivery.internet_id).unwrap();
    });
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.drafts().unwrap(), [draft()]);
    assert!(work.conflicts().unwrap().is_empty());
    assert_eq!(work.draft_troubles().unwrap()[0].state, "unconfirmed");
    work.save(&edited("Later"), 200).unwrap();
    assert_eq!(work.queue(&edited("Later"), 200).unwrap().state, "queued");
    assert_eq!(work.cancel("edit"), Ok(edited("Later")));

    // The copy is looked up under the same Message-ID, and not made again.
    let job = work.claim_draft(210).unwrap().unwrap();
    assert!(job.reconcile && !job.conclusive && !job.discard);
    assert_eq!(job.delivery.internet_id, mid(work));
    assert!(job.wrote_draft(&draft()), "the interrupted upload is known");
    work.settle_draft(&job, DraftOutcome::Unknown, 211).unwrap();
    let job = work.claim_draft(2000).unwrap().unwrap();
    assert!(job.reconcile && job.conclusive);
    work.settle_draft(&job, DraftOutcome::Missing, 2001)
        .unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.draft_troubles().unwrap()[0].state, "missing");
    assert!(work.claim_draft(9000).unwrap().is_none());

    // Discarded without knowing whether there is a copy.
    work.discard("edit").unwrap();
    assert!(!work.has_unsent().unwrap());
    let job = work.claim_draft(9000).unwrap().unwrap();
    assert!(job.reconcile && job.conclusive && job.discard);
    work.settle_draft(&job, DraftOutcome::Removed, 9001)
        .unwrap();
    assert!(work.claim_draft(99_999).unwrap().is_none());
}

#[test]
fn exit_during_an_update_is_no_conflict() {
    let (_dir, mut store) = after_exit(false, |work| {
        compose_synced(work);
        work.save(&edited("Later"), 120).unwrap();
        let job = work.claim_draft(130).unwrap().unwrap();
        assert_eq!(job.remote.as_deref(), Some("r1"));
    });
    let work = store.mailbox_mut("work").unwrap();
    assert_eq!(work.drafts().unwrap(), [edited("Later")]);
    let job = work.claim_draft(140).unwrap().unwrap();
    assert_eq!(job.remote.as_deref(), Some("r1"));
    assert!(!job.reconcile, "its reference is known");
    // Whether or not the update got through, the copy is ours.
    assert!(job.wrote_draft(&draft()) && job.wrote_draft(&edited("Later")));
    assert!(!job.wrote_draft(&edited("Later!")));
}

#[test]
fn exit_during_cleanup_keeps_the_tombstone() {
    let (dir, mut store) = after_exit(false, |work| {
        compose_synced(work);
        work.discard("edit").unwrap();
        assert!(work.claim_draft(120).unwrap().unwrap().discard);
    });
    for _ in 0..2 {
        let work = store.mailbox_mut("work").unwrap();
        assert!(work.drafts().unwrap().is_empty());
        assert_eq!(work.draft("edit"), Ok(None));
        assert_eq!(work.save(&edited("Late"), 200), Err(Error::Conflict));
        assert_eq!(work.queue(&edited("Late"), 200), Err(Error::Conflict));
        assert!(work.draft_troubles().unwrap().is_empty());
        assert!(!work.has_unsent().unwrap());
        let job = work.claim_draft(200).unwrap().unwrap();
        assert!(job.discard);
        assert_eq!(job.remote.as_deref(), Some("r1"));
        // Stopped again.
        drop(store);
        store = Store::open(dir.path(), &KEY).unwrap();
    }
    let work = store.mailbox_mut("work").unwrap();
    let job = work.claim_draft(200).unwrap().unwrap();
    work.settle_draft(&job, DraftOutcome::Removed, 201).unwrap();
    assert!(work.claim_draft(99_999).unwrap().is_none());
    assert_eq!(work.save(&edited("Late"), 300), Err(Error::Conflict));
}

#[test]
fn exit_after_a_send_leaves_only_the_cleanup() {
    let (_dir, mut store) = after_exit(false, |work| {
        compose_synced(work);
        let job = pick_up(work);
        work.settle(&job, SendOutcome::Submitted).unwrap();
    });
    let work = store.mailbox_mut("work").unwrap();
    assert!(work.outbox().unwrap().is_empty());
    assert!(work.drafts().unwrap().is_empty());
    assert!(work.claim(99_999).unwrap().is_none());
    assert_eq!(work.save(&edited("Late"), 200), Err(Error::Conflict));
    assert_eq!(work.reminders().unwrap()[0].state, "active");
    let job = work.claim_draft(200).unwrap().unwrap();
    assert!(job.discard);
    assert_eq!(job.remote.as_deref(), Some("r1"));
    store.remove("work", false).unwrap();
}

#[test]
fn exit_during_a_send_waits_for_proof_or_a_person() {
    let (dir, mut store) = after_exit(false, |work| {
        compose(work);
        pick_up(work);
    });
    let work = store.mailbox_mut("work").unwrap();
    let mid = mid(work);
    let waiting = work.uncertain_sends().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].internet_id, mid);
    assert_eq!(waiting[0].attempted_at, 130);
    assert!(work.claim(99_999).unwrap().is_none());
    assert_eq!(work.cancel("edit"), Err(Error::Uncertain));
    assert_eq!(work.abandon("edit", &mid, false), Err(Error::Uncertain));
    assert_eq!(work.abandon("edit", "other", true), Err(Error::Conflict));
    assert_eq!(work.abandon("edit", &mid, true), Ok(draft()));

    drop(store);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    assert_eq!(store.remove("work", false), Err(Error::Unsent));
    let work = store.mailbox_mut("work").unwrap();
    assert!(work.claim(99_999).unwrap().is_none(), "sent by itself");
    assert_eq!(work.drafts().unwrap(), [draft()]);
    // It had gone out after all. The draft stays, and is not sent again unchanged.
    work.apply(&sent(work), None).unwrap();
    let earlier = EarlierSend {
        draft_id: "edit".into(),
        internet_id: mid,
        sent_at: 131,
        unchanged: true,
    };
    assert_eq!(work.earlier_sends().unwrap(), [earlier]);
    assert_eq!(work.drafts().unwrap(), [draft()]);
    assert_eq!(work.queue(&draft(), 300).unwrap().state, "submitted");
    assert!(work.claim(99_999).unwrap().is_none());
    assert!(!work.has_unsent().unwrap());
}

#[test]
fn exit_during_a_sample_send_sends_it_again() {
    let (_dir, mut store) = after_exit(true, |work| {
        compose(work);
        pick_up(work);
    });
    let work = store.mailbox_mut("work").unwrap();
    assert!(work.uncertain_sends().unwrap().is_empty());
    let job = work.claim(140).unwrap().unwrap();
    assert_eq!(
        (job.draft.clone(), job.internet_id.clone()),
        (draft(), mid(work))
    );
    work.settle(&job, SendOutcome::Submitted).unwrap();
    assert!(!work.has_unsent().unwrap());
}

#[test]
fn removing_an_account_warns_about_changes_that_were_not_synced() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path(), false);
    let messages: Vec<Message> =
        serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
    let work = store.mailbox_mut("work").unwrap();
    let page = Page {
        messages: messages.into_iter().filter(|m| m.id == "q1").collect(),
        ..Page::default()
    };
    work.apply(&page, None).unwrap();
    assert!(!work.has_unsent().unwrap());
    work.mutate(&["quote".into()], &Mutation::Archive, "move")
        .unwrap();
    assert!(work.has_unsent().unwrap());
    let change = work.take_pending().unwrap().unwrap();
    assert!(work.has_unsent().unwrap(), "it is still under way");
    work.complete_pending(change.seq, true, false).unwrap();
    assert!(!work.has_unsent().unwrap());
    store.remove("work", false).unwrap();
}
