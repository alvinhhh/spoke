use spoke_model::{ImageSource, Message};
use spoke_sync::parse_mime;

fn parse(raw: &str) -> Message {
    parse_mime(raw.as_bytes()).unwrap()
}

fn multipart(kind: &str, boundary: &str, parts: &[&str]) -> String {
    let mut raw = format!("Content-Type: multipart/{kind}; boundary={boundary}\r\n\r\n");
    for part in parts {
        raw.push_str(&format!("--{boundary}\r\n{part}\r\n"));
    }
    format!("{raw}--{boundary}--\r\n")
}

const PLAIN: &str = "Content-Type: text/plain\r\n\r\nOpen in browser.";
const RECEIPT: &str = concat!(
    "Content-Type: text/html\r\n\r\n",
    "<table><tr><td>Total $18.00</td></tr></table>",
);
const PDF: &str = concat!(
    "Content-Type: application/pdf\r\n",
    "Content-Disposition: attachment; filename=invoice.pdf\r\n\r\nPDF",
);
const LOGO: &str = concat!(
    "Content-Type: image/png\r\nContent-ID: <logo@example.test>\r\n",
    "Content-Disposition: inline; filename=logo.png\r\n",
    "Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=",
);

#[test]
fn receipt_with_a_pdf_keeps_the_table_and_the_senders_plain_alternative() {
    let mixed = multipart("mixed", "m", &[RECEIPT, PDF]);
    let message = parse(&multipart("alternative", "a", &[PLAIN, &mixed]));
    assert_eq!(message.body, "Open in browser.");
    assert!(message.body_runs.is_empty());
    assert_eq!(
        message.reader_html.as_deref(),
        Some("<table><tr><td>Total $18.00</td></tr></table>")
    );
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].name, "invoice.pdf");
    assert_eq!(message.attachments[0].data, "UERG");
}

#[test]
fn receipt_keeps_scoped_inline_images_and_counts_trackers_in_all_versions() {
    let page = format!(
        "{RECEIPT}<img src='cid:logo@example.test'><img width=1 src='https://cdn.example.org/open'>"
    );
    let related = multipart("related", "r", &[&page, LOGO]);
    let earlier = "Content-Type: text/html\r\n\r\n<img hidden src='https://cdn.example.org/old'>";
    for mixed in [
        multipart("mixed", "m", &[PDF, &page, LOGO]),
        multipart("mixed", "m", &[PDF, &related]),
    ] {
        let message = parse(&multipart("alternative", "a", &[PLAIN, earlier, &mixed]));
        assert_eq!(message.body, "Open in browser.");
        let html = message.reader_html.unwrap();
        assert!(html.contains("Total $18.00"));
        assert!(html.contains("src=\"spoke-image://local/0\""));
        assert!(!html.contains("cdn.example.org"));
        assert_eq!((message.remote_images, message.suspected_trackers), (2, 2));
        assert_eq!(message.body_images.len(), 1);
        assert_eq!(message.body_images[0].source, ImageSource::Attachment(1));
        assert_eq!(message.body_images[0].offset, 16);
        assert_eq!(message.attachments.len(), 2);
        assert_eq!(message.attachments[0].name, "invoice.pdf");
        assert_eq!(message.attachments[1].name, "logo.png");
        assert_eq!(message.attachments[1].data, "iVBORw0KGgo=");
    }
}

#[test]
fn a_mixed_alternative_with_a_separate_note_cannot_supply_the_presentation() {
    let note = "Content-Type: text/plain\r\n\r\nA separate note";
    let page = format!("{RECEIPT}<img src='https://cdn.example.org/unrelated'>");
    for parts in [[note, &page[..]], [&page[..], note]] {
        let mixed = multipart("mixed", "m", &parts);
        let message = parse(&multipart("alternative", "a", &[PLAIN, &mixed]));
        assert_eq!(message.body, "Open in browser.");
        assert!(message.reader_html.is_none());
        assert!(message.body_images.is_empty());
        assert_eq!(message.remote_images, 1);
    }

    let message = parse(&multipart("mixed", "m", &[note, RECEIPT, PDF]));
    assert_eq!(message.body, "A separate note\nTotal $18.00");
    assert!(message.reader_html.is_none());
}

#[test]
fn newsletter_appends_escaped_plain_lines_without_creating_links_or_images() {
    let page = concat!(
        "Content-Type: text/html\r\n\r\n",
        "<h1>Weekly news</h1><img src='cid:logo@example.test'>",
        "<a href='https://news.example.org/read'>Read more</a>",
    );
    let footer = concat!(
        "Unsubscribe & preferences\r\n\r\n",
        "</div><img src=\"https://cdn.example.org/open\">\r\n",
        "https://news.example.org/leave",
    );
    let plain = format!("Content-Type: text/plain\r\n\r\n{footer}");
    let original = parse(&multipart("mixed", "m", &[page, LOGO]));
    let message = parse(&multipart("mixed", "m", &[page, LOGO, &plain]));
    assert_eq!(
        message.body,
        format!("{}\n{}", original.body, footer.replace("\r\n", "\n"))
    );
    assert_eq!(message.body_runs, original.body_runs);
    assert_eq!(message.body_images, original.body_images);
    assert_eq!(message.html_targets, ["https://news.example.org/read"]);
    assert_eq!((message.remote_images, message.suspected_trackers), (0, 0));
    let html = message.reader_html.unwrap();
    assert_eq!(
        html.strip_prefix(original.reader_html.as_deref().unwrap()),
        Some(concat!(
            "<div>Unsubscribe &amp; preferences<br><br>",
            "&lt;/div&gt;&lt;img src=&quot;https://cdn.example.org/open&quot;&gt;<br>",
            "https://news.example.org/leave</div>",
        ))
    );
}

#[test]
fn multiple_parts_or_an_oversized_footer_keep_the_complete_native_body() {
    let note = "Content-Type: text/plain\r\n\r\nA separate note";
    let message = parse(&multipart("mixed", "m", &[RECEIPT, note, RECEIPT]));
    assert_eq!(message.body, "Total $18.00\nA separate note\nTotal $18.00");
    assert!(message.reader_html.is_none());

    let footer = "&".repeat(110_000);
    let plain = format!("Content-Type: text/plain\r\n\r\n{footer}");
    let message = parse(&multipart("mixed", "m", &[RECEIPT, &plain]));
    assert_eq!(message.body, format!("Total $18.00\n{footer}"));
    assert!(message.reader_html.is_none());
}
