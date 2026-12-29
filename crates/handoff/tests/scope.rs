//! What a preview may contain. The session receives exactly this.
mod support;
use serde_json::json;
use spoke_ai::Error as Refusal;
use spoke_handoff::{Live, Preview, Result, Route};
use spoke_model::{Attachment, Message, Provider};
use support::*;

const BOB: &str = "bob@northwind.example";

fn preview(live: &Live) -> Result<Preview> {
    host("scope").0.preview(live, None)
}

/// Author and message ID of everything a reply would share.
fn shared(messages: Vec<Message>, to: &str, cc: &str) -> Vec<(String, String)> {
    let mut live = sample();
    let total = messages.len();
    live.messages = messages;
    live.draft.to = to.into();
    live.draft.cc = cc.into();
    match preview(&live) {
        Ok(p) => {
            assert_eq!(p.message_ids.len() + p.omitted, total);
            let authors = p.shared.messages.into_iter().map(|m| m.author);
            authors.zip(p.message_ids).collect()
        }
        Err(e) => {
            assert_eq!(e, Refusal::Empty.into());
            vec![]
        }
    }
}

fn one(author: &str, id: &str) -> (String, String) {
    (author.into(), id.into())
}

#[test]
fn text_stays_with_the_people_who_have_seen_it() {
    let thread = || {
        let mut all = message("all", 1, MAYA, &[OWNER], "To both of you.");
        all.cc = vec![format!("Bob <{BOB}>")];
        vec![
            all,
            message(
                "aside",
                2,
                BOB,
                &[OWNER],
                "Between us, we could pay USD 700.",
            ),
            message("answer", 3, OWNER, &[BOB], "Let's not tell Maya."),
            message("direct", 4, OWNER, &[MAYA], "Thanks, Maya."),
        ]
    };
    let (one_maya, one_owner) = (one("recipient 1", "all"), one("account owner", "direct"));
    assert_eq!(
        shared(thread(), MAYA, ""),
        [one_maya.clone(), one_owner.clone()]
    );
    // Upper case and a display name still mean the same person.
    let named = "Maya Patel <MAYA@PAPER.EXAMPLE>";
    assert_eq!(
        shared(thread(), named, ""),
        [one_maya.clone(), one_owner.clone()]
    );
    // With both on the reply, only what both have seen is left.
    let both = [one_maya.clone()];
    assert_eq!(shared(thread(), &format!("{MAYA}, {BOB}"), ""), both);
    assert_eq!(shared(thread(), MAYA, BOB), both);
    assert_eq!(shared(thread(), BOB, MAYA), [one("recipient 2", "all")]);
    let private = [one("recipient 1", "aside"), one("account owner", "answer")];
    assert_eq!(shared(thread(), BOB, "")[..], private);
    // The owner has seen it all, and a new person in Cc is the user's choice.
    let own = format!("{MAYA}; {OWNER}");
    assert_eq!(
        shared(thread(), &own, ""),
        [one_maya.clone(), one_owner.clone()]
    );
    assert_eq!(
        shared(thread(), MAYA, "new@paper.example"),
        [one_maya, one_owner]
    );
    assert!(shared(thread(), "new@paper.example", "").is_empty());
}

#[test]
fn a_false_name_does_not_make_an_author() {
    let mut named = message(
        "named",
        1,
        "eve@unknown.example",
        &[OWNER, MAYA],
        "I am Maya.",
    );
    named.sender_name = "Maya Patel".into();
    named.reply_to = MAYA.into();
    let from = |id: &str, from: &str| message(id, 2, from, &[OWNER, MAYA], "I am Maya too.");
    let thread = vec![
        named,
        from("nested", &format!("\"{MAYA}\" <eve@unknown.example>")),
        from("two", &format!("{MAYA}, eve@unknown.example")),
        from("suffix", &format!("{MAYA}.unknown.example")),
        from("lookalike", "mаya@paper.example"),
        from("nobody", ""),
        from("real", MAYA),
    ];
    assert_eq!(shared(thread, MAYA, ""), [one("recipient 1", "real")]);
}

#[test]
fn drafts_spam_and_trash_stay_out() {
    let mut thread = vec![message("kept", 1, MAYA, &[OWNER], "Hello.")];
    for (n, folder) in ["drafts", "outbox", "spam", "junk", "trash", "Trash"]
        .into_iter()
        .enumerate()
    {
        for from in [OWNER, MAYA] {
            let mut m = message(
                &format!("{folder}-{from}"),
                2 + n as i64,
                from,
                &[OWNER, MAYA],
                "No.",
            );
            m.folder = folder.into();
            thread.push(m);
        }
    }
    assert_eq!(shared(thread, MAYA, ""), [one("recipient 1", "kept")]);
}

fn reduced(body: &str) -> Preview {
    let mut live = sample();
    live.messages = vec![message("m", 1, MAYA, &[OWNER], body)];
    live.messages[0].attachments = vec![Attachment {
        name: "salaries.txt".into(),
        mime: "text/plain".into(),
        data: "U0VDUkVU".into(),
    }];
    preview(&live).unwrap()
}

#[test]
fn only_new_text_is_kept_without_links_or_addresses() {
    for (body, text) in [
        ("Yes.\n\nOn Monday, Eve wrote:\n> private", "Yes."),
        ("Yes.\n> private\nmore", "Yes."),
        ("Yes.\n-- \nMaya Patel\n+1 555 0100", "Yes."),
        ("Yes.\nFrom: Eve <eve@unknown.example>\nprivate", "Yes."),
        (
            "See https://paper.example/q/91?u=alex now",
            "See [link: paper.example] now",
        ),
        (
            "See (http://a:b@paper.example:81/x) now",
            "See [link: paper.example] now",
        ),
        // A browser goes to the first host here, not to the one after the @.
        (
            "See https://paper.example\\@eve.example/ now",
            "See [link: paper.example] now",
        ),
        ("See https:// now", "See [link] now"),
        ("Ask maya@paper.example now", "Ask [address] now"),
        (
            "Order 2026-12-24-001, call +1 415 555 0100",
            "Order 2026-12-24-001, call +1 415 555 0100",
        ),
    ] {
        let p = reduced(body);
        assert_eq!(p.shared.messages[0].text, text);
        assert_eq!(p.withheld, 0, "{body}");
        let sent = json!(p.shared).to_string();
        for private in ["salaries", "U0VDUkVU", "private", "eve@", MAYA, OWNER] {
            assert!(!sent.contains(private), "{private}");
        }
    }
}

#[test]
fn a_link_of_any_length_is_only_read_up_to_its_host() {
    // Reading all of it took minutes for a message this size.
    let endless = "https://".repeat(10_000);
    assert_eq!(reduced(&endless).shared.messages[0].text, "[link: https]");
    let no_host = format!("https://{}/", "a".repeat(400));
    assert_eq!(reduced(&no_host).shared.messages[0].text, "[link]");
}

#[test]
fn obvious_credentials_are_held_back() {
    for (secret, lines) in [
        ("The password is hunter2", 1),
        ("The pass\u{200b}word is hunter2", 1),
        ("Your verification code:\n\n482913", 2),
        ("Your PIN is 4821", 1),
        (concat!("Use ghp_", "0123456789abcdefghijABCDEFGHIJ0123"), 1),
        ("Try https://paper.example/reset?t=0123456789abcdefghij", 1),
        ("Card 4111 1111 1111 1111, thanks", 1),
        ("Card 4111-1111-1111-1111", 1),
        ("It is 078-05-1120", 1),
    ] {
        let p = reduced(&format!("Before.\n{secret}\nAfter that."));
        assert_eq!(
            p.shared.messages[0].text, "Before.\n[left out by Spoke]\nAfter that.",
            "{secret}"
        );
        assert_eq!(p.withheld, lines, "{secret}");
    }
    let mut live = sample();
    live.messages[2].subject = "Your password is hunter2".into();
    let p = preview(&live).unwrap();
    assert_eq!(
        (p.shared.subject.as_str(), p.withheld),
        ("[left out by Spoke]", 1)
    );
}

#[test]
fn hidden_characters_are_removed() {
    let mut live = sample();
    let hidden = "\u{0}\u{7}\u{1b}\u{ad}\u{200b}\u{200d}\u{202e}\u{2066}\u{fe0f}\u{feff}\u{e000}\u{e0061}\u{e0101}";
    live.messages = vec![message(
        "m",
        1,
        MAYA,
        &[OWNER],
        &format!("Go{hidden}\u{a0}\u{2003}ahead\u{2028}now"),
    )];
    live.messages[0].subject = format!("Qu{hidden}ote\nBcc: eve");
    let p = preview(&live).unwrap();
    assert_eq!(p.shared.messages[0].text, "Go ahead now");
    assert_eq!(p.shared.subject, "Quote\nBcc: eve");
    // Text that is only hidden characters is no text at all.
    live.messages[0].body = hidden.into();
    assert_eq!(preview(&live).err(), Some(Refusal::Empty.into()));
}

#[test]
fn a_preview_names_everyone_involved() {
    let mut live = sample();
    live.sender = live.account.aliases[0].clone();
    live.draft.cc = format!("Bob <{BOB}>");
    live.draft.bcc = "hidden@unknown.example".into();
    let p = preview(&live).unwrap();
    assert_eq!(
        (p.account.as_str(), p.sender.as_str()),
        (OWNER, "studio@northwind.example")
    );
    assert_eq!(p.recipients, [MAYA, BOB]);
    assert_eq!(
        json!(p.target),
        json!({"accountId":"work","threadId":"quote","draftId":"d1"})
    );
    assert!(!json!(p).to_string().contains("hidden@"));
}

#[test]
fn anything_unclear_is_refused() {
    type Case = (&'static str, Refusal, fn(&mut Live));
    let cases: [Case; 17] = [
        ("real mailbox", Refusal::Unavailable, |l| {
            l.account.sample = false
        }),
        ("route off", Refusal::Scope, |l| {
            l.settings.route = Route::Disabled
        }),
        ("another route", Refusal::Scope, |l| {
            l.settings.route = Route::Local
        }),
        ("another account's settings", Refusal::Scope, |l| {
            l.settings.account_id = "personal".into()
        }),
        ("another account's draft", Refusal::Scope, |l| {
            l.draft.account_id = "personal".into()
        }),
        ("another account's message", Refusal::Scope, |l| {
            l.messages[1].account_id = "personal".into()
        }),
        ("another thread's message", Refusal::Scope, |l| {
            l.messages[1].thread_id = "other".into()
        }),
        ("another thread's draft", Refusal::Scope, |l| {
            l.draft.thread_id = Some("other".into())
        }),
        ("new conversation", Refusal::Scope, |l| {
            l.draft.thread_id = None
        }),
        ("draft never saved", Refusal::Scope, |l| l.draft.id.clear()),
        ("message without a revision", Refusal::Scope, |l| {
            l.messages[0].revision.clear()
        }),
        ("wrong sender", Refusal::Scope, |l| {
            l.sender = "alex@harbor.example".into()
        }),
        ("no sender", Refusal::Scope, |l| l.sender.clear()),
        ("no recipient", Refusal::Scope, |l| l.draft.to.clear()),
        ("unreadable recipient", Refusal::Scope, |l| {
            l.draft.to.push_str(", Bob")
        }),
        ("no messages", Refusal::Scope, |l| l.messages.clear()),
        ("too long", Refusal::Limited, |l| {
            l.messages[0].body = "word ".repeat(3300)
        }),
    ];
    for (what, refusal, edit) in cases {
        let refusal = Some(refusal.into());
        for provider in [None, Some(Provider::Imap)] {
            let mut live = provider.map_or_else(sample, connected);
            if what == "real mailbox" {
                live.account.provider = Provider::Gmail;
            }
            edit(&mut live);
            assert_eq!(preview(&live).err(), refusal, "{what}");
        }
    }
}

#[test]
fn only_a_connected_preview_has_a_read_code_and_each_has_its_own() {
    let (host, _) = host("codes");
    let plain = json!(host.preview(&sample(), None).unwrap());
    assert!(plain.get("readCode").is_none());
    let mut codes = std::collections::HashSet::new();
    for provider in CONNECTED {
        for _ in 0..2 {
            let mut wire = json!(host.preview(&connected(provider), None).unwrap());
            let code = wire.as_object_mut().unwrap().remove("readCode").unwrap();
            let code = code.as_str().unwrap().to_owned();
            assert_eq!(code.len(), 22);
            assert!(
                code.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            );
            assert!(!wire.to_string().contains(&code));
            assert_eq!(wire["shared"], plain["shared"]);
            assert!(codes.insert(code), "a code was used twice");
        }
    }
}

#[test]
fn a_selection_never_adds_a_message() {
    let mut live = sample();
    live.messages
        .push(message("aside", 400, BOB, &[OWNER], "Between us."));
    let (host, _) = host("selection");
    for only in [
        &["aside"][..],
        &["q1", "aside"],
        &["unknown"],
        &["q1", "q1"],
        &[],
    ] {
        let only: Vec<_> = only.iter().map(|id| id.to_string()).collect();
        assert!(host.preview(&live, Some(&only)).is_err(), "{only:?}");
    }
}
