use spoke_model::{BodyRun, MAX_BODY_RUNS, Message};
use spoke_sync::{html_to_text, parse_mime};

fn html(source: &str) -> Message {
    let raw = format!("Content-Type: text/html; charset=utf-8\r\n\r\n{source}");
    let message = parse_mime(raw.as_bytes()).unwrap();
    assert_eq!(message.body, html_to_text(source));
    message
}

fn run(start: u32, length: u32, style: u8) -> BodyRun {
    BodyRun {
        start,
        length,
        style,
    }
}

#[test]
fn native_offsets_follow_decoded_text_and_combined_styles() {
    let message = html("A🦀 <b> B<em>&eacute;&#x1F44B;</em> D</b>!");
    assert_eq!(message.body, "A🦀 Bé👋 D!");
    assert_eq!(
        message.body_runs,
        [run(4, 1, 1), run(5, 3, 3), run(9, 1, 1)]
    );

    let message =
        html("<blockquote><h3>©<i>标题</i></h3><code>let <strong>x</strong></code></blockquote>");
    assert_eq!(message.body, "©标题\nlet x");
    assert_eq!(
        message.body_runs,
        [run(0, 1, 24), run(1, 2, 26), run(4, 3, 20), run(8, 1, 21)]
    );
}

#[test]
fn trimming_and_implicit_closures_preserve_exact_ranges() {
    let message = html("<pre>\n \t 👋\r\n  x  </pre>");
    assert_eq!(message.body, "👋\n  x");
    assert_eq!(message.body_runs, [run(0, 6, 4)]);

    let message = html("<b><div>a</b>b</div><em>c<span> d</span></em>");
    assert_eq!(message.body, "ab\nc d");
    assert_eq!(message.body_runs, [run(0, 1, 1), run(3, 3, 2)]);
}

#[test]
fn only_visible_tags_add_styles_and_destinations_remain_plain_text() {
    let message = html(concat!(
        "<style>span{font-weight:bold}</style><script>bad()</script>",
        "<span style='font-style:italic;background:url(https://hidden.invalid);--extra:private'>ok</span>",
        "<div hidden><b>secret</b><img src=https://pixel.invalid/id></div><br>",
        "<a href='https://example.test' onclick='bad()'><b>go</b></a>",
        "<code> 👋</code>",
    ));
    let before = "ok\ngo <https://example.test/> ";
    assert_eq!(message.body, format!("{before}👋"));
    assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
    assert_eq!(
        message.body_runs,
        [run(3, 2, 1), run(before.len() as u32, 2, 4)]
    );
    let wire = serde_json::to_value(&message).unwrap();
    assert_eq!(
        wire["bodyRuns"][0],
        serde_json::json!({"start":3,"length":2,"style":1})
    );
    // The reader can use normalized italics. Neither the canonical text nor
    // the separate fragment should inherit arbitrary sender CSS.
    assert!(
        wire["readerHtml"]
            .as_str()
            .unwrap()
            .starts_with(r#"<span style="font-style:italic;">ok</span>"#)
    );
    assert!(!message.body.contains("font-style"));
    for private in [
        "pixel.invalid",
        "hidden.invalid",
        "--extra",
        "private",
        "secret",
        "bad()",
        "onclick",
    ] {
        assert!(!wire.to_string().contains(private));
    }
}

#[test]
fn plain_alternative_suppresses_styles_but_preserves_image_counts() {
    let message = parse_mime(
        concat!(
            "Content-Type: multipart/alternative; boundary=A\r\n\r\n",
            "--A\r\nContent-Type: text/html\r\n\r\n<b>other</b><img src=//pixel.invalid/open>\r\n",
            "--A\r\nContent-Type: text/plain\r\n\r\n<b>literal</b>\r\n--A--\r\n",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(message.body, "<b>literal</b>");
    assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
    assert!(message.body_runs.is_empty());
    let wire = serde_json::to_value(&message).unwrap();
    assert!(wire.get("bodyRuns").is_none());
    assert_eq!(serde_json::from_value::<Message>(wire).unwrap(), message);
}

fn mixed(first: &str, last: &str) -> Message {
    let raw = format!(
        concat!(
            "Content-Type: multipart/mixed; boundary=M\r\n\r\n",
            "--M\r\nContent-Type: text/html\r\n\r\n{}\r\n",
            "--M\r\nContent-Type: text/html\r\n\r\n<b hidden>hidden</b>\r\n",
            "--M\r\nContent-Type: text/plain\r\n\r\n🦀\r\n",
            "--M\r\nContent-Type: text/html\r\n\r\n{}\r\n--M--\r\n",
        ),
        first, last
    );
    parse_mime(raw.as_bytes()).unwrap()
}

#[test]
fn mixed_parts_count_visible_separators_and_plain_text() {
    let message = mixed("<i>👋</i>", "<strong>é</strong>");
    assert_eq!(message.body, "👋\n🦀\né");
    assert_eq!(message.body_runs, [run(0, 2, 2), run(6, 1, 1)]);
}

#[test]
fn excessive_formatting_falls_back_to_the_whole_unstyled_body() {
    let full = "<b>x</b>.".repeat(MAX_BODY_RUNS);
    let plain = "x.".repeat(MAX_BODY_RUNS);
    assert_eq!(html(&full).body_runs.len(), MAX_BODY_RUNS);
    for message in [
        mixed(&full, "<i>end</i>"),
        mixed(&format!("{full}<b>!</b>"), "<i>end</i>"),
    ] {
        assert!(message.body_runs.is_empty());
        assert!(message.body.starts_with(&plain));
        assert!(message.body.ends_with("\n🦀\nend"));
    }
}
