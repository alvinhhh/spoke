//! Outgoing styled messages use the same editable draft and envelope as plain mail.
use mail_parser::{MessageParser, MimeHeaders};
use spoke_model::{Account, Attachment, Draft, DraftAlignment, DraftFont, DraftFormat, Provider};
use spoke_sync::{DeliveryOptions, Error, outgoing_with_options, parse_mime, same_draft};

fn draft(text: &str) -> Draft {
    Draft {
        id: "editable".into(),
        account_id: "work".into(),
        to: "sam@example.test".into(),
        subject: "Minutes".into(),
        body: text.into(),
        ..Default::default()
    }
}

fn send(draft: &Draft, options: DeliveryOptions) -> Result<Vec<u8>, Error> {
    let account = Account {
        id: "work".into(),
        provider: Provider::Graph,
        email: "lee@example.test".into(),
        name: "Lee".into(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    };
    outgoing_with_options(&account, draft, None, "draft-1@example.test", &options)
}

#[test]
fn emphasis_inside_a_link_does_not_repeat_its_destination_or_style_the_signature() {
    let mut d = draft("☕😀 Notes & maps\n\n-- \nLee\n\nOn 30 July, Sam wrote:\n> Look here");
    let url = "https://example.test/notes?draft=1&review=2";
    let first = DraftFormat {
        start: 4,
        length: 5,
        style: DraftFormat::BOLD | DraftFormat::UNDERLINE,
        font: Some(DraftFont::Georgia),
        color: Some(0x015522),
        highlight: Some(0xfedc91),
        size: Some(18),
        link: Some(url.into()),
        ..Default::default()
    };
    d.formatting = vec![
        first.clone(),
        DraftFormat {
            start: 9,
            length: 7,
            style: DraftFormat::ITALIC | DraftFormat::STRIKE,
            ..first
        },
    ];
    let mirror = draft(&format!(
        "☕😀 Notes & maps <{url}>\n\n-- \nLee\n\nOn 30 July, Sam wrote:\n> Look here"
    ));
    assert!(same_draft(&d, &mirror));
    assert!(!same_draft(&d, &draft(&d.body)));
    let raw = send(
        &d,
        DeliveryOptions {
            spoke_footer: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mail = MessageParser::default().parse(&raw).unwrap();
    let text = mail.body_text(0).unwrap().replace("\r\n", "\n");
    let html = mail.body_html(0).unwrap();
    assert_eq!(text.matches(url).count(), 1);
    assert!(text.contains("Lee\n\nSent with Spoke <https://spoke.alvinhua.ng/>\n\nOn 30 July"));
    assert_eq!(html.matches("<a href=").count(), 2);
    for piece in [
        "☕😀 <a href=\"https://example.test/notes?draft=1&amp;review=2\">",
        "font-family:Georgia,serif;",
        "font-size:18px;",
        "color:#015522;",
        "background-color:#fedc91;",
        "font-weight:bold;",
        "text-decoration:underline;",
        "font-style:italic;",
        "text-decoration:line-through;",
        "> &amp; maps</span></a></div>",
        "<div>Lee</div><div><br></div>",
        "Sent with <a href=\"https://spoke.alvinhua.ng/\">Spoke</a>",
        "&gt; Look here",
    ] {
        assert!(html.contains(piece), "missing {piece} in {html}");
    }
    let received = parse_mime(&raw).unwrap();
    assert_eq!(received.body.matches(url).count(), 1);
    assert_eq!(received.html_targets, [url, "https://spoke.alvinhua.ng/"]);
    let fragment = received.reader_html.unwrap();
    assert!(fragment.contains("font-weight:bold;"));
    assert!(fragment.contains("font-style:italic;"));
}

#[test]
fn a_footer_before_a_quote_only_message_does_not_move_the_styled_text() {
    for prefix in ["", "OK\n"] {
        let mut d = draft(&format!("{prefix}On 2 May, Zoë wrote:\n> Map"));
        d.formatting = vec![
            DraftFormat {
                start: prefix.len() as u32,
                length: 1,
                style: DraftFormat::ITALIC,
                ..Default::default()
            },
            DraftFormat {
                start: d.body.find("Zoë").unwrap() as u32,
                length: 3,
                style: DraftFormat::BOLD,
                ..Default::default()
            },
        ];
        let raw = send(
            &d,
            DeliveryOptions {
                spoke_footer: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mail = MessageParser::default().parse(&raw).unwrap();
        let html = mail.body_html(0).unwrap();
        assert!(html.contains("Spoke</a></span></div><div><br></div><div>"));
        assert!(html.contains("<span style=\"font-style:italic;\">O</span>n 2 May, "));
        assert!(html.contains("<span style=\"font-weight:bold;\">Zoë</span> wrote:"));
    }
}

#[test]
fn styled_paragraphs_escape_markup_and_keep_their_offsets_after_newline_normalization() {
    let mut d = draft("Heading\r\n<script>\r\nNext");
    d.formatting = vec![DraftFormat {
        start: 9,
        length: 8,
        alignment: Some(DraftAlignment::Right),
        indent: Some(2),
        style: DraftFormat::QUOTE,
        ..Default::default()
    }];
    let raw = send(&d, DeliveryOptions::default()).unwrap();
    let mail = MessageParser::default().parse(&raw).unwrap();
    let html = mail.body_html(0).unwrap();
    assert!(html.contains("text-align:right;margin-left:48px;border-left:"));
    assert!(html.contains("&lt;script&gt;</div><div>Next</div>"));
    assert!(!html.contains("<script>"));
    assert!(!html.contains("Sent with"));
    assert!(!html.contains("<img"));
}

#[test]
fn an_embedded_photo_is_a_related_part_not_an_external_load_or_a_second_copy() {
    let mut d = draft("Map \u{fffc}");
    d.attachments = vec![
        Attachment {
            name: "Map & key.png".into(),
            mime: "image/png".into(),
            data: "aGVsbG8=".into(),
        },
        Attachment {
            name: "Notes.txt".into(),
            mime: "text/plain".into(),
            data: "dGV4dA==".into(),
        },
    ];
    d.formatting = vec![DraftFormat {
        start: 4,
        length: 1,
        image: Some(0),
        ..Default::default()
    }];
    let raw = send(&d, DeliveryOptions::default()).unwrap();
    let mail = MessageParser::default().parse(&raw).unwrap();
    let html = mail.body_html(0).unwrap();
    assert!(html.contains("src=\"cid:photo-0."));
    assert!(html.contains("alt=\"Map &amp; key.png\""));
    assert_eq!(mail.body_text(0).unwrap(), "Map [Map & key.png]");
    let parts: Vec<_> = mail
        .parts
        .iter()
        .filter(|p| p.content_id().is_some())
        .collect();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].contents(), b"hello");
    assert!(html.contains(parts[0].content_id().unwrap()));
    assert_eq!(
        mail.parts
            .iter()
            .filter(|p| p.attachment_name().is_some())
            .count(),
        2
    );
    assert!(String::from_utf8_lossy(&raw).contains("multipart/related"));
    let received = parse_mime(&raw).unwrap();
    assert_eq!(received.body_images.len(), 1);
    let spoke_model::ImageSource::Attachment(index) = received.body_images[0].source else {
        panic!("An embedded picture must never need a network request");
    };
    assert_eq!(received.attachments[index].data, d.attachments[0].data);
    assert!(
        received
            .reader_html
            .unwrap()
            .contains("spoke-image://local/0")
    );
}

#[test]
fn invalid_ranges_styles_and_destinations_never_become_markup() {
    let mut d = draft("😀Hello");
    let f = DraftFormat {
        start: 2,
        length: 3,
        ..Default::default()
    };
    for bad in [
        DraftFormat {
            start: 1,
            ..f.clone()
        },
        DraftFormat {
            length: u32::MAX,
            ..f.clone()
        },
        DraftFormat {
            color: Some(0x1000000),
            ..f.clone()
        },
        DraftFormat {
            image: Some(42),
            ..f.clone()
        },
    ] {
        d.formatting = vec![bad];
        assert!(matches!(
            send(&d, DeliveryOptions::default()),
            Err(Error::Invalid)
        ));
    }
    d.formatting = vec![f.clone(), f.clone()];
    assert!(matches!(
        send(&d, DeliveryOptions::default()),
        Err(Error::Invalid)
    ));
    for url in [
        "javascript:run()",
        "data:text/html,hello",
        "https://user:pw@example.test",
        "https://example.test/\"onclick=\"x",
        "mailto:a@example.test?bcc=other@example.test",
        "https://a.test/\r\nX:",
    ] {
        d.formatting = vec![DraftFormat {
            link: Some(url.into()),
            ..f.clone()
        }];
        assert!(
            matches!(send(&d, DeliveryOptions::default()), Err(Error::Invalid)),
            "{url}"
        );
    }
}
