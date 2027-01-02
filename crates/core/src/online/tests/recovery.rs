//! Reminders while a provider replays changes or restarts a listing after a cursor expires.
use super::super::{Fixture as Gmail, *};
use spoke_model::{Message, Page};
use spoke_store::SendOutcome;

/// A Gmail mailbox at rest whose follow-up is due. Returns the Message-ID that an answer refers to.
fn overdue() -> (Gmail, String) {
    let f = Gmail::gmail();
    let mut draft = f.draft();
    draft.remind_at = Some(now() - 5);
    draft.revision += 1;
    let parent = f.mailbox(|m| {
        m.save(&draft, now() - 45).unwrap();
        m.queue(&draft, now() - 40).unwrap();
        let job = m.claim(now()).unwrap().unwrap();
        m.settle(&job, SendOutcome::Submitted).unwrap();
        let copy = Message {
            account_id: m.account.id.clone(),
            id: "sent".into(),
            thread_id: "slot".into(),
            internet_id: job.internet_id.clone(),
            from: m.account.email.clone(),
            to: vec!["foo@example.org".into()],
            subject: "Review".into(),
            folder: "sent".into(),
            at: now() - 30,
            ..Default::default()
        };
        let page = Page {
            messages: vec![copy],
            ..Default::default()
        };
        m.apply(&page, None).unwrap();
        m.set_reminder_alerts(true).unwrap();
        job.internet_id
    });
    f.stream(Stream {
        cursor: Some("20".into()),
        ..Default::default()
    });
    (f, parent)
}
fn answer(parent: &str) -> Value {
    let mime = format!(
        "From: foo@example.org\r\nTo: local@example.org\r\nSubject: Re: Review\r\nMessage-ID: <answer@example.org>\r\nIn-Reply-To: <{0}>\r\nReferences: <{0}>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nLooks good.\r\n",
        parent.trim_matches(['<', '>'])
    );
    json!({"id":"answer","threadId":"slot","internalDate":(now() * 1000).to_string(),"labelIds":["INBOX"],"historyId":"40","raw":URL_SAFE_NO_PAD.encode(mime)})
}
fn gone(suffix: &'static str) -> Exchange {
    reply(Method::GET, suffix, 404, json!({}))
}
fn anchor() -> Exchange {
    get("profile", json!({"historyId":"41"}))
}
/// A page of older mail, all of it deleted since, with more behind it.
fn page(next: &str) -> Exchange {
    get("messages", json!({"messages":[],"nextPageToken":next}))
}

impl Gmail {
    fn mailbox<R>(&self, work: impl FnOnce(&mut Mailbox) -> R) -> R {
        let mut state = self.engine.lock().unwrap();
        work(state.store.mailbox_mut(&self.account.id).unwrap())
    }
    /// Gmail has one feed for all of its mail.
    fn stream(&self, stream: Stream) {
        let streams = vec![Stream {
            folder: "all".into(),
            ..stream
        }];
        let state = SyncState {
            streams,
            ..Default::default()
        };
        self.mailbox(|m| m.set("sync", &state)).unwrap();
    }
    fn started(&self) -> Option<i64> {
        let state = self.mailbox(|m| m.get::<SyncState>("sync")).unwrap();
        state.unwrap().streams[0].change_started
    }
    fn tune_start(&self, start: i64) {
        self.mailbox(|m| {
            let mut state = m.get::<SyncState>("sync").unwrap().unwrap();
            state.streams[0].change_started = Some(start);
            m.set("sync", &state).unwrap();
        });
    }
    /// The alert's ID and revision, and whether it may be shown at the given time.
    fn alert_at(&self, clock: i64) -> (Option<String>, Option<String>, bool) {
        let alert = self.mailbox(|m| alert_for_mailbox(m, clock)).unwrap();
        (alert.id, alert.revision, alert.notify)
    }
    fn notifies(&self) -> bool {
        self.alert_at(now()).2
    }
    fn check(&mut self) -> Result<Value> {
        self.engine.background(
            &self.account,
            &mut self.client,
            &Arc::default(),
            Instant::now() + Duration::from_secs(20),
            SyncMode::ReceiveOnly,
        )
    }
}

#[test]
fn expired_gmail_history_holds_an_alert_until_the_new_listing_finds_the_answer() {
    let (mut f, parent) = overdue();
    let (id, revision, notify) = f.alert_at(now());
    assert!(notify);
    f.wire.expect([gone("history")]);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    assert_eq!(f.alert_at(now()), (id.clone(), revision.clone(), false));
    f.restart();
    assert_eq!(f.alert_at(now()), (id.clone(), revision.clone(), false));

    f.wire.expect([anchor(), page("later")]);
    assert_eq!(f.sync(None).unwrap()["more"], true);
    assert_eq!(f.alert_at(now()), (id, revision, false));

    f.wire.expect([
        get(
            "messages",
            json!({"messages":[{"id":"answer"}],"nextPageToken":"years"}),
        ),
        get("messages/answer", answer(&parent)),
    ]);
    f.sync(None).unwrap();
    f.wire.done();
    assert_eq!(f.alert_at(now()), (None, None, false));
}

/// Leave both the older mail listing and the live history feed mid-page sequence.
fn paged_import_with_live_history() -> (Gmail, String) {
    let (f, parent) = overdue();
    f.stream(Stream::default());
    f.wire.expect([
        get("profile", json!({"historyId":"20"})),
        page("a"),
        get(
            "history?startHistoryId=20",
            json!({"historyId":"40","nextPageToken":"stale"}),
        ),
        get("messages?pageToken=a", json!({"nextPageToken":"b"})),
    ]);
    f.sync(None).unwrap();
    assert!(f.notifies());
    f.wake_page().unwrap();
    f.sync(None).unwrap();
    f.wire.done();
    (f, parent)
}

#[test]
fn expired_gmail_history_during_import_holds_the_alert_until_replay_finds_the_answer() {
    let (mut f, parent) = paged_import_with_live_history();
    let held = f.alert_at(now());
    assert!(held.0.is_some() && !held.2);
    f.wire
        .expect([gone("history?startHistoryId=20&pageToken=stale")]);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.wire.done();
    assert_eq!(f.alert_at(now()), held);
    f.restart();
    assert_eq!(f.alert_at(now()), held);

    f.wire.expect([
        get(
            "history?startHistoryId=20",
            json!({"historyId":"40","history":[
                {"id":"40","messagesAdded":[{"message":{"id":"answer"}}]}
            ]}),
        ),
        get("messages/answer?format=raw", answer(&parent)),
    ]);
    let replay = f.sync(None).unwrap();
    assert_eq!(replay["changed"], 1);
    assert_eq!(replay["more"], true);
    f.wire.done();
    assert_eq!(f.alert_at(now()), (None, None, false));
}

#[test]
fn expired_gmail_history_during_import_does_not_restart_the_alert_window() {
    let (mut f, _) = paged_import_with_live_history();
    // Make expiry measurably later than the first hold without sleeping.
    let start = now() - 3;
    f.mailbox(|m| {
        let mut sync = m.get::<SyncState>("sync").unwrap().unwrap();
        sync.gmail_history.as_mut().unwrap().feed.change_started = Some(start);
        m.set("sync", &sync).unwrap();
    });
    assert!(!f.alert_at(start).2);
    f.wire
        .expect([gone("history?startHistoryId=20&pageToken=stale")]);
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    f.wire.done();
    f.restart();
    assert!(!f.alert_at(start + 44).2);
    assert!(f.alert_at(start + 45).2);
}

#[test]
fn a_reply_check_that_runs_out_of_time_after_an_expired_cursor_leaves_the_alert_held() {
    let (mut f, parent) = overdue();
    assert!(f.notifies());
    let closed = Exchange {
        verb: Method::GET,
        suffix: "profile",
        reply: Err(Remote::WindowClosed),
    };
    f.wire.expect([gone("history"), closed]);
    assert_eq!(f.check().unwrap()["recovering"], true);
    f.wire.done();
    assert!(!f.notifies());

    // The next check reads the newest mail first and has the answer.
    f.restart();
    f.wire.expect([
        anchor(),
        get("messages", json!({"messages":[{"id":"answer"}]})),
        get("messages/answer", answer(&parent)),
        gone("messages/sent"),
    ]);
    f.check().unwrap();
    f.wire.done();
    assert_eq!(f.alert_at(now()).0, None);
}

#[test]
fn a_new_listing_holds_an_alert_for_one_window_across_restarts_and_further_expiry() {
    let (mut f, _) = overdue();
    f.wire.expect([gone("history")]);
    f.sync(None).unwrap();
    assert!(!f.notifies());
    let start = f.started().unwrap();
    let since = f
        .mailbox(|m| m.get::<Hold>(ALERT_HOLD))
        .unwrap()
        .unwrap()
        .since;
    // Pages of the listing, a restart, and the loss of its own token all belong to the same wait.
    f.wire
        .expect([anchor(), page("a"), page("b"), gone("messages")]);
    f.tune_start(start - 20);
    f.sync(None).unwrap();
    f.restart();
    f.sync(None).unwrap();
    assert_eq!(f.sync(None).unwrap()["recovering"], true);
    assert_eq!(f.started(), Some(start - 20));
    assert!(!f.alert_at(start + 24).2);
    assert!(f.alert_at(start + 25).2);

    // A feed that keeps losing its cursor starts over, but the alert has had its wait.
    f.stream(Stream {
        cursor: Some("41".into()),
        ..Default::default()
    });
    f.wire.expect([gone("history")]);
    f.sync(None).unwrap();
    f.wire.done();
    f.tune_start(since + 40);
    assert!(!f.alert_at(since + 44).2);
    f.restart();
    assert!(f.alert_at(since + 45).2);
    assert!(f.alert_at(since + 60).2);
}

#[test]
fn a_cursor_that_expires_after_a_long_break_gets_a_window_of_its_own() {
    let (f, _) = overdue();
    // The app was closed in the middle of a change feed, and its page token did not last.
    f.stream(Stream {
        cursor: Some("20".into()),
        next: Some("old".into()),
        change_started: Some(now() - 86400),
        ..Default::default()
    });
    assert!(f.notifies());
    f.wire.expect([gone("history")]);
    f.sync(None).unwrap();
    f.wire.done();
    assert!(!f.notifies());
}

#[test]
fn a_first_sync_never_holds_an_alert_even_if_its_page_expires() {
    let (mut f, _) = overdue();
    f.stream(Stream::default());
    f.wire
        .expect([anchor(), page("a"), gone("messages"), anchor(), page("b")]);
    for recovering in [Value::Null, json!(true), Value::Null] {
        assert_eq!(f.sync(None).unwrap()["recovering"], recovering);
        assert_eq!(f.started(), None);
        assert!(f.notifies());
        f.restart();
    }
    f.wire.done();
}

#[test]
fn a_new_listing_that_cannot_make_progress_releases_the_alert() {
    let (f, _) = overdue();
    f.wire.expect([gone("history")]);
    f.sync(None).unwrap();
    assert!(!f.notifies());

    f.wire
        .expect([reply(Method::GET, "profile", 500, json!({}))]);
    assert!(f.sync(None).is_err());
    assert!(f.notifies());
    f.wire.expect([anchor(), page("a")]);
    f.sync(None).unwrap();
    assert!(!f.notifies());

    f.wire
        .expect([reply(Method::GET, "messages", 429, json!({}))]);
    assert_eq!(f.sync(None), Err(Error::RateLimited));
    assert!(f.notifies());
    f.mailbox(|m| m.clear("retryAfter")).unwrap();
    assert!(!f.notifies());

    f.mailbox(|m| m.set("offline", &true)).unwrap();
    assert!(f.notifies());
    f.wire.done();
}

#[test]
fn an_expired_graph_inbox_holds_an_alert_until_the_same_check_reads_it_again() {
    use super::{
        ARCHIVE, INBOX, SENT, awaited, complete, delta, error, get as fetch, listing, step,
    };
    let (f, answer) = awaited(&[INBOX, ARCHIVE, SENT]);
    let ready = f.alert();
    assert_eq!(ready["notify"], true);
    let expired = || {
        let reply = error(410, "SyncStateNotFound");
        step(Method::GET, delta(INBOX, "1"), reply)
    };
    f.expect([expired()]);
    f.sync().unwrap();
    let waiting = f.alert();
    assert_eq!(waiting["notify"], false);
    assert_eq!(waiting["id"], ready["id"]);
    assert_eq!(waiting["revision"], ready["revision"]);

    // The inbox borrows the first page. Its replacement must not wait
    // behind an entire rotation of unrelated folders.
    f.tune(|sync| {
        sync.turn = 1;
        sync.streams[0].cursor = Some(delta(INBOX, "1"));
        sync.streams[0].change_started = None;
    });
    f.expect([
        expired(),
        fetch(
            listing(INBOX),
            complete(&[answer.state()], delta(INBOX, "9")),
        ),
    ]);
    let start = f.server().calls.len();
    f.check(SyncMode::ReceiveOnly).unwrap();
    f.done();
    let pages: Vec<_> = f.server().calls[start..]
        .iter()
        .filter(|call| call.path().ends_with("/messages/delta"))
        .take(2)
        .map(|call| call.target().to_owned())
        .collect();
    assert_eq!(pages, [delta(INBOX, "1"), listing(INBOX)]);
    assert!(f.alert()["id"].is_null());
}
