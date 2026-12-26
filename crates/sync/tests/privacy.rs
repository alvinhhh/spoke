use base64::{Engine, engine::general_purpose::STANDARD};
use mail_parser::MessageParser;
use spoke_model::{Account, Attachment, Draft, Message, Provider};
use spoke_sync::{DeliveryOptions, Error, outgoing, outgoing_with_options, parse_mime};

#[test]
fn auto_submission_uses_only_the_outer_header_and_handles_extensions() {
    for (fields, expected) in [
        ("", false),
        ("Subject: Automatic reply: on leave\r\n", false),
        ("Auto-Submitted: No (manual); x=auto-generated\r\n", false),
        ("Auto-Submitted: (note (a\\)b))\r\n\tNO\r\n", false),
        ("auto-submitted:\tAUTO-Replied; owner=\"no\"\r\n", true),
        ("Auto-Submitted: (system)\r\n  auto-generated\r\n", true),
        ("Auto-Submitted: X-job; id=42\r\n", true),
        (
            "Auto-Submitted: auto-replied\r\nAuto-Submitted: no\r\n",
            true,
        ),
        ("X-Auto-Response-Suppress: All\r\n", false),
    ] {
        let source = format!("From: pat@example.test\r\n{fields}\r\nAuto-Submitted: auto-replied");
        let msg = parse_mime(source.as_bytes()).unwrap();
        assert_eq!(msg.auto_submitted, expected, "{fields}");
        assert_eq!(msg.body, "Auto-Submitted: auto-replied");
    }
    let nested = b"Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nAuto-Submitted: auto-replied\r\n\r\nText\r\n--x--\r\n";
    assert!(!parse_mime(nested).unwrap().auto_submitted);
}

fn html(body: &str) -> Message {
    parse_mime(format!("Content-Type: text/html; charset=utf-8\r\n\r\n{body}").as_bytes()).unwrap()
}

#[test]
fn detects_remote_images_and_suspicious_sizes_without_exposing_sources() {
    let message = html(
        r#"Visible
        <!-- <img src="https://comment.invalid"> -->
        <script>document.write('<img src="https://script.invalid">')</script>
        <style>body { background:url(https://css.invalid) }</style>
        <img src=cid:photo width=1><img src="data:image/png;base64,AA==" hidden>
        <img src="javascript:bad()"><img src="file:///photo.jpg">
        <img src=cid:photo src=https://second.invalid>
        <IMG SRC='https&#58;//a.invalid/photo?u=secret' WIDTH=640 HEIGHT=480>
        <img height=1 width=1 src=//b.invalid/id>
        <img src="HTTP://c.invalid/id" style="WIDTH: 1px !important;">
        <div hidden><img src=https://d.invalid/id></div>
        <img src="//e.invalid/id" style="opacity:0">
        <img src="https://f.invalid/open.gif">
        <img srcset="data:image/png;base64,AAAA 1x, //g.invalid/full 2x" src="//g.invalid/thumb">
        <img src='https://unterminated.invalid"#,
    );
    assert_eq!(message.body, "Visible");
    assert_eq!(message.remote_images, 7);
    assert_eq!(message.suspected_trackers, 5);
    assert!(message.attachments.is_empty());
    assert!(!message.receipt_requested);
}

#[test]
fn inspects_all_html_versions_but_leaves_attached_files_alone() {
    let base64 = STANDARD.encode("<img src='https://a.invalid/id' style='display:none'>");
    let raw = format!(
        concat!(
            "Content-Type: multipart/mixed; boundary=M\r\n\r\n",
            "--M\r\nContent-Type: multipart/alternative; boundary=A\r\n\r\n",
            "--A\r\nContent-Type: text/plain\r\n\r\nPlain\r\n",
            "--A\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            "--A\r\nContent-Type: multipart/related; boundary=R\r\n\r\n",
            "--R\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: quoted-printable\r\n",
            "Disposition-Notification-To: unexpected@example.test\r\n\r\n",
            "<img src=3Dhttps://b.invalid/=\r\nphoto><img src=3Dcid:xyz>\r\n--R--\r\n--A--\r\n",
            "--M\r\nContent-Type: text/html\r\nContent-Disposition: attachment\r\n\r\n",
            "<img src=https://file.invalid/pixel>\r\n--M--\r\n"
        ),
        base64
    );
    let message = parse_mime(raw.as_bytes()).unwrap();
    assert_eq!(message.body, "Plain");
    assert_eq!((message.remote_images, message.suspected_trackers), (2, 1));
    assert_eq!(message.attachments.len(), 1);
    assert!(!message.receipt_requested);
}

#[test]
fn reads_only_a_single_valid_top_level_receipt_request() {
    let parse = |headers: &str| {
        parse_mime(
            format!("{headers}\r\n\r\nDisposition-Notification-To: body@example.test").as_bytes(),
        )
        .unwrap()
    };
    let request =
        "dIsPoSiTiOn-NoTiFiCaTiOn-To: \"Doe, Pat\"\r\n\t<pat@example.test>, other@example.test";
    let message = parse(request);
    assert!(message.receipt_requested);
    assert!(message.reply_to.is_empty());
    assert!(message.to.is_empty());
    for field in [
        "Disposition-Notification-To:".into(),
        "Disposition-Notification-To: definitely broken".into(),
        "Disposition-Notification-To: <bad@>".into(),
        "Disposition-Notification-To: first@example.test, broken".into(),
        format!("{request}\r\n{request}"),
        format!(
            "Disposition-Notification-To: {}@example.test",
            "a".repeat(9000)
        ),
        "Return-Receipt-To: sender@example.test".into(),
        "X-Confirm-Reading-To: sender@example.test".into(),
        "Subject: hi\r\n Disposition-Notification-To: sender@example.test".into(),
    ] {
        assert!(!parse(&field).receipt_requested);
    }
}

#[test]
fn counts_long_sources_without_copying_them_to_the_message() {
    let secret = "東".repeat(50_000);
    let page = format!(
        "<img src='data:image/png,{secret}'><img src='https&colon;//example.test/image?{secret}' width=1>Visible"
    );
    let message = html(&page);
    assert_eq!(message.body, "Visible");
    assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
}

#[test]
fn oversized_hidden_alternatives_stay_bounded_and_do_not_break_plain_mail() {
    for extra in ["<br>".repeat(100_001), "東".repeat(1_400_000)] {
        let body = format!("<img hidden src=//a.invalid/id>{extra}<img src=//b.invalid/id>");
        let page = format!("Content-Type: text/html\r\n\r\n{body}");
        assert_eq!(parse_mime(page.as_bytes()), Err(Error::TooLarge));
        let raw = format!(
            "Content-Type: multipart/alternative; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nPlain\r\n--x\r\n{page}\r\n--x--\r\n"
        );
        let message = parse_mime(raw.as_bytes()).unwrap();
        assert_eq!(message.body, "Plain");
        assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
    }
}

fn fixture() -> (Account, Draft, Message) {
    let account = Account {
        id: "work".into(),
        provider: Provider::Graph,
        email: "me@example.test".into(),
        name: "Zoë".into(),
        aliases: vec!["alias@example.test".into()],
        signature: "Zoë".into(),
        sample: false,
    };
    let draft = Draft {
        account_id: account.id.clone(),
        subject: "Re: Hello".into(),
        to: "pat@example.test".into(),
        cc: "sam@example.test".into(),
        bcc: "blind@example.test".into(),
        body: "  Hello  \n\t</div><img src='https://evil.invalid'> & \"✓\"\n\n-- \nZoë".into(),
        attachments: vec![Attachment {
            name: "file.bin".into(),
            mime: "application/octet-stream".into(),
            data: "AP8B".into(),
        }],
        ..Default::default()
    };
    let parent = Message {
        account_id: account.id.clone(),
        internet_id: "old@example.test".into(),
        reply_to: "untrusted@example.test".into(),
        receipt_requested: true,
        remote_images: 1,
        suspected_trackers: 1,
        ..Default::default()
    };
    (account, draft, parent)
}

const ID: &str = "new@example.test";
fn pixel() -> String {
    format!("https://images.example.test/v1/p/-_{}.gif", "A".repeat(41))
}

#[test]
fn default_and_receipt_only_mail_stay_plain() {
    let (account, draft, parent) = fixture();
    for request_receipt in [false, true] {
        let raw = if request_receipt {
            outgoing_with_options(
                &account,
                &draft,
                Some(&parent),
                ID,
                &DeliveryOptions {
                    request_receipt,
                    ..Default::default()
                },
            )
        } else {
            outgoing(&account, &draft, Some(&parent), ID)
        }
        .unwrap();
        let wire = String::from_utf8_lossy(&raw);
        assert!(!wire.contains("text/html"));
        assert!(!wire.contains("untrusted@example.test"));
        assert!(!wire.contains("Return-Receipt-To"));
        let requests: Vec<_> = wire
            .lines()
            .filter(|line| line.starts_with("Disposition-Notification-To:"))
            .collect();
        if request_receipt {
            assert_eq!(requests, ["Disposition-Notification-To: me@example.test"]);
        } else {
            assert!(requests.is_empty());
        }
        let message = parse_mime(&raw).unwrap();
        assert_eq!(message.receipt_requested, request_receipt);
        assert_eq!(message.remote_images, 0);
        assert_eq!(message.body.trim_end(), draft.body);
    }
}

#[test]
fn pixel_opt_in_adds_only_one_image_to_an_escaped_alternative() {
    let (account, draft, parent) = fixture();
    for request_receipt in [false, true] {
        let options = DeliveryOptions {
            request_receipt,
            pixel_url: Some(pixel()),
        };
        let raw = outgoing_with_options(&account, &draft, Some(&parent), ID, &options).unwrap();
        let parsed = MessageParser::default().parse(&raw).unwrap();
        let html = parsed.body_html(0).unwrap().replace("\r\n", "\n");
        assert!(html.contains("white-space:pre-wrap"));
        assert!(html.contains("  Hello  \n\t&lt;/div&gt;&lt;img src=&#39;https://evil.invalid&#39;&gt; &amp; &quot;✓&quot;\n\n-- \nZoë"));
        assert_eq!(html.matches("<img").count(), 1);
        assert!(html.contains(&format!("src=\"{}\"", pixel())));
        assert!(!html.contains("blind@example.test"));
        let message = parse_mime(&raw).unwrap();
        assert_eq!(message.internet_id, ID);
        assert_eq!(message.in_reply_to, parent.internet_id);
        assert_eq!(message.from, account.email);
        assert_eq!(message.sender_name, account.name);
        assert_eq!(message.subject, draft.subject);
        assert_eq!(message.to, [draft.to.as_str()]);
        assert_eq!(message.cc, [draft.cc.as_str()]);
        assert_eq!(message.bcc, [draft.bcc.as_str()]);
        assert_eq!(message.attachments, draft.attachments);
        assert_eq!(message.body.trim_end(), draft.body);
        assert_eq!(message.receipt_requested, request_receipt);
        assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
    }
}

#[test]
fn limits_escaped_html_growth_before_serialization() {
    let (account, mut draft, _) = fixture();
    draft.body = "\"".repeat(6 * 1024 * 1024);
    let options = DeliveryOptions {
        request_receipt: false,
        pixel_url: Some(pixel()),
    };
    assert_eq!(
        outgoing_with_options(&account, &draft, None, ID, &options),
        Err(Error::TooLarge)
    );
}

#[test]
fn refuses_noncanonical_and_injected_pixel_urls_and_receipt_addresses() {
    let (mut account, draft, _) = fixture();
    let valid = pixel();
    for invalid in [
        String::new(),
        valid.replace("https:", "http:"),
        valid.replace("https:", ""),
        valid.replace("https://", "https://user:password@"),
        valid.replace("https://", "https://@"),
        valid.replace("images", "im\tages"),
        valid.replace("images", "im\"ages"),
        valid.replace("/v1/", "/foo/../v1/"),
        valid.replace("/v1/", "/%2e/v1/"),
        valid.replace("/v1/", "\\v1/"),
        valid.replace("/v1/", "//v1/"),
        valid.replace("-_", "A"),
        valid.replace("-_", "AAA"),
        valid.replace("-_", "+/"),
        valid.replace("-_", "%2D"),
        valid.replace(".gif", "=.gif"),
        valid.replace(".gif", ".png"),
        format!("{valid}?id=leak"),
        format!("{valid}#frag"),
        format!("{valid}\" onload=\"bad()"),
        format!("{valid}\r\nBcc: hidden@example.test"),
    ] {
        let options = DeliveryOptions {
            request_receipt: true,
            pixel_url: Some(invalid),
        };
        assert_eq!(
            outgoing_with_options(&account, &draft, None, ID, &options),
            Err(Error::Invalid)
        );
    }
    account.email.push_str("\r\nBcc: hidden@example.test");
    let options = DeliveryOptions {
        request_receipt: true,
        pixel_url: None,
    };
    assert_eq!(
        outgoing_with_options(&account, &draft, None, ID, &options),
        Err(Error::Invalid)
    );
}
