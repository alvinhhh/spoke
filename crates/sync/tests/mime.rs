use spoke_model::{Account, Attachment, Draft, Message, Provider};
use spoke_sync::{Error, html_to_text, outgoing, parse_mime};

fn account() -> Account {
    Account {
        id: "work".into(),
        provider: Provider::Graph,
        email: "me@example.test".into(),
        name: "Zoë Last".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    }
}
fn draft() -> Draft {
    Draft {
        id: "draft-4".into(),
        account_id: "work".into(),
        thread_id: Some("thread".into()),
        subject: "Re: 東京 – quote".into(),
        to: "\"Smith, Pat\" <pat@example.test>, Lee <lee@example.test>".into(),
        cc: "ops@example.test".into(),
        bcc: "audit@example.test".into(),
        body: "Thanks!\nKeep <this> as text.\n✔".into(),
        attachments: vec![Attachment {
            name: "test.bin".into(),
            mime: "application/octet-stream".into(),
            data: "AP8B".into(),
        }],
        ..Default::default()
    }
}
fn parent() -> Message {
    Message {
        account_id: "work".into(),
        thread_id: "thread".into(),
        internet_id: "old@example.test".into(),
        references: vec!["first@example.test".into()],
        ..Default::default()
    }
}
#[test]
fn round_trip_reply_and_binary() {
    let raw = outgoing(&account(), &draft(), Some(&parent()), "<new@example.test>").unwrap();
    let wire = String::from_utf8_lossy(&raw);
    assert!(
        wire.lines()
            .any(|s| s.starts_with("Bcc: ") && s.contains("audit@example.test"))
    );
    assert!(!wire.contains("text/html"));
    let msg = parse_mime(&raw).unwrap();
    assert_eq!(msg.internet_id, "new@example.test");
    assert_eq!(msg.in_reply_to, "old@example.test");
    assert_eq!(msg.references, ["first@example.test", "old@example.test"]);
    assert_eq!(msg.to, ["pat@example.test", "lee@example.test"]);
    assert_eq!(msg.cc, ["ops@example.test"]);
    assert_eq!(msg.from, account().email);
    assert_eq!(msg.sender_name, account().name);
    assert_eq!(msg.subject, draft().subject);
    assert_eq!(msg.body.trim_end(), draft().body);
    assert_eq!(msg.attachments, draft().attachments);
}

#[test]
fn alternative_prefers_plain_and_decodes_charset() {
    let msg=parse_mime(b"Subject: =?utf-8?Q?Hello_=E2=9C=93?=\r\nReferences: <single@x.test>\r\nReply-To: Pat <pat@example.test>\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n--A\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ncaf=E9\r\n--A\r\nContent-Type: text/html\r\n\r\n<b>other</b>\r\n--A--\r\n").unwrap();
    assert_eq!(msg.subject, "Hello ✓");
    assert_eq!(msg.reply_to, "pat@example.test");
    assert_eq!(msg.body.trim(), "café");
    assert_eq!(msg.references, ["single@x.test"]);
}

#[test]
fn html_is_inert_even_with_scripts_tracking_and_broken_markup() {
    let html = r#"<html><head><title>hidden</title><style>@import "evil";</style></head>
    <body onload="evil()"><script>evil()</script><img src="https://track.invalid" alt="bad">
    <svg><text>bad</text></svg><iframe src="//bad">bad</iframe><div hidden>bad</div>
    <p>Visible &amp; safe</p><a href="javascript:bad()">click here</a><br><b>Done"#;
    assert_eq!(html_to_text(html), "Visible & safe\nclick here\nDone");
    let m = parse_mime(format!("Content-Type: text/html; charset=utf-8\r\n\r\n{html}").as_bytes())
        .unwrap();
    assert_eq!(m.body, "Visible & safe\nclick here\nDone");
    assert_eq!(html_to_text("&lt;b&gt;literal&lt;/b&gt;"), "<b>literal</b>");
}

#[test]
fn injection_and_account_mismatch_fail_before_serialization() {
    let bad = "victim@example.test\r\nBcc: hidden@example.test";
    let cases: [fn(&mut Draft, &str); 7] = [
        |d, s| d.subject = s.into(),
        |d, s| d.to = s.into(),
        |d, s| d.cc = s.into(),
        |d, s| d.bcc = s.into(),
        |d, s| d.attachments[0].name = s.into(),
        |d, s| d.attachments[0].mime = s.into(),
        |d, s| d.attachments[0].data = s.into(),
    ];
    for change in cases {
        let mut d = draft();
        change(&mut d, bad);
        assert_eq!(
            outgoing(&account(), &d, None, "a@example.test"),
            Err(Error::Invalid)
        );
    }
    let mut a = account();
    a.name = bad.into();
    assert_eq!(
        outgoing(&a, &draft(), None, "a@example.test"),
        Err(Error::Invalid)
    );
    let mut p = parent();
    p.references.push(bad.into());
    assert_eq!(
        outgoing(&account(), &draft(), Some(&p), "a@example.test"),
        Err(Error::Invalid)
    );
    assert_eq!(
        outgoing(&account(), &draft(), None, bad),
        Err(Error::Invalid)
    );
    p.account_id = "personal".into();
    assert_eq!(
        outgoing(&account(), &draft(), Some(&p), "a@example.test"),
        Err(Error::AccountMismatch)
    );
    let mut d = draft();
    d.account_id = "personal".into();
    assert_eq!(
        outgoing(&account(), &d, None, "a@example.test"),
        Err(Error::AccountMismatch)
    );
}

#[test]
fn malformed_recipients_are_not_silently_dropped() {
    for to in [
        "a@example.test,bad",
        "a@example.test <b@example.test>",
        "<a@example.test>,",
        "a@example.test\n",
        "undisclosed:;",
        "a@example.test;evil",
    ] {
        let mut d = draft();
        d.to = to.into();
        assert_eq!(
            outgoing(&account(), &d, None, "a@example.test"),
            Err(Error::Invalid)
        );
    }
}

#[test]
fn nested_multipart_html_and_untrusted_filenames() {
    let raw = concat!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n",
        "--x\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Renewal</p><img src='https://track.invalid'>\r\n",
        "--x\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"../../secret.bin\"\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\nAP8B\r\n--x--\r\n"
    );
    let message = parse_mime(raw.as_bytes()).unwrap();
    assert_eq!(message.body, "Renewal");
    assert_eq!(message.attachments.len(), 1);
    assert!(!message.attachments[0].name.contains('/'));
    assert_eq!(message.attachments[0].data, "AP8B");
    let mut d = draft();
    d.attachments[0].name = "résumé 日本語.bin".into();
    let raw = outgoing(&account(), &d, None, "test@x.test").unwrap();
    assert_eq!(parse_mime(&raw).unwrap().attachments, d.attachments);
}

#[test]
fn reject_invalid_parts_and_excessive_attachment_counts() {
    let mut d = draft();
    d.attachments[0].name = "../bad.bin".into();
    assert_eq!(
        outgoing(&account(), &d, None, "test@x.test"),
        Err(Error::Invalid)
    );
    d = draft();
    d.attachments[0].mime = "text/plain; charset=utf-8".into();
    assert_eq!(
        outgoing(&account(), &d, None, "test@x.test"),
        Err(Error::Invalid)
    );
    d.attachments = vec![draft().attachments[0].clone(); 513];
    assert_eq!(
        outgoing(&account(), &d, None, "test@x.test"),
        Err(Error::TooLarge)
    );
}

#[test]
fn excessive_markup_is_rejected_before_dom_expansion() {
    let html = "<br>".repeat(100001);
    let raw = format!("Content-Type: text/html\r\n\r\n{html}");
    assert_eq!(parse_mime(raw.as_bytes()), Err(Error::TooLarge));
}
