use super::*;
use std::{collections::VecDeque, sync::Mutex};

const SOURCE: &str = "imap:SU5CT1g:1:2";
const ARCHIVED: &str = "imap:QXJjaGl2ZQ:2:94";
const RESTORED: &str = "imap:SU5CT1g:1:9";
const THREAD: &str = "renewal@example.test";
const KEY: [u8; 32] = [52; 32];
const CURRENT: &str =
    r#"{"v":1,"f":[{"n":"INBOX","v":1,"seen":1},{"n":"Archive","v":2,"seen":2}]}"#;

// Check the order as well as the UID. A write before the end of a pass
// could target a stale UID even if a later refresh repairs the cache.
#[derive(Debug)]
enum Call {
    Write(&'static str, Mutation, spoke_sync::Result<Option<String>>),
    Pull(Page),
    Limited(Page),
    Deadline(Option<Cancel>),
    RetryHeader(Page),
    Check(&'static str, spoke_sync::Result<bool>),
    Repair(&'static str),
    Missing(&'static str),
}
use Call::*;

struct Imap {
    settings: MailServerSettings,
    calls: Arc<Mutex<VecDeque<Call>>>,
}

impl Imap {
    fn next(&self) -> Call {
        self.calls
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected IMAP call")
    }
}

impl MailProtocol for Imap {
    fn settings(&self) -> &MailServerSettings {
        &self.settings
    }
    fn probe(&self) -> spoke_sync::Result<()> {
        Ok(())
    }
    fn receive(
        &self,
        id: &str,
        cursor: Option<&str>,
        _: u16,
        skip_failing: bool,
    ) -> spoke_sync::Result<(Page, Coverage)> {
        let (mut page, limited) = match self.next() {
            Pull(page) => (page, false),
            Limited(page) => (page, true),
            Deadline(stop) => {
                assert_eq!(cursor, Some("older"));
                assert!(!skip_failing);
                if let Some(stop) = stop {
                    stop.store(true, Ordering::Release);
                }
                return Err(Remote::WindowClosed);
            }
            RetryHeader(page) => {
                assert_eq!(cursor, Some("older"));
                assert!(skip_failing);
                (page, true)
            }
            other => panic!("unexpected pull before {other:?}"),
        };
        for m in &mut page.messages {
            m.account_id = id.into();
        }
        let coverage = Coverage {
            limited,
            ..Coverage::of(&page)
        };
        Ok((page, coverage))
    }
    fn find(&self, account_id: &str, uid: &str) -> spoke_sync::Result<Message> {
        let Repair(expected) = self.next() else {
            panic!("unexpected IMAP body lookup of {uid}")
        };
        assert_eq!(uid, expected);
        Ok(Message {
            account_id: account_id.into(),
            thread_id: uid.into(),
            ..mail(uid)
        })
    }
    fn imap_present(&self, _: &str, uid: &str) -> spoke_sync::Result<bool> {
        let (expected, result) = match self.next() {
            Missing(expected) => (expected, Ok(false)),
            Check(expected, result) => (expected, result),
            other => panic!("unexpected lookup of {uid} before {other:?}"),
        };
        assert_eq!(uid, expected);
        result
    }
    fn change(&self, uid: &str, op: &Mutation) -> spoke_sync::Result<Option<String>> {
        let Write(expected, action, result) = self.next() else {
            panic!("unexpected {op:?} on {uid}")
        };
        assert_eq!(uid, expected);
        assert_eq!(op, &action);
        result
    }
    fn imap_change(
        &self,
        uid: &str,
        op: &Mutation,
        _: &str,
        before_move: &mut dyn FnMut(&str) -> spoke_sync::Result<()>,
    ) -> spoke_sync::Result<Option<String>> {
        let result = self.change(uid, op);
        if op == &Mutation::Archive && result != Err(Remote::NotFound) {
            before_move(ARCHIVED)?;
        }
        result
    }
    fn submit(
        &self,
        _: &Account,
        _: &Draft,
        _: Option<&Message>,
        _: &str,
        _: &spoke_sync::DeliveryOptions,
    ) -> spoke_sync::Result<()> {
        panic!("unexpected SMTP submission")
    }
}

fn run<const N: usize>(
    app: &Engine,
    id: &str,
    calls: [Call; N],
    mode: SyncMode,
    cancel: &Cancel,
) -> Result<Value> {
    let calls = Arc::new(Mutex::new(VecDeque::from(calls)));
    let status = app.refresh_servers(id, mode, cancel, |settings, _| {
        Ok(Imap {
            settings,
            calls: calls.clone(),
        })
    });
    let remaining = calls.lock().unwrap();
    assert!(remaining.is_empty(), "missing IMAP calls: {remaining:?}");
    status
}

fn refresh<const N: usize>(app: &Engine, id: &str, calls: [Call; N], more: bool, incomplete: bool) {
    let status = run(app, id, calls, SyncMode::Foreground, &Arc::default()).unwrap();
    assert_eq!(status["more"], more);
    assert_eq!(status["incomplete"], incomplete);
}

fn mail(uid: &str) -> Message {
    Message {
        id: uid.into(),
        internet_id: THREAD.into(),
        from: "alice@example.test".into(),
        at: 11111,
        subject: "Annual renewal".into(),
        body: "Renew by Friday.".into(),
        folder: if matches!(uid, SOURCE | RESTORED) {
            "inbox"
        } else {
            "archive"
        }
        .into(),
        unread: true,
        ..Default::default()
    }
}

fn page(messages: Vec<Message>) -> Call {
    Pull(Page {
        messages,
        cursor: Some(CURRENT.into()),
        ..Page::default()
    })
}

fn start(app: &Engine, op: Mutation) -> String {
    let id = fake(Provider::Imap).register(app);
    refresh(app, &id, [page(vec![mail(SOURCE)])], false, false);
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    assert_eq!(m.mutate(&[THREAD.into()], &op, "edit").unwrap(), 1);
    id
}

fn undo(app: &Engine, id: &str) {
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(id).unwrap();
    assert_eq!(m.pending_counts().unwrap(), (1, 0));
    assert_eq!(m.undo("edit").unwrap(), vec![THREAD]);
    assert_eq!(m.pending_counts().unwrap(), (1, 0));
    assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
    assert!(m.message(SOURCE).unwrap().unread);
}

fn expire_backoff(app: &Engine, id: &str) {
    let state = app.lock().unwrap();
    let m = state.store.mailbox(id).unwrap();
    assert!(m.get::<i64>("writeRetryAfter").unwrap().is_some());
    m.clear("writeRetryAfter").unwrap();
}

fn check_restored(app: &Engine, id: &str) {
    let reverse = Mutation::Move {
        folder: "inbox".into(),
    };
    refresh(
        app,
        id,
        [
            Write(ARCHIVED, reverse, Ok(Some(RESTORED.into()))),
            page(vec![mail(RESTORED)]),
        ],
        false,
        false,
    );
    let state = app.lock().unwrap();
    let m = state.store.mailbox(id).unwrap();
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
    let thread = m.thread(THREAD).unwrap();
    assert_eq!(thread.len(), 1);
    assert_eq!(thread[0].id, RESTORED);
    assert_eq!(thread[0].folder, "inbox");
}

#[test]
fn imap_deadlines_retry_headers_across_restarts_and_keep_repair_queued() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Engine::open(dir.path(), &KEY).unwrap();
    let app = open();
    let id = fake(Provider::Imap).register(&app);
    let first = Pull(Page {
        messages: vec![Message {
            internet_id: "first@example.test".into(),
            ..mail(RESTORED)
        }],
        next: Some("older".into()),
        ..Page::default()
    });
    let status = run(
        &app,
        &id,
        [first, Deadline(None)],
        SyncMode::Background,
        &Arc::default(),
    )
    .unwrap();
    assert_eq!(status["changed"], 1);
    assert_eq!(status["more"], true);
    assert_eq!(status["incomplete"], true);
    drop(app);

    let app = open();
    let stop = Cancel::default();
    assert_eq!(
        run(
            &app,
            &id,
            [Deadline(Some(stop.clone()))],
            SyncMode::Foreground,
            &stop,
        ),
        Err(Error::Cancelled)
    );
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.message(RESTORED).unwrap().body, mail(RESTORED).body);
        assert_eq!(m.get::<Checkpoint>("sync").unwrap().unwrap().failures, 1);
        assert!(!settling(m, now()).unwrap());
    }
    assert_eq!(
        run(
            &app,
            &id,
            [Deadline(None)],
            SyncMode::Foreground,
            &Arc::default(),
        ),
        Err(Error::Offline)
    );
    drop(app);

    let app = open();
    let mut header = mail(SOURCE);
    header.body.clear();
    header.labels.push(spoke_sync::BODY_UNAVAILABLE.into());
    let partial = RetryHeader(Page {
        messages: vec![header],
        next: Some("remaining".into()),
        ..Page::default()
    });
    refresh(&app, &id, [partial], true, true);
    drop(app);

    let app = open();
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        let saved = m.get::<Checkpoint>("sync").unwrap().unwrap();
        assert_eq!(saved.next.as_deref(), Some("remaining"));
        assert_eq!(saved.failures, 0);
        let header = m.message(SOURCE).unwrap();
        assert!(spoke_sync::body_unavailable(&header) && header.body.is_empty());
        assert_eq!(header.subject, mail(SOURCE).subject);
        assert_eq!(m.next_recheck(i64::MAX).unwrap().as_deref(), Some(SOURCE));
    }
    // The interrupted page leaves the pass limited. Later mail arrives
    // before a clean pass can repair the stalled body.
    let later = Message {
        internet_id: "later@example.test".into(),
        ..mail(ARCHIVED)
    };
    refresh(&app, &id, [page(vec![later])], false, true);
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(
            m.message(ARCHIVED).unwrap().internet_id,
            "later@example.test"
        );
        assert!(spoke_sync::body_unavailable(&m.message(SOURCE).unwrap()));
    }
    refresh(&app, &id, [page(vec![]), Repair(SOURCE)], false, false);
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert_eq!(m.message(SOURCE).unwrap().body, mail(SOURCE).body);
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
}

#[test]
fn imap_deadlines_preserve_the_original_live_alert_window() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = fake(Provider::Imap).register(&app);
    refresh(&app, &id, [page(vec![])], false, false);
    let live = Pull(Page {
        next: Some("older".into()),
        ..Page::default()
    });
    refresh(&app, &id, [live], true, true);
    let start = {
        let state = app.lock().unwrap();
        change_started(state.store.mailbox(&id).unwrap())
            .unwrap()
            .unwrap()
    };
    run(
        &app,
        &id,
        [Deadline(None)],
        SyncMode::ReceiveOnly,
        &Arc::default(),
    )
    .unwrap();
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert!(settling(m, start + 44).unwrap());
    assert!(!settling(m, start + 45).unwrap());
}

#[test]
fn a_completed_imap_listing_can_repair_a_missing_body() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = fake(Provider::Imap).register(&app);
    let mut placeholder = mail(SOURCE);
    placeholder.body.clear();
    placeholder.labels.push(spoke_sync::BODY_UNAVAILABLE.into());
    refresh(
        &app,
        &id,
        [page(vec![placeholder]), Repair(SOURCE)],
        false,
        false,
    );
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let state = app.lock().unwrap();
    let store = state.store.mailbox(&id).unwrap();
    let repaired = store.message(SOURCE).unwrap();
    assert_eq!(repaired.body, mail(SOURCE).body);
    assert_eq!(repaired.thread_id, THREAD);
    assert!(!store.status().unwrap().0);
    assert_eq!(store.next_recheck(i64::MAX).unwrap(), None);
}

#[test]
fn an_older_archived_copy_cannot_receive_undo_after_a_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
            page(vec![mail(SOURCE)]),
            Missing(SOURCE),
        ],
        false,
        true,
    );
    undo(&app, &id);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    expire_backoff(&app, &id);
    let old = "imap:QXJjaGl2ZQ:2:93";
    refresh(&app, &id, [page(vec![mail(old)])], false, true);
    refresh(&app, &id, [page(vec![])], false, false);
    let state = app.lock().unwrap();
    let mailbox = state.store.mailbox(&id).unwrap();
    assert_eq!(mailbox.lost_edits().unwrap(), 1);
    assert_eq!(mailbox.ready_edits().unwrap(), 0);
    assert_eq!(mailbox.message(old).unwrap().folder, "archive");
}

#[test]
fn committed_move_with_lost_reply_requires_a_direct_check_before_undo() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    // A stale list still shows the source. The individual lookup proves it is gone.
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
            page(vec![mail(SOURCE)]),
            Missing(SOURCE),
        ],
        false,
        true,
    );
    undo(&app, &id);
    drop(app);

    let app = Engine::open(dir.path(), &KEY).unwrap();
    expire_backoff(&app, &id);
    // Renumbering a different folder must not block this Undo.
    let cursor = r#"{"v":1,"f":[{"n":"INBOX","v":1,"seen":1},{"n":"Sent","v":2,"seen":2}]}"#;
    let arrival = Page {
        messages: vec![mail(ARCHIVED)],
        cursor: Some(cursor.into()),
        ..Page::default()
    };
    refresh(&app, &id, [Pull(arrival)], true, false);
    check_restored(&app, &id);
}

#[test]
fn undo_after_renumbering_never_moves_a_preexisting_archive_copy() {
    for (partial, archive_first) in [(false, false), (true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let id = start(&app, Mutation::Archive);
        // MOVE lost its reply. The folder can be renumbered before the
        // direct lookup, or after a lookup during the rebuild saw no UID.
        let check = if archive_first {
            Missing(SOURCE)
        } else {
            Check(SOURCE, Err(Remote::Conflict))
        };
        refresh(
            &app,
            &id,
            [
                Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
                page(vec![mail(SOURCE)]),
                check,
            ],
            false,
            true,
        );
        undo(&app, &id);
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        expire_backoff(&app, &id);
        let mut state = app.lock().unwrap();
        let mut restored = mail(SOURCE);
        restored.id = "imap:SU5CT1g:2:2".into();
        restored.account_id = id.clone();
        let mut copy = mail(ARCHIVED);
        copy.account_id = id.clone();
        let cursor = r#"{"v":1,"f":[{"n":"INBOX","v":2,"seen":2}],"complete":["archive"]}"#;
        if archive_first {
            // A failed STATUS leaves yesterday's validity in the cursor.
            // Archive may finish before INBOX can be checked again.
            let skipped = r#"{"v":1,"f":[{"n":"INBOX","v":1,"q":true}],"complete":["archive"]}"#;
            for checkpoint in [skipped, cursor] {
                let earlier = Page {
                    messages: vec![copy.clone()],
                    next: Some(checkpoint.into()),
                    ..Page::default()
                };
                commit_page(&mut state, &id, &earlier, checkpoint, true).unwrap();
                let m = state.store.mailbox(&id).unwrap();
                assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
                assert_eq!(m.ready_edits().unwrap(), 0);
            }
        }
        let mut messages = vec![restored.clone()];
        if !archive_first {
            messages.push(copy);
        }
        let page = Page {
            messages,
            removed: vec![SOURCE.into()],
            cursor: Some(cursor.into()),
            ..Page::default()
        };
        commit_page(&mut state, &id, &page, cursor, partial).unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
        assert_eq!(m.message(&restored.id).unwrap().folder, "inbox");
        assert!(m.message(SOURCE).is_err());
        assert_eq!(m.ready_edits().unwrap(), 0);
        assert_eq!(m.move_to_verify(i64::MAX).unwrap(), None);
        assert_eq!(m.lost_edits().unwrap(), 1);
    }
}

#[test]
fn losing_the_entire_source_folder_never_retargets_undo() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
            page(vec![mail(SOURCE)]),
            Missing(SOURCE),
        ],
        false,
        true,
    );
    undo(&app, &id);
    expire_backoff(&app, &id);
    let cursor = r#"{"v":1,"f":[{"n":"Archive","v":2,"seen":2}],"complete":["archive"]}"#;
    for (partial, incomplete) in [(true, true), (true, true), (false, true), (false, false)] {
        let page = Page {
            messages: vec![mail(ARCHIVED)],
            cursor: Some(cursor.into()),
            ..Page::default()
        };
        let call = if partial { Limited(page) } else { Pull(page) };
        refresh(&app, &id, [call], false, incomplete);
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.ready_edits().unwrap(), 0);
        assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
        if partial {
            assert!(m.message(SOURCE).is_ok());
            assert_eq!(m.lost_edits().unwrap(), 0);
        }
    }
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert!(m.message(SOURCE).is_err());
    assert_eq!(m.lost_edits().unwrap(), 1);
}

#[test]
fn a_fresh_listing_retires_invalid_uids_even_without_a_removal_list() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
            page(vec![mail(SOURCE)]),
            Check(SOURCE, Err(Remote::Conflict)),
        ],
        false,
        true,
    );
    undo(&app, &id);
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    // A reset schedules every old UID for recheck. The new cursor has
    // never seen these UIDs so it won't report them in page.removed.
    m.mark_gap(None).unwrap();
    let cursor = r#"{"v":1,"f":[{"n":"INBOX","v":2,"seen":2}]}"#;
    let mut restored = mail(SOURCE);
    restored.id = "imap:SU5CT1g:2:2".into();
    restored.account_id = id.clone();
    let page = Page {
        messages: vec![restored.clone()],
        cursor: Some(cursor.into()),
        ..Page::default()
    };
    commit_page(&mut state, &id, &page, cursor, true).unwrap();
    assert!(state.store.mailbox(&id).unwrap().message(SOURCE).is_ok());
    commit_page(&mut state, &id, &page, cursor, false).unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert!(m.message(SOURCE).is_err());
    assert_eq!(m.message(&restored.id).unwrap().folder, "inbox");
    assert_eq!(m.move_to_verify(i64::MAX).unwrap(), None);
    assert_eq!(m.next_recheck(i64::MAX).unwrap(), None);
    assert_eq!(m.lost_edits().unwrap(), 1);
    assert_eq!(m.ready_edits().unwrap(), 0);
}

#[test]
fn move_without_copyuid_defers_undo_until_the_last_page_rules_out_duplicates() {
    for duplicate in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let id = start(&app, Mutation::Archive);
        refresh(
            &app,
            &id,
            [
                Write(SOURCE, Mutation::Archive, Ok(None)),
                Pull(Page {
                    messages: vec![mail(ARCHIVED)],
                    next: Some("older".into()),
                    ..Page::default()
                }),
            ],
            true,
            true,
        );
        undo(&app, &id);
        if duplicate {
            let other = "imap:QXJjaGl2ZQ:2:95";
            refresh(&app, &id, [page(vec![mail(other)])], false, true);
            refresh(&app, &id, [page(vec![])], false, false);
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            assert_eq!(m.pending_counts().unwrap(), (0, 1));
            assert_eq!(m.lost_edits().unwrap(), 1);
            for uid in [ARCHIVED, other] {
                assert_eq!(m.message(uid).unwrap().folder, "archive");
            }
        } else {
            refresh(&app, &id, [page(vec![])], true, false);
            check_restored(&app, &id);
        }
    }
}

#[test]
fn ambiguous_store_echo_preserves_the_original_flag_for_undo() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let read = Mutation::Read { value: true };
    let id = start(&app, read.clone());
    let echo = Message {
        unread: false,
        ..mail(SOURCE)
    };
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, read, Err(Remote::Ambiguous)),
            page(vec![echo.clone()]),
        ],
        false,
        false,
    );
    undo(&app, &id);
    refresh(&app, &id, [page(vec![echo])], false, false);
    expire_backoff(&app, &id);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Read { value: false }, Ok(None)),
            page(vec![mail(SOURCE)]),
        ],
        false,
        false,
    );
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert!(m.message(SOURCE).unwrap().unread);
    assert_eq!(m.pending_counts().unwrap(), (0, 0));
}

#[test]
fn source_gone_before_write_cannot_retarget_undo_to_an_unsynced_copy() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::NotFound)),
            Pull(Page {
                messages: vec![mail(ARCHIVED)],
                removed: vec![SOURCE.into()],
                cursor: Some(CURRENT.into()),
                ..Page::default()
            }),
        ],
        false,
        true,
    );
    // The copy could have been in Archive before Spoke saw the Inbox.
    // Losing the source cannot turn that copy into a target for Undo.
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    refresh(&app, &id, [page(vec![])], false, false);
    let mut state = app.lock().unwrap();
    let m = state.store.mailbox_mut(&id).unwrap();
    m.undo("edit").unwrap();
    assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
    assert!(m.message(SOURCE).is_err());
    assert_eq!(m.ready_edits().unwrap(), 0);
    assert!(m.take_pending().unwrap().is_none());
}

#[test]
fn confirmed_uid_is_retired_if_archive_is_renumbered_before_the_first_echo() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    {
        let mut state = app.lock().unwrap();
        let mailbox = state.store.mailbox_mut(&id).unwrap();
        let change = mailbox.take_pending().unwrap().unwrap();
        mailbox
            .complete_pending_with_id(change.seq, true, false, Some(ARCHIVED))
            .unwrap();
    }
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let mut state = app.lock().unwrap();
    let mut replacement = mail("imap:QXJjaGl2ZQ:3:1");
    replacement.account_id = id.clone();
    let cursor = r#"{"v":1,"f":[{"n":"INBOX","v":1,"seen":1},{"n":"Archive","v":3,"seen":3}]}"#;
    // The old archive UID was only in COPYUID and never in a listing.
    // No page.removed entry will be delivered for it.
    let arrival = Page {
        messages: vec![replacement.clone()],
        cursor: Some(cursor.into()),
        ..Page::default()
    };
    commit_page(&mut state, &id, &arrival, cursor, true).unwrap();
    assert!(state.store.mailbox(&id).unwrap().message(ARCHIVED).is_ok());
    let end = Page {
        cursor: Some(cursor.into()),
        ..Page::default()
    };
    commit_page(&mut state, &id, &end, cursor, false).unwrap();
    let mailbox = state.store.mailbox_mut(&id).unwrap();
    assert!(mailbox.message(ARCHIVED).is_err());
    assert_eq!(mailbox.message(&replacement.id).unwrap().folder, "archive");
    assert_eq!(mailbox.thread(THREAD).unwrap().len(), 1);
    mailbox.undo("edit").unwrap();
    assert_eq!(mailbox.ready_edits().unwrap(), 0);
    assert_eq!(mailbox.lost_edits().unwrap(), 0);
}

#[test]
fn a_limited_or_paged_refresh_verifies_the_source_and_defers_failed_lookups() {
    for (paged, answer) in [
        (false, Ok(true)),
        (true, Ok(true)),
        (false, Err(Remote::Server)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let id = start(&app, Mutation::Archive);
        let pull = if paged {
            Pull(Page {
                next: Some("older".into()),
                ..Page::default()
            })
        } else {
            Limited(Page {
                cursor: Some("limited".into()),
                ..Page::default()
            })
        };
        refresh(
            &app,
            &id,
            [
                Write(SOURCE, Mutation::Archive, Err(Remote::Ambiguous)),
                pull,
                Check(SOURCE, answer),
            ],
            paged,
            true,
        );
        drop(app);
        let app = Engine::open(dir.path(), &KEY).unwrap();
        expire_backoff(&app, &id);
        if answer.is_ok() {
            refresh(
                &app,
                &id,
                [
                    Write(SOURCE, Mutation::Archive, Ok(Some(ARCHIVED.into()))),
                    page(vec![mail(ARCHIVED)]),
                ],
                false,
                false,
            );
        } else {
            refresh(&app, &id, [page(vec![])], false, true);
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            assert!(m.move_to_verify(now()).unwrap().is_none());
            assert_eq!(
                m.move_to_verify(now() + 3600).unwrap().as_deref(),
                Some(SOURCE)
            );
        }
    }
}

#[test]
fn an_imap_conflict_never_repeats_the_move_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = start(&app, Mutation::Archive);
    refresh(
        &app,
        &id,
        [
            Write(SOURCE, Mutation::Archive, Err(Remote::Conflict)),
            page(vec![mail(ARCHIVED), mail(SOURCE)]),
        ],
        false,
        false,
    );
    for _ in 0..2 {
        refresh(&app, &id, [page(vec![])], false, false);
    }
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert_eq!(m.pending_counts().unwrap(), (0, 1));
    assert_eq!(m.message(SOURCE).unwrap().folder, "inbox");
    assert_eq!(m.message(ARCHIVED).unwrap().folder, "archive");
}

#[test]
fn a_reversed_imap_generation_keeps_both_messages_through_restart() {
    let dir = tempfile::tempdir().unwrap();
    let app = Engine::open(dir.path(), &KEY).unwrap();
    let id = fake(Provider::Imap).register(&app);
    let mut first = mail(SOURCE);
    first.id = "imap:SU5CT1g:1:1".into();
    let mut second = mail(SOURCE);
    second.subject = "Other conversation".into();
    second.internet_id = "other@example.test".into();
    refresh(
        &app,
        &id,
        [page(vec![first.clone(), second.clone()])],
        false,
        false,
    );

    // UID 2 used to be the second message. The first page now brings the
    // first one under UID 2. The checkpoint retains generation 1, UIDs 1–2.
    let cursor = r#"{"v":1,"g":[{"n":"INBOX","v":1,"u":"AQE"}]}"#;
    first.id = "imap:SU5CT1g:2:2".into();
    refresh(
        &app,
        &id,
        [Pull(Page {
            messages: vec![first.clone()],
            next: Some(cursor.into()),
            ..Page::default()
        })],
        true,
        true,
    );
    drop(app);
    let app = Engine::open(dir.path(), &KEY).unwrap();
    {
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert_eq!(m.count(), Ok(2));
        assert_eq!(m.thread(THREAD).unwrap()[0].id, first.id);
        assert_eq!(m.thread("other@example.test").unwrap()[0].id, SOURCE);
    }
    second.id = "imap:SU5CT1g:2:1".into();
    refresh(
        &app,
        &id,
        [Pull(Page {
            messages: vec![second.clone()],
            removed: vec![SOURCE.into(), "imap:SU5CT1g:1:1".into()],
            cursor: Some("complete".into()),
            ..Page::default()
        })],
        false,
        false,
    );
    let state = app.lock().unwrap();
    let m = state.store.mailbox(&id).unwrap();
    assert_eq!(m.count(), Ok(2));
    assert_eq!(m.thread(THREAD).unwrap()[0].id, first.id);
    assert_eq!(m.thread("other@example.test").unwrap()[0].id, second.id);
}
