use spoke_model::{ImageSource, Message};
use spoke_sync::parse_mime;

fn parse(raw: &str) -> Message {
    let message = parse_mime(raw.as_bytes()).unwrap();
    assert_eq!(message.html_version, Some(spoke_model::READER_HTML_VERSION));
    message
}

fn html(body: &str) -> String {
    format!("Content-Type: text/html; charset=utf-8\r\n\r\n{body}")
}

fn group(kind: &str, boundary: &str, parts: &[&str]) -> String {
    let mut raw = format!("Content-Type: multipart/{kind}; boundary={boundary}\r\n\r\n");
    for part in parts {
        raw.push_str(&format!("--{boundary}\r\n{part}\r\n"));
    }
    format!("{raw}--{boundary}--\r\n")
}

const PLAIN: &str = "Content-Type: text/plain\r\n\r\nOpen in browser.";

#[test]
fn receipt_preserves_nested_tables_and_logo_beside_a_poor_plain_alternative() {
    let page = html(concat!(
        "<html><body><table bgcolor='#F5F5F5'><tr><td align=center>",
        "<img src=cid:logo width=240 style='width:120px;height:32px' alt='Studio &amp; Co'>",
        "<h2 style='color:#123456;font-size:24px'>Order confirmed</h2>",
        "<table><thead><tr><th>Item<th>Qty<th>Price</thead><tbody>",
        "<tr><td>Green tea<td align=right>2<td>$18.00",
        "<tr><td colspan=2 style='font-weight:700;padding:8px 12px'>Total<td>$18.00",
        "</tbody></table></td></tr></table></body></html>",
    ));
    let related = group(
        "related",
        "r",
        &[
            &page,
            "Content-Type: image/png\r\nContent-ID: <logo>\r\nContent-Disposition: inline\r\n\r\nPNG",
        ],
    );
    let message = parse(&group("alternative", "a", &[PLAIN, &related]));
    assert_eq!(message.body, "Open in browser.");
    assert!(message.body_runs.is_empty());
    assert_eq!(message.body_images.len(), 1);
    assert_eq!(message.body_images[0].source, ImageSource::Attachment(0));
    let fragment = message.reader_html.unwrap();
    assert_eq!(fragment.matches("<table").count(), 2);
    assert_eq!(fragment.matches("</table>").count(), 2);
    for part in [
        r##"<table style="background-color:#f5f5f5;"><tr><td style="text-align:center;">"##,
        r#"<img src="spoke-image://local/0" alt="Studio &amp; Co" width="120" height="32">"#,
        r##"<h2 style="color:#123456;font-size:24px;">Order confirmed</h2>"##,
        "<thead><tr><th>Item</th><th>Qty</th><th>Price</th></tr></thead>",
        r#"<td>Green tea</td><td style="text-align:right;">2</td><td>$18.00</td>"#,
        r#"<td colspan="2" style="font-weight:700;padding:8px 12px;">Total</td>"#,
    ] {
        assert!(fragment.contains(part), "{fragment}");
    }
}

#[test]
fn html_only_receipt_keeps_raised_digits_distinct_in_the_plain_body() {
    let message = parse(&html(concat!(
        "<p>🫖 Tea $19<sup><b>&#57;9</b></sup> x 2</p>",
        "<p>H<sub>2</sub>O, 3m<sup>2</sup> and No. 1999</p>",
        "<a href='https://shop.example/1999'>Tax $2<sup>05</sup></a>",
    )));
    assert!(
        message.body.contains("🫖 Tea $19⁹⁹ x 2"),
        "{}",
        message.body
    );
    assert!(message.body.contains("H₂O, 3m² and No. 1999"));
    assert!(message.body.contains("Tax $2⁰⁵"));
    assert_eq!(message.html_targets, ["https://shop.example/1999"]);
    let bold = message
        .body_runs
        .iter()
        .find(|run| run.style & 1 != 0)
        .unwrap();
    assert_eq!(bold.start as usize, "🫖 Tea $19".encode_utf16().count());
    assert_eq!(bold.length, 2);
    assert!(
        message
            .reader_html
            .unwrap()
            .contains("$19<sup><b>99</b></sup>")
    );
}

#[test]
fn a_plain_alternative_keeps_the_senders_written_price() {
    let message = parse(&group(
        "alternative",
        "choices",
        &[
            "Content-Type: text/plain; charset=utf-8\r\n\r\nTea $19.99",
            &html("<p>Tea $19<sup>99</sup></p>"),
        ],
    ));
    assert_eq!(message.body, "Tea $19.99");
    assert!(message.reader_html.unwrap().contains("$19<sup>99</sup>"));
}

#[test]
fn receipt_rows_are_implied_inside_the_nearest_table() {
    let message = parse(&html(concat!(
        "<table><tr><td><table><td>",
        r#"<img src="https://cdn.example.org/blue.jpg" width="60" alt="Blue mug">"#,
        r#"</td><td>Blue mug</td><td align="right">$18</td></table></td></tr>"#,
        "<tr><td>Total</td><td>$18</td></tr></table>",
    )));
    assert_eq!(message.body, "Blue mug\n$18\nTotal\n$18");
    assert_eq!(message.body_images.len(), 1);
    assert_eq!(
        message.body_images[0].source,
        ImageSource::Remote("https://cdn.example.org/blue.jpg".into())
    );
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            "<table><tr><td><table><tr><td>",
            r#"<img src="spoke-image://local/0" alt="Blue mug" width="60">"#,
            r#"</td><td>Blue mug</td><td style="text-align:right;">$18</td></tr></table></td></tr>"#,
            "<tr><td>Total</td><td>$18</td></tr></table>",
        )
    );
}

#[test]
fn receipt_rows_close_at_explicit_rows_and_group_boundaries() {
    let message = parse(&html(concat!(
        "<table><thead><th>Item<th>Price<tbody>",
        "<td><a href='https://shop.example.test/mug'>Mug<td>$18",
        "<tr><td>Shipping<td>$2</tbody><tfoot><th>Total<td>$20</table>",
    )));
    assert_eq!(message.html_targets, ["https://shop.example.test/mug"]);
    assert_eq!(
        message.body,
        "Item\nPrice\nMug <https://shop.example.test/mug>\n$18\nShipping\n$2\nTotal\n$20"
    );
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            "<table><thead><tr><th>Item</th><th>Price</th></tr></thead><tbody>",
            r#"<tr><td><a data-spoke-link="0">Mug</a></td><td>$18</td></tr>"#,
            "<tr><td>Shipping</td><td>$2</td></tr></tbody>",
            "<tfoot><tr><th>Total</th><td>$20</td></tr></tfoot></table>",
        )
    );
}

#[test]
fn receipt_rows_preserve_explicit_markup_and_ignore_stray_cells() {
    let table = "<table><tbody><tr><th>Total</th><td>$18</td></tr></tbody></table>";
    let message = parse(&html(&format!("<td>Order</td>{table}")));
    assert_eq!(message.reader_html.unwrap(), format!("Order{table}"));
    assert_eq!(message.body, "Order\nTotal\n$18");
}

#[test]
fn receipt_rows_skip_hidden_cells_and_keep_misplaced_wrappers_out_of_row_repair() {
    let message = parse(&html(concat!(
        "<table><td style='display:none'>Hidden preview</td>",
        "<tr><td>Blue mug</td><td>$18</td></tr></table>",
    )));
    assert_eq!(
        message.reader_html.as_deref(),
        Some("<table><tr><td>Blue mug</td><td>$18</td></tr></table>")
    );
    let wrapped = parse(&html(concat!(
        "<table><font color='#333333'><td>Blue mug</td><td>$18</td></font></table>",
        "<a href='https://shop.example.org/order'>Review order</a>",
    )));
    let fragment = wrapped.reader_html.unwrap();
    assert!(fragment.contains("Blue mug") && fragment.contains("$18"));
    assert!(fragment.ends_with(r#"<a data-spoke-link="0">Review order</a>"#));
    assert_eq!(wrapped.html_targets, ["https://shop.example.org/order"]);
}

#[test]
fn receipt_rows_keep_thin_rules_between_totals_without_unhiding_other_content() {
    let message = parse(&html(concat!(
        "<p>Items</p><hr height='1'><p>Tax</p><hr style='height:1px'>",
        "<p>Total</p><hr style='display:none;height:1px'>",
        "<hr style='height:1px;opacity:0'><hr width='1'>",
        "<div hidden><hr height='1'></div>",
        "<img src='https://cdn.example.org/dot' height='1'>",
    )));
    assert_eq!(
        message.reader_html.as_deref(),
        Some("<p>Items</p><hr><p>Tax</p><hr><p>Total</p>")
    );
    assert_eq!(message.suspected_trackers, 1);
    assert!(message.body_images.is_empty());
}

#[test]
fn receipt_rows_count_toward_depth_and_output_limits() {
    let nested = |depth| {
        parse(&html(&format!(
            "{}<table><td>Tea</table>",
            "<div>".repeat(depth)
        )))
    };
    assert!(nested(61).reader_html.is_some());
    let deep = nested(62);
    assert!(deep.reader_html.is_none());
    assert_eq!(deep.body, "Tea");

    let text = "x".repeat(512 * 1024 - "<table><td></td></table>".len());
    let large = parse(&html(&format!("<table><td>{text}</table>")));
    assert!(large.reader_html.is_none());
    assert_eq!(large.body, text);
}

#[test]
fn block_styled_labels_keep_their_lines_in_both_copies_of_a_receipt() {
    let receipt = parse(&html(concat!(
        "<table><tr><td>",
        "<a href='https://shop.example/p/1' style='display:block'>Linen Shirt</a>",
        "<span style='Display: BLOCK !important;display:inline'>Size M, Qty 1</span>",
        "<span style='display:/**/block'><b>$48.00</b></span>",
        "</td><td>Refunded</td></tr></table>",
    )));
    assert_eq!(
        receipt.body,
        "Linen Shirt <https://shop.example/p/1>\nSize M, Qty 1\n$48.00\nRefunded"
    );
    assert_eq!(receipt.html_targets, ["https://shop.example/p/1"]);
    assert_eq!(
        receipt.reader_html.unwrap(),
        concat!(
            r#"<table><tr><td><a data-spoke-link="0">Linen Shirt</a><br>"#,
            "<span>Size M, Qty 1</span><br><span><b>$48.00</b></span>",
            "</td><td>Refunded</td></tr></table>",
        )
    );
}

#[test]
fn block_styled_text_keeps_explicit_breaks_without_extra_blank_lines() {
    let receipt = parse(&html("Price</br>$48</br style='display:none'>Paid"));
    assert_eq!(receipt.body, "Price\n$48\nPaid");
    assert_eq!(receipt.reader_html.as_deref(), Some("Price<br>$48<br>Paid"));
    let receipt = parse(&html(concat!(
        "<span style='display:block'>Receipt</span><br>",
        "<span style='display:block'>Notebook</span><br><br>",
        "<span style='display:block'>Total</span>$48.00",
    )));
    assert_eq!(receipt.body, "Receipt\nNotebook\n\nTotal\n$48.00");
    assert_eq!(
        receipt.reader_html.unwrap(),
        "<span>Receipt</span><br><span>Notebook</span><br><br><span>Total</span><br>$48.00"
    );
}

#[test]
fn block_styled_labels_keep_boundaries_when_a_wrapper_is_stripped() {
    for tag in ["form", "aside", "body", "td"] {
        let plain = parse(&html(&format!("Notebook<{tag}>$48</{tag}>Paid")));
        assert_eq!(plain.body, "Notebook\n$48\nPaid", "{tag}");
        assert_eq!(
            plain.reader_html.as_deref(),
            Some("Notebook<br>$48<br>Paid"),
            "{tag}"
        );
        let receipt = parse(&html(&format!(
            "<span style='display:block'>Notebook</span><{tag}><span style='display:block'>$48</span></{tag}>Paid"
        )));
        assert_eq!(receipt.body, "Notebook\n$48\nPaid", "{tag}");
        assert_eq!(
            receipt.reader_html.as_deref(),
            Some("<span>Notebook</span><br><span>$48</span><br>Paid"),
            "{tag}",
        );
    }
    let receipt = parse(&html(concat!(
        "<button><span style='display:block'>Track</span>",
        "<span style='display:block'>Order 51</span></button>",
        "<p>Arrives<span style='display:none'>Never</span> today</p>",
    )));
    assert_eq!(receipt.body, "Track\nOrder 51\nArrives today");
    assert_eq!(receipt.reader_html.as_deref(), Some("<p>Arrives today</p>"));
}

#[test]
fn block_styled_prices_and_thin_dividers_separate_visible_text() {
    let receipt = parse(&html(concat!(
        "Price<del style='display:block'>$60</del>$48",
        "<div style='height:1px;background:#ddd'></div>",
        "Paid<time style='display:block'>Tuesday</time>Card",
        "<span style='display:none'><div>Hidden</div></span> ending in 1234",
    )));
    assert_eq!(
        receipt.body,
        "Price\n$60\n$48\nPaid\nTuesday\nCard ending in 1234"
    );
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some("Price<br><del>$60</del><br>$48<br>Paid<br>Tuesday<br>Card ending in 1234"),
    );
}

#[test]
fn block_styled_picture_keeps_its_caption_on_the_next_line() {
    let receipt = parse(&html(concat!(
        "Linen Shirt<img src='https://cdn.example.org/shirt.jpg' alt='Shirt' width=120 style='display:block'>",
        "$48<img src='https://cdn.example.org/t.gif' width=1 height=1 style='display:block'>.00",
    )));
    assert_eq!(receipt.body, "Linen Shirt\n$48.00");
    assert_eq!(receipt.body_images.len(), 1);
    assert_eq!(receipt.body_images[0].offset, 12);
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some(
            r#"Linen Shirt<br><img src="spoke-image://local/0" alt="Shirt" width="120"><br>$48.00"#
        )
    );
}

#[test]
fn block_styled_labels_after_a_link_do_not_rely_on_removed_whitespace_rules() {
    let receipt = parse(&html(
        "<a href='https://shop.example/o' style='white-space:pre-line'>Order 51\n</a><span style='display:block'>Shipped</span>",
    ));
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some("<a data-spoke-link=\"0\">Order 51\n</a><br><span>Shipped</span>")
    );
    assert_eq!(receipt.body, "Order 51 <https://shop.example/o>\nShipped");
}

#[test]
fn block_styled_lines_respect_preserved_newlines_and_reopened_paragraphs() {
    for (start, end) in [
        ("<pre>", "</pre>"),
        ("<div style='white-space:pre-line'>", "</div>"),
        ("<div style='white-space:pre-wrap'>", "</div>"),
    ] {
        let receipt = parse(&html(&format!(
            "{start}Items:\n<span style='display:block'>Hat</span>\n<span style='display:block'>Scarf</span>\nPaid\nToday<span style='display:block'>Total</span>{end}"
        )));
        assert_eq!(receipt.body, "Items:\nHat\nScarf\nPaid\nToday\nTotal");
        let shown = receipt.reader_html.unwrap();
        assert!(
            shown.contains(
                "Items:\n<span>Hat</span>\n<span>Scarf</span>\nPaid\nToday<br><span>Total</span>"
            ),
            "{shown}"
        );
    }
    let receipt = parse(&html(
        "<a href='https://shop.example/o' style='display:block'>Order<div>51</a> shipped</div>",
    ));
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some(r#"<a data-spoke-link="0">Order<div>51</div></a><div> shipped</div>"#)
    );
    let receipt = parse(&html(
        "<b><p>A<span style='display:block'>B</span></b>C</p>",
    ));
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some("<b><p>A<br><span>B</span></p></b><p>C</p>")
    );
}

#[test]
fn block_styled_links_preserve_picture_slots_and_respect_existing_breaks() {
    let receipt = parse(&html(concat!(
        "<div><span style='display:block'>Receipt</span><br>",
        "<span style='display:inline-block'>Order</span>",
        "<span style='display:block;display:inline'> 51</span>",
        "<a href='https://shop.example/cover'><b style='display:block'>",
        "<img src='https://cdn.example.org/cover.jpg' alt='Cover' width=120></b></a>",
        "<span style='display:block'><a href='https://shop.example/order'>Details</a></span>",
        "<span style='display:none!important;display:block'>Hidden</span></div>",
        "<p>Thank you</p>",
    )));
    assert_eq!(
        receipt.html_targets,
        ["https://shop.example/cover", "https://shop.example/order"]
    );
    assert_eq!(receipt.body_images.len(), 1);
    assert_eq!(
        receipt.reader_html.unwrap(),
        concat!(
            "<div><span>Receipt</span><br><span>Order</span><span> 51</span><br>",
            r#"<a data-spoke-link="0"><b><img src="spoke-image://local/0" alt="Cover" width="120"></b></a><br>"#,
            r#"<span><a data-spoke-link="1">Details</a></span></div><p>Thank you</p>"#,
        )
    );
}

#[test]
fn formatting_survives_without_images_and_links_stay_native() {
    let page = html(concat!(
        "<h3>Notes</h3><p>A <strong>bold</strong> <em>word</em><br>",
        "<a href='https://shop.example.org/order'>Check status</a></p>",
        "<hr><blockquote><ol><li>First<li>Second</ol></blockquote>",
        "<pre>  text\n  &lt;code&gt;</pre>",
    ));
    let message = parse(&page);
    assert!(
        message
            .body
            .contains("Check status <https://shop.example.org/order>")
    );
    assert!(!message.body_runs.is_empty());
    assert_eq!(message.html_targets, ["https://shop.example.org/order"]);
    let fragment = message.reader_html.unwrap();
    assert_eq!(
        fragment,
        concat!(
            "<h3>Notes</h3><p>A <strong>bold</strong> <em>word</em><br>",
            r#"<a data-spoke-link="0">Check status</a></p>"#,
            "<hr><blockquote><ol><li>First</li><li>Second</li></ol></blockquote>",
            "<pre>  text\n  &lt;code&gt;</pre>",
        )
    );
    let related = group("related", "r", &[&page]);
    let alternative = parse(&group("alternative", "a", &[PLAIN, &related]));
    assert_eq!(alternative.reader_html.unwrap(), fragment);
    assert_eq!(alternative.html_targets, message.html_targets);
    assert_eq!(alternative.body, "Open in browser.");
    assert!(parse(PLAIN).reader_html.is_none());
}

#[test]
fn only_visible_children_claim_slots_and_exact_decoded_targets_repeat() {
    let message = parse(&html(concat!(
        "<head><a href='https://example.org/head'>head</a></head><body>",
        "<a href='https://example.org/empty'></a>",
        "<a href='https://example.org/hidden'><i hidden>hidden</i></a>",
        "<a href='https://example.org/small' style='font-size:0'>small</a>",
        "<a href='https://example.org/missing'><img src='cid:missing'></a>",
        "<a href='https://Shop.example.org/A%2fb?x=1&amp;y=2' data-spoke-link='76'>",
        "<strong>Order</strong></a>",
        "<blockquote><a href='https://example.org'>Quote</a></blockquote>",
        "<a href='https://Shop.example.org/A%2fb?x=1&#38;y=2'>Again</a></body>",
    )));
    assert_eq!(
        message.html_targets,
        [
            "https://Shop.example.org/A%2fb?x=1&y=2",
            "https://example.org"
        ]
    );
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"<a data-spoke-link="0"><strong>Order</strong></a>"#,
            r#"<blockquote><a data-spoke-link="1">Quote</a></blockquote>"#,
            r#"<a data-spoke-link="0">Again</a>"#,
        )
    );
    assert!(message.body.contains("Quote <https://example.org/>"));
}

#[test]
fn text_can_suggest_a_receipt_check_but_only_the_original_supplies_a_link() {
    let mut receipt = parse(&html(concat!(
        "<p><a href='https://shop.example.org/'>Order 41</a></p>",
        "<p><a href='https://shop.example.org:443/view'>View receipt</a></p>",
    )));
    // The plain copy has already lost the explicit port. It looks like a
    // missing action even though the original link is ineligible.
    assert!(
        receipt
            .body
            .contains("View receipt <https://shop.example.org/view>")
    );
    assert_eq!(receipt.html_targets, ["https://shop.example.org/"]);
    assert!(!receipt.needs_html_refresh());
    receipt.html_version = Some(1);
    assert!(receipt.needs_html_refresh());
    assert_eq!(receipt.html_targets, ["https://shop.example.org/"]);
}

#[test]
fn unsupported_or_ambiguous_links_leave_their_contents_inert() {
    for href in [
        "",
        "/path",
        "//shop.example.org",
        "https:///shop.example.org",
        "http://shop.example.org",
        "HTTPS://shop.example.org",
        "mailto:a@example.org",
        "javascript:alert(1)",
        "data:text/html,hi",
        "https://u:p@shop.example.org",
        "https://@shop.example.org",
        "https://a.example.org&#64;shop.example.org",
        "https://shop.example.org:443/path",
        "https://shop.example.org:8443",
        "https://shop.example.org:/",
        "https://shop.example.org#other",
        "https://shop.example.org/a&#35;b",
        "https://shop.example.org\\@example.org",
        "https://%73hop.example.org",
        "https://shop.example.org/é",
        " https://shop.example.org",
        "https://shop.example.org ",
        "https://shop.example.org/a b",
        "https://shop.example.org/a&#9;b",
        "https://shop.example.org/&#127;",
        "https://shop.example.org/&#10;",
    ] {
        let message = parse(&html(&format!(
            "<a href='{href}' data-spoke-link='0'><em>Read</em></a><a>More</a>"
        )));
        assert!(message.html_targets.is_empty(), "{href}");
        assert_eq!(message.reader_html.unwrap(), "<em>Read</em>More", "{href}");
    }
}

#[test]
fn target_limits_count_decoded_bytes_and_distinct_visible_destinations() {
    let prefix = "https://shop.example.org/";
    let full = format!("{prefix}{}", "x".repeat(2048 - prefix.len() - 1));
    let mut page = format!("<a href='{full}&amp;x'>Too long</a><a href='{full}&amp;'>Full</a>");
    for i in 1..=32 {
        page.push_str(&format!("<a href='{prefix}{i}'>{i}</a>"));
    }
    page.push_str(&format!("<a href='{prefix}1'>Again</a>"));
    let message = parse(&html(&page));
    assert_eq!(message.html_targets.len(), 32);
    assert_eq!(message.html_targets[0], format!("{full}&"));
    assert_eq!(message.html_targets[31], format!("{prefix}31"));
    let fragment = message.reader_html.unwrap();
    assert!(fragment.starts_with(r#"Too long<a data-spoke-link="0">Full</a>"#));
    assert!(
        fragment.ends_with(r#"<a data-spoke-link="31">31</a>32<a data-spoke-link="1">Again</a>"#)
    );
}

#[test]
fn sender_markup_never_supplies_resources_or_active_syntax() {
    let message = parse(&html(concat!(
        "<head><title>secret</title><base href='//evil.example.org/'>",
        "<link rel=stylesheet href='evil.css'><meta http-equiv=refresh content='0;url=evil'>",
        "<style>@import 'evil.css';</style></head><body onload='evil()'>",
        "<script>secret()</script><template>secret</template><iframe>secret</iframe>",
        "<svg><text>secret</text></svg><math><mi>secret</mi></math>",
        "<form><input value=secret><textarea>secret</textarea><button>secret</button></form>",
        "<p hidden>secret</p><span aria-hidden=true>secret</span>",
        "<div style='display:/**/none!important'>secret</div>",
        "<div style='max-height:0;overflow:hidden'>secret</div>",
        "<p style='opacity:0'>secret</p><span style='font-size:0'>secret</span>",
        "<img src='//cdn.example.org/pixel.gif' alt=secret>",
        "<img src='//cdn.example.org/logo' width=1 alt=secret>",
        "<img src='data:text/html,secret'><img src='spoke-image://local/0'>",
        "<a href='javascript:evil()'>Label</a>",
        "<p class='evil' id='evil' onclick='evil()' style='background:url(//evil);",
        "color:#123456&quot; onload=&quot;evil; padding:2px URL(evil);",
        "font-size:var(--evil); margin:-50px;text-align:right'>",
        "&lt;script&gt; &amp; &#34; &#39; &#x202e;clean</p>",
        "<img src='//cdn.example.org/receipt.jpg' srcset='//cdn.example.org/other 2x' ",
        "alt='&quot;&gt;&lt;img &amp; &#39;' onerror='evil()' width='50&quot;evil'></body>",
    )));
    assert_eq!((message.remote_images, message.suspected_trackers), (3, 2));
    assert_eq!(message.body_images.len(), 1);
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"Label<p style="text-align:right;">&lt;script&gt; &amp; &quot; &#39; clean</p>"#,
            r#"<img src="spoke-image://local/0" alt="&quot;&gt;&lt;img &amp; &#39;">"#,
        )
    );
}

#[test]
fn image_slots_follow_the_final_plain_label_sort() {
    let page = html(concat!(
        "<a href='https://shop.example.org/item'><span>",
        "<img src='//cdn.example.org/unmatched' alt='Unmatched'></span></a>",
        "<a href='http://shop.example.org/other'>",
        "<img src='//cdn.example.org/order' alt='Open'>",
        "</a><p>spoke-image://local/0</p>",
    ));
    let message = parse(&group("alternative", "a", &[PLAIN, &page]));
    assert_eq!(message.body_images[0].alt, "Open");
    assert_eq!(message.body_images[1].alt, "Unmatched");
    assert_eq!(message.html_targets, ["https://shop.example.org/item"]);
    assert_eq!(message.body, "Open in browser.");
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"<a data-spoke-link="0"><span>"#,
            r#"<img src="spoke-image://local/1" alt="Unmatched"></span></a>"#,
            r#"<img src="spoke-image://local/0" alt="Open">"#,
            "<p>spoke-image://local/0</p>",
        )
    );
}

#[test]
fn image_only_fallback_keeps_slots_but_mixed_parts_use_the_complete_native_body() {
    let page = html("<img src='//cdn.example.org/tea' alt='Tea'><img src='//cdn.example.org/bag'>");
    let message = parse(&page);
    assert_eq!(message.body, "Tea");
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"<img src="spoke-image://local/0" alt="Tea">"#,
            r#"<img src="spoke-image://local/1" alt="">"#,
        )
    );
    let message = parse(&group(
        "mixed",
        "m",
        &[PLAIN, &page, &html("<p>Another part</p>")],
    ));
    assert_eq!(message.body, "Open in browser.\nTea\nAnother part");
    assert_eq!(message.body_images.len(), 2);
    assert!(message.reader_html.is_none());
}

#[test]
fn limits_apply_to_escaped_utf8_and_final_image_numbers_without_clipping_text() {
    const LIMIT: usize = 512 * 1024;
    let full = "🍵".repeat(LIMIT / 4);
    assert_eq!(parse(&html(&full)).reader_html.unwrap().len(), LIMIT);
    let message = parse(&html(&format!("{full}x")));
    assert!(message.reader_html.is_none());
    assert_eq!(message.body.len(), LIMIT + 1);
    let message = parse(&html(&"&".repeat(LIMIT / 5 + 1)));
    assert!(message.reader_html.is_none());
    assert_eq!(message.body.len(), LIMIT / 5 + 1);
    let nested = format!("{}Visible", "<div>".repeat(65));
    let message = parse(&html(&nested));
    assert!(message.reader_html.is_none());
    assert_eq!(message.body, "Visible");
    let images = format!(
        "<a href='https://shop.example.org/item'>{}</a>",
        "<img src='//cdn.example.org/item'>".repeat(65)
    );
    let message = parse(&html(&images));
    assert_eq!(message.body_images.len(), 64);
    assert_eq!(message.html_targets, ["https://shop.example.org/item"]);
    let fragment = message.reader_html.unwrap();
    assert_eq!(fragment.matches("<img ").count(), 64);
    assert!(fragment.contains("spoke-image://local/63\""));
    let overflow = format!("{}{images}", "x".repeat(LIMIT + 1 - fragment.len()));
    let message = parse(&html(&overflow));
    assert!(message.reader_html.is_none());
    assert!(message.html_targets.is_empty());
}

#[test]
fn discarded_fragments_lose_their_targets() {
    let link = "<a href='https://shop.example.org/item'>Item</a>";
    let truncated = html(&format!("{link}{}", "<br>".repeat(100_000)));
    for raw in [
        group("alternative", "a", &[PLAIN, &truncated]),
        group("mixed", "m", &[&html(link), &html("A separate note")]),
        html(&format!("{link}{}", "<div>".repeat(65))),
    ] {
        let message = parse(&raw);
        assert!(message.reader_html.is_none());
        assert!(message.html_targets.is_empty());
    }
}

#[test]
fn visible_form_text_and_flexible_receipt_rows_survive_without_controls() {
    let message = parse(&html(concat!(
        "<p>Thanks</p><form method=post action='https://submit.example.org'>",
        "<table style='height:1px'><tbody width=1><tr height=1>",
        "<td style='font-size:0'>preview<div style='font:italic 700 16px/1.4 Arial'>Total $18.00</div>",
        "<img src='//cdn.example.org/logo-transparent.png' width=200>",
        "<input value='secret'><button>Submit</button></td></tr>",
        "<tr style='max-height:0'><td>hidden<img src='//cdn.example.org/track-order.png'></td></tr>",
        "</tbody></table></form>"
    )));
    let fragment = message.reader_html.unwrap();
    assert!(
        fragment.contains(r#"<div style="font-size:16px;">Total $18.00</div>"#),
        "{fragment}"
    );
    assert!(fragment.contains("spoke-image://local/0"));
    assert_eq!(message.body_images.len(), 1);
    assert_eq!(message.suspected_trackers, 1);
    for absent in ["secret", "Submit", "<form", "preview", "hidden", "https:"] {
        assert!(!fragment.contains(absent), "{fragment}");
    }
}

#[test]
fn preserved_lines_ignore_table_indentation_but_keep_breaks_inside_receipt_cells() {
    let receipt = parse(&html(concat!(
        "<div style='white-space:pre-wrap'><table>\n  <thead>\n    <tr>\n",
        "<th>Item</th>\n<th>Price</th>\n</tr>\n</thead>\n<tbody>\n",
        "<tr>\n<td>Sage\nNotebook</td>\n<td>$48</td>\n</tr>\n</tbody>\n</table></div>",
    )));
    assert_eq!(receipt.body, "Item\nPrice\nSage\nNotebook\n$48");
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some(concat!(
            "<div style=\"white-space:pre-wrap;\"><table><thead><tr>",
            "<th>Item</th><th>Price</th></tr></thead><tbody>",
            "<tr><td>Sage\nNotebook</td><td>$48</td></tr></tbody></table></div>"
        ))
    );
}

#[test]
fn preserved_lines_follow_the_visible_rule_and_resume_after_an_inner_reset() {
    let receipt = parse(&html(concat!(
        "<div style='white-space:pre-line!important;white-space:normal'>",
        "Items\n<span style='white-space:pre-wrap; WHITE-SPACE: normal'>Blue\nMug</span>",
        "\nTotal\n$48</div><p style='white-space:pre-line;white-space:normal'>Paid\nToday</p>",
    )));
    assert_eq!(receipt.body, "Items\nBlue Mug\nTotal\n$48\nPaid Today");
    let layout = receipt.reader_html.unwrap();
    assert!(
        layout.contains("<div style=\"white-space:pre-line;\">"),
        "{layout}"
    );
    assert!(
        layout.contains("<span style=\"white-space:normal;\">"),
        "{layout}"
    );
    assert!(!layout.contains("pre-wrap"), "{layout}");
}

#[test]
fn preserved_lines_end_before_a_blocked_card_caption() {
    let receipt = parse(&html(concat!(
        "<span style='white-space:pre-wrap'>Paid</span>",
        "<img src='http://cdn.example.org/card.png' alt='Visa'>",
        "<strong>ending in 4242</strong>"
    )));
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some(
            "<span style=\"white-space:pre-wrap;\">Paid</span> Visa <strong>ending in 4242</strong>"
        )
    );
}

#[test]
fn preserved_lines_keep_a_card_label_distinct_from_the_next_styled_run() {
    let receipt = parse(&html(concat!(
        "<a href='https://shop.example/card'><img src='http://cdn.example.org/card.png' alt='Visa'></a>",
        "<span style='white-space:pre-wrap'>ending in 4242</span>",
        "<p style='white-space:pre-line'>From<img src='http://cdn.example.org/store.png' ",
        "alt='Northwind'>Store\nJanuary</p>",
    )));
    assert_eq!(receipt.html_targets, ["https://shop.example/card"]);
    assert_eq!(
        receipt.reader_html.as_deref(),
        Some(concat!(
            r#"<a data-spoke-link="0">Visa</a> <span style="white-space:pre-wrap;">ending in 4242</span>"#,
            "<p style=\"white-space:pre-line;\">From Northwind Store\nJanuary</p>"
        ))
    );
}

#[test]
fn preserved_lines_separate_labels_in_malformed_rows_and_keep_authored_tabs() {
    let receipt = parse(&html(concat!(
        "<div style='white-space:pre-wrap'>Part\tQty\nBox  3<table><colgroup>\n <col>\n <col>\n",
        "</colgroup><tr><b>Subtotal</b> <i>$40</i></tr></table></div>",
    )));
    assert_eq!(receipt.body, "Part\tQty\nBox  3\nSubtotal $40");
    let layout = receipt.reader_html.unwrap();
    assert!(layout.contains("<b>Subtotal</b> <i>$40</i>"), "{layout}");
}

#[test]
fn local_receipt_caption_separates_words_without_padding_cells() {
    let receipt = parse(&html(concat!(
        "<table role='presentation' aria-hidden='true'><tr><td>",
        "<img src='https://cdn.example.org/store.png' width=120 height=32 alt='Northwind'>",
        "Order 41</td><td>$18.00</td></tr></table>",
    )));
    assert!(receipt.body_images.is_empty());
    assert_eq!(
        receipt.reader_html.unwrap(),
        "<table><tr><td>Northwind Order 41</td><td>$18.00</td></tr></table>"
    );
}

#[test]
fn blocked_caption_spaces_stay_outside_adjacent_links_and_emphasis() {
    let receipt = parse(&html(concat!(
        "<em>From</em><a href='https://shop.example/store'><b>",
        "<img src='http://cdn.example.org/store.png' alt='Northwind'>",
        "</b></a><strong>Order</strong> 41<br>",
        "View<img src='http://cdn.example.org/store.png' alt='Northwind'>",
        "<a href='https://shop.example/order'><em>details</em></a>.",
    )));
    assert!(receipt.body_images.is_empty());
    assert_eq!(
        receipt.html_targets,
        ["https://shop.example/store", "https://shop.example/order"]
    );
    assert_eq!(
        receipt.reader_html.unwrap(),
        concat!(
            r#"<em>From</em> <a data-spoke-link="0"><b>Northwind</b></a> <strong>Order</strong> 41<br>"#,
            r#"View Northwind <a data-spoke-link="1"><em>details</em></a>."#
        )
    );
}

#[test]
fn blocked_caption_respects_existing_spacing_breaks_and_picture_slots() {
    let receipt = parse(&html(concat!(
        "From <img src='http://cdn.example.org/store.png' alt='Northwind'>, ",
        "Or<img hidden src='http://cdn.example.org/store.png' alt='Secret'><b>der</b>",
        "<img src='http://cdn.example.org/store.png' alt='Northwind' style='display:block'>",
        "Item<img src='https://cdn.example.org/cover.jpg' width=120 alt='Cover'>41",
        "<pre>A<img src='http://cdn.example.org/store.png' alt='Northwind'>B  C</pre>",
    )));
    assert_eq!(receipt.body_images.len(), 1);
    assert_eq!(
        receipt.reader_html.unwrap(),
        concat!(
            "From Northwind, Or<b>der</b><br>Northwind<br>",
            r#"Item<img src="spoke-image://local/0" alt="Cover" width="120">41"#,
            "<pre>ANorthwindB  C</pre>"
        )
    );
}

#[test]
fn a_blocked_image_can_keep_its_action_without_exposing_a_target() {
    let message = parse(&html(concat!(
        "<a href='https://shop.example.org/order'><img src='http://cdn.example.org/b.png' ",
        "alt='Track &amp; trace &lt;order&gt;'></a>",
        "<img src='http://cdn.example.org/pixel.gif' alt='secret'>",
        "<img src='http://cdn.example.org/b.png' alt='https://other.example.org'>"
    )));
    assert!(message.body_images.is_empty());
    assert_eq!(message.html_targets, ["https://shop.example.org/order"]);
    assert_eq!(
        message.reader_html.unwrap(),
        r#"<a data-spoke-link="0">Track &amp; trace &lt;order&gt;</a>"#
    );
}

#[test]
fn misplaced_emphasis_does_not_flatten_a_whole_receipt() {
    let message = parse(&html(concat!(
        "<strong><p>Total</strong> $18.00</p>",
        "<table><tr><td>Notebook</td><td>1</td></tr></table>"
    )));
    assert_eq!(
        message.reader_html.unwrap(),
        "<strong><p>Total</p></strong><p> $18.00</p><table><tr><td>Notebook</td><td>1</td></tr></table>"
    );
}

#[test]
fn mso_hide_keeps_receipt_rows_and_button_without_loading_remote_images() {
    let page = html(concat!(
        "<div style='display:none'><a href='https://shop.example.org/preview'>Preheader</a></div>",
        "<!--[if mso]><a href='https://shop.example.org/word'>Outlook only</a><![endif]-->",
        "<div style='mso-hide:all'><table><tr><td>Tea</td><td>$18.00</td></tr></table>",
        "<a href='https://shop.example.org/order'><strong>View order</strong></a>",
        "<img src='https://cdn.example.org/banner.jpg' width=240></div>",
    ));
    let message = parse(&group("alternative", "a", &[PLAIN, &page]));
    assert!(message.body_images.is_empty());
    assert_eq!(message.html_targets, ["https://shop.example.org/order"]);
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            "<div><table><tr><td>Tea</td><td>$18.00</td></tr></table>",
            r#"<a data-spoke-link="0"><strong>View order</strong></a></div>"#,
        )
    );
}

#[test]
fn outlook_only_hiding_keeps_a_sized_buttons_label_but_not_a_tracking_pixel() {
    let message = parse(&html(concat!(
        "<h2>Order</h2><div style='MSO-hide: all !important'>",
        "<a href='https://shop.example.org/order'>",
        "<img width=160 height=44 src='//cdn.example.org/order.png' alt='View order'></a>",
        "<a href='https://shop.example.org/other'>",
        "<img width=1 height=1 src='//cdn.example.org/id' alt='Invisible'></a>",
        "<div style='mso-hide:all;max-height:0'>Hidden</div>",
        "<div style='opacity:0;mso-hide:all'>Hidden</div></div>"
    )));
    assert_eq!((message.remote_images, message.suspected_trackers), (2, 2));
    assert!(message.body_images.is_empty());
    assert_eq!(message.html_targets, ["https://shop.example.org/order"]);
    assert_eq!(
        message.reader_html.as_deref(),
        Some(r#"<h2>Order</h2><div><a data-spoke-link="0">View order</a></div>"#)
    );
}

#[test]
fn misplaced_anchor_end_in_a_receipt_cell_keeps_following_text_unlinked() {
    let message = parse(&html(concat!(
        "<table><tr><td><a href='https://shop.example.org/tea'><div>Tea</a> after</div>",
        "</td><td>$18.00</td></tr>",
        "<tr><td><a href='https://shop.example.org/cake'>Cake</a></td><td>$5.00</td></tr></table>",
    )));
    assert_eq!(
        message.html_targets,
        [
            "https://shop.example.org/tea",
            "https://shop.example.org/cake"
        ]
    );
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"<table><tr><td><a data-spoke-link="0"><div>Tea</div></a><div> after</div>"#,
            "</td><td>$18.00</td></tr>",
            r#"<tr><td><a data-spoke-link="1">Cake</a></td><td>$5.00</td></tr></table>"#,
        )
    );
}

#[test]
fn nested_anchors_across_a_table_boundary_discard_the_fragment_and_targets() {
    let message = parse(&html(concat!(
        "<a href='https://shop.example.org/order'>Order<table><tr><td>",
        "<a href='https://shop.example.org/tea'>Tea</a></td></tr></table></a>",
    )));
    assert!(message.reader_html.is_none());
    assert!(message.html_targets.is_empty());
}

#[test]
fn zero_size_layouts_keep_logos_and_cells_that_restore_text_size() {
    let message = parse(&html(concat!(
        "<div style='font-size:0'>preheader",
        "<img src='//cdn.example.org/logo' width='160' style='max-width:80px' ",
        "alt='https://cdn.example.org/private'>",
        "<span style='font-size:16px'>Invoice</span></div>",
    )));
    assert_eq!(
        message.reader_html.unwrap(),
        concat!(
            r#"<div><img src="spoke-image://local/0" alt="" width="80">"#,
            r#"<span style="font-size:16px;">Invoice</span></div>"#,
        )
    );
}

#[test]
fn preferred_html_does_not_bind_an_older_alternatives_images() {
    let earlier = html(concat!(
        "<a href='https://shop.example.org/earlier'>",
        "<img src='//cdn.example.org/earlier' alt='Open'></a>",
    ));
    let preferred = html("<p><a href='https://shop.example.org/new'>Updated receipt</a></p>");
    let message = parse(&group("alternative", "a", &[PLAIN, &earlier, &preferred]));
    assert_eq!(
        message.reader_html.as_deref(),
        Some(r#"<p><a data-spoke-link="0">Updated receipt</a></p>"#)
    );
    assert_eq!(message.html_targets, ["https://shop.example.org/new"]);
    assert_eq!(message.body_images.len(), 1);
    assert_eq!(message.body, "Open in browser.");
}
