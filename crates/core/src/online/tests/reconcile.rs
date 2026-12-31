use super::*;
use spoke_store::SendOutcome;

fn queue(f: &Fixture) {
    let draft = f.draft();
    f.engine
        .lock()
        .unwrap()
        .store
        .mailbox_mut(&f.account.id)
        .unwrap()
        .queue(&draft, now() - 40)
        .unwrap();
}

fn uncertain(f: &Fixture, started: i64) -> String {
    queue(f);
    let mut state = f.engine.lock().unwrap();
    let m = state.store.mailbox_mut(&f.account.id).unwrap();
    let job = m.claim(started).unwrap().unwrap();
    m.settle(&job, SendOutcome::Unknown).unwrap();
    job.internet_id
}

fn interrupted(error: Remote) -> Exchange {
    Exchange {
        verb: Method::GET,
        suffix: "messages",
        reply: Err(error),
    }
}

fn send_and_receive(f: &Fixture, first: &str, second: &str) {
    queue(f);
    f.wire.expect([
        reply(Method::POST, "messages/send", 200, json!({"id":"other"})),
        get("profile", json!({"historyId":"20"})),
        get("messages", json!({"messages":[{"id":"arrival"}]})),
        get("messages/arrival", raw("arrival", "New order")),
    ]);
    f.wake_page().unwrap();
    f.wire.done();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    assert_eq!(m.message("arrival").unwrap().subject, "New order");
    let pending = m.uncertain_sends().unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].internet_id, first);
    assert_eq!(pending[1].internet_id, second);
    assert_eq!(m.get::<i64>("retryAfter").unwrap(), None);
}

fn confirm_second_first(f: &Fixture, first: &str, second: &str) {
    // The second lookup must go first. Only its headers match this hit.
    f.wire.expect([
        get("messages", json!({"messages":[{"id":"sent2"}]})),
        get(
            "messages/sent2",
            json!({
                "id":"sent2", "labelIds":["SENT"], "payload":{"headers":[
                    {"name":"From","value":f.account.email},
                    {"name":"Message-ID","value":format!("<{second}>")}
                ]}
            }),
        ),
        get("messages", json!({})),
        get("messages", json!({})),
        get("history", json!({"historyId":"22"})),
    ]);
    f.wake_page().unwrap();
    f.wire.done();
    let state = f.engine.lock().unwrap();
    let m = state.store.mailbox(&f.account.id).unwrap();
    let pending = m.uncertain_sends().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].internet_id, first);
    assert_eq!(m.get::<i64>("reconcileRetryAfter").unwrap(), None);
}

#[test]
fn interrupted_sent_lookup_yields_across_restart_and_rotates_on_retry() {
    for (remote, expected) in [
        (Remote::WindowClosed, Error::Cancelled),
        (Remote::Offline, Error::Offline),
    ] {
        let mut f = Fixture::gmail();
        let first = uncertain(&f, now() - 2);
        let second = uncertain(&f, now() - 1);
        f.wire.expect([interrupted(remote)]);
        let before = now();
        assert_eq!(f.wake_page(), Err(expected));
        f.restart();
        {
            let state = f.engine.lock().unwrap();
            let m = state.store.mailbox(&f.account.id).unwrap();
            let retry = m.get::<i64>("reconcileRetryAfter").unwrap().unwrap();
            assert!((before + 300..=now() + 300).contains(&retry));
            assert_eq!(m.get::<i64>("retryAfter").unwrap(), None);
        }

        send_and_receive(&f, &first, &second);
        // Even after the incoming turn, rapid wakes respect the short pause.
        f.wire.expect([get("history", json!({"historyId":"21"}))]);
        f.wake_page().unwrap();
        f.wire.done();
        {
            let state = f.engine.lock().unwrap();
            let m = state.store.mailbox(&f.account.id).unwrap();
            m.set("reconcileRetryAfter", &(now() - 1)).unwrap();
        }
        confirm_second_first(&f, &first, &second);
    }
}

#[test]
fn expired_sent_pause_still_yields_to_incoming_after_outbox_only_push_and_restart() {
    let mut f = Fixture::gmail();
    let first = uncertain(&f, now() - 2);
    let second = uncertain(&f, now() - 1);
    f.wire.expect([interrupted(Remote::WindowClosed)]);
    assert_eq!(f.wake_page(), Err(Error::Cancelled));
    {
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        // The five-minute pause expired 25 minutes before this wake.
        m.set("reconcileRetryAfter", &(now() - 25 * 60)).unwrap();
    }
    f.restart();
    queue(&f);
    f.wire.expect([reply(
        Method::POST,
        "messages/send",
        200,
        json!({"id":"outbox-only"}),
    )]);
    f.engine
        .push(&f.account.id, &f.client, &Arc::default(), None)
        .unwrap();
    f.wire.done();
    f.restart();

    // Cancelling before the read cannot use up the incoming turn either.
    let cancelled = Cancel::default();
    cancelled.store(true, Ordering::Release);
    assert_eq!(
        f.engine
            .pull_page(&f.account, &f.client, None, &cancelled, Poll::Wake),
        Err(Error::Cancelled)
    );
    send_and_receive(&f, &first, &second);
    confirm_second_first(&f, &first, &second);
}

#[test]
fn inaccessible_sent_lookup_rotates_without_blocking_send_or_incoming() {
    for failure in [
        reply(Method::GET, "messages", 403, json!({"error":{"code":403}})),
        interrupted(Remote::Forbidden),
        interrupted(Remote::Server),
    ] {
        let f = Fixture::gmail();
        let first = uncertain(&f, now() - 2);
        let second = uncertain(&f, now() - 1);
        f.wire.expect([failure]);
        send_and_receive(&f, &first, &second);
        confirm_second_first(&f, &first, &second);
    }
}

#[test]
fn sent_lookup_preserves_provider_throttles_and_account_errors() {
    let f = Fixture::gmail();
    uncertain(&f, now());
    for (remote, expected) in [
        (Remote::Unauthorized, Error::Unauthorized),
        (Remote::AccountMismatch, Error::WrongAccount),
        (Remote::AddressChanged, Error::AddressChanged),
        (Remote::Certificate, Error::Certificate),
        (Remote::RateLimited { retry_after: 241 }, Error::RateLimited),
    ] {
        f.wire.expect([interrupted(remote)]);
        let before = now();
        assert_eq!(f.wake_page(), Err(expected));
        f.wire.done();
        let state = f.engine.lock().unwrap();
        let m = state.store.mailbox(&f.account.id).unwrap();
        assert_eq!(m.get::<i64>("reconcileRetryAfter").unwrap(), None);
        assert_eq!(m.uncertain_sends().unwrap().len(), 1);
        if matches!(remote, Remote::RateLimited { .. }) {
            assert!(m.get::<i64>("retryAfter").unwrap().unwrap() >= before + 241);
        }
    }
}

mod graph_retry {
    use super::*;

    const SUBJECT: &str = "graph-retry";
    const ME: &str = "dana@northwind.example";
    const SENT: &str = "mailFolders/sentitems/messages";

    struct Graph<'a> {
        wire: &'a Wire,
    }

    impl Transport for Graph<'_> {
        fn execute(&self, request: WireRequest) -> spoke_sync::Result<Response> {
            assert_eq!(request.url().host_str(), Some("graph.microsoft.com"));
            // No second POST is safe while the Sent lookup is failing.
            assert_eq!(request.method(), Method::GET);
            let path = request.url().path();
            if path == "/v1.0/me" {
                return get("", json!({"id":SUBJECT,"mail":ME})).reply;
            }
            let mut script = self.wire.0.lock().unwrap();
            let call = script.pop_front().expect("unexpected Graph request");
            assert_eq!(path, format!("/v1.0/me/{}", call.suffix));
            call.reply
        }
    }

    fn check_retry(
        failure: Exchange,
        first_error: Option<Error>,
        repeated_inbox_error: Option<(Remote, Error)>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), &[53; 32]).unwrap();
        let profile = spoke_sync::Profile {
            id: SUBJECT.into(),
            email: ME.into(),
            name: "Dana".into(),
        };
        engine
            .accept_profile(Provider::Graph, profile, None, &Cancel::default())
            .unwrap();
        let id = identity(Provider::Graph, SUBJECT);
        let (account, queued) = {
            let mut state = engine.lock().unwrap();
            let m = state.store.mailbox_mut(&id).unwrap();
            let mut draft = compose::compose(m, None, Mode::New, None, now() - 120).unwrap();
            draft.to = "desk@filings.example".into();
            draft.subject = "Reservation".into();
            draft.body = "Please reserve Tuesday.".into();
            draft.revision = 1;
            let queued = m.queue(&draft, now() - 100).unwrap();
            let job = m.claim(now() - 60).unwrap().unwrap();
            m.settle(&job, SendOutcome::Retry { at: now() - 40 })
                .unwrap();
            let sync = SyncState {
                streams: vec![Stream {
                    folder: "inbox".into(),
                    ..Default::default()
                }],
                discovered: now(),
                ..Default::default()
            };
            m.set("sync", &sync).unwrap();
            (m.account.clone(), queued)
        };
        let wire = Wire::new();
        let wake = || {
            let client =
                Client::with_transport_bound(account.clone(), Graph { wire: &wire }, SUBJECT)?;
            engine.pull_page(&account, &client, None, &Cancel::default(), Poll::Wake)
        };
        wire.expect([failure]);
        if let Some(error) = first_error {
            assert_eq!(wake(), Err(error));
            wire.done();
            let reschedule = |at| {
                let mut state = engine.lock().unwrap();
                let m = state.store.mailbox_mut(&id).unwrap();
                assert_eq!(m.outbox().unwrap(), std::slice::from_ref(&queued));
                let job = m.claim(now() + 7200).unwrap().unwrap();
                assert_eq!(job.draft.id, queued.draft_id);
                m.settle(&job, SendOutcome::Retry { at }).unwrap();
            };
            if let Some((remote, expected)) = repeated_inbox_error {
                // Keep both wakes inside the send backoff without racing a real timer.
                reschedule(now() + 3600);
                for _ in 0..2 {
                    wire.expect([Exchange {
                        verb: Method::GET,
                        suffix: "mailFolders/inbox",
                        reply: Err(remote),
                    }]);
                    assert_eq!(wake().unwrap_err(), expected);
                    wire.done();
                }
                // Once due, the original ticket must get another Sent lookup.
                // A 500 keeps it queued and lets the Inbox recover in the same wake.
                wire.expect([reply(Method::GET, SENT, 500, json!({}))]);
            }
            // Simulate a wake two hours later with the same ticket due again.
            reschedule(now() - 1);
            let state = engine.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            assert!(m.next_send_at().unwrap().unwrap() <= now());
            let mut sync = m.get::<SyncState>("sync").unwrap().unwrap();
            sync.discovered -= 7200;
            m.set("sync", &sync).unwrap();
            if let Some(at) = m.get::<i64>("reconcileRetryAfter").unwrap() {
                m.set("reconcileRetryAfter", &(at - 7200)).unwrap();
            }
        }

        let mime = b"From: May <may@news.example>\r\nSubject: New order\r\n\r\nPlease review.";
        wire.expect([
            get("mailFolders/inbox", json!({"id":"In"})),
            get(
                "mailFolders/In/messages/delta",
                json!({
                    "value":[{
                        "id":"arrival", "conversationId":"thread", "parentFolderId":"In",
                        "isRead":false, "flag":null, "categories":[], "changeKey":"new",
                        "bccRecipients":[]
                    }],
                    "@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/mailFolders/In/messages/delta?$deltatoken=new"
                }),
            ),
            Exchange {
                verb: Method::GET,
                suffix: "messages/arrival/$value",
                reply: Ok(Response {
                    status: 200,
                    body: mime.to_vec(),
                    retry_after: None,
                }),
            },
        ]);
        wake().unwrap();
        wire.done();
        let state = engine.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        let arrival = m.message("arrival").unwrap();
        assert_eq!(arrival.folder, "inbox");
        assert_eq!(arrival.subject, "New order");
        assert_eq!(m.outbox().unwrap(), [queued]);
        assert_eq!(m.get::<i64>("retryAfter").unwrap(), None);
    }

    #[test]
    fn interrupted_preflight_leaves_the_next_sparse_wake_for_inbox_before_discovery() {
        for (remote, expected) in [
            (Remote::WindowClosed, Error::Cancelled),
            (Remote::Offline, Error::Offline),
        ] {
            check_retry(
                Exchange {
                    verb: Method::GET,
                    suffix: SENT,
                    reply: Err(remote),
                },
                Some(expected),
                None,
            );
        }
    }

    #[test]
    fn due_preflight_retries_after_two_interrupted_inbox_wakes() {
        for failure in [
            (Remote::WindowClosed, Error::Cancelled),
            (Remote::Offline, Error::Offline),
        ] {
            check_retry(
                Exchange {
                    verb: Method::GET,
                    suffix: SENT,
                    reply: Err(Remote::WindowClosed),
                },
                Some(Error::Cancelled),
                Some(failure),
            );
        }
    }

    #[test]
    fn sent_preflight_500_allows_inbox_in_the_same_wake() {
        check_retry(reply(Method::GET, SENT, 500, json!({})), None, None);
    }
}
