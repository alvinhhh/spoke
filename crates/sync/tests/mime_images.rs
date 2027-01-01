use spoke_model::{ImageSource, Message};
use spoke_sync::parse_mime;

fn parse(raw: &str) -> Message {
    parse_mime(raw.as_bytes()).unwrap()
}

fn html(text: &str) -> String {
    format!("Content-Type: text/html; charset=utf-8\r\n\r\n{text}")
}

fn multipart(kind: &str, boundary: &str, parts: &[&str]) -> String {
    let mut raw = format!("Content-Type: multipart/{kind}; boundary={boundary}\r\n\r\n");
    for part in parts {
        raw.push_str(&format!("--{boundary}\r\n{part}\r\n"));
    }
    format!("{raw}--{boundary}--\r\n")
}

const PRODUCT: &str = concat!(
    "Content-Type: image/png\r\nContent-ID: <Product@example.test>\r\n",
    "Content-Disposition: inline; filename=original.png\r\n",
    "Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=",
);

#[test]
fn order_keeps_links_and_filenames_and_uses_final_utf16_positions() {
    let page = html(concat!(
        "<p>Order 📦</p><img src='CID:Product%40example.test' alt='Blue &amp; green'>",
        "<b>Hat</b><br><a href='https://shop.example/order'>",
        "<img src='//CDN.example.org/bag.jpg?k=private&amp;size=2' alt='🎁 Bag'></a>",
        "<img src='cid:Product@example.test'>",
    ));
    let related = multipart("related", "r", &[PRODUCT, &page]);
    let message = parse(&multipart(
        "mixed",
        "m",
        &[
            "Content-Type: text/plain\r\n\r\nHi 😀",
            "Content-Type: application/pdf; name=invoice.pdf\r\n\r\nPDF",
            &related,
        ],
    ));
    assert_eq!(
        message.body,
        "Hi 😀\nOrder 📦\nHat\n🎁 Bag <https://shop.example/order>"
    );
    assert_eq!(message.attachments[1].name, "original.png");
    assert_eq!(message.attachments[1].data, "iVBORw0KGgo=");
    assert_eq!((message.remote_images, message.suspected_trackers), (1, 0));
    assert!(message.images_scanned);
    let [hat, bag, last] = message.body_images.as_slice() else {
        panic!()
    };
    assert_eq!(hat.source, ImageSource::Attachment(1));
    assert_eq!(hat.alt, "Blue & green");
    assert_eq!(
        hat.offset,
        "Hi 😀\nOrder 📦\n".encode_utf16().count() as u32
    );
    assert_eq!(message.body_runs[0].start, hat.offset);
    assert_eq!(bag.offset, hat.offset + 4);
    assert_eq!(bag.alt, "🎁 Bag");
    assert_eq!(
        bag.source,
        ImageSource::Remote("https://cdn.example.org/bag.jpg?k=private&size=2".into())
    );
    assert_eq!(last.offset, message.body.encode_utf16().count() as u32);
    assert!(last.alt.is_empty());
    assert_eq!(last.source, hat.source);
}

#[test]
fn plain_uses_one_html_counterpart_and_counts_all_versions() {
    let related = multipart(
        "related",
        "r",
        &[
            &html(concat!(
                "<p>Suppressed HTML text</p><img src='cid:Product@example.test' alt='Sneakers'>",
                "<img src='//cdn.example.org/bag' alt='Bag'><img hidden src='//cdn.example.org/id'>",
            )),
            PRODUCT,
        ],
    );
    let mixed = multipart(
        "mixed",
        "m",
        &[
            &html("<img src='//cdn.example.org/unrelated'>"),
            "Content-Type: text/plain\r\n\r\nA separate note",
        ],
    );
    let message = parse(&multipart(
        "alternative",
        "a",
        &[
            "Content-Type: text/plain; charset=utf-8\r\n\r\n📦 Sneakers\r\nTotal $54",
            &html("<img src='//cdn.example.org/earlier'>"),
            &related,
            &mixed,
            &html("<div style='display:none'><img src='//cdn.example.org/hidden'></div>"),
        ],
    ));
    assert_eq!(message.body, "📦 Sneakers\nTotal $54");
    assert!(message.body_runs.is_empty());
    assert_eq!((message.remote_images, message.suspected_trackers), (5, 2));
    let [first, last] = message.body_images.as_slice() else {
        panic!()
    };
    assert_eq!(first.offset, 3);
    assert_eq!(first.source, ImageSource::Attachment(0));
    assert_eq!(last.offset, message.body.encode_utf16().count() as u32);
    assert_eq!(
        last.source,
        ImageSource::Remote("https://cdn.example.org/bag".into())
    );
}

#[test]
fn cid_requires_a_unique_inline_raster_in_scope() {
    let page = html("Receipt<img src='cid:Product@example.test'>");
    for other in [
        PRODUCT,
        "Content-Type: text/plain\r\nContent-ID: <Product@example.test>\r\n\r\nText",
    ] {
        let msg = parse(&multipart("related", "r", &[&page, PRODUCT, other]));
        assert!(msg.body_images.is_empty());
        assert_eq!(msg.attachments.len(), 2);
    }
    for invalid in [
        PRODUCT.replace("image/png", "image/svg+xml"),
        PRODUCT.replace("inline;", "attachment;"),
        PRODUCT.replace("Product@", "product@"),
        PRODUCT.replace("Content-ID:", "Content-ID: <extra>\r\nContent-ID:"),
    ] {
        let msg = parse(&multipart("related", "r", &[&page, &invalid]));
        assert!(msg.body_images.is_empty());
        assert_eq!(msg.attachments[0].name, "original.png");
        assert!(msg.images_scanned);
    }
    let first = multipart("related", "r", &[&html("Other"), PRODUCT]);
    let msg = parse(&multipart("alternative", "a", &[&first, &page]));
    assert_eq!(msg.body, "Receipt");
    assert!(msg.body_images.is_empty());
}

#[test]
fn image_only_parts_keep_empty_alts_and_fallback_positions() {
    let msg = parse(&multipart(
        "mixed",
        "m",
        &[
            &html("<img src='//cdn.example.org/first'>"),
            &html(
                "<img src='//cdn.example.org/second' alt='🍵 Tea'><img src='//cdn.example.org/third' alt='Bag'>",
            ),
            &html("<img src='//cdn.example.org/last'>"),
        ],
    ));
    assert_eq!(msg.body, "🍵 Tea\nBag");
    let offsets: Vec<_> = msg.body_images.iter().map(|p| p.offset).collect();
    assert_eq!(offsets, [0, 0, 7, 10]);
    assert!(!parse("Content-Type: text/plain\r\n\r\nHello").images_scanned);
}

#[test]
fn unsafe_or_suspicious_sources_are_never_placements() {
    let srcs = [
        "data:image/png;base64,iVBORw0KGgo=",
        "javascript:alert(1)",
        "file:///a.png",
        "http://cdn.example.org/a.png",
        "https://user:secret@cdn.example.org/a",
        "//@cdn.example.org/a",
        "https://localhost/a",
        "https://x.local/a",
        "https://cdn.example/unresolvable",
        "https://10.0.1.1/a",
        "https://2130706433/a",
        "https://169.254.169.254/a",
        "https://[::1]/a",
        "https://[::ffff:127.0.0.1]/a",
        "https://[fc00::1]/a",
        "https://cdn.example.org/notice.svg",
        "//cdn.example.org/%70ixel.gif",
        "https://cdn.example.org/beacon/a",
        "https://cdn.example.org/a?tracking=1",
        "https://cdn.example.org/1x1",
    ];
    let mut page = String::from("Receipt");
    for src in srcs {
        page.push_str(&format!("<img src='{src}'>"));
    }
    page.push_str(concat!(
        "<img width=1 src='//cdn.example.org/a'><img style='opacity:0' src='//cdn.example.org/b'>",
        "<div hidden><img src='//cdn.example.org/c'></div>",
        "<img src='//cdn.example.org/d' srcset='//cdn.example.org/open 2x'>",
        "<img src='//cdn.example.org/g.webp'>",
    ));
    let msg = parse(&html(&page));
    assert_eq!(msg.body, "Receipt");
    // The eighth tracker is the alternate resolution in the mixed srcset.
    assert_eq!((msg.remote_images, msg.suspected_trackers), (22, 8));
    assert_eq!(msg.body_images.len(), 1);
    assert_eq!(
        msg.body_images[0].source,
        ImageSource::Remote("https://cdn.example.org/g.webp".into())
    );
}

#[test]
fn srcset_only_selects_one_remote_image_without_exposing_urls() {
    for (set, expected) in [
        ("//cdn.example.org/f 2x", "f"),
        (
            "//cdn.example.org/large 2x, https://CDN.example.org/item?a=1&amp;b=2 1x",
            "item?a=1&b=2",
        ),
        (
            "//cdn.example.org/item, //cdn.example.org/large 1.5x",
            "item",
        ),
        (
            "//cdn.example.org/large 960w,//cdn.example.org/item 480w",
            "item",
        ),
    ] {
        let msg = parse(&html(&format!("Receipt<img srcset='{set}'>")));
        assert_eq!((msg.remote_images, msg.suspected_trackers), (1, 0));
        assert_eq!(msg.body_images.len(), 1, "{set}");
        assert_eq!(
            msg.body_images[0].source,
            ImageSource::Remote(format!("https://cdn.example.org/{expected}"))
        );
        assert_eq!(msg.body, "Receipt");
        assert_eq!(
            msg.reader_html.as_deref(),
            Some(r#"Receipt<img src="spoke-image://local/0" alt="">"#)
        );
        assert!(msg.html_targets.is_empty());
    }
}

#[test]
fn responsive_receipts_keep_cdn_options_and_pick_a_legible_image() {
    for (attributes, set, expected) in [
        (
            "width='600'",
            "/thumb 32w, /w_640,c_fill/hat.jpg 640w, /large 1024w",
            "/w_640,c_fill/hat.jpg",
        ),
        (
            "style='width: 600px; max-width: 180px'",
            "/small 240w, /large 640w",
            "/small",
        ),
        ("width='800'", "/thumb 32w, /large 640w", "/large"),
        (
            "width='600'",
            "/cdn-cgi/image/width=600,format=auto/https://shop.example.org/hat.jpg 600w",
            "/cdn-cgi/image/width=600,format=auto/https://shop.example.org/hat.jpg",
        ),
        ("", "/thumb 32w, /full 640w", "/full"),
        (
            "",
            "/thumb 0.25x, /width=480,quality=75/hat.jpg 1x, /large 2x",
            "/width=480,quality=75/hat.jpg",
        ),
        ("", "/thumb 0.25x, /icon 0.75x", "/icon"),
    ] {
        let host = "https://img.shop.example.org";
        let sources = set
            .split(", ")
            .map(|item| format!("{host}{item}"))
            .collect::<Vec<_>>()
            .join(", ");
        let msg = parse(&html(&format!(
            "Order<img {attributes} srcset='{sources}'>"
        )));
        assert_eq!((msg.remote_images, msg.suspected_trackers), (1, 0));
        assert_eq!(msg.body_images.len(), 1, "{set}");
        assert_eq!(
            msg.body_images[0].source,
            ImageSource::Remote(format!("{host}{expected}")),
            "{set}"
        );
        assert!(!msg.reader_html.as_deref().unwrap().contains(host));
    }
}

#[test]
fn responsive_mail_upgrades_only_an_explicit_lower_resolution_on_the_same_site() {
    let msg = parse(&html(concat!(
        "<p>Receipt</p>",
        "<img width=600 src='//cdn.example.org/hat-s.jpg' ",
        "srcset='//cdn.example.org/hat-s.jpg 32w, //cdn.example.org/hat.jpg 640w'>",
        "<img width=600 src='//cdn.example.org/pants.jpg' ",
        "srcset='//cdn.example.org/pants.jpg 16w, //third.example.org/pants.jpg 600w'>",
        "<img width=600 src='//cdn.example.org/cap.jpg' ",
        "srcset='//cdn.example.org/cap-s.jpg 150w, //cdn.example.org/cap-xl.jpg 600w'>",
        "<img width=180 src='//cdn.example.org/tee.jpg' ",
        "srcset='//cdn.example.org/tee.jpg 800w, //cdn.example.org/tee-s.jpg 200w'>",
        "<img width=600 src='//cdn.example.org/bag.jpg' ",
        "srcset='//cdn.example.org/bag.jpg 32w, //cdn.example.org/open.gif 640w'>",
    )));
    assert_eq!((msg.remote_images, msg.suspected_trackers), (5, 1));
    let shown: Vec<_> = msg
        .body_images
        .iter()
        .map(|item| item.source.clone())
        .collect();
    assert_eq!(
        shown,
        ["hat", "pants", "cap", "tee"]
            .map(|name| ImageSource::Remote(format!("https://cdn.example.org/{name}.jpg")))
    );
    assert!(!msg.reader_html.unwrap().contains("example.org"));
}

#[test]
fn a_blocked_product_photo_keeps_its_caption_without_loading_the_picture() {
    let msg = parse(&html(concat!(
        "<p>Your order</p>",
        "<div><img width=600 src='//img.example.org/track-jacket.jpg' alt='Track &amp; field jacket'></div>",
        "<div><img style='width: 180px' src='//img.example.org/pixel-case.png' alt='Phone case'></div>",
        "<img hidden width=600 src='//img.example.org/open' alt='Hidden'>",
        "<img width=600 height=1 src='//img.example.org/open' alt='Pixel'>",
        "<img src='//img.example.org/open' alt='Unspecified'>",
        "<img width=600 src='//img.example.org/open' alt='https://website.example.org'>",
    )));
    assert!(msg.body_images.is_empty());
    assert_eq!((msg.remote_images, msg.suspected_trackers), (6, 6));
    let rich = msg.reader_html.unwrap();
    assert!(
        rich.contains("Track &amp; field jacket") && rich.contains("Phone case"),
        "{rich}"
    );
    for hidden in ["Hidden", "Pixel", "Unspecified", "example.org", "<img"] {
        assert!(!rich.contains(hidden), "{rich}");
    }
    let single = parse(&html(
        "<img width=240 src='//img.example.org/track-jacket.jpg' alt='Track jacket'>",
    ));
    assert_eq!(single.body, "Track jacket");
    assert!(single.body_images.is_empty());
}

#[test]
fn srcset_does_not_replace_inline_or_ineligible_sources_or_reveal_hidden_images() {
    let page = html(concat!(
        "Receipt<img src='' srcset='//cdn.example.org/a'>",
        "<img src='http://cdn.example.org/plain' srcset='//cdn.example.org/b'>",
        "<img src='cid:missing' srcset='//cdn.example.org/c'>",
        "<img src='cid:Product@example.test' srcset='//cdn.example.org/d'>",
        "<img src='//cdn.example.org/item' srcset='//cdn.example.org/e'>",
        "<source srcset='//cdn.example.org/f'>",
        "<img hidden srcset='//cdn.example.org/g'><img width=1 srcset='//cdn.example.org/h'>",
        "<img srcset='//cdn.example.org/item 1x, //cdn.example.org/%70ixel.gif 2x'>",
    ));
    let msg = parse(&multipart("related", "r", &[&page, PRODUCT]));
    assert_eq!((msg.remote_images, msg.suspected_trackers), (9, 3));
    assert_eq!(msg.body_images.len(), 2);
    assert_eq!(msg.body_images[0].source, ImageSource::Attachment(0));
    assert_eq!(
        msg.body_images[1].source,
        ImageSource::Remote("https://cdn.example.org/item".into())
    );
}

#[test]
fn srcset_rejects_ambiguous_or_ineligible_alternatives() {
    for set in [
        ",//cdn.example.org/a 1x",
        "//cdn.example.org/a 1x,",
        "//cdn.example.org/a,, //cdn.example.org/b 2x",
        "//cdn.example.org/a,//cdn.example.org/b 2x",
        "//cdn.example.org/a,https://cdn.example.org/b 2x",
        "//cdn.example.org/a,http://cdn.example.org/b 2x",
        "//cdn.example.org/a 1x 2x",
        "//cdn.example.org/a 0x",
        "//cdn.example.org/a 1w",
        "//cdn.example.org/a 1.x",
        "//cdn.example.org/a 1x, //cdn.example.org/b 640w",
        "//cdn.example.org/a, //cdn.example.org/b 1.0x",
        "//cdn.example.org/a 1x, http://cdn.example.org/b 2x",
        "//cdn.example.org/a 1x, //127.0.0.1/b 2x",
        "//cdn.example.org/a 1x, //cdn.example.org/b.svg 2x",
        "data:image/png;base64,AAAA 1x, //cdn.example.org/b 2x",
        "data:image/png;base64,//cdn.example.org/a 1x",
        "//cdn.example.org/a 1x, //cdn.example.org/b\u{202e} 2x",
        &format!(
            "//cdn.example.org/a 1x, //cdn.example.org/{} 2x",
            "b".repeat(2048)
        ),
    ] {
        let msg = parse(&html(&format!("Receipt<img srcset='{set}'>")));
        assert!(msg.body_images.is_empty(), "{set}");
        assert_eq!(msg.body, "Receipt");
    }
}

#[test]
fn srcset_placement_limits_do_not_stop_tracker_inspection() {
    let many = (1..=17)
        .map(|n| format!("//cdn.example.org/item{n} {n}x"))
        .collect::<Vec<_>>()
        .join(", ");
    let msg = parse(&html(&format!(
        "Receipt<img srcset='{many}'><img srcset='{many}, //cdn.example.org/open 18x'>"
    )));
    assert_eq!((msg.remote_images, msg.suspected_trackers), (2, 1));
    assert!(msg.body_images.is_empty());
}

#[test]
fn metadata_limits_apply_across_parts_without_truncating_sources_or_counts() {
    let huge = "z".repeat(2048);
    let alt = "🎁".repeat(200);
    let page = html(&format!(
        "Order<img src='//cdn.example.org/{huge}'><img src='//cdn.example.org/small' alt='{alt}'>"
    ));
    let many = html(&"<img src='//cdn.example.org/p.jpg'>".repeat(70));
    let msg = parse(&multipart("mixed", "m", &[&page, &many]));
    assert_eq!(msg.body, "Order");
    assert_eq!(msg.remote_images, 72);
    assert_eq!(msg.body_images.len(), 64);
    assert_eq!(msg.body_images[0].alt.len(), 512);
    assert_eq!(
        msg.body_images[0].source,
        ImageSource::Remote("https://cdn.example.org/small".into())
    );
}

#[test]
fn hidden_containers_and_suppressed_html_do_not_supply_sources() {
    let page = html(concat!(
        "<head><img src='//cdn.example.org/header'></head>",
        "<body>Order<div style='opacity:0'><img src='//cdn.example.org/hidden'></div>",
        "<img src='//cdn.example.org/small' style='max-height:1px'></body>",
    ));
    let msg = parse(&multipart(
        "alternative",
        "a",
        &[&html("<img src='//cdn.example.org/not-selected'>"), &page],
    ));
    assert_eq!(msg.remote_images, 4);
    assert_eq!(msg.body, "Order");
    assert!(msg.body_images.is_empty());
    assert!(msg.images_scanned);
    let msg = parse(&html(
        "<body hidden><img src='//cdn.example.org/private'></body>",
    ));
    assert!(msg.body_images.is_empty());
}
