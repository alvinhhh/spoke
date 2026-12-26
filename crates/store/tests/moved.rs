//! Synthetic IMAP replies continue to point to the right message after MOVE.
use serde_json::json;
use spoke_model::{Account, Attachment, Draft, Message, Mutation, Page, Provider};
use spoke_store::{Error, Mailbox, Store, View};
use std::sync::Arc;

const KEY: [u8; 32] = [52; 32];
const SOURCE: &str = "imap:SU5CT1g:1:2";
const ARCHIVED: &str = "imap:QXJjaGl2ZQ:2:94";
const RESTORED: &str = "imap:SU5CT1g:1:9";
const SENDER: &str = "work@example.test";

fn mailbox() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    store
        .register(Account {
            id: "work".into(),
            provider: Provider::Imap,
            email: SENDER.into(),
            name: "Sam".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        })
        .unwrap();
    let m = store.mailbox_mut("work").unwrap();
    m.rules(
        serde_json::from_value(json!({
            "action":"save", "rule":{"label":"Purchases","enabled":true,"domain":"shop.test"}
        }))
        .unwrap(),
        1,
    )
    .unwrap();
    m.apply(
        &Page {
            messages: vec![message(SOURCE, "order")],
            ..Page::default()
        },
        None,
    )
    .unwrap();
    (dir, store)
}

fn message(id: &str, tid: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: id.into(),
        thread_id: tid.into(),
        from: "alice@shop.test".into(),
        to: vec![SENDER.into()],
        at: 25,
        subject: "Confirmation".into(),
        body: "freight paid".into(),
        folder: "inbox".into(),
        attachments: vec![Attachment {
            name: "receipt.txt".into(),
            mime: "text/plain".into(),
            data: "MTIz".into(),
        }],
        ..Message::default()
    }
}

fn check_copy(m: &Mailbox, uid: &str) {
    assert_eq!(m.thread("order").unwrap()[0].id, uid);
    assert_eq!(m.attachment(uid, 0).unwrap().data, "MTIz");
    let view = m.reader_thread("order").unwrap();
    let file = view[0].attachment_info[0].as_ref().unwrap();
    assert_eq!(file.bytes, 3);
    assert_eq!(
        m.selected_attachment(uid, 0, &file.version).unwrap().data,
        "MTIz"
    );
    let hits = m
        .list(
            View::All,
            "freight label:purchases",
            999,
            20,
            Arc::default(),
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread_id, "order");
}

#[test]
fn undo_while_moving_and_restart_keep_reply_files_exceptions_and_search() {
    let (dir, mut first) = mailbox();
    let m = first.mailbox_mut("work").unwrap();
    let d = Draft {
        id: "reply".into(),
        account_id: "work".into(),
        thread_id: Some("order".into()),
        to: "alice@shop.test".into(),
        subject: "Re: Confirmation".into(),
        body: "Thanks.".into(),
        revision: 1,
        ..Draft::default()
    };
    m.origin(&d, SENDER, Some(SOURCE), 30).unwrap();
    m.save(&d, 31).unwrap();
    m.mark_gap(None).unwrap();
    m.mutate(&["order".into()], &Mutation::Archive, "receipt")
        .unwrap();
    let flying = m.take_pending().unwrap().unwrap();
    m.undo("receipt").unwrap();
    m.complete_pending_with_id(flying.seq, true, false, Some(ARCHIVED))
        .unwrap();
    assert_eq!(m.message(SOURCE), Err(Error::Unavailable));
    check_copy(m, ARCHIVED);
    drop(first);
    let mut resumed = Store::open(dir.path(), &KEY).unwrap();
    let m = resumed.mailbox_mut("work").unwrap();
    assert_eq!(m.next_recheck(1000).unwrap().as_deref(), Some(ARCHIVED));
    let reverse = m.take_pending().unwrap().unwrap();
    assert_eq!(reverse.uid, ARCHIVED);
    assert_eq!(
        reverse.action,
        Mutation::Move {
            folder: "inbox".into()
        }
    );
    m.complete_pending_with_id(reverse.seq, true, false, Some(RESTORED))
        .unwrap();
    assert_eq!(m.message(RESTORED).unwrap().folder, "inbox");
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    check_copy(m, RESTORED);
    m.queue(&d, 40).unwrap();
    let claim = m.claim(60).unwrap().unwrap();
    assert_eq!(claim.parent.as_deref(), Some(RESTORED));
    assert_eq!(claim.sender, SENDER);
}

#[test]
fn a_reused_destination_never_overwrites_someone_elses_message() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(
        &Page {
            messages: vec![message(ARCHIVED, "other")],
            ..Page::default()
        },
        None,
    )
    .unwrap();
    m.mutate(&["order".into()], &Mutation::Trash, "change")
        .unwrap();
    let change = m.take_pending().unwrap().unwrap();
    assert_eq!(
        m.complete_pending_with_id(change.seq, true, false, Some(ARCHIVED)),
        Err(Error::Conflict)
    );
    assert_eq!(m.message(SOURCE).unwrap().thread_id, "order");
    assert_eq!(m.message(ARCHIVED).unwrap().thread_id, "other");
    m.complete_pending(change.seq, false, false).unwrap();
    assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
}

const TRASHED: &str = "imap:VHJhc2g:3:8";

fn identified(uid: &str, folder: &str) -> Message {
    Message {
        internet_id: "<order@shop.test>".into(),
        folder: folder.into(),
        ..message(uid, "order")
    }
}

fn arrivals(messages: Vec<Message>) -> Page {
    Page {
        messages,
        ..Page::default()
    }
}

fn missing_source(messages: Vec<Message>) -> Page {
    Page {
        removed: vec![SOURCE.into()],
        ..arrivals(messages)
    }
}

fn start_move(m: &mut Mailbox, action: Mutation) -> i64 {
    m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
        .unwrap();
    take_move(m, action)
}

fn take_move(m: &mut Mailbox, action: Mutation) -> i64 {
    m.mutate(&["order".into()], &action, "move").unwrap();
    let change = m.take_pending().unwrap().unwrap();
    assert_eq!(change.uid, SOURCE);
    assert_eq!(change.action, action);
    change.seq
}

fn check_reversal(m: &mut Mailbox, uid: &str) {
    assert_eq!(m.message(SOURCE), Err(Error::Unavailable));
    assert_eq!(m.message(uid).unwrap().folder, "inbox");
    let reverse = m.take_pending().unwrap().unwrap();
    assert_eq!(reverse.uid, uid);
    assert_eq!(
        reverse.action,
        Mutation::Move {
            folder: "inbox".into()
        }
    );
    m.complete_pending_with_id(reverse.seq, true, false, Some(RESTORED))
        .unwrap();
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    check_copy(m, RESTORED);
}

#[test]
fn undo_before_or_after_success_without_copyuid_waits_for_the_last_page() {
    for undo_first in [true, false] {
        let (_dir, mut store) = mailbox();
        let m = store.mailbox_mut("work").unwrap();
        let seq = start_move(m, Mutation::Archive);
        if undo_first {
            m.undo("move").unwrap();
        }
        m.complete_pending_with_id(seq, true, false, None).unwrap();
        if !undo_first {
            m.undo("move").unwrap();
        }
        assert_eq!(m.take_pending().unwrap(), None);
        let first = missing_source(vec![identified(ARCHIVED, "archive")]);
        m.apply_sync(&first, "{}", false).unwrap();
        assert_eq!(m.take_pending().unwrap(), None);
        m.apply_sync(&Page::default(), "{}", true).unwrap();
        check_reversal(m, ARCHIVED);
    }
}

#[test]
fn crash_during_trash_preserves_later_edits_and_a_scheduled_reply() {
    let (dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
        .unwrap();
    let draft = Draft {
        id: "scheduled".into(),
        account_id: "work".into(),
        thread_id: Some("order".into()),
        to: "alice@shop.test".into(),
        subject: "Re: Confirmation".into(),
        body: "Thanks.".into(),
        send_at: Some(100),
        revision: 1,
        ..Draft::default()
    };
    m.origin(&draft, SENDER, Some(SOURCE), 30).unwrap();
    m.save(&draft, 31).unwrap();
    m.queue(&draft, 40).unwrap();
    take_move(m, Mutation::Trash);
    let star = Mutation::Star { value: true };
    m.mutate(&["order".into()], &star, "star").unwrap();
    drop(store);

    let mut resumed = Store::open(dir.path(), &KEY).unwrap();
    let m = resumed.mailbox_mut("work").unwrap();
    assert_eq!(m.take_pending().unwrap(), None);
    m.apply(&missing_source(vec![]), None).unwrap();
    assert_eq!(m.take_pending().unwrap(), None);
    m.apply_sync(&arrivals(vec![identified(TRASHED, "trash")]), "{}", true)
        .unwrap();
    let edit = m.take_pending().unwrap().unwrap();
    assert_eq!(edit.uid, TRASHED);
    assert_eq!(edit.action, star);
    assert!(m.message(TRASHED).unwrap().starred);
    m.complete_pending(edit.seq, true, false).unwrap();
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    let claim = m.claim(120).unwrap().unwrap();
    assert_eq!(claim.parent.as_deref(), Some(TRASHED));
}

#[test]
fn lost_ack_retries_only_after_the_source_is_seen_and_only_if_still_wanted() {
    for undone in [false, true] {
        let (_dir, mut store) = mailbox();
        let m = store.mailbox_mut("work").unwrap();
        let seq = start_move(m, Mutation::Archive);
        m.uncertain_pending(seq).unwrap();
        if undone {
            m.undo("move").unwrap();
        }
        assert_eq!(m.take_pending().unwrap(), None);
        m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
            .unwrap();
        if undone {
            assert_eq!(m.take_pending().unwrap(), None);
            assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
        } else {
            let retry = m.take_pending().unwrap().unwrap();
            assert_eq!(retry.uid, SOURCE);
            assert_eq!(retry.action, Mutation::Archive);
            m.complete_pending_with_id(retry.seq, true, false, Some(ARCHIVED))
                .unwrap();
        }
        assert_eq!(m.pending_counts().unwrap(), (0, 0));
    }
}

#[test]
fn after_disconnect_a_matching_arrival_alone_does_not_prove_a_move() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    let seq = start_move(
        m,
        Mutation::Move {
            folder: "archive".into(),
        },
    );
    m.undo("move").unwrap();
    m.uncertain_pending(seq).unwrap();
    m.apply_sync(&arrivals(vec![identified(ARCHIVED, "archive")]), "{}", true)
        .unwrap();
    assert_eq!(m.take_pending().unwrap(), None);
    m.apply_sync(&missing_source(vec![]), "{}", true).unwrap();
    check_reversal(m, ARCHIVED);
}

#[test]
fn undo_discard_follows_a_verified_imap_copy_before_or_after_discard() {
    for already_moved in [false, true] {
        let (dir, mut store) = mailbox();
        let m = store.mailbox_mut("work").unwrap();
        m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
            .unwrap();
        let parent = m.message(SOURCE).unwrap();
        let draft = Draft {
            id: "reply".into(),
            account_id: "work".into(),
            thread_id: Some("order".into()),
            to: "alice@shop.test".into(),
            body: "Thanks.".into(),
            revision: 1,
            ..Draft::default()
        };
        m.start_reply(&draft, SENDER, &parent, false, false, 30)
            .unwrap();
        m.save(&draft, 31).unwrap();
        if already_moved {
            m.apply(&missing_source(vec![identified(ARCHIVED, "archive")]), None)
                .unwrap();
            assert_eq!(m.reply_source("order", &draft.id).unwrap().0.id, ARCHIVED);
            m.discard(&draft.id).unwrap();
        } else {
            let seq = take_move(m, Mutation::Archive);
            m.discard(&draft.id).unwrap();
            m.apply(&arrivals(vec![identified(ARCHIVED, "archive")]), None)
                .unwrap();
            m.complete_pending_with_id(seq, true, false, Some(ARCHIVED))
                .unwrap();
        }
        drop(store);
        let store = Store::open(dir.path(), &KEY).unwrap();
        let m = store.mailbox("work").unwrap();
        let copy = m
            .recover_with_options(
                draft,
                SENDER,
                40,
                Some("55555555555555555555555555555555"),
                None,
                true,
            )
            .unwrap();
        assert_eq!(copy.thread_id.as_deref(), Some("order"));
        assert_eq!(m.reply_source("order", &copy.id).unwrap().0.id, ARCHIVED);
        assert_eq!(m.sender(&copy).unwrap(), SENDER);
    }
}

#[test]
fn copyuid_can_confirm_a_copy_already_cached_by_sync() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    let seq = start_move(m, Mutation::Archive);
    m.undo("move").unwrap();
    m.apply(&arrivals(vec![identified(ARCHIVED, "archive")]), None)
        .unwrap();
    m.complete_pending_with_id(seq, true, false, Some(ARCHIVED))
        .unwrap();
    assert_eq!(m.thread("order").unwrap().len(), 1);
    check_reversal(m, ARCHIVED);
}

fn check_failed_recovery(m: &mut Mailbox, case: &str) {
    assert_eq!(m.take_pending().unwrap(), None, "{case}");
    m.apply_sync(&Page::default(), "{}", true).unwrap();
    assert_eq!(m.take_pending().unwrap(), None, "{case}");
    let (pending, failed) = m.pending_counts().unwrap();
    assert_eq!(pending, 0, "{case}");
    assert!(failed > 0, "an unresolved move must be visible for {case}");
}

#[test]
fn a_second_identical_arrival_on_the_last_page_blocks_reversal() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    let seq = start_move(m, Mutation::Archive);
    m.complete_pending_with_id(seq, true, false, None).unwrap();
    m.undo("move").unwrap();
    let first = missing_source(vec![identified(ARCHIVED, "archive")]);
    m.apply_sync(&first, "{}", false).unwrap();
    assert_eq!(m.take_pending().unwrap(), None);
    let other = "imap:QXJjaGl2ZQ:2:95";
    m.apply_sync(&arrivals(vec![identified(other, "archive")]), "{}", true)
        .unwrap();
    check_failed_recovery(m, "duplicate");
    for uid in [ARCHIVED, other] {
        assert_eq!(m.message(uid).unwrap().folder, "archive");
    }
}

#[test]
fn a_missing_message_id_or_a_single_mismatch_cannot_redirect_an_edit() {
    for field in [
        "missing", "id", "from", "to", "subject", "date", "body", "folder",
    ] {
        let (_dir, mut store) = mailbox();
        let m = store.mailbox_mut("work").unwrap();
        let mut dest = identified(ARCHIVED, "archive");
        let mut source = identified(SOURCE, "inbox");
        match field {
            "missing" => {
                source.internet_id.clear();
                dest.internet_id.clear();
            }
            "id" => dest.internet_id = "<different@shop.test>".into(),
            "from" => dest.from = "eve@shop.test".into(),
            "to" => dest.to = vec!["other@example.test".into()],
            "subject" => dest.subject.push('!'),
            "date" => dest.at += 1,
            "body" => dest.body.push('!'),
            "folder" => dest = identified(TRASHED, "trash"),
            _ => unreachable!(),
        }
        m.apply(&arrivals(vec![source]), None).unwrap();
        let seq = take_move(m, Mutation::Archive);
        m.mutate(&["order".into()], &Mutation::Star { value: true }, "star")
            .unwrap();
        m.complete_pending_with_id(seq, true, false, None).unwrap();
        let page = missing_source(vec![dest.clone()]);
        m.apply_sync(&page, "{}", true).unwrap();
        check_failed_recovery(m, field);
        assert!(!m.message(&dest.id).unwrap().starred, "{field}");
    }
}

#[test]
fn one_lost_edit_does_not_block_or_get_dismissed_by_bulk_undo() {
    let (dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(
        &arrivals(vec![message("b", "second"), message("c", "third")]),
        None,
    )
    .unwrap();
    let threads = ["order".into(), "second".into(), "third".into()];
    m.mutate(&threads, &Mutation::Archive, "bulk").unwrap();
    let first = m.take_pending().unwrap().unwrap();
    m.complete_pending_with_id(first.seq, true, false, Some(ARCHIVED))
        .unwrap();
    let removed = Page {
        removed: vec!["b".into()],
        ..Page::default()
    };
    m.apply_sync(&removed, "{}", true).unwrap();
    m.apply_sync(&Page::default(), "{}", true).unwrap();
    let last = m.take_pending().unwrap().unwrap();
    assert_eq!(last.uid, "c");
    m.complete_pending_with_id(last.seq, true, false, Some("imap:other:3:2"))
        .unwrap();
    drop(store);
    let mut store = Store::open(dir.path(), &KEY).unwrap();
    let m = store.mailbox_mut("work").unwrap();
    assert_eq!(m.lost_edits().unwrap(), 1);
    let remaining = ["order", "third"];
    assert_eq!(m.check_undo("bulk").unwrap(), remaining);
    assert_eq!(m.undo("bulk").unwrap(), remaining);
    assert_eq!(m.message(ARCHIVED).unwrap().folder, "inbox");
    assert_eq!(m.message("imap:other:3:2").unwrap().folder, "inbox");
    assert_eq!(m.pending_counts().unwrap(), (2, 1));
    assert_eq!(m.lost_edits().unwrap(), 1);
    m.dismiss_lost().unwrap();
    assert_eq!(m.pending_counts().unwrap(), (2, 0));
}

#[test]
fn other_device_moved_a_queued_message_before_our_first_attempt() {
    for existing in [false, true] {
        let (_dir, mut store) = mailbox();
        let m = store.mailbox_mut("work").unwrap();
        m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
            .unwrap();
        let copy = arrivals(vec![identified(ARCHIVED, "archive")]);
        if existing {
            m.apply(&copy, None).unwrap();
        }
        m.mutate(&["order".into()], &Mutation::Archive, "move")
            .unwrap();
        if !existing {
            m.apply_sync(&copy, "{}", false).unwrap();
        }
        m.apply_sync(&missing_source(vec![]), "{}", true).unwrap();
        m.apply_sync(&Page::default(), "{}", true).unwrap();
        assert_eq!(m.lost_edits().unwrap(), u32::from(existing));
        m.undo("move").unwrap();
        if existing {
            assert_eq!(m.take_pending().unwrap(), None);
            assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
        } else {
            check_reversal(m, ARCHIVED);
        }
    }
}

#[test]
fn a_source_can_return_while_its_absence_is_being_checked() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    let seq = start_move(m, Mutation::Archive);
    m.uncertain_pending(seq).unwrap();
    m.apply_sync(&missing_source(vec![]), "{}", true).unwrap();
    m.undo("move").unwrap();
    for _ in 0..2 {
        m.apply_sync(&arrivals(vec![identified(SOURCE, "inbox")]), "{}", true)
            .unwrap();
    }
    assert_eq!(m.move_to_verify(0).unwrap().as_deref(), Some(SOURCE));
    assert_eq!(m.next_recheck(0).unwrap(), None);
    m.verify_move(SOURCE, true).unwrap();
    assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    assert_eq!(m.move_to_verify(0).unwrap(), None);
}

#[test]
fn backfilled_parent_cannot_break_a_move_or_redirect_its_undo() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    let mut reply = identified(SOURCE, "inbox");
    reply.thread_id.clear();
    reply.in_reply_to = "<parent@shop.test>".into();
    m.apply(&arrivals(vec![reply.clone()]), None).unwrap();
    let thread = reply.internet_id.clone();
    m.mutate(std::slice::from_ref(&thread), &Mutation::Archive, "move")
        .unwrap();
    let move_id = m.take_pending().unwrap().unwrap().seq;
    m.uncertain_pending(move_id).unwrap();
    let parent = Message {
        internet_id: reply.in_reply_to.clone(),
        ..message("p", "parent")
    };
    reply.id = ARCHIVED.into();
    reply.folder = "archive".into();
    let copy = arrivals(vec![reply.clone()]);
    m.apply_sync(&missing_source(vec![parent, reply]), "{}", false)
        .unwrap();
    m.apply_imap_page(&Page::default(), "{}", &["inbox".into()])
        .unwrap();
    assert!(m.take_pending().unwrap().is_none());
    assert_eq!(m.message(ARCHIVED).unwrap().thread_id, "parent");
    m.apply_imap_page(&Page::default(), "{}", &["archive".into()])
        .unwrap();
    assert_eq!(m.message(SOURCE), Err(Error::Unavailable));
    assert_eq!(m.thread("parent").unwrap().len(), 1);
    m.apply_sync(&copy, "{}", true).unwrap();
    assert_eq!(m.message(ARCHIVED).unwrap().thread_id, thread);
    assert_eq!(m.undo("move").unwrap(), [thread]);
    assert_eq!(m.take_pending().unwrap().unwrap().uid, ARCHIVED);
}

#[test]
fn mailbox_restore_cannot_reapply_an_edit_to_an_unrelated_message() {
    let (_dir, mut store) = mailbox();
    let m = store.mailbox_mut("work").unwrap();
    m.apply(&arrivals(vec![identified(SOURCE, "inbox")]), None)
        .unwrap();
    m.mutate(&["order".into()], &Mutation::Trash, "trash")
        .unwrap();
    let mut replacement = message(SOURCE, "renewal");
    replacement.internet_id = "<different@shop.test>".into();
    replacement.attachments.clear();
    m.apply_sync(&arrivals(vec![replacement]), "{}", true)
        .unwrap();
    assert!(!m.contains("order").unwrap());
    assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
    assert_eq!(m.lost_edits().unwrap(), 1);
    assert_eq!(m.take_pending().unwrap(), None);
    assert!(m.undo("trash").unwrap().is_empty());
    assert_eq!(m.lost_edits().unwrap(), 1);
    assert!(m.attachment(SOURCE, 0).is_err());
}
