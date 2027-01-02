//! The "Sent with Spoke" line in outgoing mail. All messages are fictional.
use mail_parser::MessageParser;
use spoke_model::{Account, Attachment, Draft, Message, Provider};
use spoke_sync::{
    DeliveryOptions, Error, html_to_text, outgoing, outgoing_from, outgoing_with_options,
    parse_mime,
};

const ID: &str = "new@example.test";
const FOOTER: &str = "Sent with Spoke <https://spoke.alvinhua.ng/>";
const ANCHOR: &str = "Sent with <a href=\"https://spoke.alvinhua.ng/\">Spoke</a>";

fn account() -> Account {
    Account {
        id: "work".into(),
        provider: Provider::Gmail,
        email: "me@example.test".into(),
        name: "Zoë Last".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    }
}

fn draft(body: &str) -> Draft {
    Draft {
        id: "draft".into(),
        account_id: "work".into(),
        to: "lee@example.test".into(),
        cc: "sam@example.test".into(),
        bcc: "blind@example.test".into(),
        subject: "Quote".into(),
        body: body.into(),
        ..Default::default()
    }
}

fn footer() -> DeliveryOptions {
    DeliveryOptions {
        spoke_footer: true,
        ..Default::default()
    }
}

fn pixel() -> String {
    format!("https://images.example.test/v1/p/{}.gif", "A".repeat(43))
}

/// The decoded plain and HTML versions with LF line endings.
fn versions(raw: &[u8]) -> (String, String) {
    let mail = MessageParser::default().parse(raw).unwrap();
    assert_eq!((mail.text_body.len(), mail.html_body.len()), (1, 1));
    (
        mail.body_text(0).unwrap().replace("\r\n", "\n"),
        mail.body_html(0).unwrap().replace("\r\n", "\n"),
    )
}

fn sent(body: &str) -> (String, String) {
    versions(&outgoing_with_options(&account(), &draft(body), None, ID, &footer()).unwrap())
}

#[test]
fn off_by_default_and_then_absent() {
    assert!(!DeliveryOptions::default().spoke_footer);
    let raw = outgoing(&account(), &draft("Hello"), None, ID).unwrap();
    let wire = String::from_utf8(raw).unwrap();
    assert!(!wire.contains("Spoke"));
    assert!(!wire.contains("text/html"));
    assert!(!wire.contains("multipart/"));

    let options = DeliveryOptions {
        pixel_url: Some(pixel()),
        ..Default::default()
    };
    let raw = outgoing_with_options(&account(), &draft("Hello"), None, ID, &options).unwrap();
    let (text, html) = versions(&raw);
    assert_eq!(text, "Hello");
    assert_eq!(
        html,
        format!(
            "<div style=\"white-space:pre-wrap\">Hello</div>\
             <img width=\"1\" height=\"1\" alt=\"\" src=\"{}\">",
            pixel()
        )
    );
}

#[test]
fn adds_one_plain_line_and_one_escaped_link() {
    let body = "  Hi </div><a href='https://evil.invalid'>x</a> & \"✓\"";
    let (text, html) = sent(body);
    assert_eq!(text, format!("{body}\n\n\n\n{FOOTER}"));
    assert_eq!(
        html,
        format!(
            "<div style=\"white-space:pre-wrap\">  Hi &lt;/div&gt;\
             &lt;a href=&#39;https://evil.invalid&#39;&gt;x&lt;/a&gt; &amp; &quot;✓&quot;\
             <br><br><br><br><span style=\"font-size:12px;color:#70757a\">{ANCHOR}</span></div>"
        )
    );
}

#[test]
fn footer_is_separate_from_the_message_and_appended_to_the_signature() {
    for end in ["", "\n", "\n\n", "\n\n\n", "\n\n\n\n"] {
        let (plain, html) = sent(&format!("Thanks{end}"));
        assert_eq!(plain, format!("Thanks\n\n\n\n{FOOTER}"));
        assert!(html.contains("Thanks<br><br><br><br>"));
        assert!(html.contains(ANCHOR));
        assert_eq!(html.matches("<a ").count(), 1);
    }
    let (plain, html) = sent("Thanks\n\n-- \nZoë\nNorthwind");
    assert_eq!(plain, format!("Thanks\n\n-- \nZoë\nNorthwind\n\n{FOOTER}"));
    assert!(html.contains("Northwind<br><br>"));
    assert!(html.find("Northwind") < html.find(ANCHOR));
}

#[test]
fn works_with_every_other_choice() {
    let parent = Message {
        account_id: "work".into(),
        internet_id: "old@example.test".into(),
        references: vec!["first@example.test".into()],
        ..Default::default()
    };
    for bits in 0..16 {
        let [receipt, image, file, reply] = [1, 2, 4, 8].map(|bit| bits & bit != 0);
        let mut draft = draft("Hello ✓\r\n\r\n-- \r\nZoë");
        if file {
            draft.attachments = vec![Attachment {
                name: "file.bin".into(),
                mime: "application/octet-stream".into(),
                data: "AP8B".into(),
            }];
        }
        let before = draft.clone();
        let options = DeliveryOptions {
            request_receipt: receipt,
            pixel_url: image.then(pixel),
            ..footer()
        };
        let parent = reply.then_some(&parent);
        let sender = "team@example.test";
        let raw = outgoing_from(&account(), sender, &draft, parent, ID, &options).unwrap();
        assert_eq!(draft, before);
        // Every line break on the wire is CRLF.
        assert!(
            raw.iter()
                .enumerate()
                .all(|(i, &b)| b != b'\n' || i > 0 && raw[i - 1] == b'\r'),
            "{bits}"
        );
        let (text, html) = versions(&raw);
        assert_eq!(text, format!("Hello ✓\n\n-- \nZoë\n\n{FOOTER}"), "{bits}");
        assert_eq!(html.matches(ANCHOR).count(), 1, "{bits}");
        assert_eq!(html.matches("<img").count(), usize::from(image), "{bits}");

        let message = parse_mime(&raw).unwrap();
        assert_eq!(message.body, text, "{bits}");
        assert_eq!(message.from, sender);
        assert_eq!(message.internet_id, ID);
        assert_eq!(message.subject, draft.subject);
        assert_eq!(message.to, [draft.to.as_str()]);
        assert_eq!(message.cc, [draft.cc.as_str()]);
        assert_eq!(message.bcc, [draft.bcc.as_str()]);
        assert_eq!(message.attachments, draft.attachments, "{bits}");
        assert_eq!(message.receipt_requested, receipt, "{bits}");
        assert_eq!(message.remote_images, u32::from(image), "{bits}");
        assert_eq!(
            message.in_reply_to,
            if reply { "old@example.test" } else { "" }
        );
    }
}

#[test]
fn paragraphs_signature_and_quote_survive_a_reader_that_drops_styles() {
    let body = "Hi Dana,\r\n\r\nThursday works.\r\n\r\n-- \r\nSam Rivera\r\nDesign\r\n\r\nOn Jan 1, Dana wrote:\r\n> Is Thursday good?\r\n> Let me know.";
    let (plain, html) = sent(body);
    let unstyled = html.replace(" style=\"white-space:pre-wrap\"", "");
    let read = html_to_text(&unstyled);
    let lines = |text: &str| {
        text.lines()
            .map(|s| s.trim_end().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(lines(&read), lines(&plain));
}

#[test]
fn stays_above_history_and_below_everything_else() {
    let forward =
        "---------- Forwarded message ----------\nFrom: lee@example.test\nSubject: Old\n\nOld text";
    let quote = "On Tue, Dec 22, 2026, Lee <lee@example.test> wrote:\n> Old\n>\n> text";
    let wrapped = "On Tue, Dec 22, 2026 at 9:30 AM Lee\n<lee@example.test> wrote:\n\n> Old";
    for history in [forward, quote, wrapped] {
        // A line directly above the history is not part of it.
        for (own, gap) in [("Hi\n", "\n\n\n"), ("Hi\n\n-- \nZoë\n\n", ""), ("", "")] {
            let body = format!("{own}{history}");
            let (text, html) = sent(&body);
            assert_eq!(text, format!("{own}{gap}{FOOTER}\n\n{history}"), "{body}");
            assert_eq!(html.matches(ANCHOR).count(), 1);
            assert!(html.find(ANCHOR) < html.find("Old"));
        }
    }
    for body in [
        // Answers between or below quotes, and quotes without a clear introduction.
        "On Tue, Dec 22, 2026, Lee wrote:\n> First?\nYes.\n> Second?\nNo.",
        "On Tue, Dec 22, 2026, Lee wrote:\n> First?\n\nYes.",
        "Hi\n\n> Old",
        "> Old",
        "On the board I wrote:\n> Hello",
        "Le mardi, Lee a écrit :\n> Ancien",
        "On Tue, Dec 22, 2026, Lee wrote:",
        // Only a mention of a forward.
        "See ---------- Forwarded message ----------\nFrom: a\nSubject: b",
        "---------- Forwarded message ----------\nHello",
    ] {
        assert_eq!(sent(body).0, format!("{body}\n\n\n\n{FOOTER}"), "{body}");
    }
}

#[test]
fn repeated_encoding_never_adds_a_second_footer() {
    for body in [
        "",
        "Hi",
        "Hi\n\n\n",
        "Hi\n\n---------- Forwarded message ----------\nFrom: a\nSubject: b\n\nOld",
        "Hi\n\nOn Tue, Dec 22, 2026, Lee wrote:\n> Old",
    ] {
        let first = sent(body);
        assert_eq!(first.0.matches(FOOTER).count(), 1, "{body}");
        // The same draft again, and a draft restored from the sent text.
        assert_eq!(sent(body), first, "{body}");
        assert_eq!(sent(&first.0), first, "{body}");
        assert_eq!(sent(&first.0.replace('\n', "\r\n")), first, "{body}");
    }
    // A footer in someone else's text or inside a sentence is not ours.
    for body in [
        format!("Hi\n\n> {FOOTER}"),
        format!("It says {FOOTER}"),
        format!(
            "Hi\n\n---------- Forwarded message ----------\nFrom: a\nSubject: b\n\nOld\n\n{FOOTER}"
        ),
    ] {
        let (text, html) = sent(&body);
        assert_eq!(text.matches(FOOTER).count(), 2, "{body}");
        assert_eq!(html.matches(ANCHOR).count(), 1, "{body}");
    }
}

#[test]
fn the_link_reads_as_the_plain_line() {
    assert_eq!(html_to_text(ANCHOR), FOOTER);
    let (_, html) = sent("Hi\n\nOn Tue, Dec 22, 2026, Lee wrote:\n> Old");
    assert_eq!(html_to_text(&html).matches(FOOTER).count(), 1);
}

#[test]
fn keeps_pixel_checks_and_size_limits() {
    for invalid in [
        pixel().replace("https:", "http:"),
        format!("{}?id=leak", pixel()),
        format!("{}\" onload=\"bad()", pixel()),
    ] {
        let options = DeliveryOptions {
            pixel_url: Some(invalid),
            ..footer()
        };
        assert_eq!(
            outgoing_with_options(&account(), &draft("Hi"), None, ID, &options),
            Err(Error::Invalid)
        );
    }
    // The escaped version alone exceeds the limit.
    let large = draft(&"\"".repeat(6 * 1024 * 1024));
    assert!(outgoing(&account(), &large, None, ID).is_ok());
    assert_eq!(
        outgoing_with_options(&account(), &large, None, ID, &footer()),
        Err(Error::TooLarge)
    );
}
