use base64::{Engine, engine::general_purpose::STANDARD};
use spoke_model::{Account, Attachment, Draft, Message, Provider};
use spoke_sync::{Error, html_to_text, outgoing, parse_mime};
use std::{sync::mpsc, thread, time::Duration};

const CSV: &[u8] = b"caf\xe9\xff";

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

fn draft() -> Draft {
    Draft {
        account_id: "work".into(),
        subject: "Re: quote".into(),
        to: "pat@example.test".into(),
        body: "Thanks!".into(),
        ..Default::default()
    }
}

fn parent(id: &str, references: &[&str]) -> Message {
    Message {
        account_id: "work".into(),
        internet_id: id.into(),
        references: references.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

fn reply(parent: &Message) -> Message {
    parse_mime(&outgoing(&account(), &draft(), Some(parent), "new@example.test").unwrap()).unwrap()
}

/// Builds a multipart body. Every part starts with its own header.
fn multipart(kind: &str, boundary: &str, parts: &[&str]) -> String {
    let mut out = format!("Content-Type: multipart/{kind}; boundary=\"{boundary}\"\r\n\r\n");
    for part in parts {
        out += &format!("--{boundary}\r\n{part}\r\n");
    }
    out + &format!("--{boundary}--\r\n")
}

fn text(body: &str) -> String {
    format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{body}")
}

fn html(body: &str) -> String {
    format!("Content-Type: text/html; charset=utf-8\r\n\r\n{body}")
}

fn file(name: &str, mime: &str) -> String {
    format!(
        "Content-Type: {mime}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAP8B"
    )
}

fn parse(raw: impl AsRef<[u8]>) -> Message {
    parse_mime(raw.as_ref()).unwrap()
}

fn names(message: &Message) -> Vec<&str> {
    message
        .attachments
        .iter()
        .map(|a| a.name.as_str())
        .collect()
}

fn bytes(attachment: &Attachment) -> Vec<u8> {
    STANDARD.decode(&attachment.data).unwrap()
}

/// Runs on the small stack of a worker thread and fails instead of hanging.
fn bounded<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || send.send(run()))
        .unwrap();
    receive
        .recv_timeout(Duration::from_secs(60))
        .expect("the work should be proportional to the input")
}

#[test]
fn every_text_part_of_a_mixed_message_is_shown() {
    let price = html("<p>Price USD 650</p>");
    for (parts, body) in [
        (
            vec![price.clone(), text("list footer")],
            "Price USD 650\nlist footer",
        ),
        (vec![text("intro"), price.clone()], "intro\nPrice USD 650"),
        (
            vec![
                multipart("alternative", "a", &[&text("plain"), &price]),
                text("list footer"),
            ],
            "plain\nlist footer",
        ),
        (
            vec![
                multipart("alternative", "a", &[&text(" \r\n"), &price]),
                html("<i>footer</i>"),
            ],
            "Price USD 650\nfooter",
        ),
        (
            vec![text("before"), file("p.jpg", "image/jpeg"), text("after")],
            "before\nafter",
        ),
    ] {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        assert_eq!(parse(multipart("mixed", "x", &parts)).body, body);
        // Unknown kinds of multipart are read like mixed.
        assert_eq!(parse(multipart("x-new", "x", &parts)).body, body);
    }
}

#[test]
fn one_alternative_is_shown_and_files_in_the_others_are_kept() {
    let photo = file("p.png", "image/png");
    let related = multipart(
        "related",
        "r",
        &[&html("<b>rich</b><img src=cid:p>"), &photo],
    );
    let message = parse(multipart("alternative", "a", &[&text("plain"), &related]));
    assert_eq!(message.body, "plain");
    assert_eq!(names(&message), ["p.png"]);

    // Apple Mail puts files between two pieces of HTML.
    let pieces = multipart(
        "mixed",
        "m",
        &[
            &html("<p>one"),
            &file("a.pdf", "application/pdf"),
            &html("<p>two"),
        ],
    );
    let message = parse(multipart("alternative", "a", &[&text("plain"), &pieces]));
    assert_eq!(message.body, "plain");
    assert_eq!(names(&message), ["a.pdf"]);
    let message = parse(multipart("alternative", "a", &[&text(""), &pieces]));
    assert_eq!(message.body, "one\ntwo");
    assert_eq!(names(&message), ["a.pdf"]);

    // The last version is the fullest, and an invitation is still a file.
    let invite =
        "Content-Type: text/calendar; method=REQUEST; name=invite.ics\r\n\r\nBEGIN:VCALENDAR";
    let message = parse(multipart(
        "alternative",
        "a",
        &[&html("<p>short"), &html("<p>full"), invite],
    ));
    assert_eq!(message.body, "full");
    assert_eq!(names(&message), ["invite.ics"]);
    assert_eq!(bytes(&message.attachments[0]), b"BEGIN:VCALENDAR");

    // HTML that is too large to convert does not matter if it is not shown.
    let large = html(&"<br>".repeat(100_001));
    let message = parse(multipart("alternative", "a", &[&text("plain"), &large]));
    assert_eq!(message.body, "plain");
}

#[test]
fn named_and_attached_text_stays_a_file() {
    let log = "Content-Type: text/plain; name=log.txt\r\nContent-Disposition: inline\r\n\r\nlog";
    let page = "Content-Type: text/html\r\nContent-Disposition: attachment\r\n\r\n<p>page";
    let nested = multipart("mixed", "n", &[log]);
    let message = parse(multipart(
        "mixed",
        "x",
        &[&text("body"), log, page, &nested],
    ));
    assert_eq!(message.body, "body");
    assert_eq!(names(&message), ["log.txt", "attachment", "log.txt"]);
    assert_eq!(bytes(&message.attachments[1]), b"<p>page");

    // Only the first text of a related group is the message.
    let css = "Content-Type: text/css\r\n\r\np{}";
    let message = parse(multipart(
        "related",
        "x",
        &[css, &html("<p>body"), &html("<p>frame")],
    ));
    assert_eq!(message.body, "body");
    assert_eq!(message.attachments.len(), 2);
    assert_eq!(message.attachments[0].mime, "text/css");
    assert_eq!(bytes(&message.attachments[1]), b"<p>frame");
}

#[test]
fn files_keep_their_exact_bytes_in_every_transfer_encoding() {
    let all: Vec<u8> = (0..=255).collect();
    let lines = b"\n\nunix\nmac\rdos\r\n \t\r\n--xy\r\n--\r\n\r\n".to_vec();
    for data in [CSV.to_vec(), all, lines, vec![]] {
        let quoted: String = data.iter().map(|b| format!("={b:02x}")).collect();
        let quoted = quoted.replace("=61", "=61=\r\n");
        let base64 = STANDARD.encode(&data).replace("AA", "A\r\nA");
        for mime in [
            "text/csv; name=a.csv",
            "text/csv; charset=iso-8859-1; name=a.csv",
            "text/plain; charset=utf-16; name=a.txt",
            "text/html; name=a.html",
            "application/octet-stream",
        ] {
            for (encoding, content) in [
                ("8bit", data.as_slice()),
                ("binary", data.as_slice()),
                ("x-unknown", data.as_slice()),
                ("BASE64 (comment)", base64.as_bytes()),
                ("Quoted-Printable", quoted.as_bytes()),
            ] {
                let head = format!(
                    "Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\n\r\nhi\r\n--x\r\n\
                     Content-Type: {mime}\r\nContent-Transfer-Encoding: {encoding}\r\n\
                     Content-Disposition: attachment\r\n\r\n"
                );
                let raw = [head.as_bytes(), content, b"\r\n--x--\r\n"].concat();
                let message = parse(raw);
                assert_eq!(message.body, "hi");
                assert_eq!(message.attachments.len(), 1);
                let file = &message.attachments[0];
                assert_eq!(bytes(file), data, "{mime} as {encoding}");
                assert!(mime.starts_with(&file.mime));
            }
        }
    }
    assert_eq!(STANDARD.encode(CSV), "Y2Fm6f8=");
}

#[test]
fn attached_multipart_keeps_its_payload_as_one_file() {
    let page = html("<p>inner</p><img src=https://example.invalid/pixel>");
    let image = concat!(
        "Content-Type: image/png\r\nContent-ID: <logo>\r\n",
        "Content-Disposition: inline; filename=logo.png\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\nAP8B"
    );
    let group = multipart("related", "r", &[&page, image]);
    let (_, payload) = group.split_once("\r\n\r\n").unwrap();
    for (name, expected) in [("bundle.bin", "bundle.bin"), ("../..", "attachment")] {
        let part = format!("Content-Disposition: attachment; filename=\"{name}\"\r\n{group}");
        let message = parse(multipart("mixed", "m", &[&text("body"), &part]));
        assert_eq!(message.body, "body");
        assert_eq!(message.remote_images, 0);
        assert_eq!(names(&message), [expected]);
        assert_eq!(message.attachments[0].mime, "application/octet-stream");
        assert_eq!(bytes(&message.attachments[0]), payload.as_bytes());
    }

    let inline = format!("Content-Disposition: inline\r\n{group}");
    let message = parse(multipart("mixed", "m", &[&text("body"), &inline]));
    assert_eq!(message.body, "body\ninner");
    assert_eq!(message.remote_images, 1);
    assert_eq!(names(&message), ["logo.png"]);
    assert_eq!(message.attachments[0].data, "AP8B");
}

#[test]
fn nested_messages_keep_their_source() {
    let inner = multipart(
        "mixed",
        "x",
        &[&text("inner"), &file("deep.bin", "image/png")],
    );
    let inner =
        format!("Subject: =?utf-8?q?inner?=\r\n\tfolded\r\nBcc: a@example.test\r\n{inner}\r\n\r\n");
    let plain = format!("Content-Type: message/rfc822\r\n\r\n{inner}");
    let packed = format!(
        "Content-Type: message/rfc822; name=mail.eml\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
        STANDARD.encode(&inner)
    );
    let digest = multipart("digest", "d", &[&format!("\r\n{inner}")]);
    let raw = multipart("mixed", "outer", &[&text("body"), &plain, &packed, &digest]);
    let message = parse(raw);
    assert_eq!(message.body, "body");
    assert!(message.bcc.is_empty());
    assert_eq!(names(&message), ["attachment", "mail.eml", "attachment"]);
    for file in &message.attachments {
        assert_eq!(file.mime, "message/rfc822");
        assert_eq!(String::from_utf8(bytes(file)).unwrap(), inner);
    }
}

#[test]
fn broken_multiparts_lose_nothing() {
    let head = "Content-Type: multipart/mixed; boundary=x\r\n\r\n";
    for (raw, body, files) in [
        // No closing delimiter, and one that is followed by more parts.
        (
            format!("{head}--x\r\n\r\none\r\n--x\r\n\r\ntwo"),
            "one\ntwo",
            0,
        ),
        (
            format!("{head}--x\r\n\r\none\r\n--x--\r\n--x\r\n\r\ntwo\r\n--x--"),
            "one\ntwo",
            0,
        ),
        // Longer lines are text, but space after a delimiter is allowed.
        (
            format!("{head}--x \t\r\n\r\n--xy\r\n--x-\r\n --x\r\na--x\r\n--x-- \r\nend"),
            "--xy\n--x-\n --x\na--x",
            0,
        ),
        // Unix line endings, and a part without a header.
        (
            format!("{head}--x\none\n--x\n\ntwo\n--x--\n"),
            "one\ntwo",
            0,
        ),
        // A nested group that never ends does not take the parts after it.
        (
            format!(
                "{head}--x\r\nContent-Type: multipart/mixed; boundary=y\r\n\r\n--y\r\n\r\none\r\n--x\r\n{}\r\n--x--",
                file("a.bin", "image/png")
            ),
            "one",
            1,
        ),
        // No blank line after the header of a group or of a part.
        (
            "Content-Type: multipart/mixed; boundary=x\r\n--x\r\nContent-Type: text/plain\r\none\r\n--x--"
                .into(),
            "one",
            0,
        ),
        // Without usable delimiters the source is the only thing to show.
        (format!("{head}one\r\n--y\r\ntwo"), "one\n--y\ntwo", 0),
        (
            "Content-Type: multipart/mixed\r\n\r\n--x\r\none".into(),
            "--x\none",
            0,
        ),
        // Headers that never end, or are followed by text.
        (
            "Subject: a\r\nnot a header\r\n\r\nbody".into(),
            "not a header\n\nbody",
            0,
        ),
        ("just text\r\n\r\nmore".into(), "just text\n\nmore", 0),
        ("Subject: a\r\n\r\n  indented".into(), "  indented", 0),
        ("Subject: a\r\n \r\n\r\nbody".into(), "body", 0),
    ] {
        let message = parse(&raw);
        assert_eq!(message.body, body, "{raw:?}");
        assert_eq!(message.attachments.len(), files, "{raw:?}");
    }
    for raw in ["", "\r\n\r\n", " \t\r\n"] {
        assert_eq!(parse_mime(raw.as_bytes()), Err(Error::Protocol));
    }
}

#[test]
fn damaged_encodings_are_read_as_far_as_possible() {
    for (encoding, content, data) in [
        // A soft break at the very end is not data.
        ("quoted-printable", "abc=\r\n", "abc"),
        ("quoted-printable", "=\r\n", ""),
        ("quoted-printable", "abc=", "abc"),
        ("quoted-printable", "a= \t\r\nb  \r\nc\n", "ab\r\nc\n"),
        ("quoted-printable", "=4x=zz=4", "=4x=zz=4"),
        // Lines that were padded one by one, or followed by a footer.
        ("base64", "Y2E=\r\nYg==\r\nYw==\r\n", "cabc"),
        ("base64", "Y2E=\r\nYg==\r\n\r\nSent from my phone", "cab"),
        // A server split this long line, and the last text has the wrong label.
        (
            "base64",
            "YSBsaW5lIHRoYXQgd2FzIHNwbGl0!\r\n IGJ5IGEgc2VydmVyIG9uIHRoZSB3YXk",
            "a line that was split by a server on the way",
        ),
        (
            "base64",
            "Hello, not base64 = text",
            "Hello, not base64 = text",
        ),
    ] {
        let part = format!(
            "Content-Type: application/x-data\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n{content}"
        );
        let message = parse(multipart("mixed", "x", &[&part]));
        let data: Vec<u8> = data.chars().map(|c| c as u8).collect();
        assert_eq!(bytes(&message.attachments[0]), data, "{content:?}");
    }
}

#[test]
fn text_is_decoded_with_or_without_a_charset() {
    for (kind, body, text) in [
        ("text/plain", &b"caf\xc3\xa9"[..], "café"),
        ("text/plain", b"caf\xe9 \x80", "café €"),
        ("text/plain; charset=us-ascii", b"caf\xc3\xa9", "café"),
        ("text/plain; charset=\"KOI8-R\"", b"\xf0\xf2", "ПР"),
        ("text/plain; charset=nonsense", b"caf\xc3\xa9", "café"),
        ("text/html; charset=iso-8859-1", b"<p>caf\xe9</p>", "café"),
        ("text", b"\xef\xbb\xbfa\r\nb\rc\0", "a\nb\nc"),
    ] {
        let raw = [format!("Content-Type: {kind}\r\n\r\n").as_bytes(), body].concat();
        assert_eq!(parse(raw).body, text, "{kind}");
    }
}

#[test]
fn recipients_include_every_bcc() {
    let message = parse(concat!(
        "From: =?utf-8?q?Zo=C3=AB?= <zoe@example.test>\r\n",
        "To: \"Smith, Pat\" <pat@example.test>, lee@example.test (Lee, too)\r\n",
        "Cc: Team: a@example.test, b@example.test;\r\n",
        "bcc: one@example.test,\r\n\ttwo@example.test\r\n",
        "Bcc : Three <three@example.test>\r\n",
        "X-Bcc: other@example.test\r\n\r\nbody"
    ));
    assert_eq!(message.sender_name, "Zoë");
    assert_eq!(message.to, ["pat@example.test", "lee@example.test"]);
    assert_eq!(message.cc, ["a@example.test", "b@example.test"]);
    assert_eq!(
        message.bcc,
        ["one@example.test", "two@example.test", "three@example.test"]
    );

    let mut d = draft();
    d.bcc = "Audit <audit@example.test>; ops@example.test".into();
    let sent = parse(outgoing(&account(), &d, None, "new@example.test").unwrap());
    assert_eq!(sent.bcc, ["audit@example.test", "ops@example.test"]);

    // A long list or a very long name does not lose anyone.
    let list: String = (0..5000)
        .map(|i| format!("P <p{i}@example.test>,\r\n "))
        .collect();
    let name = "=?x?q?".repeat(400);
    let raw = format!("To: {list}last@example.test\r\nBcc: {name} , end@example.test\r\n\r\nbody");
    let message = bounded(move || parse(raw));
    assert_eq!(message.to.len(), 5001);
    assert_eq!(message.bcc, ["end@example.test"]);
}

#[test]
fn header_text_cannot_add_lines_or_hide_its_direction() {
    let message = parse(concat!(
        "From: =?utf-8?q?Pat=0D=0ABcc=3A_x=40example.test?= <pat@example.test>\r\n",
        "Subject: =?utf-8?q?One=0D=0ATwo=E2=80=A8Three=E2=80=AEFour=00?=\r\n",
        "Message-ID: <long.\r\n id@example.test>\r\n",
        "To: pat@ex\u{202e}ample.test, <lee@example\x01.test>\r\n",
        "References: <a@example.test>\r\n\t<b\x01@example.test> <c\u{2028}@example.test>\r\n",
        "Content-Type: application/x-data; name*=utf-8''..%2Fa%0D%0Ab%22%E2%80%AEc\r\n\r\nx"
    ));
    assert_eq!(message.sender_name, "Pat  Bcc: x@example.test");
    assert_eq!(message.subject, "One  Two ThreeFour ");
    // An address is never changed into another one that works.
    assert_eq!(message.to, ["pat@ex ample.test", "lee@example .test"]);
    assert_eq!(message.internet_id, "long.id@example.test");
    assert_eq!(
        message.references,
        ["a@example.test", "b@example.test", "c@example.test"]
    );
    assert_eq!(message.attachments[0].name, "..abc");

    // A subject that grows when decoded can still be sent back.
    let raw = format!(
        "Subject: =?windows-1251?q?{}?=\r\n\r\nx",
        "\u{e6}".repeat(8000)
    );
    let mut d = draft();
    d.subject = format!("Re: {}", parse(raw).subject);
    assert!(outgoing(&account(), &d, None, "new@example.test").is_ok());
}

#[test]
fn forms_keep_their_visible_text() {
    assert_eq!(
        html_to_text("<form><p>Invoice due</p></form>"),
        "Invoice due"
    );
    let form = concat!(
        "<form action=https://track.invalid><fieldset><legend>Order</legend>",
        "<label>Name</label><input value='Pat &amp; Lee'><input type=hidden value=token>",
        "<input type=PASSWORD value=secret><input type=checkbox value=on>",
        "<select><option>Small<option selected>Large</select>",
        "<textarea>\n1 &lt; 2\n<b>x</b></textarea>",
        "<button>Pay</button><input type=submit value=Send></fieldset></form>"
    );
    assert_eq!(
        html_to_text(form),
        "Order\nName Pat & Lee\nSmall\nLarge\n1 < 2\n<b>x</b> Pay Send"
    );
}

#[test]
fn links_show_where_they_lead() {
    for (html, text) in [
        (
            "<a href='https://example.test/reset'>Reset</a>.",
            "Reset <https://example.test/reset>.",
        ),
        (
            "<A HREF=https://a.test/?x=1&amp;y=2&copy=3>One</A><a href=http://b.test>Two</a>",
            "One <https://a.test/?x=1&y=2&copy=3> Two <http://b.test/>",
        ),
        // The address is not repeated, but a false one is exposed.
        (
            "<a href='https://example.test/'>https://example.test</a>",
            "https://example.test",
        ),
        (
            "<a href='https://evil.test/'>https://bank.test</a>",
            "https://bank.test <https://evil.test/>",
        ),
        (
            "<a href='https://bank.test:x@evil.test/'>Bank</a>",
            "Bank <https://evil.test/>",
        ),
        (
            "<a href='https://b\u{430}nk.test/\u{202e}\u{a0}>'>Bank</a>",
            "Bank <https://xn--bnk-6cd.test/%E2%80%AE%C2%A0%3E>",
        ),
        (
            "<a href='mailto:pat@example.test'>pat@example.test</a> <a href='mailto:pat@example.test'>Pat</a>",
            "pat@example.test Pat <mailto:pat@example.test>",
        ),
        (
            "<a href='tel:+15550100'>+1 (555) 01-00</a> <a href='tel:+15550100'>Call</a>",
            "+1 (555) 01-00 Call <tel:+15550100>",
        ),
        // Pictures use their description, and never a line that starts with `<`.
        (
            "<a href='https://a.test/'><img src='https://track.invalid' alt='Shoes'></a>",
            "Shoes <https://a.test/>",
        ),
        (
            "New<a href='https://a.test/'><img alt=Shoes></a>",
            "New Shoes <https://a.test/>",
        ),
        ("<a href='https://a.test/'><img></a>.", "https://a.test/ ."),
        (
            "<a href='https://a.test/' title='Pay now'>&nbsp;</a>",
            "Pay now <https://a.test/>",
        ),
        ("<a href='https://a.test/'> </a>text", "text"),
        (
            "<a href='https://a.test/'><table><tr><td>Button</td></tr></table></a>end",
            "Button <https://a.test/>\nend",
        ),
        (
            "<table><tr><td><a href='https://a.test/'>open<td>next</table>",
            "open <https://a.test/>\nnext",
        ),
        (
            "<a href='https://a.test/'>one<a href='https://b.test/'>two",
            "one <https://a.test/> two <https://b.test/>",
        ),
    ] {
        assert_eq!(html_to_text(html), text, "{html}");
    }
    for href in [
        "javascript:alert(1)",
        " JaVa\n\tScRiPt:alert(1)",
        "&#106;avascript:alert(1)",
        "data:text/html,x",
        "vbscript:x",
        "file:///etc/passwd",
        "cid:part",
        "//example.test/x",
        "/relative",
        "#top",
        "https://",
        "mailto:",
        "",
    ] {
        assert_eq!(
            html_to_text(&format!("<a href=\"{href}\">x</a>")),
            "x",
            "{href}"
        );
    }
    let long = format!("<a href='https://a.test/{}'>x</a>", "a".repeat(9000));
    assert_eq!(html_to_text(&long), "x");
}

#[test]
fn hidden_content_and_code_are_left_out() {
    for html in [
        "<p hidden>bad<p>ok",
        "<div aria-hidden=TRUE>bad<b></div>ok",
        "<div style='color:red; DISPLAY : none'>bad</div>ok",
        "<div style='display:none!important;display:block'>bad</div>ok",
        "<span style='visibility:hidden'>bad</span>ok",
        "<div><span hidden>bad</div>ok",
        "<ul><li hidden>bad<li>ok",
        "<table><tr hidden><td>bad<tr><td>ok",
        "<b hidden><p>bad</b>ok",
        "<a hidden href=https://bad.test>bad</a>ok",
        "<script>if(a<b)bad()</SCRIPT x>ok",
        "<script>bad</scripts>bad</script/>ok",
        "<script><!-- '<script>bad</script>' bad --></script>ok",
        "<style>p>a{content:'</p>bad'}</style>ok",
        "<title><b>bad</title>ok",
        "<iframe src=//bad><p>bad</iframe>ok",
        "<template><table><td>bad</template>ok",
        "<svg><style/><script>bad</script><text>bad</text></svg>ok",
        "<svg><title>bad<p>ok",
        "<!-- bad > bad -->ok",
        "<!-- bad --!>ok",
        "<!--[if mso]><p>bad<![endif]-->ok",
        "<![if !mso]>ok<![endif]>",
        "<?xml bad='1'?>ok",
        "<p title='>bad' onclick=\"bad('>')\">ok",
        "<datalist><option>bad</datalist>ok",
        "ok<script>bad",
        "ok<!-- bad",
        "ok<a href='bad>bad",
    ] {
        assert_eq!(html_to_text(html), "ok", "{html}");
    }
    // A later rule can show the element again, and stray end tags change nothing.
    for html in [
        "<div style='display:none;display:block'>ok</div>",
        "</div></p></table>ok</b>",
        "<svg/>ok",
        "<noscript>ok</noscript>",
        "<object data=//bad>ok</object>",
    ] {
        assert_eq!(html_to_text(html), "ok", "{html}");
    }
}

#[test]
fn html_text_keeps_its_lines_and_characters() {
    for (html, text) in [
        ("a<br>b<br><br>c<br><br><br>d", "a\nb\n\nc\n\nd"),
        ("<div>a<br></div><div><br></div>b", "a\n\nb"),
        ("<ul><li>a<li>b<ul><li>c</ul></ul>d", "a\nb\nc\nd"),
        ("<table><tr><td>a<td>b<tr><th>c</table>d", "a\nb\nc\nd"),
        ("<object><p>a</object>b", "a\nb"),
        ("a <b> b </b> c", "a b c"),
        (
            "<pre>\none\r\n  two\n\nthree\n</pre>four",
            "one\n  two\n\nthree\nfour",
        ),
        ("a < b > c &lt;d&gt;", "a < b > c <d>"),
        (
            "&amp;lt; &eacute;&#233;&#xE9;&#128; &nosuch; &",
            "&lt; ééé€ &nosuch; &",
        ),
        ("&#0;&#xD800;&#99999999999;", "\u{fffd}\u{fffd}\u{fffd}"),
        ("a\u{200b}b\u{202e}c\u{0}\u{1b}d&shy;e", "abcde"),
        ("👩\u{200d}💻 &zwnj;&nbsp;&zwnj; x", "👩\u{200d}💻 x"),
        ("<xmp><b>&amp;</xmp>", "<b>&amp;"),
    ] {
        assert_eq!(html_to_text(html), text, "{html}");
    }
}

#[test]
fn malformed_html_cannot_grow_or_stall() {
    // An HTML parser copies open styles and links into every block that follows.
    for (tags, count) in [
        ("<b><i><u><p>x</b>", 3000),
        ("<b><div></b></i>x", 3000),
        ("<table><b><tr><i>x", 3000),
        ("<font a=1><font a=2><p>x", 3000),
        ("<div><svg><p>x</table>", 3000),
        ("<!--<!-- x", 10_000),
        ("<script <style x", 10_000),
        ("<x a=1 a='2' \"", 10_000),
        ("</x </y> &x", 10_000),
        ("<", 50_000),
        ("&#", 50_000),
    ] {
        let html = tags.repeat(count);
        let size = html.len();
        let text = bounded(move || html_to_text(&html));
        assert!(text.len() <= size, "{tags} grew to {}", text.len());
    }
    // Links are written once and only next to their text.
    let links = "<table><a href=https://a.test><b>x".repeat(3000);
    let text = bounded(move || html_to_text(&links));
    assert_eq!(text.matches("<https://a.test/>").count(), 3000);

    let attributes: String = (0..30_000).map(|i| format!(" a{i}=b")).collect();
    let tag = format!("<p{attributes}>text</p>");
    assert_eq!(bounded(move || html_to_text(&tag)), "text");

    let deep = "<div>".repeat(20_000) + "text" + &"</div>".repeat(20_000);
    assert_eq!(bounded(move || html_to_text(&deep)), "text");

    for large in ["<br>".repeat(100_001), "x".repeat(4 * 1024 * 1024 + 1)] {
        assert_eq!(html_to_text(&large), "HTML message too large to display");
        assert_eq!(parse_mime(html(&large).as_bytes()), Err(Error::TooLarge));
        // The same page as a file is never converted.
        let page = format!("Content-Disposition: attachment\r\n{}", html(&large));
        assert_eq!(parse(page).attachments.len(), 1);
    }
}

#[test]
fn hostile_messages_stay_bounded() {
    // Each of these repeated work over the rest of the message or ran out of stack.
    let nested = "Content-Type: message/rfc822\r\n\r\n".repeat(50_000);
    let source = nested["Content-Type: message/rfc822\r\n\r\n".len()..].to_owned();
    let message = bounded(move || parse(nested));
    assert_eq!(bytes(&message.attachments[0]), source.into_bytes());

    let deep: String = (0..5000)
        .map(|i| format!("Content-Type: multipart/mixed; boundary=b{i}\r\n\r\n--b{i}\r\n"))
        .collect();
    let message = bounded(move || parse(deep));
    assert_eq!(message.attachments.len(), 1);
    assert!(bytes(&message.attachments[0]).starts_with(b"--b32\r\n"));

    let open = "Content-Type: multipart/mixed; boundary=y\r\n\r\nz";
    let message = bounded(move || parse(multipart("mixed", "x", &vec![open; 1000])));
    assert_eq!(message.body.lines().count(), 1000);

    let word = "=?AB?q?x ".repeat(20_000);
    let raw = format!("Subject: {word}\r\nFrom: {word}\r\nTo: {word}\r\n\r\nbody");
    assert_eq!(bounded(move || parse(raw)).body, "body");

    let parameters: String = (0..20_000).map(|i| format!("; a{i}*=''b")).collect();
    let raw = format!("Content-Type: text/plain{parameters}\r\n\r\nbody");
    assert_eq!(bounded(move || parse(raw)).body, "body");

    let parts = "Content-Type: multipart/mixed; boundary=x\r\n\r\n".to_owned();
    let empty = parts.clone() + &"--x\r\n".repeat(50_000);
    assert_eq!(
        bounded(move || parse_mime(empty.as_bytes())),
        Err(Error::TooLarge)
    );
    let files = |n| parts.clone() + &"--x\r\nContent-Type: image/png\r\n\r\n".repeat(n);
    assert_eq!(parse(files(512)).attachments.len(), 512);
    assert_eq!(parse_mime(files(513).as_bytes()), Err(Error::TooLarge));
    assert_eq!(
        parse_mime(&vec![b'a'; 36 * 1024 * 1024 + 1]),
        Err(Error::TooLarge)
    );
}

#[test]
fn replies_work_when_the_thread_is_incomplete() {
    for id in [
        "",
        "noat",
        "@example.test",
        "bad id@example.test",
        "<a@b>c",
        "\u{e9}@example.test",
    ] {
        let sent = reply(&parent(id, &["first@example.test", id]));
        assert_eq!(sent.in_reply_to, "", "{id:?}");
        assert_eq!(sent.references, ["first@example.test"], "{id:?}");
        let sent = reply(&parent(id, &[]));
        assert!(sent.references.is_empty(), "{id:?}");
    }
    // Real IDs outside the strict grammar still link the reply.
    for id in [
        "x@[192.0.2.1]",
        "a:b@example.test",
        "a@b@example.test",
        "\"a,b\"@example.test",
    ] {
        let sent = reply(&parent(id, &["bad id", "first@example.test"]));
        assert_eq!(sent.in_reply_to, id);
        assert_eq!(sent.references, ["first@example.test", id]);
    }
    let mut earlier = parent("last@example.test", &["bad"]);
    earlier.in_reply_to = "first@example.test".into();
    assert_eq!(
        reply(&earlier).references,
        ["first@example.test", "last@example.test"]
    );

    let long: Vec<String> = (0..900).map(|i| format!("{i:040}@example.test")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let sent = reply(&parent("last@example.test", &long));
    assert_eq!(sent.in_reply_to, "last@example.test");
    assert_eq!(sent.references[0], long[0]);
    let newest = &sent.references[1..sent.references.len() - 1];
    assert_eq!(sent.references.last().unwrap(), "last@example.test");
    assert!(
        newest.len() > 200
            && long.ends_with(&newest.iter().map(String::as_str).collect::<Vec<_>>())
    );
    assert!(sent.references.iter().map(String::len).sum::<usize>() < 17_000);
}

#[test]
fn replies_cannot_add_header_fields() {
    for bad in [
        "a@b.test\r\nBcc: x@example.test",
        "a@b.test\n",
        "a\0@b.test",
        "a@b\u{2028}.test",
    ] {
        let mut in_reply_to = parent("a@example.test", &[]);
        in_reply_to.in_reply_to = bad.into();
        for p in [
            parent(bad, &[]),
            parent("a@example.test", &[bad]),
            in_reply_to,
        ] {
            assert_eq!(
                outgoing(&account(), &draft(), Some(&p), "new@example.test"),
                Err(Error::Invalid)
            );
        }
        // IDs we generate and our own address follow the strict grammar.
        assert_eq!(
            outgoing(&account(), &draft(), None, bad),
            Err(Error::Invalid)
        );
        let mut sender = account();
        sender.email = bad.into();
        assert_eq!(
            outgoing(&sender, &draft(), None, "new@example.test"),
            Err(Error::Invalid)
        );
    }
    for id in [
        "",
        "noat",
        "x@[192.0.2.1]",
        "a:b@example.test",
        "a@b@example.test",
    ] {
        assert_eq!(
            outgoing(&account(), &draft(), None, id),
            Err(Error::Invalid),
            "{id}"
        );
    }
}

#[test]
fn sent_files_arrive_unchanged() {
    let message = b"Subject: inner\r\n\r\nline\r\n--x\r\n".to_vec();
    let latin = b"Subject: caf\xe9\r\n\r\nline\r\n".to_vec();
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("text/csv", CSV.to_vec()),
        (
            "text/plain",
            b"nul \0 mac \r unix \n dos \r\n  \r\n.\r\nFrom x".to_vec(),
        ),
        ("text/html", (0..=255).cycle().take(5000).collect()),
        ("image/png", vec![]),
        ("message/rfc822", message.clone()),
        ("message/rfc822", latin),
        (
            "message/rfc822",
            [message.as_slice(), &[b'a'; 1200]].concat(),
        ),
    ];
    let mut d = draft();
    d.body = "one\r\ntwo\rthree\nfour \0é".into();
    d.attachments = files
        .iter()
        .enumerate()
        .map(|(i, (mime, data))| Attachment {
            name: format!("{i} – file.bin"),
            mime: mime.to_string(),
            data: STANDARD.encode(data),
        })
        .collect();
    let raw = outgoing(&account(), &d, None, "new@example.test").unwrap();
    // The wire format is short ASCII lines, so no server has to change it.
    assert!(raw.is_ascii() && !raw.contains(&0));
    let wire = String::from_utf8(raw.clone()).unwrap();
    for line in wire.split_inclusive('\n') {
        let line = line.strip_suffix("\r\n").unwrap();
        assert!(line.len() <= 998 && !line.contains('\r'));
    }
    // A nested message is only encoded if it has to be.
    assert!(wire.contains("\r\n\r\nSubject: inner\r\n\r\nline\r\n--x\r\n\r\n"));

    let received = parse(&raw);
    assert_eq!(received.body.trim_end(), "one\ntwo\nthree\nfour é");
    assert_eq!(received.attachments, d.attachments);
}

#[test]
fn any_received_file_can_be_forwarded() {
    let types = [
        "message/rfc822",
        "text/csv; charset=x",
        "bad type/x",
        "image",
        "é/é",
        "",
    ];
    let parts: Vec<String> = types
        .iter()
        .map(|mime| {
            format!(
                "Content-Type: {mime}\r\nContent-Disposition: attachment; filename=\"a\\\"/:\u{202e}b\"\r\n\r\nx"
            )
        })
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let received = parse(multipart("mixed", "x", &parts));
    assert_eq!(received.attachments.len(), types.len());
    assert_eq!(names(&received), vec!["ab"; types.len()]);
    let mut d = draft();
    d.attachments = received.attachments.clone();
    let raw = outgoing(&account(), &d, None, "new@example.test").unwrap();
    assert_eq!(parse(&raw).attachments, received.attachments);
}
