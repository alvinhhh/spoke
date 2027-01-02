//! Bound clients, uncertain writes, draft recovery and sent reconciliation.
mod support;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use spoke_model::{Draft, Message, Provider, Provider::Gmail, Provider::Graph};
use spoke_sync::{
    Client, Error, Method, RemoteDraft, Response, Result, outgoing, parse_mime, same_draft,
};
use support::{
    BOTH, Fault, ID, Mailbox, Script, account, body, draft, file, ok, queries, reply, writes,
};

const TAG: &str = "W/\"v1\"";

fn known(provider: Provider) -> RemoteDraft {
    RemoteDraft {
        id: "d1".into(),
        revision: if provider == Gmail { "m1" } else { TAG }.into(),
    }
}

/// The reply to a successful write or a check of the draft above.
fn current(provider: Provider) -> Value {
    match provider {
        Provider::Imap | Provider::Pop3 => unreachable!("HTTP provider fixture"),
        Gmail => json!({"id":"d1","message":{"id":"m1","labelIds":["DRAFT"]}}),
        Graph => json!({"id":"d1","isDraft":true,"@odata.etag":TAG,
            "bccRecipients":[{"emailAddress":{"address":"AUDIT@example.test"}},{"emailAddress":{"address":"legal@example.test"}}]}),
    }
}

/// Replies to the requests that precede an update of the draft above.
fn checks(provider: Provider) -> Vec<Result<Response>> {
    let mut replies = vec![ok(current(provider))];
    if provider == Graph {
        let source = outgoing(&account(Graph), &draft(), None, ID).unwrap();
        replies.push(reply(200, source));
    }
    replies
}

#[test]
fn a_bound_client_requires_the_stored_id_and_the_address() {
    let profile = |id: &str, address: &str| {
        ok(json!({"id":id,"mail":address,"emailAddress":address,"historyId":"1"}))
    };
    let connect = |provider, expected: &str, reply| {
        let mut calls = vec![reply];
        if provider == Gmail {
            calls.push(ok(json!({"sub":"google-1"})));
        }
        let count = calls.len();
        let script = Script::new(calls);
        let result = Client::with_transport_bound(account(provider), script.clone(), expected);
        let sent = script.done();
        assert_eq!(sent.len(), count);
        if provider == Gmail {
            assert_eq!(
                sent[1].url().as_str(),
                "https://openidconnect.googleapis.com/v1/userinfo"
            );
        }
        result.map(drop)
    };
    let me = "me@example.test";
    assert_eq!(
        connect(Graph, "subject", profile("subject", "ME@example.test")),
        Ok(())
    );
    assert_eq!(
        connect(Gmail, "google-1", profile("", "ME@example.test")),
        Ok(())
    );
    for (provider, expected, id, address) in [
        // A different subject never qualifies for an address change.
        (Graph, "subject", "other", me),
        (Graph, "subject", "Subject", me),
        (Graph, "subject", "other", "new@example.test"),
        (Gmail, "google-2", "", me),
        (Gmail, "Google-1", "", me),
        (Gmail, "google-2", "", "new@example.test"),
    ] {
        assert_eq!(
            connect(provider, expected, profile(id, address)),
            Err(Error::AccountMismatch)
        );
    }
    // A verified subject with a new primary still gets no usable client.
    for (provider, expected) in [(Graph, "subject"), (Gmail, "google-1")] {
        assert_eq!(
            connect(provider, expected, profile(expected, "new@example.test")),
            Err(Error::AddressChanged)
        );
    }
    assert_eq!(
        connect(Graph, "subject", reply(401, "")),
        Err(Error::Unauthorized)
    );
    for provider in BOTH {
        let script = Script::default();
        let mut sample = account(provider);
        sample.sample = true;
        for (account, expected) in [(account(provider), ""), (sample, me)] {
            let result = Client::with_transport_bound(account, script.clone(), expected);
            assert_eq!(result.err(), Some(Error::AccountMismatch));
        }
        assert!(script.done().is_empty());
        // An unusable token fails before anything is sent.
        let result = Client::new_bound(account(provider), "bad\r\ntoken".into(), me);
        assert_eq!(result.err(), Some(Error::Unauthorized));
    }
}

#[test]
fn uncertain_draft_writes_are_ambiguous_and_never_repeated() {
    let uncertain = || {
        vec![
            Err(Error::Offline),
            // The reply was too large to read, but the write was accepted.
            Err(Error::TooLarge),
            reply(302, ""),
            reply(408, ""),
            reply(423, ""),
            reply(500, ""),
            reply(503, ""),
        ]
    };
    let unclear = [
        reply(200, "not json"),
        ok(json!({})),
        ok(json!({"id":"d1"})),
    ];
    for provider in BOTH {
        let prev = known(provider);
        for bad in uncertain().into_iter().chain(unclear.iter().map(copy)) {
            let (client, script) = Script::client(provider, vec![copy(&bad)]);
            let saved = client.save_draft(&draft(), None, ID, None);
            assert_eq!(saved.err(), Some(Error::Ambiguous));
            assert_eq!(writes(&script.done()), 1);

            let mut replies = checks(provider);
            replies.push(bad);
            let (client, script) = Script::client(provider, replies);
            let saved = client.save_draft(&draft(), None, ID, Some(&prev));
            assert_eq!(saved.err(), Some(Error::Ambiguous));
            assert_eq!(writes(&script.done()), 1);
        }
        // An update must not adopt a different draft.
        let mut other = current(provider);
        other["id"] = json!("d2");
        let mut replies = checks(provider);
        replies.push(ok(other));
        let (client, script) = Script::client(provider, replies);
        let saved = client.save_draft(&draft(), None, ID, Some(&prev));
        assert_eq!(saved.err(), Some(Error::Ambiguous));
        script.done();
        for bad in uncertain() {
            let (client, script) = Script::client(provider, vec![ok(current(provider)), bad]);
            assert_eq!(client.delete_draft(&prev), Err(Error::Ambiguous));
            assert_eq!(writes(&script.done()), 1);
        }
    }
}

fn copy(result: &Result<Response>) -> Result<Response> {
    match result {
        Ok(r) => reply(r.status, &r.body),
        Err(e) => Err(*e),
    }
}

#[test]
fn a_connection_failure_and_a_lost_response_have_different_recovery_paths() {
    for provider in BOTH {
        for (failure, expected) in [
            (Error::NotConnected, Error::Offline),
            (Error::WindowClosed, Error::WindowClosed),
            (Error::Offline, Error::Ambiguous),
        ] {
            let (client, script) = Script::client(provider, vec![Err(failure)]);
            assert_eq!(
                client.save_draft(&draft(), None, ID, None).err(),
                Some(expected)
            );
            assert_eq!(writes(&script.done()), 1);
            let (client, script) = Script::client(provider, vec![Err(failure)]);
            assert_eq!(client.send(&draft(), None, ID), Err(expected));
            assert_eq!(writes(&script.done()), 1);
        }
    }
}

#[test]
fn preconnection_failures_leave_offline_edits_retryable() {
    for provider in BOTH {
        let (client, script) = Script::client(provider, vec![Err(Error::NotConnected)]);
        let change = spoke_model::Mutation::Read { value: true };
        assert_eq!(client.mutate("m1", &change), Err(Error::Offline));
        assert_eq!(writes(&script.done()), 1);
    }
}

#[test]
fn refused_draft_writes_and_failed_checks_stay_distinct() {
    for provider in BOTH {
        let prev = known(provider);
        for (status, created, updated) in [
            (400, Error::Invalid, Error::Invalid),
            (401, Error::Unauthorized, Error::Unauthorized),
            (403, Error::Forbidden, Error::Forbidden),
            (404, Error::NotFound, Error::Conflict),
            // Without a revision there is nothing to conflict with.
            (409, Error::Ambiguous, Error::Conflict),
            (412, Error::Ambiguous, Error::Conflict),
            (413, Error::TooLarge, Error::TooLarge),
            (
                429,
                Error::RateLimited { retry_after: 60 },
                Error::RateLimited { retry_after: 60 },
            ),
        ] {
            let (client, script) = Script::client(provider, vec![reply(status, "")]);
            let saved = client.save_draft(&draft(), None, ID, None);
            assert_eq!(saved.err(), Some(created));
            assert_eq!(writes(&script.done()), 1);
            let mut replies = checks(provider);
            replies.push(reply(status, ""));
            let (client, script) = Script::client(provider, replies);
            let saved = client.save_draft(&draft(), None, ID, Some(&prev));
            assert_eq!(saved.err(), Some(updated));
            assert_eq!(writes(&script.done()), 1);
        }
        // Nothing was written yet, so these can simply be tried again.
        for (failure, error) in [
            (Err(Error::Offline), Error::Offline),
            (reply(503, ""), Error::Server),
            (reply(404, ""), Error::Conflict),
        ] {
            let (client, script) = Script::client(provider, vec![failure]);
            let saved = client.save_draft(&draft(), None, ID, Some(&prev));
            assert_eq!(saved.err(), Some(error));
            assert_eq!(writes(&script.done()), 0);
        }
    }
}

#[test]
fn a_styled_draft_survives_provider_reconciliation_without_losing_link_targets_or_photos() {
    use spoke_model::DraftFormat;
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        let client = remote.client();
        let mut local = draft();
        local.body = "Check the map \u{fffc}".into();
        local
            .attachments
            .push(file("map.png", "image/png", b"photo"));
        local.formatting = vec![
            DraftFormat {
                start: 10,
                length: 3,
                style: DraftFormat::BOLD,
                link: Some("https://example.test/map".into()),
                ..Default::default()
            },
            DraftFormat {
                start: 14,
                length: 1,
                image: Some(2),
                ..Default::default()
            },
        ];
        let saved = client.save_draft(&local, None, ID, None).unwrap();
        let read = client.get_draft(&saved).unwrap();
        assert_eq!(
            read.body,
            "Check the map <https://example.test/map> [map.png]"
        );
        assert_eq!(read.attachments.len(), 3);
        assert!(same_draft(&read, &local));
        let snapshot = client.draft_for_comparison(&saved, None).unwrap();
        assert!(same_draft(&snapshot, &local));
        let mut changed = local.clone();
        changed.formatting[0].link = Some("https://example.test/route".into());
        assert!(!same_draft(&snapshot, &changed));
        let updated = client.save_draft(&changed, None, ID, Some(&saved)).unwrap();
        assert!(same_draft(&client.get_draft(&updated).unwrap(), &changed));
        assert_eq!(remote.stored().len(), 1);
        assert_eq!(remote.writes(), 2);

        // Submit from Spoke after the provider draft was updated. Sending the
        // provider's editable text copy here would silently lose the styles.
        let (sender, script) = Script::client(provider, vec![reply(202, b"")]);
        sender
            .send_with_options(
                &changed,
                None,
                ID,
                &spoke_sync::DeliveryOptions {
                    spoke_footer: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let requests = script.done();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        let raw = if provider == Gmail {
            assert!(request.url().path().ends_with("/messages/send"));
            URL_SAFE_NO_PAD.decode(body(request)["raw"].as_str().unwrap())
        } else {
            assert!(request.url().path().ends_with("/me/sendMail"));
            STANDARD.decode(request.body())
        }
        .unwrap();
        let mail = mail_parser::MessageParser::default().parse(&raw).unwrap();
        let html = mail.body_html(0).unwrap();
        assert!(html.contains("href=\"https://example.test/route\""));
        assert!(html.contains("font-weight:bold"));
        assert!(html.contains("src=\"cid:photo-2."));
        assert_eq!(html.matches("Sent with <a href=").count(), 1);
        assert!(!html.contains("https://example.test/map"));
        assert!(
            mail.body_text(0)
                .unwrap()
                .contains("map <https://example.test/route> [map.png]")
        );
        assert_eq!(mail.attachments().count(), 3);
    }
}

#[test]
fn a_lost_reply_does_not_lead_to_a_second_draft() {
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        let client = remote.client();
        let mut local = draft();
        remote.fail_next(Fault::ReplyLost);
        let saved = client.save_draft(&local, None, ID, None);
        assert_eq!(saved.err(), Some(Error::Ambiguous));
        if provider == Gmail {
            remote.delay_index();
        }
        let found = client.find_draft(ID).unwrap().expect("the saved draft");
        assert!(same_draft(&client.get_draft(&found).unwrap(), &local));
        let checked = client.draft_for_comparison(&found, None).unwrap();
        assert!(same_draft(&checked, &local));

        // The recovered reference is good for further edits.
        local.body = "Second version".into();
        local.bcc = "audit@example.test".into();
        let saved = client.save_draft(&local, None, ID, Some(&found)).unwrap();
        assert!(saved != found && saved.id == found.id);
        let stored = remote.stored();
        assert_eq!(stored.len(), 1);
        assert!(same_draft(&stored[0], &local));
        assert_eq!(remote.writes(), 2);
        client.delete_draft(&saved).unwrap();
        assert!(remote.stored().is_empty());
        assert!(client.find_draft(ID).unwrap().is_none());
    }
}

#[test]
fn an_interrupted_update_shows_which_version_was_kept() {
    for provider in BOTH {
        for fault in [Fault::RequestLost, Fault::ReplyLost] {
            let remote = Mailbox::new(provider);
            let client = remote.client();
            let first = client.save_draft(&draft(), None, ID, None).unwrap();
            let mut edited = draft();
            edited.body = "Second version".into();
            edited.bcc = "legal@example.test".into();
            remote.fail_next(fault);
            let saved = client.save_draft(&edited, None, ID, Some(&first));
            assert_eq!(saved.err(), Some(Error::Ambiguous));

            let now = client.refresh_draft(&first).unwrap().expect("one draft");
            assert_eq!(now == first, fault == Fault::RequestLost);
            let arrived = same_draft(&client.get_draft(&now).unwrap(), &edited);
            assert_eq!(arrived, fault == Fault::ReplyLost);
            if !arrived {
                client.save_draft(&edited, None, ID, Some(&now)).unwrap();
            }
            let stored = remote.stored();
            assert_eq!(stored.len(), 1);
            assert!(same_draft(&stored[0], &edited));
        }
    }
}

#[test]
fn an_edit_made_elsewhere_is_reported_and_can_be_read_in_full() {
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        let client = remote.client();
        let old = client.save_draft(&draft(), None, ID, None).unwrap();
        let mut theirs = draft();
        theirs.body = "Changed on another device".into();
        theirs.bcc = "audit@example.test, secret@example.test".into();
        theirs.attachments.pop();
        // Another client can also assign a new Message-ID.
        remote.edit(0, &theirs, "rewritten@example.test");

        let mut mine = draft();
        mine.body = "Changed here".into();
        let saved = client.save_draft(&mine, None, ID, Some(&old));
        assert_eq!(saved.err(), Some(Error::Conflict));
        assert_eq!(client.delete_draft(&old), Err(Error::Conflict));
        assert_eq!(client.get_draft(&old).err(), Some(Error::Conflict));
        assert!(same_draft(&remote.stored()[0], &theirs));

        // The Message-ID no longer finds it, but the draft was not deleted.
        assert!(client.find_draft(ID).unwrap().is_none());
        let now = client.refresh_draft(&old).unwrap().expect("same draft");
        assert_eq!(now.id, old.id);
        let read = client.get_draft(&now).unwrap();
        assert!(same_draft(&read, &theirs) && !same_draft(&read, &mine));
        assert_eq!(read.bcc, "audit@example.test, secret@example.test");
        assert_eq!(remote.writes(), 1);
    }
}

#[test]
fn deleted_drafts_are_gone_and_deleting_can_be_repeated() {
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        let client = remote.client();
        let saved = client.save_draft(&draft(), None, ID, None).unwrap();
        remote.fail_next(Fault::ReplyLost);
        assert_eq!(client.delete_draft(&saved), Err(Error::Ambiguous));
        assert_eq!(client.delete_draft(&saved), Ok(()));
        assert_eq!(remote.writes(), 2);

        // A draft in the trash still answers to its ID.
        let saved = client.save_draft(&draft(), None, ID, None).unwrap();
        remote.trash(0);
        assert!(client.refresh_draft(&saved).unwrap().is_none());
        assert!(client.find_draft(ID).unwrap().is_none());
        assert_eq!(client.get_draft(&saved).err(), Some(Error::NotFound));
        let update = client.save_draft(&draft(), None, ID, Some(&saved));
        assert_eq!(update.err(), Some(Error::Conflict));
        assert_eq!(client.delete_draft(&saved), Ok(()));
        assert_eq!(remote.writes(), 3);
    }
}

#[test]
fn a_draft_is_followed_until_it_is_sent_or_deleted() {
    let folders = |last: Vec<Result<Response>>| {
        let known = ["Dra", "In", "Arc", "Del", "Sent", "Junk"];
        let mut replies: Vec<_> = known.map(|id| ok(json!({"id":id}))).into();
        replies.extend(last);
        replies
    };
    let recoverable = || ok(json!({"id":"Deletions","parentFolderId":"Dumpster"}));
    let at = |folder: &str, is_draft: bool| {
        ok(json!({"id":"d1","isDraft":is_draft,"@odata.etag":TAG,"parentFolderId":folder}))
    };
    let moved = vec![
        recoverable(),
        ok(json!({"id":"Work","parentFolderId":"Root"})),
    ];
    for (current, lookups, exists) in [
        (at("Dra", true), vec![ok(json!({"id":"Dra"}))], true),
        (at("Work", true), folders(moved), true),
        (
            at("Del", true),
            ["Dra", "In", "Arc", "Del"]
                .map(|id| ok(json!({"id":id})))
                .into(),
            false,
        ),
        (at("Deletions", true), folders(vec![recoverable()]), false),
        // A sent message keeps the ID of its draft.
        (at("Sent", false), vec![], false),
        (reply(404, ""), vec![], false),
        (reply(410, ""), vec![], false),
    ] {
        let mut replies = vec![current];
        replies.extend(lookups);
        let (client, script) = Script::client(Graph, replies);
        let found = client.refresh_draft(&known(Graph)).unwrap();
        assert_eq!(found.is_some(), exists);
        script.done();
    }
    for status in [404, 410] {
        let (client, script) = Script::client(Gmail, vec![reply(status, "")]);
        assert!(client.refresh_draft(&known(Gmail)).unwrap().is_none());
        script.done();
    }
    for provider in BOTH {
        let mut other = current(provider);
        other["id"] = json!("d2");
        let (client, script) = Script::client(provider, vec![ok(other), reply(503, "")]);
        let refresh = || client.refresh_draft(&known(provider)).err();
        assert_eq!(refresh(), Some(Error::Protocol));
        assert_eq!(refresh(), Some(Error::Server));
        script.done();
    }
}

#[test]
fn duplicate_drafts_are_listed_for_the_caller_to_resolve() {
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        for n in 0..2 {
            remote.edit(n, &draft(), ID);
        }
        remote.edit(2, &draft(), "unrelated@example.test");
        let client = remote.client();
        assert_eq!(client.find_draft(ID).err(), Some(Error::Conflict));
        let found = client.find_drafts(ID).unwrap();
        assert_eq!(found.len(), 2);
        let copies: Vec<Draft> = found.iter().map(|d| client.get_draft(d).unwrap()).collect();
        assert!(same_draft(&copies[0], &copies[1]));
        client.delete_draft(&found[1]).unwrap();
        assert!(client.find_draft(ID).unwrap().unwrap() == found[0]);
        assert_eq!(remote.stored().len(), 2);
        assert_eq!(client.find_draft("bad\r\n@id").err(), Some(Error::Invalid));
    }
}

#[test]
fn graph_must_confirm_hidden_recipients_and_the_message_id() {
    let created = |bcc: Value, id: &str| json!({"id":"d1","isDraft":true,"@odata.etag":TAG,"bccRecipients":bcc,"internetMessageId":id});
    let wanted = format!("<{ID}>");
    let complete = current(Graph)["bccRecipients"].clone();
    let (client, script) = Script::client(
        Graph,
        vec![reply(201, created(complete.clone(), &wanted).to_string())],
    );
    assert!(client.save_draft(&draft(), None, ID, None).is_ok());
    assert_eq!(writes(&script.done()), 1);

    let mut unconfirmed = created(json!([]), &wanted);
    unconfirmed.as_object_mut().unwrap().remove("bccRecipients");
    for (lossy, usable) in [
        (created(json!([]), &wanted), false),
        (created(json!([]), "<renamed@example.test>"), false),
        (unconfirmed, false),
        // All recipients are there and the reference is known.
        (created(complete, "<renamed@example.test>"), true),
    ] {
        let repaired = json!({"id":"d1","isDraft":true,"@odata.etag":"W/\"v2\""});
        let (client, script) =
            Script::client(Graph, vec![reply(201, lossy.to_string()), ok(repaired)]);
        let saved = client.save_draft(&draft(), None, ID, None).unwrap();
        assert_eq!(saved.revision, "W/\"v2\"");
        let requests = script.done();
        assert_eq!(requests[1].method(), Method::PATCH);
        assert_eq!(requests[1].if_match(), Some(TAG));
        let patch = body(&requests[1]);
        assert_eq!(patch["internetMessageId"], wanted);
        assert_eq!(patch["bccRecipients"].as_array().unwrap().len(), 2);
        // Without its hidden recipients the draft must not count as saved.
        for failure in [Err(Error::Offline), reply(400, ""), reply(412, "")] {
            let (client, script) =
                Script::client(Graph, vec![reply(201, lossy.to_string()), failure]);
            match client.save_draft(&draft(), None, ID, None) {
                Ok(saved) => assert!(usable && saved.revision == TAG),
                Err(error) => assert_eq!((error, usable), (Error::Ambiguous, false)),
            }
            script.done();
        }
    }
}

fn gmail_draft(raw: &str) -> Result<Draft> {
    let (client, script) = Script::client(
        Gmail,
        vec![ok(
            json!({"id":"d1","message":{"id":"m1","threadId":"thread","labelIds":["DRAFT"],"raw":URL_SAFE_NO_PAD.encode(raw)}}),
        )],
    );
    let draft = client.get_draft(&known(Gmail));
    assert_eq!(queries(&script.done()[0], "format"), ["raw"]);
    draft
}

#[test]
fn comparison_needs_a_unique_sender_plain_body_and_matching_reply_headers() {
    let parent = Message {
        account_id: "work".into(),
        thread_id: "thread".into(),
        internet_id: "parent@example.test".into(),
        references: vec!["root@example.test".into()],
        ..Default::default()
    };
    let compare = |headers: &str, parent: Option<&Message>| {
        let raw = format!("{headers}Subject: Plan\r\nContent-Type: text/plain\r\n\r\nOne");
        let (client, script) = Script::client(
            Gmail,
            vec![ok(
                json!({"id":"d1","message":{"id":"m1","threadId":"thread","labelIds":["DRAFT"],"raw":URL_SAFE_NO_PAD.encode(raw)}}),
            )],
        );
        let result = client.draft_for_comparison(&known(Gmail), parent);
        assert_eq!(script.done().len(), 1);
        result
    };
    let valid = "From: Me <ME@example.test>\r\n";
    let reply = format!(
        "{valid}In-Reply-To: <parent@example.test>\r\nReferences: <root@example.test> <parent@example.test>\r\n"
    );
    assert!(compare(valid, None).is_ok());
    assert!(compare(&reply, Some(&parent)).is_ok());
    assert_eq!(compare(&reply, None), Err(Error::Conflict));
    assert_eq!(compare(valid, Some(&parent)), Err(Error::Conflict));
    for part in ["root", "parent"] {
        let changed = reply.replace(part, "unrelated");
        assert_eq!(compare(&changed, Some(&parent)), Err(Error::Conflict));
    }
    assert!(compare("", None).is_err());
    for header in [
        "From: me@example.test",
        "From: other@example.test",
        "Sender: other@example.test",
        "Resent-From: other@example.test",
        "Reply-To: me@example.test",
        "Disposition-Notification-To: me@example.test",
        "Subject: Plan",
        "Content-Type: text/html",
        "Content-Disposition: attachment",
        "References: <earlier@example.test>",
    ] {
        let h = format!("{valid}{header}\r\n");
        assert_eq!(compare(&h, None), Err(Error::Conflict), "{header}");
    }
}

#[test]
fn graph_comparison_checks_its_envelope_and_the_original_mime() {
    let mut base = graph_item();
    base["from"] = json!({"emailAddress":{"address":"me@example.test"}});
    base["sender"] = base["from"].clone();
    base["replyTo"] = json!([]);
    let raw = "From: me@example.test\r\nSubject: Plan\r\n\r\nOne\r\nTwo";
    let compare = |item: Value, raw: &str| {
        let (client, script) = Script::client(Graph, vec![ok(item), reply(200, raw)]);
        let result = client.draft_for_comparison(&known(Graph), None);
        if result.is_ok() {
            let fields = queries(&script.done()[0], "$select");
            for name in ["from", "sender", "replyTo"] {
                assert!(fields[0].split(',').any(|s| s == name));
            }
        }
        result
    };
    assert!(compare(base.clone(), raw).is_ok());
    for name in ["from", "sender"] {
        let mut item = base.clone();
        item[name]["emailAddress"]["address"] = json!("other@example.test");
        assert_eq!(compare(item, raw), Err(Error::Conflict));
    }
    let mut changed = base.clone();
    changed["replyTo"] = json!([changed["from"]]);
    assert_eq!(compare(changed, raw), Err(Error::Conflict));
    let html = raw.replace("Subject:", "Content-Type: text/html\r\nSubject:");
    assert_eq!(compare(base, &html), Err(Error::Conflict));
}

fn with_file(headers: &str, data: &str) -> String {
    format!(
        "To: pat@example.test\r\nSubject: Files\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nText\r\n--B\r\nContent-Type: application/octet-stream; name=\"a.bin\"\r\nContent-Disposition: attachment\r\n{headers}\r\n{data}\r\n--B--\r\n"
    )
}

#[test]
fn a_mime_draft_is_copied_exactly_or_refused() {
    let base64 = "Content-Transfer-Encoding: base64\r\n";
    let read = gmail_draft(&with_file(base64, "AP8N\r\nCj0=")).unwrap();
    assert_eq!((read.account_id.as_str(), read.id.as_str()), ("work", ""));
    assert_eq!(
        (read.subject.as_str(), read.body.as_str()),
        ("Files", "Text")
    );
    let expected = file("a.bin", "application/octet-stream", &[0, 255, 13, 10, 61]);
    assert_eq!(read.attachments, [expected]);
    let quoted = "Content-Transfer-Encoding: quoted-printable\r\n";
    let read = gmail_draft(&with_file(quoted, "a=3Db=\r\n=00=FF")).unwrap();
    assert_eq!(read.attachments[0].data, STANDARD.encode(b"a=b\x00\xff"));
    // Missing padding is common and leaves no doubt about the bytes.
    let read = gmail_draft(&with_file(base64, "AP8B/w")).unwrap();
    assert_eq!(read.attachments[0].data, STANDARD.encode([0, 255, 1, 255]));
    for (headers, data) in [
        (base64, "AP8N*Cj0="),
        (base64, "AP8NC"),
        (base64, "AP8NCj0=\r\nfooter"),
        (quoted, "a=ZZb"),
        ("Content-Transfer-Encoding: x-uuencode\r\n", "begin 644 a"),
    ] {
        let refused = gmail_draft(&with_file(headers, data));
        assert_eq!(refused.err(), Some(Error::Unsupported), "{data}");
    }
    // The end of the message, and maybe of the file, was cut off.
    let whole = with_file(base64, "AP8NCj0=");
    let refused = gmail_draft(whole.trim_end().trim_end_matches("--B--"));
    assert_eq!(refused.err(), Some(Error::Unsupported));
    // Readers disagree about parts without a boundary or after the end.
    let late = "--B\r\nContent-Disposition: attachment\r\n\r\nlate\r\n--B--\r\n";
    let bare = "Content-Type: multipart/mixed\r\n\r\n--\r\n\r\nText\r\n----\r\n";
    let damaged = "Content-Transfer-Encoding: base64\r\n\r\nVGV4*dA==";
    for unclear in [whole + late, bare.into(), damaged.into()] {
        assert_eq!(gmail_draft(&unclear).err(), Some(Error::Unsupported));
    }
}

#[test]
fn attached_messages_are_copied_without_being_opened() {
    let inner = "Subject: inner\r\nContent-Type: multipart/mixed; boundary=q\r\n\r\n--q\r\n\r\none\r\n--q\r\nContent-Transfer-Encoding: base64\r\n\r\n*damaged*\r\n--q--\r\n";
    // Forwarded mail can be nested far deeper than any reader can follow.
    let deep = "Content-Type: message/rfc822\r\n\r\n".repeat(20_000) + "Subject: x\r\n\r\nx";
    let slow = format!("Subject: {}\r\n\r\nx", "=?".repeat(256 * 1024));
    let eight_bit = inner.replace("one", "\u{e9}");
    for message in [inner, &deep, &slow, &eight_bit, ""] {
        let mut sent = draft();
        sent.attachments = vec![file("mail.eml", "message/rfc822", message.as_bytes())];
        let raw = outgoing(&account(Gmail), &sent, None, ID).unwrap();
        let read = gmail_draft(std::str::from_utf8(&raw).unwrap()).unwrap();
        assert!(read.attachments == sent.attachments && same_draft(&read, &sent));
    }
}

#[test]
fn a_mime_draft_beyond_the_limits_is_refused() {
    let nested = |depth: usize| {
        let mut raw = String::from("To: pat@example.test\r\n");
        for n in 0..depth {
            raw += &format!("Content-Type: multipart/mixed; boundary=b{n}\r\n\r\n--b{n}\r\n");
        }
        raw += "\r\nText";
        for n in (0..depth).rev() {
            raw += &format!("\r\n--b{n}--");
        }
        raw
    };
    assert_eq!(gmail_draft(&nested(16)).unwrap().body, "Text");
    let padded = |size: usize| {
        format!(
            "To: pat@example.test\r\nX-Pad: {}\r\n\r\nText",
            "x".repeat(size)
        )
    };
    assert!(gmail_draft(&padded(100 * 1024)).is_ok());
    // Display shortens such a subject. A copy must not.
    let titled = format!("Subject: {}\r\n\r\nText", "x".repeat(9000));
    for raw in [nested(17), nested(200), padded(200 * 1024), titled] {
        assert_eq!(gmail_draft(&raw).err(), Some(Error::Unsupported));
    }
}

#[test]
fn recipients_of_a_mime_draft_are_never_dropped() {
    let read = gmail_draft("To: \"Smith, Pat\" <pat@example.test>\r\nCc: Team: a@example.test, b@example.test;\r\nBcc: audit@example.test\r\nBcc: legal@example.test\r\nSubject: =?utf-8?Q?Caf=C3=A9?=\r\n\r\nText").unwrap();
    assert_eq!(read.to, "pat@example.test");
    assert_eq!(read.cc, "a@example.test, b@example.test");
    assert_eq!(read.bcc, "audit@example.test, legal@example.test");
    assert_eq!((read.subject.as_str(), read.thread_id), ("Café", None));
    let empty = gmail_draft("To: \r\nBcc:\r\nSubject: \r\n\r\n").unwrap();
    assert!(empty.to.is_empty() && empty.bcc.is_empty() && empty.body.is_empty());
    for unfinished in [
        "To: pat",
        "Bcc: audit@example.test, legal",
        "Cc: Smith, Pat <pat@example.test>",
        "To: jos\u{e9}@example.test",
    ] {
        let refused = gmail_draft(&format!("{unfinished}\r\nSubject: x\r\n\r\nText"));
        assert_eq!(refused.err(), Some(Error::Unsupported), "{unfinished}");
    }
}

#[test]
fn replies_keep_their_thread_and_new_drafts_have_none() {
    let reply = "To: pat@example.test\r\nIn-Reply-To: <old@example.test>\r\nSubject: Re: x\r\nContent-Type: text/html\r\n\r\n<p>Yes &amp; no</p>";
    let read = gmail_draft(reply).unwrap();
    assert_eq!(read.thread_id.as_deref(), Some("thread"));
    assert_eq!(read.body, "Yes & no");
    let read = gmail_draft("References: <old@example.test>\r\n\r\nText").unwrap();
    assert_eq!(read.thread_id.as_deref(), Some("thread"));
    let parent = Message {
        account_id: "work".into(),
        internet_id: "old@example.test".into(),
        thread_id: "conversation".into(),
        ..Default::default()
    };
    let remote = Mailbox::new(Graph);
    let client = remote.client();
    for (parent, thread) in [(Some(&parent), Some("conversation")), (None, None)] {
        let saved = client.save_draft(&draft(), parent, ID, None).unwrap();
        let read = client.get_draft(&saved).unwrap();
        assert_eq!(read.thread_id.as_deref(), thread);
        client.delete_draft(&saved).unwrap();
    }
    // Every later version needs the same parent, or the reply would lose its thread.
    let saved = client
        .save_draft(&draft(), Some(&parent), ID, None)
        .unwrap();
    let mut other = parent.clone();
    other.internet_id = "other@example.test".into();
    for wrong in [None, Some(&other)] {
        let result = client.save_draft(&draft(), wrong, ID, Some(&saved));
        assert_eq!(result.err(), Some(Error::Unsupported));
    }
    let result = client.save_draft(&draft(), Some(&parent), ID, Some(&saved));
    assert!(result.is_ok());
}

/// A complete Graph draft, as returned with its attachments.
fn graph_item() -> Value {
    json!({"id":"d1","isDraft":true,"@odata.etag":TAG,"conversationId":"conversation","subject":"Plan",
        "body":{"contentType":"text","content":"One\r\nTwo"},
        "toRecipients":[{"emailAddress":{"name":"Pat","address":"pat@example.test"}}],
        "ccRecipients":[],
        "bccRecipients":[{"emailAddress":{"address":"audit@example.test"}}],
        "attachments":[{"@odata.type":"#microsoft.graph.fileAttachment","name":"q\"1/2:a\u{7}\u{202e}.bin","contentType":"odd type","contentBytes":"AP8="}]})
}

fn graph_draft(item: Value) -> Result<Draft> {
    let (client, script) = Script::client(
        Graph,
        vec![ok(item), reply(200, "Subject: Plan\r\n\r\nOne")],
    );
    let draft = client.get_draft(&known(Graph));
    if draft.is_ok() {
        let first = &script.done()[0];
        assert_eq!(queries(first, "$expand"), ["attachments"]);
        assert!(queries(first, "$select")[0].contains("bccRecipients"));
        assert!(
            first
                .prefer()
                .unwrap()
                .ends_with("body-content-type=\"text\"")
        );
    }
    draft
}

#[test]
fn a_graph_draft_is_copied_exactly_or_refused() {
    let read = graph_draft(graph_item()).unwrap();
    assert_eq!(
        (read.to.as_str(), read.cc.as_str()),
        ("pat@example.test", "")
    );
    assert_eq!(read.bcc, "audit@example.test");
    assert_eq!((read.body.as_str(), read.thread_id), ("One\nTwo", None));
    // Names and types are adjusted to what can be sent. The bytes are not.
    let expected = file("q12a.bin", "application/octet-stream", &[0, 255]);
    assert_eq!(read.attachments, [expected]);

    let change = |edit: &dyn Fn(&mut Value)| {
        let mut item = graph_item();
        edit(&mut item);
        graph_draft(item)
    };
    let html = change(&|i| i["body"] = json!({"contentType":"html","content":"<p>A &lt; B</p>"}));
    assert_eq!(html.unwrap().body, "A < B");
    type Edit<'a> = &'a dyn Fn(&mut Value);
    let refused: [(Edit, Error); 15] = [
        // Bytes that are missing, damaged or stored elsewhere.
        (
            &|i| i["attachments"][0]["contentBytes"] = Value::Null,
            Error::Unsupported,
        ),
        (
            &|i| i["attachments"][0]["contentBytes"] = json!("AP8*"),
            Error::Unsupported,
        ),
        (
            &|i| i["attachments"][0]["contentBytes"] = json!("AP8BA"),
            Error::Unsupported,
        ),
        (
            &|i| i["attachments"][0]["@odata.type"] = json!("#microsoft.graph.itemAttachment"),
            Error::Unsupported,
        ),
        (
            &|i| i["attachments"][0]["@odata.type"] = json!("#microsoft.graph.referenceAttachment"),
            Error::Unsupported,
        ),
        (
            &|i| i["attachments@odata.nextLink"] = json!("https://graph.microsoft.com/v1.0/me/x"),
            Error::Unsupported,
        ),
        (&|i| i["attachments"] = Value::Null, Error::Protocol),
        // Recipients that cannot be represented, or were not returned.
        (
            &|i| i["bccRecipients"][0] = json!({"emailAddress":{"name":"Audit"}}),
            Error::Unsupported,
        ),
        (
            &|i| i["toRecipients"][0]["emailAddress"]["address"] = json!("/O=ORG/CN=PAT"),
            Error::Unsupported,
        ),
        (
            &|i| {
                i["bccRecipients"][0]["emailAddress"]["address"] =
                    json!("a@example.test,b@example.test")
            },
            Error::Unsupported,
        ),
        (&|i| i["bccRecipients"] = Value::Null, Error::Protocol),
        (
            &|i| i["body"]["contentType"] = json!("rtf"),
            Error::Protocol,
        ),
        (&|i| i["body"] = Value::Null, Error::Protocol),
        // The draft was sent or changed after it was found.
        (&|i| i["isDraft"] = json!(false), Error::Conflict),
        (&|i| i["@odata.etag"] = json!("W/\"v2\""), Error::Conflict),
    ];
    for (n, (edit, error)) in refused.into_iter().enumerate() {
        assert_eq!(change(edit).err(), Some(error), "case {n}");
    }
    let huge = "<".repeat(5 * 1024 * 1024);
    let result = change(&|i| i["body"] = json!({"contentType":"html","content":huge}));
    assert_eq!(result.err(), Some(Error::TooLarge));
}

#[test]
fn drafts_compare_by_what_recipients_receive() {
    let a = draft();
    let mut b = a.clone();
    b.to = "LEE@example.test, pat@example.test, lee@example.test".into();
    b.body = a.body.replacen('\n', "\r", 1).replace('\n', "\r\n") + "\0 \r\n\r\n";
    b.attachments.reverse();
    b.attachments[0].mime = "text/x-other".into();
    (b.id, b.revision, b.send_at) = ("other".into(), 90, Some(5));
    b.thread_id = Some("thread".into());
    assert!(same_draft(&a, &b));
    let differs = |edit: &dyn Fn(&mut Draft)| {
        let mut b = a.clone();
        edit(&mut b);
        !same_draft(&a, &b) && !same_draft(&b, &a)
    };
    assert!(differs(&|d| d.cc.clear()));
    assert!(differs(&|d| d.bcc.clear()));
    assert!(differs(&|d| (d.cc, d.bcc) = (d.bcc.clone(), d.cc.clone())));
    assert!(differs(&|d| d.subject.push('!')));
    assert!(differs(&|d| d.body.insert(0, ' ')));
    assert!(differs(&|d| d.attachments[0].data = "AP8NCj4=".into()));
    assert!(differs(&|d| d.attachments[1].name = "other.txt".into()));
    assert!(differs(&|d| d.attachments.truncate(1)));
    assert!(differs(&|d| d.to = "pat@".into()));
}

fn sent(labels: Value, headers: Value) -> Result<Response> {
    let mut message = json!({"id":"m1","payload":{"headers":headers}});
    if !labels.is_null() {
        message["labelIds"] = labels;
    }
    ok(message)
}

#[test]
fn gmail_reconciliation_covers_trash_index_delay_and_replaced_ids() {
    let list = || ok(json!({"messages":[{"id":"m1"}]}));
    let none = || ok(json!({"resultSizeEstimate":0}));
    let message_id = json!({"name":"Message-ID","value":format!("<{ID}>")});
    let from = json!({"name":"From","value":account(Gmail).email});
    let own = json!([message_id, from]);
    for incomplete in [
        json!([message_id]),
        json!([message_id, from, from]),
        json!([message_id,{"name":"From","value":"other@example.test"}]),
    ] {
        let (client, script) =
            Script::client(Gmail, vec![list(), sent(json!(["SENT"]), incomplete)]);
        assert_eq!(client.reconcile(ID), Err(Error::Ambiguous));
        script.done();
    }
    let replaced = json!([from,
        {"name":"Message-ID","value":"<CAF123@mail.gmail.com>"},
        {"name":"X-Google-Original-Message-ID","value":format!("<{ID}>")}]);
    for (labels, headers) in [
        (json!(["SENT"]), own.clone()),
        (json!(["SENT", "TRASH"]), own.clone()),
        (json!(["SENT"]), replaced),
    ] {
        // Found by search, or among the newest sent messages.
        for replies in [vec![list()], vec![none(), list()]] {
            let mut replies = replies;
            replies.push(sent(labels.clone(), headers.clone()));
            let (client, script) = Script::client(Gmail, replies);
            assert_eq!(client.reconcile(ID), Ok(Some("m1".into())));
            for r in script
                .done()
                .iter()
                .filter(|r| r.url().path().ends_with("/messages"))
            {
                assert_eq!(queries(r, "labelIds"), ["SENT"]);
                assert_eq!(queries(r, "includeSpamTrash"), ["true"]);
            }
        }
    }
    let twice = json!([own[0], own[0]]);
    let other = json!([{"name":"Message-ID","value":"<other@example.test>"}]);
    for (labels, headers) in [
        // Archived incoming mail can come without any labels.
        (Value::Null, own.clone()),
        (json!(["DRAFT"]), own.clone()),
        (json!(["SENT"]), twice),
        (json!(["SENT"]), other),
        (json!(["SENT"]), json!([])),
    ] {
        // A message seen in the search is not read again.
        let (client, script) = Script::client(Gmail, vec![list(), sent(labels, headers), list()]);
        assert_eq!(client.reconcile(ID), Ok(None));
        script.done();
    }
    let (client, script) = Script::client(Gmail, vec![none(), reply(503, "")]);
    assert_eq!(client.reconcile(ID), Err(Error::Server));
    script.done();
    // One message can disappear between the listing and the check.
    let two = ok(json!({"messages":[{"id":"gone"},{"id":"m1"}]}));
    let replies = vec![two, reply(404, ""), sent(json!(["SENT"]), own)];
    let (client, script) = Script::client(Gmail, replies);
    assert_eq!(client.reconcile(ID), Ok(Some("m1".into())));
    script.done();
}

fn graph_copy() -> Value {
    json!({
        "id":"m1", "isDraft":false, "internetMessageId":format!("<{ID}>"),
        "from":{"emailAddress":{"address":"ME@example.test"}}
    })
}

#[test]
fn graph_reconciliation_requires_the_account_from_in_every_folder() {
    let own = graph_copy();
    let other = json!({"emailAddress":{"address":"other@example.test"}});
    let mut no_from = own.clone();
    no_from.as_object_mut().unwrap().remove("from");
    no_from["sender"] = own["from"].clone();
    let mut wrong_from = own.clone();
    wrong_from["from"] = other.clone();
    let mut wrong_sender = own.clone();
    wrong_sender["sender"] = other;
    let mut malformed = own.clone();
    malformed["from"] = json!({"emailAddress":{"name":"me@example.test"}});
    let mut no_status = own.clone();
    no_status.as_object_mut().unwrap().remove("isDraft");
    let mut no_id = own.clone();
    no_id.as_object_mut().unwrap().remove("id");
    for item in [
        no_from,
        wrong_from,
        wrong_sender,
        malformed,
        no_status,
        no_id,
    ] {
        for mut replies in [vec![], vec![ok(json!({"value":[]}))]] {
            replies.push(ok(json!({"value":[item]})));
            let (client, script) = Script::client(Graph, replies);
            assert_eq!(client.reconcile(ID), Err(Error::Ambiguous), "{item}");
            for r in script.done() {
                assert_eq!(r.method(), Method::GET);
                assert_eq!(
                    queries(&r, "$select"),
                    ["id,internetMessageId,isDraft,from,sender"]
                );
            }
        }
    }
    let (client, script) = Script::client(Graph, vec![]);
    assert_eq!(
        client.reconcile_from(ID, "other@example.test"),
        Err(Error::AccountMismatch)
    );
    assert!(script.done().is_empty());
}

#[test]
fn graph_reconciliation_checks_later_pages_for_conflicting_copies() {
    let mut other = graph_copy();
    other["id"] = json!("m2");
    other["from"]["emailAddress"]["address"] = json!("other@example.test");
    let next = "https://graph.microsoft.com/v1.0/me/messages?$skip=1";
    let (client, script) = Script::client(
        Graph,
        vec![
            ok(json!({"value":[]})),
            ok(json!({"value":[graph_copy()], "@odata.nextLink":next})),
            ok(json!({"value":[other]})),
        ],
    );
    assert_eq!(client.reconcile(ID), Err(Error::Ambiguous));
    assert_eq!(script.done()[2].url().as_str(), next);
}

#[test]
fn graph_reconciliation_finds_moved_mail_but_not_pending_drafts() {
    let found = || ok(json!({"value":[graph_copy()]}));
    let pending = json!({"id":"m1","isDraft":true,"internetMessageId":format!("<{ID}>")});
    let none = || ok(json!({"value":[]}));
    for (replies, expected) in [
        (vec![found()], Some("m1")),
        (vec![none(), found()], Some("m1")),
        // A mailbox without that folder.
        (vec![reply(404, ""), found()], Some("m1")),
        // Graph keeps outgoing mail in Drafts until it is handed over.
        (vec![none(), ok(json!({"value":[pending]}))], None),
        (vec![none(), none()], None),
        // The wider query is an addition and may be refused.
        (vec![none(), reply(400, "")], None),
    ] {
        let (client, script) = Script::client(Graph, replies);
        assert_eq!(client.reconcile(ID), Ok(expected.map(str::to_owned)));
        let requests = script.done();
        assert!(requests[0].url().path().ends_with("/sentitems/messages"));
        assert!(
            requests[1..]
                .iter()
                .all(|r| r.url().path() == "/v1.0/me/messages")
        );
    }
    // A search that never ends proves nothing, but must not block the account.
    let page = |path: &str, n: usize| {
        ok(
            json!({"value":[],"@odata.nextLink":format!("https://graph.microsoft.com/v1.0/me/{path}?$skip={n}")}),
        )
    };
    let pages = (0..10).map(|n| page("mailFolders/sentitems/messages", n));
    let replies = pages.chain((0..10).map(|n| page("messages", n))).collect();
    let (client, script) = Script::client(Graph, replies);
    assert_eq!(client.reconcile(ID), Ok(None));
    script.done();
    let pages = (0..10)
        .map(|n| page("mailFolders/sentitems/messages", n))
        .collect();
    for replies in [
        pages,
        vec![none(), reply(400, "")],
        vec![none(), reply(404, "")],
    ] {
        let (client, script) = Script::client(Graph, replies);
        assert_eq!(
            client.reconcile_before_retry(ID, &account(Graph).email),
            Err(Error::Ambiguous)
        );
        script.done();
    }
    for failure in [Err(Error::Offline), reply(503, "")] {
        let error = failure.as_ref().map_or_else(|e| *e, |_| Error::Server);
        let (client, script) = Script::client(Graph, vec![none(), failure]);
        assert_eq!(client.reconcile(ID), Err(error));
        script.done();
    }
}

#[test]
fn gmail_finds_drafts_whose_message_id_was_replaced() {
    let list = |ids: &[&str]| {
        let drafts: Vec<_> = ids.iter().map(|id| json!({"id":id})).collect();
        ok(json!({"drafts":drafts}))
    };
    let shown = |id: &str, header: &str| {
        ok(
            json!({"id":id,"message":{"id":format!("m-{id}"),"labelIds":["DRAFT"],
            "payload":{"headers":[{"name":"Message-ID","value":"<CAF@mail.gmail.com>"},{"name":header,"value":format!("<{ID}>")}]}}}),
        )
    };
    let (client, script) = Script::client(
        Gmail,
        vec![
            list(&[]),
            list(&["new", "gone", "d1"]),
            shown("new", "X-Other"),
            reply(404, ""),
            shown("d1", "X-Google-Original-Message-ID"),
        ],
    );
    let found = client.find_draft(ID).unwrap().expect("the draft");
    assert_eq!((found.id.as_str(), found.revision.as_str()), ("d1", "m-d1"));
    let requests = script.done();
    assert_eq!(queries(&requests[0], "q"), [format!("rfc822msgid:<{ID}>")]);
    assert!(queries(&requests[1], "q").is_empty());
}

#[test]
fn saved_drafts_carry_every_recipient_and_file_to_the_provider() {
    for provider in BOTH {
        let remote = Mailbox::new(provider);
        remote
            .client()
            .save_draft(&draft(), None, ID, None)
            .unwrap();
        let stored = &remote.stored()[0];
        assert_eq!(stored.bcc, "audit@example.test, Legal@example.test");
        assert_eq!(stored.attachments, draft().attachments);
    }
    let (client, script) = Script::client(Gmail, vec![ok(current(Gmail))]);
    client.save_draft(&draft(), None, ID, None).unwrap();
    let raw = body(&script.done()[0])["message"]["raw"].clone();
    let raw = URL_SAFE_NO_PAD.decode(raw.as_str().unwrap()).unwrap();
    assert_eq!(parse_mime(&raw).unwrap().internet_id, ID);
}

#[test]
fn gmail_resubmission_checks_rewritten_ids_older_than_the_first_page() {
    let none = || ok(json!({}));
    let recent = || ok(json!({"nextPageToken":"more"}));
    let found = ok(json!({"messages":[{"id":"m1"}]}));
    let proof = sent(
        json!(["SENT"]),
        json!([
            {"name":"From","value":account(Gmail).email},
            {"name":"Message-ID","value":"<new@mail.gmail.com>"},
            {"name":"X-Google-Original-Message-ID","value":format!("<{ID}>")}
        ]),
    );
    // Old timestamps on the first Sent page do not prove that later
    // pages are safe to ignore. The clock can be wrong on either device.
    let history = ok(json!({"messages":[{"id":"old"}],"nextPageToken":"older"}));
    let old = ok(
        json!({"id":"old","internalDate":"1699999999000","labelIds":["SENT"],
        "payload":{"headers":[{"name":"Message-ID","value":"<old@paper.example>"}]}}),
    );
    let (client, script) = Script::client(
        Gmail,
        vec![
            none(),
            recent(),
            ok(json!({"historyId":"130"})),
            history,
            old,
            recent(),
            found,
            proof,
        ],
    );
    assert_eq!(
        client.reconcile_before_retry(ID, &account(Gmail).email),
        Ok(Some("m1".into()))
    );
    let seen = script.done();
    assert!(queries(&seen[5], "q").is_empty());
    assert_eq!(queries(&seen[5], "pageToken"), ["older"]);
    assert_eq!(queries(&seen[6], "pageToken"), ["more"]);
    // A provider can keep yielding pages. Reaching our work limit
    // must not authorize a resend.
    let mut replies = vec![none(), recent(), ok(json!({"historyId":"130"}))];
    replies.extend((0..9).map(|i| ok(json!({"nextPageToken":format!("more{i}")}))));
    let (client, script) = Script::client(Gmail, replies);
    assert_eq!(
        client.reconcile_before_retry(ID, &account(Gmail).email),
        Err(Error::Protocol)
    );
    script.done();
}

#[test]
fn a_gmail_retry_needs_conclusive_metadata_even_for_index_misses() {
    let none = || ok(json!({}));
    let hit = || ok(json!({"messages":[{"id":"m1"}]}));
    let identifier = json!({"name":"Message-ID","value":format!("<{ID}>")});
    let other = json!({"name":"Message-ID","value":"<somebody@example.test>"});
    let from = json!({"name":"From","value":account(Gmail).email});
    for direct in [true, false] {
        for response in [
            reply(404, ""),
            sent(json!(["SENT"]), json!([from])),
            sent(json!(["SENT"]), json!([from, identifier, identifier])),
            sent(
                json!(["SENT"]),
                json!([other, {"name":"X-Google-Original-Message-ID","value":null}]),
            ),
            sent(json!(["DRAFT"]), json!([from, identifier])),
        ] {
            let replies = if direct {
                vec![hit(), response, hit()]
            } else {
                vec![none(), hit(), response]
            };
            let (client, _) = Script::client(Gmail, replies);
            assert_eq!(
                client.reconcile_before_retry(ID, &account(Gmail).email),
                Err(Error::Ambiguous)
            );
        }
    }
    // A disappearing result does not prevent another message proving delivery.
    let two = ok(json!({"messages":[{"id":"gone"},{"id":"m1"}]}));
    let (client, script) = Script::client(
        Gmail,
        vec![
            two,
            reply(404, ""),
            sent(json!(["SENT"]), json!([from, identifier])),
        ],
    );
    assert_eq!(
        client.reconcile_before_retry(ID, &account(Gmail).email),
        Ok(Some("m1".into()))
    );
    script.done();
}

#[test]
fn an_unresolved_graph_submission_does_not_authorize_a_retry() {
    let none = || ok(json!({"value":[]}));
    let hit = |item| ok(json!({"value":[item]}));
    for item in [
        json!({"id":"m1","isDraft":true,"internetMessageId":format!("<{ID}>")}),
        json!({"id":"m1","isDraft":false,"from":graph_copy()["from"]}),
        json!({"id":"m1","isDraft":false,"internetMessageId":null}),
    ] {
        let (client, _) = Script::client(Graph, vec![none(), hit(item.clone())]);
        assert_eq!(
            client.reconcile_before_retry(ID, &account(Graph).email),
            Err(Error::Ambiguous)
        );
        let (client, _) = Script::client(Graph, vec![hit(item), none()]);
        assert_eq!(
            client.reconcile_before_retry(ID, &account(Graph).email),
            Err(Error::Ambiguous)
        );
    }
}

#[test]
fn reconciliation_obeys_a_service_wide_retry_after() {
    for p in [Gmail, Graph] {
        let mut busy = reply(503, "").unwrap();
        busy.retry_after = Some(75);
        let (client, script) = Script::client(p, vec![Ok(busy)]);
        assert_eq!(
            client.reconcile(ID),
            Err(Error::RateLimited { retry_after: 75 })
        );
        script.done();
    }
}

#[path = "drafts/graph_evidence.rs"]
mod graph_evidence;

#[path = "drafts/gmail_evidence.rs"]
mod gmail_evidence;
