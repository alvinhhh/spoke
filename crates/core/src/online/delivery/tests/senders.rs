//! A grant to send through a mailbox is not proof of who wrote a message.
use super::*;

const TEAM: &str = "team@northwind.example";
const OTHER: &str = "lee@northwind.example";

fn directory(available: bool) -> Value {
    json!({"sendAs":[
        {"sendAsEmail":ME,"isPrimary":true},
        {"sendAsEmail":TEAM, "verificationStatus":if available {"accepted"} else {"pending"}},
        {"sendAsEmail":OTHER, "verificationStatus":"pending"}
    ]})
}

impl Fixture {
    fn discover(&self, clock: i64) -> Result<()> {
        let client = self.client();
        let generation = self.mailbox(|m| m.generation.clone());
        self.engine
            .as_ref()
            .unwrap()
            .refresh_senders(&self.account, &generation, clock, || {
                client.verified_gmail_aliases()
            })
    }

    fn with_team() -> Self {
        let f = Self::new(Provider::Gmail);
        f.server().senders = Some(directory(true));
        f.discover(now()).unwrap();
        f
    }

    fn call(&self, request: Value) -> Result<Value> {
        self.engine
            .as_ref()
            .unwrap()
            .execute(serde_json::from_value(request).unwrap())
    }
    fn team_draft(&self) -> Draft {
        self.mailbox(|m| {
            let mut d = compose::compose(m, None, Mode::New, Some(TEAM), now() - 60).unwrap();
            d.to = OTHER.into();
            d.body = "Please keep our slot.".into();
            d.revision = 1;
            m.save(&d, now() - 50).unwrap();
            d
        })
    }
}

#[test]
fn discovery_is_bounded_cached_and_scoped_to_the_verified_profile() {
    let mut f = Fixture::with_team();
    let clock = now();
    let request = json!({"op":"senderOptions","accountId":f.account.id});
    f.restart();
    let options = f.call(request.clone()).unwrap();
    assert_eq!(
        options,
        json!({"accountId":f.account.id,"email":ME,"addresses":[ME,TEAM]})
    );
    f.discover(clock + 60).unwrap();
    assert_eq!(f.server().calls, ["GET settings/sendAs"]);
    f.server().senders = Some(json!({"sendAs":[{"sendAsEmail":TEAM,"isPrimary":true}]}));
    assert_eq!(f.discover(clock + 3700), Err(Error::WrongAccount));
    f.discover(clock + 3701).unwrap();
    assert_eq!(f.server().calls.len(), 2);
    assert_eq!(f.call(request.clone()).unwrap(), options);
    let engine = f.engine.as_ref().unwrap();
    let stale = engine.refresh_senders(&f.account, "removed", clock + 4100, || {
        panic!("stale profile fetched")
    });
    assert_eq!(stale, Err(Error::WrongAccount));
    f.server().senders = Some(directory(false));
    f.discover(clock + 4100).unwrap();
    assert_eq!(f.call(request).unwrap()["addresses"], json!([ME]));
    for sender in [TEAM, OTHER] {
        assert_eq!(
            f.call(json!({"op":"compose","accountId":f.account.id,"mode":"new","sender":sender})),
            Err(Error::WrongAccount)
        );
    }
}

#[test]
fn only_the_receiving_mailbox_can_choose_the_sender() {
    let f = Fixture::with_team();
    let id = &f.account.id;
    let other = Account {
        id: "other".into(),
        email: TEAM.into(),
        ..f.account.clone()
    };
    f.engine
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .store
        .register(other.clone())
        .unwrap();
    let options = f
        .call(json!({"op":"senderOptions","accountId":other.id}))
        .unwrap();
    assert_eq!(options["addresses"], json!([TEAM]));
    // TEAM can be another user writing to us. Do not infer authorship.
    let msg = Message {
        account_id: id.clone(),
        id: "m".into(),
        thread_id: "received".into(),
        from: TEAM.into(),
        to: vec![ME.into(), OTHER.into()],
        folder: "inbox".into(),
        at: 100,
        ..Message::default()
    };
    let mut sent = msg.clone();
    sent.id = "s".into();
    sent.thread_id = "sent".into();
    sent.labels = vec!["SENT".into()];
    let mut both = msg.clone();
    both.id = "b".into();
    both.thread_id = "both".into();
    both.from = OTHER.into();
    both.to = vec![ME.into(), TEAM.into()];
    let mut list = both.clone();
    list.id = "u".into();
    list.thread_id = "undisclosed".into();
    list.to.clear();
    f.mailbox(|m| {
        m.apply(
            &Page {
                messages: vec![msg, sent, both, list],
                ..Page::default()
            },
            None,
        )
    })
    .unwrap();
    let reply = |tid: &str, sender: Option<&str>| {
        f.call(json!({"op":"compose","accountId":id,
        "mode":"replyAll","threadId":tid,"sender":sender}))
    };
    let from = |d: &Value| {
        f.call(json!({"op":"identity","draft":d,"accountId":id}))
            .unwrap()
    };
    let received = reply("received", None).unwrap();
    assert_eq!(from(&received), ME);
    assert_eq!(received["to"], TEAM);
    assert_eq!(received["cc"], OTHER);
    let authored = reply("sent", None).unwrap();
    assert_eq!(from(&authored), TEAM);
    assert_eq!(authored["to"], OTHER);
    for tid in ["both", "undisclosed"] {
        assert_eq!(reply(tid, None), Err(Error::ChooseSender));
        assert_eq!(reply(tid, Some(OTHER)), Err(Error::WrongAccount));
        assert_eq!(from(&reply(tid, Some(ME)).unwrap()), ME);
        let chosen = reply(tid, Some("Team@Northwind.example")).unwrap();
        assert_eq!(from(&chosen), TEAM);
        assert_eq!(chosen["cc"], "");
    }
    assert_eq!(
        f.call(json!({"op":"identity","accountId":other.id,"draft":received})),
        Err(Error::Store(spoke_store::Error::WrongAccount))
    );
}

#[test]
fn the_same_sender_reaches_gmail_for_the_reply_its_edits_and_the_send() {
    let mut f = Fixture::with_team();
    let mut d = f.uploaded_reply_to("Team@Northwind.example");
    f.restart();
    assert_eq!(f.mailbox(|m| m.sender(&d)).unwrap(), TEAM);
    d.body.push_str(" Thank you.");
    d.revision += 1;
    f.mailbox(|m| m.save(&d, now() - 40)).unwrap();
    f.push().unwrap();
    let read = |f: &Fixture| {
        let s = f.server();
        let item = s.items.last().unwrap();
        let parsed = parse_mime(item.mime.as_bytes()).unwrap();
        assert_eq!(parsed.from, TEAM);
        assert!(parsed.sender_name.is_empty() || parsed.sender_name == TEAM);
        assert!(parsed.body.contains("Thank you."));
        assert!(item.mime.contains("filing@example.test"));
    };
    read(&f);
    f.server().change(Change::Touched);
    f.hear(false);
    f.push().unwrap();
    assert_eq!(f.trouble(), None);
    f.queue(&d);
    f.push().unwrap();
    assert_eq!(f.state(), None);
    assert_eq!(f.server().sends(), 1);
    assert_eq!(f.server().drafts(), 0);
    read(&f);
    let calls = f.server().calls.clone();
    let posted = calls
        .iter()
        .position(|s| s == "POST messages/send")
        .unwrap();
    assert_eq!(calls[posted - 1], "GET drafts/r1");
    assert_eq!(
        f.server()
            .calls
            .iter()
            .filter(|x| x.as_str() == "GET settings/sendAs")
            .count(),
        4
    );
}

#[test]
fn a_remote_change_of_from_is_a_conflict_even_if_both_senders_are_permitted() {
    let f = Fixture::with_team();
    let d = f.uploaded_reply_to(TEAM);
    f.server().change(Change::Touched);
    {
        let mut s = f.server();
        let mime = &mut s.items[0].mime;
        *mime = mime.replace(TEAM, ME);
    }
    f.queue(&d);
    f.push().unwrap();
    assert_eq!(f.state().as_deref(), Some("failed"));
    assert_eq!(f.trouble().as_deref(), Some("conflict"));
    assert_eq!(f.server().sends(), 0);
    assert_eq!(f.server().drafts(), 1);
}

#[test]
fn a_revoked_from_address_never_falls_back_to_primary() {
    let mut f = Fixture::with_team();
    let d = f.uploaded_reply_to(TEAM);
    f.queue(&d);
    f.server().senders = Some(directory(false));
    f.push().unwrap();
    assert_eq!(f.state().as_deref(), Some("failed"));
    assert_eq!(f.server().sends(), 0);
    f.restart();
    let request = json!({"op":"copyFromPrimary","accountId":f.account.id,"draftId":d.id,
        "expectedRevision":d.revision,"sender":TEAM});
    assert!(f.call(request.clone()).is_err());
    f.mailbox(|m| m.cancel(&d.id)).unwrap();
    let opts = f
        .call(json!({"op":"senderOptions","accountId":f.account.id,"draftId":d.id}))
        .unwrap();
    assert_eq!(opts["addresses"], json!([ME]));
    assert_eq!(opts["previousSender"], TEAM);
    assert_eq!(
        f.mailbox(|m| compose::validate(m, &d)),
        Err(Error::SenderUnavailable)
    );
    let mut bad = request.clone();
    bad["sender"] = json!(ME);
    assert!(f.call(bad).is_err());
    let mut stale = request.clone();
    stale["expectedRevision"] = json!(d.revision + 1);
    assert!(f.call(stale).is_err());
    let saved = f.call(request.clone()).unwrap();
    let copy: Draft = serde_json::from_value(saved.clone()).unwrap();
    assert_ne!(d.id, copy.id);
    assert_eq!(copy.revision, 1);
    assert_eq!(copy.thread_id, d.thread_id);
    assert_eq!(copy.body, d.body);
    assert_eq!(copy.bcc, d.bcc);
    assert_eq!(f.call(request).unwrap(), saved);
    f.mailbox(|m| {
        assert_eq!(m.sender(&copy).unwrap(), ME);
        assert_eq!(m.sender(&d).unwrap(), TEAM);
        assert_eq!(m.reply_source("thread", &copy.id).unwrap().0.id, "original");
        assert_eq!(m.draft(&d.id).unwrap(), Some(d.clone()));
        m.discard(&d.id).unwrap();
    });
    f.server().change(Change::Touched);
    f.push().unwrap();
    assert_eq!(f.server().drafts(), 0);
    assert_eq!(f.state(), None);
    assert_eq!(f.server().sends(), 0);
}

#[test]
fn switching_to_the_primary_address_keeps_a_separate_drafts_warning() {
    let mut f = Fixture::with_team();
    let mut d = f.team_draft();
    d.to = "lee@example.net, maya@example.net".into();
    d.revision += 1;
    f.mailbox(|m| {
        m.save(&d, now() - 45).unwrap();
        m.queue_separately(&d, now() - 40, Default::default(), 2, &Default::default())
            .unwrap();
        m.cancel(&d.id).unwrap();
    });
    f.server().senders = Some(directory(false));
    f.push().unwrap();
    let request = json!({"op":"copyFromPrimary","accountId":f.account.id,"draftId":d.id,
        "expectedRevision":d.revision,"sender":TEAM});
    let copy = f.call(request.clone()).unwrap();
    assert_eq!(copy["wasSeparate"], true);
    assert_ne!(copy["newComposition"], true);
    f.restart();
    assert_eq!(f.call(request).unwrap(), copy);
    let reopened = f
        .call(json!({"op":"openDraft","accountId":f.account.id,"draftId":copy["id"]}))
        .unwrap();
    assert_eq!(reopened["wasSeparate"], true);
    let draft: Draft = serde_json::from_value(reopened).unwrap();
    assert_eq!(
        f.mailbox(|m| m.queue(&draft, now())),
        Err(spoke_store::Error::GroupConfirmationRequired)
    );
}

#[test]
fn revoked_before_upload_remains_editable_and_copy_drops_scheduling_and_receipts() {
    let f = Fixture::with_team();
    let mut d = f.team_draft();
    f.server().senders = Some(directory(false));
    f.push().unwrap();
    assert_eq!(f.trouble().as_deref(), Some("rejected"));
    assert!(f.server().items.is_empty());
    f.mailbox(|m| {
        d.body.push_str(" New details.");
        d.revision += 1;
        d.send_at = Some(now() + 1000);
        d.remind_at = Some(now() + 2000);
        m.save(&d, now()).unwrap();
        let mut settings = m.tracking_settings(None).unwrap();
        settings.receipt = true;
        settings.spoke_footer = false;
        m.choose_tracking(&d.id, &settings).unwrap();
        let copy = m.copy_from_primary(&d.id, TEAM, d.revision, now()).unwrap();
        let choice = m.tracking_settings(Some(&copy.id)).unwrap();
        assert!(!choice.pixel && !choice.receipt && !choice.spoke_footer);
        assert_eq!((copy.send_at, copy.remind_at), (None, None));
        assert_eq!(copy.body, d.body);
        assert!(m.tracking_settings(Some(&d.id)).unwrap().receipt);
        let recovered = m.recover_draft(d.clone(), TEAM, now()).unwrap();
        assert_eq!(m.sender(&recovered).unwrap(), TEAM);
        assert!(compose::validate(m, &recovered).is_err());
        assert!(m.recover_draft(d, OTHER, now()).is_err());
    });
}

#[test]
fn loss_of_permission_after_an_ambiguous_send_does_not_cause_a_resend() {
    for different_from in [false, true] {
        let mut f = Fixture::with_team();
        let draft = f.team_draft();
        f.queue(&draft);
        f.server().mute = true;
        assert_eq!(f.push(), Err(Error::Uncertain));
        assert_eq!(f.state().as_deref(), Some("uncertain"));
        f.restart();
        {
            let mut s = f.server();
            s.mute = false;
            s.senders = Some(directory(false));
            if different_from {
                let raw = &mut s.items[0].mime;
                *raw = raw.replace(TEAM, ME);
            }
        }
        f.discover(now() + 3800).unwrap();
        f.push().unwrap();
        f.hear(true);
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
        assert_eq!(f.state().as_deref(), different_from.then_some("uncertain"));
    }
}

#[test]
fn settings_outage_never_authorizes_a_different_sender_or_blocks_primary_mail() {
    let f = Fixture::with_team();
    let d = f.team_draft();
    f.queue(&d);
    f.server().failure = Some(("settings/sendAs", 503));
    assert_eq!(f.push(), Err(Error::Offline));
    assert_eq!(f.state().as_deref(), Some("queued"));
    assert_eq!(f.server().sends(), 0);
    let primary = f.draft();
    f.queue(&primary);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 1);
    assert_eq!(
        parse_mime(f.server().items[0].mime.as_bytes())
            .unwrap()
            .from,
        ME
    );
}

#[test]
fn a_revoked_sender_is_still_checked_for_earlier_delivery() {
    let f = Fixture::with_team();
    let draft = f.team_draft();
    f.queue(&draft);
    f.server().mute = true;
    assert_eq!(f.push(), Err(Error::Uncertain));
    f.server().mute = false;
    let held = f.mailbox(|m| m.uncertain_sends()).unwrap().remove(0);
    f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true))
        .unwrap();
    f.queue(&draft);
    f.server().senders = Some(directory(false));
    f.discover(now() + 3800).unwrap();
    f.push().unwrap();
    assert_eq!(f.state(), None);
    assert_eq!(f.server().sends(), 1);
}

#[test]
fn a_bad_settings_response_cannot_create_a_phantom_remote_draft() {
    let f = Fixture::with_team();
    let d = f.team_draft();
    f.server().senders = Some(json!({"sendAs":[{"sendAsEmail":TEAM,"isPrimary":true}]}));
    f.push().unwrap();
    assert_eq!(f.trouble().as_deref(), Some("rejected"));
    assert!(f.server().items.is_empty());
    f.server().senders = Some(directory(true));
    f.queue(&d);
    f.push().unwrap();
    assert_eq!(f.server().sends(), 1);
    assert_eq!(f.state(), None);
}

#[test]
fn delivery_evidence_follows_the_primary_copy_after_discard_and_restart() {
    for evidence in ["before copy", "after restart", "sent lookup"] {
        let mut f = Fixture::with_team();
        let draft = f.team_draft();
        f.queue(&draft);
        f.server().mute = true;
        assert_eq!(f.push(), Err(Error::Uncertain));
        f.server().mute = false;
        let held = f.mailbox(|m| m.uncertain_sends()).unwrap().remove(0);
        f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true))
            .unwrap();
        f.server().senders = Some(directory(false));
        f.discover(now() + 3800).unwrap();
        if evidence == "before copy" {
            f.hear(true);
            assert_eq!(
                f.mailbox(|m| m.copy_from_primary(&draft.id, TEAM, draft.revision, now())),
                Err(spoke_store::Error::Uncertain)
            );
            continue;
        }
        let copy = f
            .mailbox(|m| m.copy_from_primary(&draft.id, TEAM, draft.revision, now()))
            .unwrap();
        f.mailbox(|m| m.discard(&draft.id)).unwrap();
        f.queue(&copy);
        f.restart();
        if evidence == "after restart" {
            f.hear(true);
            assert_eq!(f.state().as_deref(), Some("failed"));
        }
        f.push().unwrap();
        assert_eq!(f.state().as_deref(), Some("failed"));
        assert_eq!(f.server().sends(), 1);
        let earlier = f.mailbox(|m| m.earlier_sends()).unwrap();
        assert!(
            earlier
                .iter()
                .any(|a| a.draft_id == copy.id && a.internet_id == held.internet_id && a.unchanged)
        );
        f.mailbox(|m| m.cancel(&copy.id)).unwrap();
        assert_eq!(
            f.mailbox(|m| m.queue(&copy, now())),
            Err(spoke_store::Error::Uncertain)
        );
    }
}

#[test]
fn the_revoked_address_can_recover_unsaved_edits_after_submit_or_discard() {
    for submitted in [false, true] {
        let mut f = Fixture::with_team();
        let mut d = f.team_draft();
        if submitted {
            f.queue(&d);
            f.push().unwrap();
        } else {
            f.mailbox(|m| m.discard(&d.id)).unwrap();
        }
        f.server().senders = Some(directory(false));
        f.discover(now() + 3800).unwrap();
        f.restart();
        d.body.push_str(" More details.");
        d.revision += 1;
        f.mailbox(|m| {
            assert!(m.recover_draft(d.clone(), OTHER, now()).is_err());
            assert!(m.recover_draft(d.clone(), ME, now()).is_err());
            let restored = m.recover_draft(d.clone(), TEAM, now()).unwrap();
            assert_ne!(restored.id, d.id);
            assert_eq!(m.sender(&restored).unwrap(), TEAM);
            assert_eq!(restored.body, d.body);
            assert!(restored.thread_id.is_none());
            assert_eq!(
                compose::validate(m, &restored),
                Err(Error::SenderUnavailable)
            );
            let copy = m
                .copy_from_primary(&restored.id, TEAM, restored.revision, now())
                .unwrap();
            assert_eq!(m.sender(&copy).unwrap(), ME);
            assert_eq!(copy.body, d.body);
        });
        assert_eq!(f.state(), None);
    }
}

#[test]
fn alias_receipts_go_to_the_approved_from_address() {
    let f = Fixture::with_team();
    let d = f.team_draft();
    let options = spoke_sync::DeliveryOptions {
        request_receipt: true,
        pixel_url: None,
        ..Default::default()
    };
    f.client()
        .send_from(TEAM, &d, None, "out@spoke.invalid", &options)
        .unwrap();
    let raw = f.server().items[0].mime.clone();
    assert!(
        raw.lines()
            .any(|h| h.eq_ignore_ascii_case(&format!("Disposition-Notification-To: {TEAM}")))
    );
    assert!(!raw.contains(ME));
    let graph = Fixture::new(Provider::Graph);
    let primary = graph.draft();
    assert_eq!(
        graph
            .client()
            .send_from(TEAM, &primary, None, "out@spoke.invalid", &options),
        Err(Remote::AccountMismatch)
    );
    assert_eq!(graph.server().sends(), 0);
}

#[test]
fn sent_evidence_does_not_cancel_a_different_scheduled_message() {
    for provider in [Provider::Gmail, Provider::Graph] {
        let f = Fixture::new(provider);
        let d = f.draft();
        f.queue(&d);
        let copy = f.mailbox(|m| {
            let mut edited = d.clone();
            edited.body.push_str(" There is a second slot.");
            let edited = m.recover_draft(edited, ME, now() - 50).unwrap();
            m.queue(&edited, now() - 25).unwrap();
            edited
        });
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
        let waiting = f.mailbox(|m| m.outbox()).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].state, "queued");
        let prior = f.mailbox(|m| m.earlier_sends()).unwrap();
        assert!(prior.iter().any(|p| p.draft_id == copy.id && !p.unchanged));
        f.push().unwrap();
        assert_eq!(f.server().sends(), 2);
        assert!(f.state().is_none());
    }
}

#[test]
fn recovering_a_discarded_copy_keeps_the_first_submission_for_lookup() {
    for (provider, alias) in [
        (Provider::Gmail, true),
        (Provider::Gmail, false),
        (Provider::Graph, false),
    ] {
        let mut f = if alias {
            Fixture::with_team()
        } else {
            Fixture::new(provider)
        };
        let d = if alias { f.team_draft() } else { f.draft() };
        f.queue(&d);
        f.server().mute = true;
        assert_eq!(f.push(), Err(Error::Uncertain));
        f.server().mute = false;
        let prior = f.mailbox(|m| m.uncertain_sends()).unwrap().remove(0);
        f.mailbox(|m| m.abandon(&d.id, &prior.internet_id, true))
            .unwrap();
        let copy = if alias {
            f.server().senders = Some(directory(false));
            f.discover(now() + 3800).unwrap();
            f.mailbox(|m| m.copy_from_primary(&d.id, TEAM, d.revision, now()))
                .unwrap()
        } else {
            f.mailbox(|m| m.recover_draft(d.clone(), ME, now()))
                .unwrap()
        };
        f.mailbox(|m| {
            m.discard(&d.id).unwrap();
            m.discard(&copy.id).unwrap();
        });
        f.restart();
        let recovered = f.mailbox(|m| m.recover_draft(copy, ME, now())).unwrap();
        f.queue(&recovered);
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 1);
        assert_eq!(f.state().as_deref(), Some("failed"));
        assert!(
            f.mailbox(|m| m.earlier_sends())
                .unwrap()
                .iter()
                .any(|s| s.internet_id == prior.internet_id
                    && s.draft_id == recovered.id
                    && s.unchanged)
        );
    }
}

#[test]
fn an_empty_directory_after_a_rename_still_checks_gmail_before_upload() {
    let f = Fixture::with_team();
    let d = f.team_draft();
    f.mailbox(|m| m.clear("gmailSendAs")).unwrap();
    assert_eq!(
        f.mailbox(|m| m.sender_options(Some(&d.id)))
            .unwrap()
            .previous_sender
            .as_deref(),
        Some(TEAM)
    );
    f.push().unwrap();
    assert_eq!(f.trouble(), None);
    assert_eq!(f.server().drafts(), 1);
    assert!(f.server().items[0].mime.contains(TEAM));
}

#[test]
fn a_matching_message_id_under_another_address_never_settles_the_primary_send() {
    let mut f = Fixture::with_team();
    let d = f.draft();
    f.queue(&d);
    f.server().mute = true;
    assert_eq!(f.push(), Err(Error::Uncertain));
    {
        let mut server = f.server();
        server.mute = false;
        let mime = &mut server.items[0].mime;
        *mime = mime.replace(ME, TEAM);
    }
    f.restart();
    f.push().unwrap();
    f.hear(true);
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    assert_eq!(f.server().sends(), 1);
}

#[test]
fn recovery_of_a_discarded_primary_draft_cannot_switch_to_an_approved_alias() {
    let f = Fixture::with_team();
    let d = f.draft();
    f.mailbox(|m| {
        m.discard(&d.id).unwrap();
        assert_eq!(
            m.recover_draft(d.clone(), TEAM, now()),
            Err(spoke_store::Error::WrongAccount)
        );
        let restored = m.recover_draft(d, ME, now()).unwrap();
        assert_eq!(m.sender(&restored).unwrap(), ME);
    });
}

#[test]
fn revocation_cannot_hide_a_copy_already_sent_by_another_client() {
    for lost_before_revocation in [false, true] {
        let mut f = Fixture::with_team();
        let draft = f.uploaded_reply_to(TEAM);
        f.queue(&draft);
        if lost_before_revocation {
            f.server().change(Change::Sent);
        }
        f.server().senders = Some(directory(false));
        f.push().unwrap();
        if lost_before_revocation {
            assert_eq!(f.state().as_deref(), Some("uncertain"));
            let held = f.mailbox(|m| m.uncertain_sends()).unwrap().pop().unwrap();
            f.mailbox(|m| m.abandon(&draft.id, &held.internet_id, true))
                .unwrap();
        } else {
            assert_eq!(f.state().as_deref(), Some("failed"));
            f.mailbox(|m| m.cancel(&draft.id)).unwrap();
        }
        let copy = f
            .mailbox(|m| m.copy_from_primary(&draft.id, TEAM, draft.revision, now()))
            .unwrap();
        if !lost_before_revocation {
            f.server().change(Change::Sent);
        }
        f.mailbox(|m| m.discard(&draft.id)).unwrap();
        f.restart();
        f.queue(&copy);
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("failed"));
        assert!(
            f.mailbox(|m| m.earlier_sends())
                .unwrap()
                .iter()
                .any(|past| past.draft_id == copy.id && past.unchanged)
        );
        f.mailbox(|m| m.cancel(&copy.id)).unwrap();
        assert_eq!(
            f.mailbox(|m| m.queue(&copy, now())),
            Err(spoke_store::Error::Uncertain)
        );
    }
}

#[test]
fn a_primary_sent_message_cannot_retire_an_alias_draft_with_the_same_copy_id() {
    let f = Fixture::with_team();
    let d = f.uploaded_reply_to(TEAM);
    f.queue(&d);
    f.server().change(Change::Sent);
    f.push().unwrap();
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    {
        let mut server = f.server();
        let original = &mut server.items[0].mime;
        *original = original.replace(TEAM, ME);
        assert_eq!(parse_mime(original.as_bytes()).unwrap().from, ME);
    }
    f.hear(true);
    assert_eq!(f.state().as_deref(), Some("uncertain"));
    assert_eq!(f.mailbox(|m| m.draft(&d.id)), Ok(Some(d)));
    assert!(f.mailbox(|m| m.earlier_sends()).unwrap().is_empty());
}

#[test]
fn an_earlier_provider_draft_holds_a_matching_copy_even_after_the_source_changes() {
    for during_send in [false, true] {
        let f = Fixture::with_team();
        let mut source = f.uploaded_reply_to(TEAM);
        f.server().senders = Some(directory(false));
        f.discover(now() + 3800).unwrap();
        let copy = f
            .mailbox(|m| m.copy_from_primary(&source.id, TEAM, source.revision, now()))
            .unwrap();
        source.body.push_str(" Hold the proof.");
        source.revision += 1;
        f.mailbox(|m| m.save(&source, now())).unwrap();
        f.queue(&copy);
        f.server().change(Change::Sent);
        if during_send {
            f.engine
                .as_ref()
                .unwrap()
                .send_next_with(&f.account.id, &f.client(), &Cancel::default(), |_| {
                    f.hear(true);
                    // The independent Sent index has not caught up with the feed.
                    f.server().items.clear();
                    Ok(Default::default())
                })
                .unwrap();
        } else {
            f.hear(true);
            f.server().items.clear();
            f.push().unwrap();
        }
        assert_eq!(f.server().sends(), 0);
        assert_eq!(f.state().as_deref(), Some("failed"));
        assert_eq!(f.mailbox(|m| m.draft(&source.id)), Ok(Some(source)));
        assert_eq!(f.mailbox(|m| m.cancel(&copy.id)), Ok(copy));
    }
}

#[test]
fn a_sent_alias_copy_after_keep_local_survives_a_lagging_sent_index() {
    for change in [Change::Restyled, Change::Rewritten] {
        let mut f = Fixture::with_team();
        let d = f.uploaded_reply_to(TEAM);
        f.queue(&d);
        f.server().change(change);
        f.push().unwrap();
        f.mailbox(|m| m.cancel(&d.id)).unwrap();
        f.mailbox(|m| m.keep_local(&d.id)).unwrap();
        f.server().change(Change::Sent);
        f.queue(&d);
        f.hear(true);
        f.server().items.clear();
        f.restart();
        f.push().unwrap();
        assert_eq!(f.server().sends(), 0);
        assert_eq!(
            f.state().as_deref(),
            (change == Change::Rewritten).then_some("uncertain")
        );
    }
}
