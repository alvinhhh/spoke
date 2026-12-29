//! Two independent encrypted app stores, a real QR round trip and TLS on loopback.
//! Substitute text only at the native on-device model boundary.
use super::*;
use crate::{Request, compose, now, request::Mode};
use std::{
    thread,
    time::{Duration, Instant},
};

struct App {
    app: Engine,
    mobile: bool,
    _dir: tempfile::TempDir,
}

impl App {
    fn connected_phone(provider: spoke_model::Provider) -> (Self, Draft) {
        let seed = Self::new(true);
        seed.app.execute(Request::Sample).unwrap();
        let state = seed.app.lock().unwrap();
        let source = state.store.mailbox("work").unwrap();
        let mut account = source.account.clone();
        account.sample = false;
        account.provider = provider;
        let page = spoke_model::Page {
            messages: source.thread("quote").unwrap(),
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open_connected(dir.path(), &[34; 32]).unwrap();
        let draft = {
            let mut state = app.lock().unwrap();
            state.store.register(account).unwrap();
            let m = state.store.mailbox_mut("work").unwrap();
            m.apply(&page, None).unwrap();
            compose::compose(m, Some("quote".into()), Mode::Reply, None, now()).unwrap()
        };
        (
            Self {
                app,
                mobile: true,
                _dir: dir,
            },
            draft,
        )
    }

    fn new(mobile: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            app: Engine::open(dir.path(), &[34; 32]).unwrap(),
            mobile,
            _dir: dir,
        }
    }

    fn call(&self, mut args: Value) -> Result<Value> {
        args["op"] = json!("pairing");
        let Request::Pairing { command } = serde_json::from_value(args)? else {
            unreachable!()
        };
        self.app
            .pairing
            .run(&self.app, command, &Cancel::default(), self.mobile)
    }

    fn next(&self, kind: &str) -> Value {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            let reply = self.call(json!({"action":"poll"})).unwrap();
            if let Some(prompt) = reply["prompts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["kind"] == kind)
            {
                return prompt.clone();
            }
            assert!(Instant::now() < until, "No prompt");
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn setup(&self) {
        assert_eq!(
            self.call(json!({"action":"status"})).unwrap()["enabled"],
            false
        );
        assert!(
            !self
                .app
                .lock()
                .unwrap()
                .store
                .pairing_initialized()
                .unwrap()
        );
        self.call(json!({"action":"enable"})).unwrap();
        if !self.mobile {
            assert_eq!(
                self.call(json!({"action":"listen","address":"127.0.0.1:0","trusted":false})),
                Err(Error::Denied)
            );
            self.call(json!({"action":"listen","address":"127.0.0.1:0","trusted":true}))
                .unwrap();
        }
    }

    fn invitation(&self) -> String {
        let result = self.call(json!({"action":"invite"})).unwrap();
        let rows = result["rows"].as_array().unwrap();
        let side = (rows.len() + 8) * 4;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let col = (x / 4).wrapping_sub(4);
            let row = (y / 4).wrapping_sub(4);
            if rows
                .get(row)
                .and_then(Value::as_str)
                .and_then(|s| s.as_bytes().get(col))
                == Some(&b'1')
            {
                0
            } else {
                255
            }
        });
        let grids = image.detect_grids();
        grids[0].decode().unwrap().1
    }

    fn connect(&self, phone: &Self) {
        self.setup();
        phone.setup();
        self.pair(phone);
    }

    fn pair(&self, phone: &Self) {
        let scan = phone
            .call(json!({"action":"scan","invitation":self.invitation()}))
            .unwrap();
        let prompt = self.next("phone");
        assert!(prompt.get("code").is_none());
        let id = &prompt["promptId"];
        assert!(
            self.call(json!({"action":"approvePhone","promptId":id,"code":"abc"}))
                .is_err()
        );
        thread::scope(|scope| {
            let pending = scope.spawn(|| {
                self.call(json!({"action":"approvePhone","promptId":id,"code":scan["code"]}))
            });
            phone
                .call(json!({"action":"approveDesktop","promptId":scan["promptId"]}))
                .unwrap();
            pending.join().unwrap().unwrap();
        });
        assert_eq!(
            phone.call(json!({"action":"reachability"})).unwrap(),
            "online"
        );
    }

    fn consent(&self, on: bool) {
        let desktop = self.call(json!({"action":"status"})).unwrap()["devices"][0]["id"].clone();
        assert_eq!(
            self.call(
                json!({"action":"permission","accountId":"work","enabled":on,"deviceId":desktop})
            )
            .unwrap(),
            json!({"enabled":on})
        );
    }

    fn local_ai(&self, on: bool) {
        self.app
            .execute(Request::SetLocalAI {
                account_id: "work".into(),
                enabled: on,
            })
            .unwrap();
    }

    fn waiting_for_code(&self) -> Arc<Session> {
        let session = guard(&self.app.pairing.live).unwrap().clone().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !guard(&session.state).unwrap().prompts.approving_desktop() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(10));
        }
        session
    }

    fn draft(&self) -> Draft {
        self.app.execute(Request::Sample).unwrap();
        let state = self.app.lock().unwrap();
        let m = state.store.mailbox("work").unwrap();
        compose::compose(m, Some("quote".into()), Mode::Reply, None, now()).unwrap()
    }

    fn approve(&self, draft: &Draft) -> Value {
        let preview = self
            .call(json!({"action":"prepare","accountId":"work","draft":draft,
            "instruction":"Ask them to hold the updated quote."}))
            .unwrap();
        let brief = preview["brief"].to_string();
        assert!(brief.contains("650"));
        assert!(!brief.contains("signature-secret"));
        assert!(!brief.contains("spoke:"));
        let approval = json!({"action":"approveRequest","accountId":"work","draft":draft,
            "requestId":preview["requestId"]});
        let reply = self.call(approval.clone()).unwrap();
        assert!(self.call(approval).is_err());
        json!({"action":"sendRequest","accountId":"work","draft":draft,"approvalId":reply["approvalId"]})
    }

    fn propose(&self, phone: &Self, draft: &Draft) -> Value {
        let approved = phone.approve(draft);
        thread::scope(|scope| {
            let submission = approved.clone();
            let reply = scope.spawn(move || phone.call(submission));
            let pending = self.next("draft");
            let id = &pending["promptId"];
            // The phone can still read mail while the desktop waits for a person.
            assert!(phone.app.execute(Request::Accounts).is_ok());
            let start = self
                .call(json!({"action":"beginWriting","promptId":id}))
                .unwrap();
            assert!(start["prompt"].as_str().unwrap().contains("650"));
            let mark = start["prompt"]
                .as_str()
                .unwrap()
                .lines()
                .find(|line| line.starts_with("=== "))
                .unwrap();
            let message = "Could you hold the updated quote of USD 650 until Friday?";
            let mut finish = json!({"action":"finishWriting","promptId":id,"writingId":"wrong",
                "text":format!("{mark}\n{message}\n{mark}")});
            assert_eq!(self.call(finish.clone()), Err(Error::Conflict));
            finish["writingId"] = start["writingId"].clone();
            self.call(finish.clone()).unwrap();
            assert!(self.call(finish).is_err());
            let out = reply.join().unwrap().unwrap();
            assert_eq!(out["message"], message);
            assert!(phone.call(approved).is_err());
            assert!(!out["sourceIds"].as_array().unwrap().is_empty());
            json!({"action":"apply","accountId":"work","draft":draft,"proposalId":out["proposalId"]})
        })
    }
}

#[test]
fn connected_mail_requires_a_separate_grant_and_a_current_review() {
    use spoke_model::Provider::*;
    for provider in [Graph, Imap, Pop3, Gmail] {
        let (phone, draft) = App::connected_phone(provider);
        let host = App::new(false);
        host.connect(&phone);
        let prepare = json!({"action":"prepare","accountId":"work","draft":draft,
            "instruction":"Reply"});
        assert_eq!(phone.call(prepare.clone()), Err(Error::Denied));
        if provider == Gmail {
            assert_eq!(
                phone.call(json!({"action":"permission","accountId":"work","enabled":true})),
                Err(Error::Denied)
            );
            phone.consent(false);
            assert_eq!(phone.call(prepare), Err(Error::Denied));
            continue;
        }
        for device in [json!(null), json!("old-computer")] {
            assert_eq!(phone.call(json!({"action":"permission","accountId":"work","enabled":true,"deviceId":device})), Err(Error::Conflict));
        }
        phone.consent(true);
        let revoked = phone.approve(&draft);
        phone.consent(false);
        assert_eq!(phone.call(prepare), Err(Error::Denied));
        phone.consent(true);
        assert!(phone.call(revoked).is_err());
        let apply = host.propose(&phone, &draft);
        {
            let mut state = phone.app.lock().unwrap();
            let m = state.store.mailbox_mut("work").unwrap();
            let mut messages = m.thread("quote").unwrap();
            messages[0].unread = !messages[0].unread;
            messages[0].starred = !messages[0].starred;
            messages[0].revision = "changed-flags".into();
            m.apply(
                &spoke_model::Page {
                    messages,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        }
        let result = phone.call(apply.clone()).unwrap();
        assert_eq!(result["accountId"], "work");
        assert_eq!(result["to"], draft.to);
        assert_eq!(result["id"], draft.id);
        assert!(result["body"].as_str().unwrap().contains("650"));
        assert!(phone.call(apply).is_err());
        let state = phone.app.lock().unwrap();
        let mailbox = state.store.mailbox("work").unwrap();
        assert!(mailbox.outbox().unwrap().is_empty());
        assert!(mailbox.draft(&draft.id).unwrap().is_none());
    }
}

#[test]
fn replacing_a_computer_discards_grants_and_unapplied_replies() {
    let (phone, draft) = App::connected_phone(spoke_model::Provider::Graph);
    let first = App::new(false);
    first.connect(&phone);
    phone.consent(true);
    let previous_reply = first.propose(&phone, &draft);
    let old = phone.call(json!({"action":"status"})).unwrap()["devices"][0]["id"].clone();
    let second = App::new(false);
    second.setup();
    second.pair(&phone);
    assert_eq!(
        phone
            .call(json!({"action":"permission","accountId":"work"}))
            .unwrap()["enabled"],
        false
    );
    assert_eq!(
        phone.call(json!({"action":"permission","accountId":"work","enabled":true,"deviceId":old})),
        Err(Error::Conflict)
    );
    phone.consent(true);
    assert!(phone.call(previous_reply).is_err());
    let apply = second.propose(&phone, &draft);
    {
        let mut state = phone.app.lock().unwrap();
        let mailbox = state.store.mailbox_mut("work").unwrap();
        let mut messages = mailbox.thread("quote").unwrap();
        messages[0].body.push_str(" Corrected");
        messages[0].revision = "changed-text".into();
        mailbox
            .apply(
                &spoke_model::Page {
                    messages,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    }
    assert!(phone.call(apply).is_err());
}

#[test]
fn a_reviewed_proposal_changes_only_the_returned_draft() {
    let host = App::new(false);
    let phone = App::new(true);
    host.connect(&phone);
    let mut draft = phone.draft();
    draft.body = format!("signature-secret{}", draft.body);
    draft.revision += 1;
    phone.local_ai(true);
    assert_eq!(
        phone.call(
            json!({"action":"prepare","draft":draft,"accountId":"work","instruction":"Reply"})
        ),
        Err(Error::Denied)
    );
    phone.local_ai(false);
    phone.consent(true);
    let apply = host.propose(&phone, &draft);
    phone.local_ai(true);
    phone.local_ai(false);
    let mut wrong = apply.clone();
    wrong["accountId"] = json!("personal");
    assert!(phone.call(wrong).is_err());
    let result = phone.call(apply.clone()).unwrap();
    assert!(result["body"].as_str().unwrap().contains("650"));
    assert_eq!(result["to"], draft.to);
    assert_eq!(result["accountId"], "work");
    assert_eq!(result["revision"], draft.revision + 1);
    assert!(phone.call(apply).is_err());
    let state = phone.app.lock().unwrap();
    let mail = state.store.mailbox("work").unwrap();
    assert!(mail.outbox().unwrap().is_empty());
    assert!(mail.draft(&draft.id).unwrap().is_none());
}

#[test]
fn edits_revocation_and_pause_end_live_authority() {
    let host = App::new(false);
    let phone = App::new(true);
    host.connect(&phone);
    let draft = phone.draft();
    phone.consent(true);
    let mut edited = host.propose(&phone, &draft);
    edited["draft"]["subject"] = json!("Edited subject");
    assert_eq!(phone.call(edited), Err(Error::Conflict));
    let preview = phone.approve(&draft);
    phone.consent(false);
    phone.consent(true);
    assert!(phone.call(preview).is_err());
    let apply = host.propose(&phone, &draft);
    let status = phone.call(json!({"action":"status"})).unwrap();
    assert_eq!(
        phone.call(json!({"action":"remove","deviceId":"wrong"})),
        Err(Error::Conflict)
    );
    let remove = json!({"action":"remove","deviceId":status["devices"][0]["id"]});
    phone.call(remove.clone()).unwrap();
    phone.call(remove).unwrap();
    assert_eq!(
        phone
            .call(json!({"action":"permission","accountId":"work"}))
            .unwrap()["enabled"],
        false
    );
    assert!(phone.call(apply).is_err());
    host.call(json!({"action":"pause"})).unwrap();
    assert!(host.call(json!({"action":"invite"})).is_err());
    assert!(host.call(json!({"action":"status"})).unwrap()["address"].is_null());
    host.call(json!({"action":"disable"})).unwrap();
    assert_eq!(
        host.call(json!({"action":"status"})).unwrap()["enabled"],
        false
    );
}

#[test]
fn pause_reuses_the_peer_and_disable_clears_permissions_and_trust() {
    let host = App::new(false);
    let phone = App::new(true);
    host.connect(&phone);
    let draft = phone.draft();
    let query = json!({"action":"permission","accountId":"work"});
    assert_eq!(phone.call(query.clone()).unwrap()["enabled"], false);
    phone.consent(true);
    assert_eq!(
        phone
            .call(json!({"action":"permission","accountId":"personal"}))
            .unwrap()["enabled"],
        false
    );
    let send = phone.approve(&draft);
    let old = guard(&phone.app.pairing.live).unwrap().clone().unwrap();
    phone.call(json!({"action":"pause"})).unwrap();
    let resumed = phone.call(json!({"action":"status"})).unwrap();
    assert_eq!(resumed["devices"].as_array().unwrap().len(), 1);
    assert_eq!(phone.call(query.clone()).unwrap()["enabled"], true);
    assert!(phone.call(send).is_err());
    phone.call(json!({"action":"pause"})).unwrap();
    phone.call(json!({"action":"disable"})).unwrap();
    assert!(old.peer.phone().unwrap().desktop().is_none());
    // The old session still owns the vault, so status cannot open it again.
    assert_eq!(
        phone.call(json!({"action":"status"})).unwrap()["enabled"],
        false
    );
    drop(old);
    let enabled = phone.call(json!({"action":"enable"})).unwrap();
    assert_eq!(enabled["devices"], json!([]));
    assert_eq!(phone.call(query).unwrap()["enabled"], false);
}

#[test]
fn permission_revocation_stops_an_active_call_and_expires_reviews() {
    let host = App::new(false);
    let phone = App::new(true);
    host.connect(&phone);
    let draft = phone.draft();
    phone.consent(true);
    let send = phone.approve(&draft);
    thread::scope(|scope| {
        let waiting = scope.spawn(|| phone.call(send));
        host.next("draft");
        phone.consent(false);
        phone.consent(true);
        assert_eq!(waiting.join().unwrap(), Err(Error::Cancelled));
    });
    let apply = host.propose(&phone, &draft);
    phone.consent(false);
    phone.consent(true);
    assert!(phone.call(apply).is_err());
}

#[test]
fn permission_survives_restart_but_not_mailbox_replacement() {
    let phone = App::new(true);
    phone.setup();
    phone.app.execute(Request::Sample).unwrap();
    phone.consent(true);
    let App { app, mobile, _dir } = phone;
    drop(app);
    let phone = App {
        app: Engine::open(_dir.path(), &[34; 32]).unwrap(),
        mobile,
        _dir,
    };
    let query = json!({"action":"permission","accountId":"work"});
    assert_eq!(phone.call(query.clone()).unwrap()["enabled"], true);
    phone
        .app
        .lock()
        .unwrap()
        .store
        .remove("work", true)
        .unwrap();
    phone.app.execute(Request::Sample).unwrap();
    assert_eq!(phone.call(query).unwrap()["enabled"], false);
}

#[test]
fn desktop_confirmation_remains_visible_and_cancellable() {
    let host = App::new(false);
    let phone = App::new(true);
    host.setup();
    phone.setup();
    let scan = phone
        .call(json!({"action":"scan","invitation":host.invitation()}))
        .unwrap();
    let id = &scan["promptId"];
    thread::scope(|scope| {
        let waiting = scope.spawn(|| phone.call(json!({"action":"approveDesktop","promptId":id})));
        phone.waiting_for_code();
        assert_eq!(phone.next("desktop"), scan);
        assert_eq!(
            phone.call(json!({"action":"scan","invitation":"invalid"})),
            Err(Error::Conflict)
        );
        phone
            .call(json!({"action":"decline","promptId":id}))
            .unwrap();
        assert!(waiting.join().unwrap().is_err());
    });
    let state = phone.call(json!({"action":"poll"})).unwrap();
    assert_eq!(state["prompts"], json!([]));
    assert_eq!(state["devices"], json!([]));
}

#[test]
fn cleanup_after_pairing_commits_does_not_change_success_to_cancellation() {
    let host = App::new(false);
    let phone = App::new(true);
    host.setup();
    phone.setup();
    let scan = phone
        .call(json!({"action":"scan","invitation":host.invitation()}))
        .unwrap();
    let incoming = host.next("phone");
    let cancel = Cancel::default();
    thread::scope(|scope| {
        let pending = scope.spawn(|| {
            phone.app.pairing.run(
                &phone.app,
                Command::ApproveDesktop {
                    prompt_id: scan["promptId"].as_str().unwrap().into(),
                },
                &cancel,
                true,
            )
        });
        // Hold the UI lock until the host has received the phone's saved
        // acknowledgement. Simulate cleanup before the phone can return.
        let session = phone.waiting_for_code();
        let mut open = guard(&session.state).unwrap();
        host.call(
            json!({"action":"approvePhone","promptId":incoming["promptId"],"code":scan["code"]}),
        )
        .unwrap();
        cancel.store(true, Ordering::Release);
        open.prompts = Default::default();
        drop(open);
        let device = pending.join().unwrap().unwrap();
        assert_eq!(
            phone.call(json!({"action":"status"})).unwrap()["devices"][0]["id"],
            device["id"]
        );
    });
}

#[test]
fn stopped_listener_can_restart_without_pausing_the_session() {
    let host = App::new(false);
    host.setup();
    let listen = json!({"action":"listen","address":"127.0.0.1:0","trusted":true});
    assert_eq!(host.call(listen.clone()), Err(Error::Conflict));
    let session = guard(&host.app.pairing.live).unwrap().clone().unwrap();
    guard(&session.state)
        .unwrap()
        .listener
        .as_ref()
        .unwrap()
        .stop();
    assert!(host.call(listen).unwrap()["address"].is_string());
    host.call(json!({"action":"pause"})).unwrap();
}
