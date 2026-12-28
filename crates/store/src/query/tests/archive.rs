use super::*;
use spoke_model::Mutation;

fn message(account: &str, uid: &str, tid: &str, folder: &str, at: i64) -> Message {
    Message {
        account_id: account.into(),
        id: uid.into(),
        thread_id: tid.into(),
        internet_id: format!("{uid}@example.test"),
        from: "maya@example.test".into(),
        to: vec!["sales@example.test".into()],
        folder: folder.into(),
        at,
        subject: format!("Subject {uid}"),
        body: format!("Body {uid}"),
        revision: "17".into(),
        ..Default::default()
    }
}

fn rows(mailbox: &Mailbox, view: View) -> Vec<Row> {
    mailbox.list(view, "", 0, 100, Arc::default()).unwrap()
}

#[test]
fn clearing_a_conversation_with_a_sent_reply_is_visible_and_undoable() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    for account in ["work", "personal"] {
        let mailbox = store.mailbox_mut(account).unwrap();
        let old = message(account, "old", "quote", "archive", 1);
        let mut incoming = message(account, "incoming", "quote", "inbox", 10);
        incoming.unread = true;
        incoming.starred = true;
        incoming.labels = vec!["IMPORTANT".into(), "Label_7".into()];
        incoming.attachments.push(Attachment {
            name: "quote.txt".into(),
            mime: "text/plain".into(),
            data: "MQ==".into(),
        });
        let mut sent = message(account, "sent", "quote", "sent", 20);
        sent.from = mailbox.account.email.clone();
        sent.labels = vec!["SENT".into(), "Label_7".into()];
        mailbox
            .apply(
                &missing_page(vec![old.clone(), incoming.clone(), sent.clone()]),
                None,
            )
            .unwrap();
        let mut stored_incoming = incoming.clone();
        stored_incoming.attachments[0].data.clear();
        assert_eq!(rows(mailbox, View::Inbox).len(), 1);
        assert!(rows(mailbox, View::Archive).is_empty());

        assert_eq!(
            mailbox
                .mutate(&["quote".into()], &Mutation::Archive, "clear")
                .unwrap(),
            1
        );
        assert!(rows(mailbox, View::Inbox).is_empty());
        let done = rows(mailbox, View::Archive);
        assert_eq!(done.len(), 1);
        let row = &done[0];
        assert_eq!(row.thread_id, "quote");
        assert_eq!(row.folder, "sent");
        assert_eq!(row.subject, sent.subject);
        assert_eq!(row.at, sent.at);
        assert_eq!(row.count, 3);
        assert!(row.unread && row.starred && row.has_attachments);
        assert_eq!(rows(mailbox, View::Sent), done);
        let mut archived = stored_incoming.clone();
        archived.folder = "archive".into();
        assert_eq!(mailbox.message("incoming").unwrap(), archived);
        assert_eq!(
            mailbox.attachment("incoming", 0).unwrap(),
            incoming.attachments[0]
        );
        assert_eq!(mailbox.message("old").unwrap(), old);
        assert_eq!(mailbox.message("sent").unwrap(), sent);
        assert_eq!(
            mailbox
                .mutate(&["quote".into()], &Mutation::Archive, "clear-again")
                .unwrap(),
            0
        );
        assert_eq!(rows(mailbox, View::Archive), done);

        assert_eq!(mailbox.undo("clear").unwrap(), ["quote"]);
        assert!(rows(mailbox, View::Archive).is_empty());
        assert_eq!(rows(mailbox, View::Inbox).len(), 1);
        assert_eq!(mailbox.message("incoming").unwrap(), stored_incoming);
        assert_eq!(
            mailbox.attachment("incoming", 0).unwrap(),
            incoming.attachments[0]
        );
        assert_eq!(mailbox.message("old").unwrap(), old);
        assert_eq!(mailbox.message("sent").unwrap(), sent);
    }
}

#[test]
fn restoring_a_cleared_conversation_and_undoing_the_restore_updates_archive() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    for account in ["work", "personal"] {
        let mailbox = store.mailbox_mut(account).unwrap();
        let incoming = message(account, "incoming", "quote", "inbox", 10);
        let sent = message(account, "sent", "quote", "sent", 20);
        let draft = message(account, "draft", "quote", "drafts", 15);
        mailbox
            .apply(
                &missing_page(vec![incoming.clone(), sent.clone(), draft.clone()]),
                None,
            )
            .unwrap();
        assert!(rows(mailbox, View::Inbox)[0].in_inbox);
        assert_eq!(rows(mailbox, View::Inbox)[0].folder, "sent");
        mailbox
            .mutate(&["quote".into()], &Mutation::Archive, "clear")
            .unwrap();
        let done = rows(mailbox, View::Archive);
        assert_eq!(done.len(), 1);
        assert!(!done[0].in_inbox);

        assert_eq!(
            mailbox
                .mutate(
                    &["quote".into()],
                    &Mutation::Move {
                        folder: "inbox".into(),
                    },
                    "restore",
                )
                .unwrap(),
            1
        );
        assert_eq!(mailbox.message("sent").unwrap(), sent);
        assert_eq!(mailbox.message("draft").unwrap(), draft);
        assert!(rows(mailbox, View::Archive).is_empty());
        assert_eq!(rows(mailbox, View::Inbox).len(), 1);
        assert_eq!(mailbox.undo("restore").unwrap(), ["quote"]);
        assert!(rows(mailbox, View::Inbox).is_empty());
        assert_eq!(rows(mailbox, View::Archive), done);
        assert_eq!(mailbox.message("sent").unwrap(), sent);
        assert_eq!(mailbox.undo("clear").unwrap(), ["quote"]);
        assert!(rows(mailbox, View::Archive).is_empty());
        assert_eq!(mailbox.message("incoming").unwrap(), incoming);
    }
}

#[test]
fn an_inbox_reply_removes_a_conversation_from_archive_even_before_the_latest_sent_reply() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    for account in ["work", "personal"] {
        let mailbox = store.mailbox_mut(account).unwrap();
        for at in [15, 30] {
            let tid = format!("reply-{at}");
            let archived = message(account, &format!("old-{at}"), &tid, "archive", 10);
            let sent = message(account, &format!("sent-{at}"), &tid, "sent", 20);
            mailbox
                .apply_sync(&missing_page(vec![archived.clone(), sent]), "1", true)
                .unwrap();
            assert!(
                rows(mailbox, View::Archive)
                    .iter()
                    .any(|row| row.thread_id == tid)
            );
            let incoming = message(account, &format!("incoming-{at}"), &tid, "inbox", at);
            mailbox
                .apply_sync(&missing_page(vec![incoming]), "2", true)
                .unwrap();
            assert!(
                rows(mailbox, View::Archive)
                    .iter()
                    .all(|row| row.thread_id != tid)
            );
            let inbox = rows(mailbox, View::Inbox);
            let row = inbox.iter().find(|row| row.thread_id == tid).unwrap();
            assert_eq!(row.folder, if at < 20 { "sent" } else { "inbox" });
            assert_eq!(mailbox.message(&archived.id).unwrap(), archived);
            mailbox
                .snooze(&[tid], 100, &format!("snooze-{at}"))
                .unwrap();
            assert!(rows(mailbox, View::Archive).is_empty());
        }
    }
}

#[test]
fn archive_requires_an_archived_message_and_no_inbox_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    let cases: &[(&str, &[&str], bool)] = &[
        ("archive-only", &["archive"], true),
        ("archive-sent", &["archive", "sent"], true),
        ("sent-archive", &["sent", "archive"], true),
        ("archive-draft", &["archive", "drafts"], true),
        ("trash-archive", &["trash", "archive"], true),
        ("spam-archive", &["spam", "archive"], true),
        ("archive-inbox-sent", &["archive", "inbox", "sent"], false),
        ("inbox-archive", &["inbox", "archive"], false),
        ("archive-inbox", &["archive", "inbox"], false),
        ("inbox-only", &["inbox"], false),
        ("sent-only", &["sent"], false),
        ("sent-draft", &["sent", "drafts"], false),
        ("trash-only", &["trash"], false),
        ("spam-only", &["spam"], false),
        ("trash-sent", &["trash", "sent"], false),
        ("spam-sent", &["spam", "sent"], false),
        ("draft-only", &["drafts"], false),
        ("custom-folder", &["receipts"], false),
    ];
    for account in ["work", "personal"] {
        let mailbox = store.mailbox_mut(account).unwrap();
        let mut messages = vec![];
        for &(tid, folders, _) in cases {
            for (index, folder) in folders.iter().enumerate() {
                let mut mail = message(
                    account,
                    &format!("{tid}-{index}"),
                    tid,
                    folder,
                    index as i64,
                );
                mail.unread = true;
                mail.starred = true;
                // User labels and provider flags do not replace folder membership.
                mail.labels = vec!["IMPORTANT".into(), "Archive".into(), "Label_7".into()];
                if *folder == "sent" {
                    mail.labels.push("SENT".into());
                }
                messages.push(mail);
            }
        }
        mailbox
            .apply(&missing_page(messages.clone()), None)
            .unwrap();
        let mut actual: Vec<_> = rows(mailbox, View::Archive)
            .into_iter()
            .map(|row| row.thread_id)
            .collect();
        actual.sort();
        let mut expected: Vec<_> = cases
            .iter()
            .filter(|case| case.2)
            .map(|case| case.0.to_owned())
            .collect();
        expected.sort();
        assert_eq!(actual, expected, "{account}");
        for mail in messages {
            assert_eq!(mailbox.message(&mail.id).unwrap(), mail);
        }
    }
}

#[test]
fn archive_pages_keep_account_and_thread_identity_without_duplicate_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    for account in ["work", "personal"] {
        let mut messages = vec![];
        for (tid, at) in [("z", 30), ("a", 20), ("b", 20), ("reopened", 40)] {
            messages.push(message(account, &format!("{tid}-old"), tid, "archive", 1));
            messages.push(message(account, &format!("{tid}-filed"), tid, "archive", 2));
            messages.push(message(account, &format!("{tid}-sent"), tid, "sent", at));
            if tid == "reopened" {
                messages.push(message(account, "inbox", tid, "inbox", 3));
            }
        }
        store
            .mailbox_mut(account)
            .unwrap()
            .apply(&missing_page(messages), None)
            .unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    let expected = [
        ("personal", "z"),
        ("work", "z"),
        ("personal", "a"),
        ("personal", "b"),
        ("work", "a"),
        ("work", "b"),
    ];
    for page in [0..1, 1..3, 3..6, 6..9] {
        let result = pages
            .list(None, View::Archive, "", 0, page.clone(), Arc::default())
            .unwrap();
        let actual: Vec<_> = result
            .rows
            .iter()
            .map(|row| (row.account_id.as_str(), row.thread_id.as_str()))
            .collect();
        assert_eq!(actual, expected[page.start..page.end.min(expected.len())]);
        assert_eq!(result.more, page.end < expected.len());
        assert!(
            result
                .rows
                .iter()
                .all(|row| row.count == 3 && row.folder == "sent")
        );
    }
    for account in ["work", "personal"] {
        let result = pages
            .list(Some(account), View::Archive, "", 0, 1..3, Arc::default())
            .unwrap();
        assert!(!result.more);
        let actual: Vec<_> = result
            .rows
            .iter()
            .map(|row| (row.account_id.as_str(), row.thread_id.as_str()))
            .collect();
        assert_eq!(actual, [(account, "a"), (account, "b")]);
    }
}

#[test]
fn searching_from_archive_still_searches_all_mail_and_matches_individual_message_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = live_boxes(&dir);
    for account in ["work", "personal"] {
        let mut messages = vec![];
        for (tid, folders) in [
            ("done", vec!["archive", "sent"]),
            ("reopened", vec!["archive", "inbox"]),
            ("sent-only", vec!["sent"]),
            ("inbox-only", vec!["inbox"]),
        ] {
            for (index, folder) in folders.into_iter().enumerate() {
                let mut mail = message(
                    account,
                    &format!("{tid}-{index}"),
                    tid,
                    folder,
                    index as i64,
                );
                mail.body = "Filing details".into();
                mail.unread = true;
                messages.push(mail);
            }
        }
        store
            .mailbox_mut(account)
            .unwrap()
            .apply(&missing_page(messages), None)
            .unwrap();
    }
    let readers = store.inbox_readers().unwrap();
    let pages = readers.pages().unwrap();
    for query in ["filing", "is:unread", "filing in:archive", "filing in:sent"] {
        let archive = pages
            .list(None, View::Archive, query, 0, 0..20, Arc::default())
            .unwrap();
        let all = pages
            .list(None, View::All, query, 0, 0..20, Arc::default())
            .unwrap();
        assert_eq!(archive.rows, all.rows, "{query}");
        assert_eq!(
            archive.rows.len(),
            if query.contains("in:") { 4 } else { 8 }
        );
        if query.ends_with("in:archive") {
            for row in archive.rows {
                assert!(matches!(row.thread_id.as_str(), "done" | "reopened"));
                let hit = row.search_match.unwrap();
                assert_eq!(hit.folder, "archive");
                assert!(hit.earlier);
            }
        }
    }
    let whitespace = pages
        .list(None, View::Archive, "  \t ", 0, 0..20, Arc::default())
        .unwrap();
    assert_eq!(whitespace.rows.len(), 2);
    assert!(whitespace.rows.iter().all(|row| row.thread_id == "done"));
}
