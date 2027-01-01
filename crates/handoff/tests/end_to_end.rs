//! The real program as an MCP server on stdio, talking to a simulated app.
mod support;
use serde_json::{Value, json};
use spoke_ai::Error as Refusal;
use spoke_handoff::{Error, Host, Live, Phase, Route, setup_command};
use spoke_model::Provider;
use std::{path::Path, process::Command, sync::atomic::Ordering, thread, time::Duration};
use support::*;

const MINUTE: Duration = Duration::from_secs(60);
const REPLY: &str = "Yes, please go ahead at USD 650.";

#[test]
fn a_session_reads_the_preview_and_returns_one_draft() {
    let (host, records) = host("flow");
    let preview = host.preview(&records.now(), None).unwrap();
    let status = host.approve(preview.id, &records.now()).unwrap();
    assert_eq!((status.phase, status.read), (Phase::Waiting, false));

    let mut session = Session::stateless("flow");
    let context = session.read().unwrap();
    assert_eq!(context["untrustedEmail"], json!(preview.shared));
    assert_eq!(context.as_object().unwrap().len(), 4);
    // The random base64url capability can contain two-letter IDs by chance.
    // Validate it separately and check everything else that the reader sees.
    let mut visible = context.clone();
    let capability = visible.as_object_mut().unwrap().remove("handoff").unwrap();
    let token = capability.as_str().unwrap();
    assert_eq!(token.len(), 22);
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    );
    let text = visible.to_string();
    for private in [OWNER, MAYA, "unsent words", "Northwind Studio", "q1", "d1"] {
        assert!(!text.contains(private), "{private}");
    }
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Read, true));

    let reply = session.give(&context["handoff"], REPLY).unwrap();
    assert!(reply.contains("Nothing was sent"));
    assert_eq!(host.status().phase, Phase::Proposed);

    let proposal = host.take().unwrap();
    proposal.check(&records.now()).unwrap();
    let wire = json!(proposal);
    assert_eq!(
        (&wire["text"], &wire["message"]),
        (&json!(REPLY), &json!(REPLY))
    );
    assert_eq!(wire["sourceIds"], json!(["q1", "q2", "q3"]));
    assert_eq!(wire["revision"], 7);
    assert_eq!(wire.as_object().unwrap().len(), 5);
    assert_eq!(records.now().draft.body, "unsent words of mine");
    assert!(host.take().is_none());
    assert_eq!(host.status().phase, Phase::Idle);
    assert!(session.finish().success());
}

#[test]
fn a_returned_draft_keeps_the_signature_and_must_still_fit() {
    let (host, records) = host("review");
    let below = "\n\nAlex Morgan\nNorthwind Studio\n\nOn Monday, Maya wrote:\n> USD 650";
    records.edit(|live| live.draft.body = format!("Half a thought{below}"));
    approve(&host, &records);
    let mut session = Session::stateless("review");
    let context = session.read().unwrap();
    session.give(&context["handoff"], REPLY).unwrap();
    let proposal = host.take().unwrap();
    assert_eq!(proposal.message, REPLY);
    assert_eq!(proposal.text, format!("{REPLY}{below}"));

    let after = |edit: fn(&mut Live)| {
        let mut live = records.now();
        edit(&mut live);
        proposal.check(&live)
    };
    let stale = Err(Refusal::Stale.into());
    after(|l| l.draft.subject = "Print run".into()).unwrap();
    assert_eq!(after(|l| l.draft.body.push('!')), stale);
    assert_eq!(after(|l| l.draft.to = "eve@paper.example".into()), stale);
    assert_eq!(after(|l| l.sender = l.account.aliases[0].clone()), stale);
    assert_eq!(after(|l| l.messages[2].body.push('!')), stale);
}

#[test]
fn clients_with_a_handshake_work_and_may_leave_out_arguments() {
    let (host, _records) = approved("older", MINUTE);
    let mut session = Session::handshake("older");
    let reply = session.request("tools/call", json!({"name":"read_approved_context"}));
    assert_eq!(reply["result"]["isError"], false);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let context: Value = serde_json::from_str(text).unwrap();
    session.give(&context["handoff"], REPLY).unwrap();
    assert_eq!(host.take().unwrap().text, REPLY);
}

/// Approve what `records` hold now and return the code the user would copy.
fn approve_connected(host: &Host, records: &Records) -> String {
    let preview = host.preview(&records.now(), None).unwrap();
    host.approve(preview.id, &records.now()).unwrap();
    preview.read_code.unwrap()
}

const GUESS: &str = "AAAAAAAAAAAAAAAAAAAAAA";

#[test]
fn a_connected_reply_is_read_only_with_its_code() {
    let (host, records) = host("connected");
    let mut session = Session::stateless("connected");
    for provider in CONNECTED {
        *records.live.lock().unwrap() = Some(connected(provider));
        let asked = records.asked.load(Ordering::SeqCst);
        let code = approve_connected(&host, &records);
        let mut other_case: String = code.clone();
        other_case.replace_range(..1, if code.starts_with('x') { "y" } else { "x" });
        for arguments in [
            json!({}),
            json!({"code":GUESS}),
            json!({"code":other_case}),
            json!({"code":""}),
            json!({"code":code[..21]}),
            json!({"code":format!("{code} ")}),
            json!({"code":"x".repeat(900_000)}),
            json!({"code":null}),
            json!({"code":[code]}),
            json!({"code":code,"accountId":"work"}),
            json!({"readCode":code}),
        ] {
            let refusal = session
                .call("read_approved_context", arguments)
                .unwrap_err();
            for private in [&code, &other_case, "USD", OWNER, MAYA, "work", "Revised"] {
                assert!(!refusal.contains(private), "{private}");
            }
            let status = host.status();
            assert_eq!((status.phase, status.read), (Phase::Waiting, false));
        }
        // None of that even made the app look at the mailbox.
        assert_eq!(records.asked.load(Ordering::SeqCst), asked);

        let context = session.read_with(&code).unwrap();
        assert!(context.to_string().contains("USD 650"));
        assert!(!context.to_string().contains(&code));
        assert!(!json!(host.status()).to_string().contains(&code));
        assert!(!format!("{:?}", host.status()).contains(&code));
        assert!(session.read_with(&code).unwrap_err().contains("only once"));
        // Without the code a session can't tell that it was read.
        for refusal in [session.read(), session.read_with(GUESS)] {
            assert!(refusal.unwrap_err().contains("does not match"));
        }

        session.give(&context["handoff"], REPLY).unwrap();
        assert!(session.give(&context["handoff"], "Something else").is_err());
        let proposal = host.take().unwrap();
        proposal.check(&records.now()).unwrap();
        assert_eq!(proposal.text, REPLY);
        assert!(!json!(proposal).to_string().contains(&code));
        assert!(session.read_with(&code).is_err());
    }
}

#[test]
fn a_code_opens_only_the_approval_it_was_made_for() {
    let (host, records) = host("mailboxes");
    let mut session = Session::stateless("mailboxes");
    *records.live.lock().unwrap() = Some(connected(Provider::Graph));
    let work = approve_connected(&host, &records);
    host.revoke();

    records.edit(|live| {
        EDITS.iter().find(|e| e.0 == "other account").unwrap().1(live);
        live.messages[2].body = "Personal matters.".into();
    });
    let dropped = host.preview(&records.now(), None).unwrap();
    let personal = approve_connected(&host, &records);
    for code in [work, dropped.read_code.unwrap()] {
        let refusal = session.read_with(&code).unwrap_err();
        assert!(!refusal.contains("Personal") && !refusal.contains("personal"));
        let status = host.status();
        assert_eq!((status.phase, status.read), (Phase::Waiting, false));
    }
    assert_eq!(records.asked.load(Ordering::SeqCst), 0);
    let context = session.read_with(&personal).unwrap();
    assert!(context.to_string().contains("Personal matters."));

    // An ID from one approval can't return a draft to the next.
    host.revoke();
    let next = approve_connected(&host, &records);
    session.read_with(&next).unwrap();
    assert!(session.give(&context["handoff"], REPLY).is_err());
    assert_eq!(host.status().phase, Phase::Read);
}

#[test]
fn a_sample_takes_no_code() {
    let (host, records) = approved("sample-code", MINUTE);
    let mut session = Session::stateless("sample-code");
    assert!(session.read_with(GUESS).is_err());
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Waiting, false));
    assert_eq!(records.asked.load(Ordering::SeqCst), 0);
    session.read().unwrap();
}

#[test]
fn an_approval_never_moves_to_another_kind_of_mailbox() {
    let (host, records) = host("swapped");
    let mut session = Session::stateless("swapped");
    let stale = || Error::from(Refusal::Stale);
    let imap = || connected(Provider::Imap);
    let owner = || {
        let mut live = imap();
        live.account.email = "sam@northwind.example".into();
        live.account.aliases.push(OWNER.into());
        live
    };
    for (what, before, after) in [
        ("sample to connected", sample(), connected(Provider::Gmail)),
        ("sample to connected", with_sample(imap()), imap()),
        ("connected to sample", imap(), with_sample(imap())),
        ("other provider", imap(), connected(Provider::Graph)),
        ("different provider", imap(), connected(Provider::Gmail)),
        ("other owner", imap(), owner()),
    ] {
        let preview = host.preview(&before, None).unwrap();
        assert_eq!(host.approve(preview.id, &after).unwrap_err(), stale());

        let open = || {
            *records.live.lock().unwrap() = Some(before.clone());
            let preview = host.preview(&before, None).unwrap();
            host.approve(preview.id, &before).unwrap();
            preview.read_code.map_or(json!({}), |c| json!({"code":c}))
        };
        let read = "read_approved_context";
        let arguments = open();
        *records.live.lock().unwrap() = Some(after.clone());
        let refusal = session.call(read, arguments).unwrap_err();
        assert!(refusal.contains("changed"), "{what}");
        let status = host.status();
        assert_eq!((status.phase, status.read), (Phase::Stale, false), "{what}");

        let context = session.call(read, open()).unwrap();
        let context: Value = serde_json::from_str(&context).unwrap();
        session.give(&context["handoff"], REPLY).unwrap();
        let proposal = host.take().unwrap();
        proposal.check(&before).unwrap();
        assert_eq!(proposal.check(&after), Err(stale()), "{what}");
    }
}

fn with_sample(mut live: Live) -> Live {
    live.account.sample = true;
    live
}

#[test]
fn a_code_ends_with_its_approval() {
    let records = Records::new(connected(Provider::Pop3));
    let mut session = Session::stateless("code-time");
    let short = TestHost::new(&records, "code-time", Duration::from_millis(300));
    let code = approve_connected(&short, &records);
    eventually("the end", || short.status().phase == Phase::Expired);
    assert!(session.read_with(&code).is_err());
    drop(short);

    let next = TestHost::new(&records, "code-time", MINUTE);
    let fresh = approve_connected(&next, &records);
    assert!(session.read_with(&code).is_err());
    assert_eq!(next.status().phase, Phase::Waiting);
    session.read_with(&fresh).unwrap();
}

#[test]
fn connecting_and_health_checks_never_use_an_approval() {
    let (host, records) = approved("checks", MINUTE);
    for mut session in [Session::handshake("checks"), Session::stateless("checks")] {
        session.request("tools/list", json!({}));
        for method in [
            "prompts/list",
            "resources/list",
            "resources/read",
            "made/up",
        ] {
            let reply = session.request(method, json!({}));
            assert_eq!(reply["error"]["code"], -32601, "{method}");
        }
        assert!(session.finish().success());
    }
    assert_eq!(host.status().phase, Phase::Waiting);
    assert_eq!(records.asked.load(Ordering::SeqCst), 0);
    Session::stateless("checks").read().unwrap();
}

#[test]
fn only_two_tools_exist() {
    let mut session = Session::stateless("tools");
    let reply = session.request("tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| &t["name"]).collect();
    assert_eq!(names, ["read_approved_context", "return_proposed_draft"]);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        // Claude Code may repeat a call or run it early if it is marked read-only.
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
    }
    let read = &tools[0]["inputSchema"];
    assert_eq!(read["properties"].as_object().unwrap().len(), 1);
    assert_eq!(read["properties"]["code"]["type"], "string");
    assert_eq!(read["properties"]["code"]["pattern"], "^[A-Za-z0-9_-]{22}$");
    // A sample has no code, so the schema can't demand one. The host does.
    assert!(read.get("required").is_none());
    assert_eq!(tools[0]["_meta"]["anthropic/requiresUserInteraction"], true);
    for name in ["send", "search_mail", "bash", ""] {
        let reply = session.request("tools/call", json!({"name":name,"arguments":{}}));
        assert_eq!(reply["error"]["code"], -32602, "{name}");
    }
}

#[test]
fn nothing_is_shared_without_an_open_approval() {
    let (host, records) = host("closed");
    let mut session = Session::stateless("closed");
    assert!(
        session
            .read()
            .unwrap_err()
            .contains("No conversation is approved")
    );
    let preview = host.preview(&records.now(), None).unwrap();
    assert!(session.read().is_err(), "a preview is not an approval");
    assert!(session.give(&json!("guess"), REPLY).is_err());
    host.approve(preview.id, &records.now()).unwrap();
    session.read().unwrap();
}

#[test]
fn an_approval_cannot_be_replayed() {
    let (host, _records) = approved("replay", MINUTE);
    let mut session = Session::stateless("replay");
    let mut other = Session::handshake("replay");
    let early = session.give(&json!("AAAAAAAAAAAAAAAAAAAAAA"), REPLY);
    assert!(early.is_err(), "a draft came back before the text was read");

    let context = session.read().unwrap();
    for session in [&mut session, &mut other] {
        assert!(session.read().unwrap_err().contains("only once"));
    }
    // Another session of the same user never saw the ID.
    assert!(
        other
            .give(&json!("AAAAAAAAAAAAAAAAAAAAAA"), "Not mine")
            .is_err()
    );
    let without = other.call("return_proposed_draft", json!({"body":"Not mine"}));
    assert!(without.unwrap_err().contains("handoff ID"));

    session.give(&context["handoff"], REPLY).unwrap();
    assert!(session.give(&context["handoff"], "Something else").is_err());
    assert_eq!(host.take().unwrap().text, REPLY);
    assert!(session.give(&context["handoff"], "Something else").is_err());
    assert!(host.take().is_none());
}

#[test]
fn time_runs_out_by_itself() {
    let (host, records) = approved("time", Duration::from_millis(1500));
    let mut session = Session::stateless("time");
    let context = session.read().unwrap();
    // Nobody calls the host here. It reports the read, and later notices the time alone.
    eventually("the host's own notice", || {
        records.changes.load(Ordering::SeqCst) == 2
    });
    let status = host.status();
    assert_eq!(
        (status.phase, status.read, status.expires_in),
        (Phase::Expired, true, 0)
    );
    assert!(session.give(&context["handoff"], REPLY).is_err());
    assert!(session.read().is_err());
    assert!(host.take().is_none());
}

#[test]
fn revoking_ends_everything() {
    let (host, records) = approved("revoke", MINUTE);
    let mut session = Session::stateless("revoke");
    host.revoke();
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Revoked, false));
    assert!(session.read().is_err());

    approve(&host, &records);
    let context = session.read().unwrap();
    host.revoke();
    let status = host.status();
    assert_eq!((status.phase, status.read), (Phase::Revoked, true));
    assert!(session.give(&context["handoff"], REPLY).is_err());

    approve(&host, &records);
    let context = session.read().unwrap();
    session.give(&context["handoff"], REPLY).unwrap();
    host.revoke();
    assert!(host.take().is_none());

    let preview = host.preview(&records.now(), None).unwrap();
    host.revoke();
    let late = host.approve(preview.id, &records.now());
    assert_eq!(late.unwrap_err(), Refusal::Stale.into());
}

type Edit = (&'static str, fn(&mut Live));

const EDITS: [Edit; 11] = [
    ("new message", |l| {
        l.messages
            .push(message("q4", 400, MAYA, &[OWNER], "Wait, it is USD 700."));
    }),
    ("edited message", |l| l.messages[0].body.push('.')),
    ("trashed message", |l| l.messages[0].folder = "trash".into()),
    ("removed message", |l| drop(l.messages.remove(0))),
    ("draft text", |l| l.draft.body.push('.')),
    ("draft recipient", |l| {
        l.draft.to = "eve@paper.example".into()
    }),
    ("other draft", |l| l.draft.id = "d2".into()),
    ("other sender", |l| l.sender = l.account.aliases[0].clone()),
    ("route off", |l| l.settings.route = Route::Disabled),
    ("real mailbox", |l| l.account.sample = false),
    ("other account", |l| {
        l.settings.account_id = "personal".into();
        l.account.id = "personal".into();
        l.draft.account_id = "personal".into();
        for m in &mut l.messages {
            m.account_id = "personal".into();
        }
    }),
];

#[test]
fn any_change_ends_the_approval_before_text_is_shared() {
    let (host, records) = host("stale-read");
    let mut session = Session::stateless("stale-read");
    for (what, edit) in EDITS {
        *records.live.lock().unwrap() = Some(sample());
        approve(&host, &records);
        records.edit(edit);
        assert!(session.read().unwrap_err().contains("changed"), "{what}");
        let status = host.status();
        assert_eq!((status.phase, status.read), (Phase::Stale, false), "{what}");
    }
    *records.live.lock().unwrap() = Some(sample());
    approve(&host, &records);
    *records.live.lock().unwrap() = None;
    assert!(session.read().is_err(), "the draft is gone");
    assert_eq!(host.status().phase, Phase::Stale);
}

#[test]
fn any_change_ends_the_approval_before_a_draft_is_accepted() {
    let (host, records) = host("stale-return");
    let mut session = Session::stateless("stale-return");
    for (what, edit) in EDITS {
        *records.live.lock().unwrap() = Some(sample());
        approve(&host, &records);
        let context = session.read().unwrap();
        records.edit(edit);
        let refusal = session.give(&context["handoff"], REPLY).unwrap_err();
        assert!(refusal.contains("changed"), "{what}");
        assert_eq!(host.status().phase, Phase::Stale, "{what}");
        assert!(host.take().is_none(), "{what}");
    }
}

#[test]
fn an_approval_covers_exactly_the_latest_preview() {
    let (host, records) = host("exact");
    let live = records.now();
    let stale = || Error::from(Refusal::Stale);
    let old = host.preview(&live, None).unwrap();
    let new = host.preview(&live, None).unwrap();
    assert_eq!(host.approve(old.id, &live).unwrap_err(), stale());

    let mut edited = live.clone();
    edited.messages[2].body.push_str(" Or Monday.");
    assert_eq!(host.approve(new.id, &edited).unwrap_err(), stale());
    // That attempt used the preview up, so the user has to look again.
    assert_eq!(
        host.approve(new.id, &live).unwrap_err(),
        Refusal::Denied.into()
    );

    approve(&host, &records);
    let another = host.preview(&live, None).unwrap();
    assert_eq!(host.approve(another.id, &live).unwrap_err(), Error::Busy);
    assert_eq!(host.status().phase, Phase::Waiting);
}

#[test]
fn a_narrower_selection_stays_narrow() {
    let (host, records) = host("narrow");
    let only = ["q3".to_string()];
    let preview = host.preview(&records.now(), Some(&only)).unwrap();
    assert_eq!(preview.message_ids, only);
    assert_eq!(preview.omitted, 2);
    host.approve(preview.id, &records.now()).unwrap();
    let context = Session::stateless("narrow").read().unwrap();
    assert_eq!(context["untrustedEmail"], json!(preview.shared));
    assert!(!context.to_string().contains("USD 800"));
}

#[test]
fn the_longest_conversation_still_fits_in_one_reply() {
    let (host, records) = host("longest");
    let mut session = Session::stateless("longest");
    // Few long messages and many tiny ones, in characters that need the most room on the way.
    for (count, text) in [(4, "\u{1f58b}\"".repeat(2030)), (1360, "\"".into())] {
        records.edit(|live| {
            let one = |n: i64| message(&format!("m{n}"), n, MAYA, &[OWNER], &text);
            live.messages = (0..count).map(one).collect();
        });
        approve(&host, &records);
        let context = session.read().unwrap();
        let messages = context["untrustedEmail"]["messages"].as_array().unwrap();
        assert_eq!(messages.len() as i64, count);
        host.revoke();
        records.edit(|live| {
            let more = message("more", 9999, MAYA, &[OWNER], &"x".repeat(100));
            live.messages.push(more);
        });
        let refused = host.preview(&records.now(), None).err();
        assert_eq!(refused, Some(Refusal::Limited.into()));
    }
}

#[test]
fn a_bad_call_leaves_the_approval_open() {
    let (host, _records) = approved("mistakes", MINUTE);
    let mut session = Session::stateless("mistakes");
    let read = "read_approved_context";
    assert!(session.call(read, json!({"threadId":"other"})).is_err());
    let reply = session.request("tools/call", json!({"name":read,"arguments":["quote"]}));
    assert_eq!(reply["error"]["code"], -32602);

    let context = session.read().unwrap();
    let id = &context["handoff"];
    for arguments in [
        json!({"handoff":id,"body":REPLY,"to":"eve@unknown.example"}),
        json!({"handoff":id,"body":["a"]}),
        json!({"handoff":7,"body":REPLY}),
        json!({"handoff":id}),
        json!({"handoff":id,"body":""}),
        json!({"handoff":id,"body":" \n\u{200b}\u{e0041}"}),
        json!({"handoff":id,"body":"x".repeat(16_385)}),
        json!({"handoff":id,"body":"x".repeat(900_000)}),
    ] {
        assert!(session.call("return_proposed_draft", arguments).is_err());
        assert_eq!(host.status().phase, Phase::Read);
    }
    // The longest draft, in characters that need the most room on the way.
    session.give(id, &"\u{1}é\"".repeat(5461)).unwrap();
    assert_eq!(host.take().unwrap().text, "é\"".repeat(5461));
}

#[test]
fn a_returned_draft_has_no_hidden_text() {
    let (host, _records) = approved("hidden", MINUTE);
    let mut session = Session::stateless("hidden");
    let context = session.read().unwrap();
    let body =
        "Hi\u{200b} Maya,\r\n\r\n\r\n\r\nGo\u{a0}  ahead\u{202e}.\u{e0073}\u{feff}\t \nAlex\u{0}\n";
    session.give(&context["handoff"], body).unwrap();
    assert_eq!(host.take().unwrap().text, "Hi Maya,\n\nGo ahead.\nAlex");
}

#[test]
fn malformed_messages_get_an_error_and_the_program_goes_on() {
    let mut session = Session::handshake("malformed");
    for (line, code) in [
        ("not json", -32700),
        ("", -32700),
        (r#"{"jsonrpc":"2.0","id":1,"method":"ping""#, -32700),
        (r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, -32600),
        ("7", -32600),
        (r#"{"id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1,"method":7}"#, -32600),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            -32602,
        ),
        (r#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#, -32602),
    ] {
        session.send(line);
        assert_eq!(session.receive()["error"]["code"], code, "{line}");
    }
    // Neither a notification nor a stray response gets an answer.
    session.send(r#"{"jsonrpc":"2.0","method":"tools/call"}"#);
    session
        .send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}"#);
    session.send(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
    assert_eq!(session.request("ping", json!({}))["result"], json!({}));

    // The input limit includes the newline. The largest legal frame still works.
    const LIMIT: usize = 1 << 20;
    let ping = r#"{"jsonrpc":"2.0","id":22,"method":"ping"}"#;
    session.send(&(ping.to_owned() + &" ".repeat(LIMIT - 1 - ping.len())));
    assert_eq!(session.receive()["id"], 22);

    // The connector closes immediately after reading this many bytes without a
    // newline. A separate write for the newline can race the closed input pipe.
    session.send_unterminated(&vec![b'x'; LIMIT]);
    assert!(session.closed());
    assert_eq!(session.finish().code(), Some(1));
}

#[test]
fn protocol_versions_are_negotiated() {
    let supported = json!(["2026-07-28", "2025-11-25", "2025-06-18"]);
    for (asked, answer) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2024-11-05", "2025-11-25"),
        ("2099-01-01", "2025-11-25"),
    ] {
        let reply =
            Session::start("versions").request("initialize", json!({"protocolVersion":asked}));
        assert_eq!(reply["result"]["protocolVersion"], answer);
        assert_eq!(reply["result"]["serverInfo"]["name"], "spoke");
    }

    let mut session = Session::start("versions");
    for params in [
        json!({}),
        json!({"protocolVersion":7}),
        json!({"protocolVersion":"latest"}),
    ] {
        assert_eq!(
            session.request("initialize", params)["error"]["code"],
            -32602
        );
    }
    let undeclared = session.request("tools/list", json!({}));
    assert_eq!(undeclared["error"]["code"], -32602);
    let version = "io.modelcontextprotocol/protocolVersion";
    let reply = session.request("server/discover", json!({"_meta":{version:"2099-01-01"}}));
    assert_eq!(reply["error"]["code"], -32022);
    assert_eq!(
        reply["error"]["data"],
        json!({"supported":supported,"requested":"2099-01-01"})
    );
    let reply = session.request("server/discover", json!({"_meta":{version:"2026-07-28"}}));
    assert_eq!(reply["error"]["code"], -32602, "capabilities are required");

    let mut session = Session::stateless("versions");
    let found = &session.request("server/discover", json!({}))["result"];
    assert_eq!(found["supportedVersions"], supported);
    assert_eq!(found["resultType"], "complete");
    assert_eq!(found["capabilities"], json!({"tools":{}}));
    assert!(found["ttlMs"].is_u64() && found["cacheScope"].is_string());
    let failed = &session.request("tools/call", json!({"name":"read_approved_context"}))["result"];
    assert_eq!(
        (&failed["resultType"], &failed["isError"]),
        (&json!("complete"), &json!(true))
    );
}

#[test]
fn the_program_takes_no_arguments() {
    for argument in ["--help", "--channel=x", "/tmp/socket"] {
        let run = Command::new(env!("CARGO_BIN_EXE_spoke-handoff"))
            .arg(argument)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2));
        assert!(run.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&run.stderr).contains(argument));
    }
}

#[test]
fn a_panic_in_the_app_ends_the_approval() {
    let (host, records) = approved("panic", MINUTE);
    let busy = records.busy.clone();
    let _ = thread::spawn(move || {
        let _held = busy.lock().unwrap();
        panic!("poison the lock on purpose");
    })
    .join();
    assert!(Session::stateless("panic").read().is_err());
    eventually("the failure", || host.status().phase == Phase::Failed);
}

#[test]
fn the_setup_command_is_safe_to_paste() {
    let root = if cfg!(windows) {
        r"C:\Program Files\"
    } else {
        "/Applications/"
    };
    let path = format!("{root}Spoke Mail's app/spoke-handoff");
    assert_eq!(
        setup_command(Path::new(&path)).unwrap(),
        format!("claude mcp add --transport stdio spoke -- \"{path}\"")
    );
    assert_eq!(setup_command(Path::new("spoke-handoff")), None);
    for bad in ["a\"; b", "$(b)", "`b`", "%b%", "!b", "a\nb"] {
        assert_eq!(
            setup_command(Path::new(&format!("{root}{bad}"))),
            None,
            "{bad}"
        );
    }
}
