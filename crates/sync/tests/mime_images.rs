use base64::{Engine, engine::general_purpose::STANDARD};
use spoke_model::{ImageSource, MAX_EMBEDDED_IMAGE_BYTES, Message};
use spoke_sync::{html_to_text, parse_mime};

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

// Two encodings of a solid blue 12 x 8 rectangle.
const PNG: &str = concat!(
    "iVBORw0KGgoAAAANSUhEUgAAAAwAAAAICAIAAABChommAAAAEUlEQVR4nGNwzHxIEDGMKgIA",
    "bKOUIVKtDCwAAAAASUVORK5CYII=",
);
const JPEG: &str = concat!(
    "/9j/4AAQSkZJRgABAgAAAQABAAD/2wBDAAgEBAQEBAUFBQUFBQYGBgYGBgYGBgYGBgYHBwcICAgH",
    "BwcGBgcHCAgICAkJCQgICAgJCQoKCgwMCwsODg4RERT/xABMAAEBAAAAAAAAAAAAAAAAAAAABQEB",
    "AQAAAAAAAAAAAAAAAAAABQcQAQAAAAAAAAAAAAAAAAAAAAARAQAAAAAAAAAAAAAAAAAAAAD/wAAR",
    "CAAIAAwDASIAAhEAAxEA/9oADAMBAAIRAxEAPwCUAoYF/9k=",
);

#[test]
fn embedded_images_share_reader_slots_with_cid_and_remote_images() {
    let wrapped = format!("{} \r\n\t{}", &PNG[..37], &PNG[37..]);
    let page = html(&format!(
        "📦<img src='DaTa:ImAgE/PnG;BaSe64,{wrapped}' alt='Blue &amp; green'>\
         <img src='cid:Product@example.test'>\
         <img src='//cdn.example.org/shirt.jpg'>\
         <img src='data:image/JPEG;base64,{JPEG}'>Order"
    ));
    let msg = parse(&multipart("related", "r", &[&page, PRODUCT]));
    assert_eq!(msg.body, "📦Order");
    assert_eq!((msg.remote_images, msg.suspected_trackers), (1, 0));
    assert_eq!(msg.attachments.len(), 1);
    let [png, cid, remote, jpeg] = msg.body_images.as_slice() else {
        panic!()
    };
    assert_eq!(png.offset, 2);
    assert_eq!(png.alt, "Blue & green");
    assert_eq!(cid.source, ImageSource::Attachment(0));
    assert_eq!(
        remote.source,
        ImageSource::Remote("https://cdn.example.org/shirt.jpg".into())
    );
    for (image, encoded) in [(png, PNG), (jpeg, JPEG)] {
        assert_eq!(
            msg.embedded_images.get(&image.source).unwrap(),
            STANDARD.decode(encoded).unwrap()
        );
    }
    let fragment = msg.reader_html.as_deref().unwrap();
    for index in 0..4 {
        assert!(fragment.contains(&format!(r#"src="spoke-image://local/{index}""#)));
    }
    assert!(msg.html_targets.is_empty());
    let json = serde_json::to_string(&msg).unwrap().to_ascii_lowercase();
    for private in ["data:image", &PNG[..32], &JPEG[..32], "embeddedImages"] {
        assert!(!json.contains(&private.to_ascii_lowercase()));
    }
}

#[test]
fn embedded_images_accept_jpg_utf8_and_unpadded_base64() {
    for (header, encoded) in [
        ("DaTa:ImAgE/JpG;BaSe64", JPEG),
        ("data:image/jpeg;CHARSET=utf-8;BASE64", JPEG),
        ("data:image/png;charset=UTF-8;base64", PNG),
        ("data:image/png; base64", PNG),
        ("data:image/jpeg; name=product.jpg; base64", JPEG),
    ] {
        for payload in [encoded, encoded.trim_end_matches('=')] {
            let msg = parse(&html(&format!("<img src='{header},{payload}'>")));
            let [image] = msg.body_images.as_slice() else {
                panic!("expected a single image for {header}")
            };
            assert_eq!(
                msg.embedded_images.get(&image.source).unwrap(),
                STANDARD.decode(encoded).unwrap()
            );
        }
    }

    // One comment changes the length so that the canonical encoding ends in ==.
    let jpeg = STANDARD.decode(JPEG).unwrap();
    let bytes = [&jpeg[..2], &[0xff, 0xfe, 0, 3, b'A'], &jpeg[2..]].concat();
    let encoded = STANDARD.encode(&bytes);
    let bare = encoded.strip_suffix("==").unwrap();
    for (suffix, expected) in [("", 1), ("=", 0), ("==", 1), ("===", 0)] {
        let msg = parse(&html(&format!(
            "<img src='data:image/jpg;charset=utf-8;base64,{bare}{suffix}'>"
        )));
        assert_eq!(msg.body_images.len(), expected);
        if expected == 1 {
            assert_eq!(
                msg.embedded_images.get(&msg.body_images[0].source).unwrap(),
                bytes
            );
        } else {
            assert_eq!(msg.embedded_images.byte_len(), 0);
        }
    }
}

#[test]
fn embedded_images_omit_data_uri_labels_from_layout_and_text() {
    let page = format!(
        "<img src='data:image/png;base64,{PNG}' alt='DaTa:text/plain,private'>\
         <img src='data:,bad' alt='Logo (data&#58;,private)'>\
         <img src='data:image/png;base64,{PNG}' alt='data:;base64,cHJpdmF0ZQ==' \
              aria-label='data:application/octet-stream,private' title='Data: 42, 43'>"
    );
    let msg = parse(&html(&page));
    assert_eq!(msg.body, "Data: 42, 43");
    assert_eq!(html_to_text(&page), "Data: 42, 43");
    let [first, second] = msg.body_images.as_slice() else {
        panic!()
    };
    assert!(first.alt.is_empty());
    assert_eq!(second.alt, "Data: 42, 43");
    assert_eq!(
        msg.reader_html.as_deref(),
        Some(
            r#"<img src="spoke-image://local/0" alt=""><img src="spoke-image://local/1" alt="Data: 42, 43">"#
        )
    );
}

#[test]
fn embedded_image_only_mail_deduplicates_bytes_and_omits_uri_labels() {
    let uri = format!("data:image/png;base64,{PNG}");
    let msg = parse(&html(&format!(
        "<a href='{uri}'><img src='{uri}' alt='{uri}'></a><img src='{uri}' alt='Blue'>"
    )));
    assert_eq!(msg.body, "Blue");
    assert!(msg.images_scanned);
    assert_eq!((msg.remote_images, msg.suspected_trackers), (0, 0));
    assert!(msg.attachments.is_empty() && msg.html_targets.is_empty());
    let [first, second] = msg.body_images.as_slice() else {
        panic!()
    };
    assert!(first.alt.is_empty());
    assert_eq!(first.source, second.source);
    assert_eq!(
        msg.embedded_images.byte_len(),
        STANDARD.decode(PNG).unwrap().len()
    );
    assert_eq!(
        msg.reader_html.as_deref(),
        Some(
            r#"<img src="spoke-image://local/0" alt=""><img src="spoke-image://local/1" alt="Blue">"#
        )
    );
}

#[test]
fn embedded_images_retain_only_the_selected_alternative() {
    let chosen = html(&format!(
        "<img src='data:image/png;base64,{PNG}' alt='Blue'>"
    ));
    let other = html(&format!("<img src='data:image/jpeg;base64,{JPEG}'>"));
    let msg = parse(&multipart(
        "alternative",
        "a",
        &[
            "Content-Type: text/plain\r\n\r\nOrder Blue",
            &other,
            &chosen,
        ],
    ));
    assert_eq!(msg.body, "Order Blue");
    assert_eq!(msg.body_images.len(), 1);
    let image = &msg.body_images[0];
    assert_eq!(image.offset, 6);
    let png = STANDARD.decode(PNG).unwrap();
    assert_eq!(msg.embedded_images.get(&image.source).unwrap(), png);
    assert_eq!(msg.embedded_images.byte_len(), png.len());

    let msg = parse(&multipart("alternative", "a", &[&other, &html("Selected")]));
    assert_eq!(msg.body, "Selected");
    assert!(msg.body_images.is_empty());
    assert_eq!(msg.embedded_images.byte_len(), 0);
}

#[test]
fn embedded_images_require_a_visible_img_src() {
    let uri = format!("data:image/png;base64,{PNG}");
    let msg = parse(&html(&format!(
        "<head><img src='{uri}'></head><body>Receipt\
         <div hidden><img src='{uri}'></div><img style='display:none' src='{uri}'>\
         <img width=1 src='{uri}'><img src='{uri}' style='opacity:0'>\
         <noscript><img src='{uri}'></noscript><input type=image src='{uri}'>\
         <span style='background-image:url({uri})'></span>\
         <source srcset='{uri} 1x'><img srcset='{uri} 1x'></body>"
    )));
    assert_eq!(msg.body, "Receipt");
    assert!(msg.body_images.is_empty());
    assert_eq!(msg.embedded_images.byte_len(), 0);
    assert_eq!((msg.remote_images, msg.suspected_trackers), (0, 0));
    assert!(!serde_json::to_string(&msg).unwrap().contains(PNG));
}

#[test]
fn embedded_images_reject_invalid_data_without_remote_fallback() {
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNwzHwIAAJ6AYyVbL89AAAAAElFTkSuQmCC";
    let mut png = STANDARD.decode(PNG).unwrap();
    let truncated = STANDARD.encode(&png[..png.len() - 12]);
    let trailing_png = STANDARD.encode([png.as_slice(), &[0]].concat());
    png[23] ^= 1; // Plausible height, but the original IHDR checksum.
    let mut jpeg = STANDARD.decode(JPEG).unwrap();
    let trailing_jpeg = STANDARD.encode([jpeg.as_slice(), &[0]].concat());
    let no_end = STANDARD.encode(&jpeg[..jpeg.len() - 2]);
    let scan = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    let no_scan = STANDARD.encode([&jpeg[..scan], &[0xff, 0xd9]].concat());
    let frame = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    jpeg[frame + 5..frame + 9].copy_from_slice(&[0x40, 0, 0x40, 0]);
    let oversized = STANDARD.encode(&jpeg);
    jpeg[frame + 5..frame + 9].copy_from_slice(&[0, 1, 0, 12]);
    for uri in [
        format!("data:image/jpeg;base64,{PNG}"),
        format!("data:image/jpg;charset=UTF-8;base64,{PNG}"),
        format!("data:image/png;base64,{JPEG}"),
        format!("data:image/png;charset=utf-8;base64,{trailing_png}"),
        format!("data:image/jpg;base64,{trailing_jpeg}"),
        format!("data:image/png;base64,{pixel}"),
        format!("data:image/png;base64,{truncated}"),
        format!("data:image/png;base64,{}", STANDARD.encode(png)),
        format!("data:image/jpeg;base64,{no_end}"),
        format!("data:image/jpeg;base64,{no_scan}"),
        format!("data:image/jpeg;base64,{oversized}"),
        format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)),
        format!("data:image/png,{PNG}"),
        format!("data:image/png;charset=ascii;base64,{PNG}"),
        format!("data:image/png;charset=utf-8;charset=utf-8;base64,{PNG}"),
        format!("data:image/png;name=a.png;name=b.png;base64,{PNG}"),
        format!("data:image/png;base64;charset=utf-8,{PNG}"),
        format!("data:image/png;;base64,{PNG}"),
        format!("data:image/png;base64,{PNG}="),
        format!("data:image/png;base64,{}J", PNG.strip_suffix("I=").unwrap()),
        format!("data:image/png;base64,{}=A", &PNG[..PNG.len() - 2]),
        format!("data:image/png;base64,{PNG}!"),
        "data:image/svg+xml;base64,PHN2Zy8+".into(),
        "data:image/png;base64,PHN2Zy8+".into(),
        "data:image/jpeg;base64,//cdn.example.org/resource".into(),
    ] {
        assert_no_embedded_fallback(&uri);
    }
}

#[track_caller]
fn assert_no_embedded_fallback(uri: &str) {
    let msg = parse(&html(&format!(
        "Order<img src='{uri}' srcset='https://cdn.example.org/other 1x'>"
    )));
    assert_eq!(msg.body, "Order");
    assert!(msg.body_images.is_empty(), "{uri}");
    assert_eq!(msg.embedded_images.byte_len(), 0);
    // The explicit HTTPS candidate still counts, but has no placement.
    assert_eq!((msg.remote_images, msg.suspected_trackers), (1, 0));
    assert_eq!(msg.reader_html.as_deref(), Some("Order"));
}

// Solid blue 8 x 8 swatches. The GIF89a declares a transparent palette entry.
const GIF87: &str = "R0lGODdhCAAIAIAAAChu3P///ywAAAAACAAIAAACB4SPqcvtXQAAOw==";
const GIF89: &str = "R0lGODlhCAAIAIAAAChu3P///yH5BAEAAAEALAAAAAAIAAgAAAIHhI+py+1dAAA7";
const VP8L: &str = "UklGRh4AAABXRUJQVlA4TBEAAAAvB8ABAAdQt6KUu/+BiOh/AAA=";
const VP8: &str =
    "UklGRjoAAABXRUJQVlA4IC4AAADQAQCdASoIAAgAAgA0JaACdLoB+AADsAD+694v/SbPIM+QZ+fv/8gvVvm2NAAA";

// The same color at half opacity, with a compressed alpha plane.
const VP8X: &str = concat!(
    "UklGRl4AAABXRUJQVlA4WAoAAAAQAAAABwAABwAAQUxQSAoAAAABB9C/iAhERP8D",
    "VlA4IC4AAADQAQCdASoIAAgAAgA0JaACdLoB+AADsAD+694v/SbPIM+QZ+fv/8gvVvm2NAAA",
);

#[track_caller]
fn assert_local_swatch(kind: &str, encoded: &str) {
    let uri = format!("data:image/{kind};base64,{encoded}");
    let msg = parse(&html(&format!(
        "Order<img alt='Blue' src='{uri}'><img hidden src='{uri}'><img width=1 src='{uri}'>"
    )));
    let [image] = msg.body_images.as_slice() else {
        panic!("expected one visible {kind} swatch")
    };
    assert_eq!(
        msg.embedded_images.get(&image.source).unwrap(),
        STANDARD.decode(encoded).unwrap()
    );
    assert_eq!((msg.remote_images, msg.suspected_trackers), (0, 0));
    let layout = msg.reader_html.unwrap();
    assert!(layout.contains(r#"src="spoke-image://local/0""#));
    assert!(!layout.contains("data:") && !layout.contains(encoded));
}

#[track_caller]
fn reject_swatch(kind: &str, bytes: &[u8]) {
    assert_no_embedded_fallback(&format!(
        "data:image/{kind};base64,{}",
        STANDARD.encode(bytes)
    ));
}

#[test]
fn embedded_images_gif_and_webp_stay_local() {
    for (kind, encoded) in [
        ("gif", GIF87),
        ("GIF", GIF89),
        ("WebP", VP8L),
        ("webp", VP8),
        ("webp", VP8X),
    ] {
        assert_local_swatch(kind, encoded);
    }
}

#[test]
fn embedded_gif_preserves_the_screen_around_an_inset_logo() {
    // One 8 x 8 frame in a larger canvas, as exported for a padded logo.
    let mut logo = STANDARD.decode(GIF87).unwrap();
    logo[6..10].copy_from_slice(&[40, 0, 24, 0]);
    logo[20..24].copy_from_slice(&[16, 0, 8, 0]);
    assert_local_swatch("gif", &STANDARD.encode(&logo));
    for (offset, value) in [(20, 33), (22, 17), (24, 2), (26, 0)] {
        let mut bad = logo.clone();
        bad[offset] = value;
        reject_swatch("gif", &bad);
    }
    logo[20..22].copy_from_slice(&u16::MAX.to_le_bytes());
    reject_swatch("gif", &logo);
}

#[test]
fn embedded_images_gif_extensions_preserve_one_image() {
    let mut gif = STANDARD.decode(GIF89).unwrap();
    gif[4] = b'7'; // sips retains the old signature with graphic control.
    for disposal in 0..=3 {
        gif[22] = (disposal << 2) | 1;
        assert_local_swatch("gif", &STANDARD.encode(&gif));
    }
    for control in [2, 0x10, 0x1c, 0x20, 0x40, 0x80] {
        gif[22] = control;
        reject_swatch("gif", &gif);
    }

    let gif = STANDARD.decode(GIF89).unwrap();
    let looping = b"!\xff\x0bNETSCAPE2.0\x03\x01\0\0\0";
    let comment = b"!\xfe\x03red\x02,;\0";
    let with = |extension: &[u8]| [&gif[..19], extension, &gif[19..]].concat();
    assert_local_swatch("gif", &STANDARD.encode(with(looping)));
    let annotated = [
        &gif[..19],
        comment,
        looping,
        &gif[19..27],
        comment,
        &gif[27..47],
        comment,
        b";",
    ]
    .concat();
    assert_local_swatch("gif", &STANDARD.encode(&annotated));
    let metadata = [
        &gif[..19],
        b"!\xff\x0bICCRGBG1012\x04test\0",
        &gif[19..47],
        b"!\xff\x0bXMP DataXMP\x03xml\0;",
    ]
    .concat();
    assert_local_swatch("gif", &STANDARD.encode(&metadata));
    for invalid in [
        &gif[19..27],   // Duplicate control.
        &looping[..18], // No terminator.
        b"!\xff\x0bNETSCAPE2.0\x03\x02\0\0\0",
        b"!\xff\x0bICCRGBG1012\xffshort",
        b"!\xff\x0aXMP DataXM\x03xml\0",
        b"!\xfe\xffshort",
        b"!\x01\x0cabcdefghijkl\0", // Plain text renders another graphic.
    ] {
        reject_swatch("gif", &with(invalid));
    }
    reject_swatch(
        "gif",
        &[&annotated[..annotated.len() - 1], &gif[27..]].concat(),
    );
}

#[test]
fn embedded_images_webp_requires_matching_static_chunks() {
    let swatch = STANDARD.decode(VP8X).unwrap();
    let extended = |flags: u8, chunks: &[&[u8]]| {
        let mut bytes = swatch[..30].to_vec();
        bytes[20] = flags;
        for chunk in chunks {
            bytes.extend_from_slice(chunk);
        }
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    };
    let alpha = &swatch[30..48];
    let lossy = &swatch[48..];
    let lossless = STANDARD.decode(VP8L).unwrap();
    let lossless = &lossless[12..];
    let raw = [b"ALPH\x41\0\0\0\0".as_slice(), &[127; 64], &[0]].concat();
    // Metadata is opaque. Check its flags, placement, length and padding.
    let icc = b"ICCP\x04\0\0\0prof";
    let exif = b"EXIF\x02\0\0\0II";
    let xmp = b"XMP \x05\0\0\0<x />\0";
    for bytes in [
        extended(0x10, &[&raw, lossy]),
        extended(0x2c, &[icc, lossless, exif, xmp]),
        extended(0x1c, &[alpha, lossy, xmp, exif]),
    ] {
        assert_local_swatch("webp", &STANDARD.encode(bytes));
    }
    for bytes in [
        extended(0x10, &[lossy]),
        extended(0, &[alpha, lossy]),
        extended(0x10, &[alpha, lossless]),
        extended(0x10, &[alpha, alpha, lossy]),
        extended(0x10, &[b"ALPH\x01\0\0\0\x01\0", lossy]),
        extended(0, &[lossy, lossless]),
        extended(0x20, &[lossy, icc]),
        extended(0x08, &[lossless]),
        extended(0x04, &[lossless, xmp, xmp]),
        extended(0x04, &[lossless, &xmp[..13]]),
        extended(0, &[lossy, exif]),
        extended(0, &[lossy, b"ANMF\0\0\0\0"]),
    ] {
        reject_swatch("webp", &bytes);
    }
    // Animation, reserved fields, canvas mismatch, raw alpha length,
    // unsupported compression and preprocessing, and reserved alpha bits.
    for (at, value) in [
        (20, 0x12),
        (20, 0x90),
        (21, 1),
        (24, 8),
        (29, 1),
        (38, 0),
        (38, 2),
        (38, 0x21),
        (38, 0x41),
    ] {
        let mut bad = swatch.clone();
        bad[at] = value;
        reject_swatch("webp", &bad);
    }
    // A matching VP8X and VP8 header still cannot exceed the pixel budget.
    let mut oversized = swatch;
    oversized[24..30].copy_from_slice(&[0xff, 0x1f, 0, 0xff, 0x1f, 0]);
    oversized[62..66].copy_from_slice(&[0, 0x20, 0, 0x20]);
    reject_swatch("webp", &oversized);
}

#[test]
fn embedded_images_gif_and_webp_require_complete_static_frames() {
    for (kind, encoded) in [
        ("gif", GIF87),
        ("gif", GIF89),
        ("webp", VP8L),
        ("webp", VP8),
        ("webp", VP8X),
    ] {
        let mut bytes = STANDARD.decode(encoded).unwrap();
        reject_swatch(if kind == "gif" { "webp" } else { "gif" }, &bytes);
        for end in 0..bytes.len() {
            reject_swatch(kind, &bytes[..end]);
        }
        bytes.push(0);
        reject_swatch(kind, &bytes);
    }

    let mut controlled = STANDARD.decode(GIF89).unwrap();
    // Repeat the control block and image before the trailer.
    reject_swatch("gif", &[&controlled[..47], &controlled[19..]].concat());
    controlled[25] = 2; // Transparent index outside the two-color palette.
    reject_swatch("gif", &controlled);
    let gif = STANDARD.decode(GIF87).unwrap();
    // Missing palette, out-of-bounds or tiny frame, invalid LZW header or sub-blocks.
    for (at, value) in [
        (10, 0),
        (20, 1),
        (24, 2),
        (28, 8),
        (29, 9),
        (30, 8),
        (31, 0),
        (38, 1),
    ] {
        let mut bad = gif.clone();
        bad[at] = value;
        reject_swatch("gif", &bad);
    }
    for size in [[2, 0, 8, 0], [1, 64, 8, 0], [0, 32, 0, 32]] {
        let mut bad = gif.clone();
        bad[6..10].copy_from_slice(&size);
        bad[24..28].copy_from_slice(&size);
        reject_swatch("gif", &bad);
    }

    // Both swatches in an animated VP8X container.
    let animation = concat!(
        "UklGRqQAAABXRUJQVlA4WAoAAAACAAAABwAABwAAQU5JTQYAAAAAAAAAAABBTk1GRgAAAAAAAAAAAAcAAAcA",
        "AGQAAABWUDggLgAAANABAJ0BKggACAACADQloAJ0ugH4AAOwAP7r3i/9Js8gz5Bn5+//yC9W+bY0AABBTk1G",
        "KgAAAAAAAAAAAAcAAAcAAGQAAABWUDhMEQAAAC8HwAEAB1C3opS7/4GI6H8AAA==",
    );
    assert_no_embedded_fallback(&format!("data:image/webp;base64,{animation}"));
    let mut doubled = STANDARD.decode(VP8L).unwrap();
    doubled.extend_from_within(12..);
    doubled[4] = (doubled.len() - 8) as u8;
    reject_swatch("webp", &doubled);
    // Invalid RIFF or chunk length, magic, tiny width, version and odd-byte padding.
    for (at, value) in [(4, 29), (16, 15), (20, 0), (21, 1), (24, 32), (37, 1)] {
        let mut bad = STANDARD.decode(VP8L).unwrap();
        bad[at] = value;
        reject_swatch("webp", &bad);
    }
    // Interframe, missing partition, bad start code, tiny height or scaled width.
    for (at, value) in [(20, 0xd1), (22, 1), (23, 0), (28, 2), (27, 64)] {
        let mut bad = STANDARD.decode(VP8).unwrap();
        bad[at] = value;
        reject_swatch("webp", &bad);
    }
}

fn padded_jpeg(length: usize, comment: u8) -> Vec<u8> {
    // Pad a complete JPEG with legal comment segments, well past the URL cap.
    let jpeg = STANDARD.decode(JPEG).unwrap();
    let mut data = jpeg[..2].to_vec();
    let mut extra = length - jpeg.len();
    while extra > 0 {
        let n = extra.min(64_000);
        data.extend_from_slice(&[0xff, 0xfe]);
        data.extend_from_slice(&((n - 2) as u16).to_be_bytes());
        data.resize(data.len() + n - 4, comment);
        extra -= n;
    }
    data.extend_from_slice(&jpeg[2..]);
    data
}

#[test]
fn embedded_pictures_in_an_unused_alternative_do_not_consume_the_selected_limit() {
    let mut chosen = "Receipt".to_owned();
    for num in 0..64 {
        let jpeg = STANDARD.encode(padded_jpeg(512, num));
        chosen.push_str(&format!("<img src='data:image/jpeg;base64,{jpeg}'>"));
    }
    let other = html(&format!("<img src='data:image/png;base64,{PNG}'>"));
    let message = parse(&multipart(
        "alternative",
        "parts",
        &[&html(&chosen), &other],
    ));
    assert_eq!(message.body, "Receipt");
    assert_eq!(message.body_images.len(), 64);
    assert_eq!(message.embedded_images.byte_len(), 64 * 512);
    for (num, picture) in message.body_images.iter().enumerate() {
        assert_eq!(
            message.embedded_images.get(&picture.source).unwrap(),
            padded_jpeg(512, num as u8)
        );
    }
}

#[test]
fn embedded_photos_and_prices_survive_presentation_only_receipt_markup() {
    let receipt = html(&format!(
        "<table aria-hidden='TRUE' role='presentation'><tr><td>\
         <img alt='Blue hat' src='data:image/png;base64,{PNG}'>\
         <img src='https://example.org/hidden'>Total $24.50</td></tr></table>\
         <div style='mso-hide:all'><img alt='Blue scarf' src='cid:Product@example.test'>\
         <img src='https://example.org/beacon'>\
         <span style='display:none'><img alt='Invisible' src='data:image/png;base64,{PNG}'></span></div>\
         <img aria-hidden='true' alt='Logo' src='data:image/png;base64,{PNG}'>\
         <img aria-hidden='true' src='https://example.org/logo'>\
         <img alt='Small' width='1' style='mso-hide:all' src='data:image/png;base64,{PNG}'>"
    ));
    let m = parse(&multipart("related", "parts", &[&receipt, PRODUCT]));
    assert!(m.body.contains("Total $24.50"));
    assert_eq!((m.remote_images, m.suspected_trackers), (3, 3));
    assert_eq!(m.body_images.len(), 3);
    assert!(m.body_images[0].source.embedded_position().is_some());
    assert_eq!(m.body_images[1].source, ImageSource::Attachment(0));
    assert!(m.body_images[2].source.embedded_position().is_some());
    let layout = m.reader_html.unwrap();
    for text in ["Blue hat", "Blue scarf", "Logo", "Total $24.50"] {
        assert!(layout.contains(text), "{layout}");
    }
    for text in ["Invisible", "Small", "example.org", "aria-hidden", "base64"] {
        assert!(!layout.contains(text), "{layout}");
    }
}

#[test]
fn embedded_picture_bytes_do_not_hide_the_order_total_in_a_large_receipt() {
    let mut page = String::from("<p>Receipt</p>");
    for num in 0..6 {
        let jpeg = STANDARD.encode(padded_jpeg(MAX_EMBEDDED_IMAGE_BYTES, num));
        page.push_str(&format!(
            "<img alt='Package {num}' src='data:image/jpeg;base64,{jpeg}'>"
        ));
    }
    page.push_str("<p>Total $24.50</p>");
    assert!(page.len() > 8 * 1024 * 1024);
    let m = parse(&html(&page));
    assert!(m.body.contains("Total $24.50"));
    assert_eq!(m.embedded_images.byte_len(), 2 * MAX_EMBEDDED_IMAGE_BYTES);
    assert_eq!(m.body_images.len(), 2);
    let layout = m.reader_html.unwrap();
    assert!(layout.contains("Package 5") && layout.contains("Total $24.50"));
    assert!(!layout.contains("base64"));
}

#[test]
fn embedded_art_in_an_unavailable_format_never_replaces_the_receipt() {
    let page = format!(
        "<img alt='Blue hat' src='data:image/avif;base64,{}' \
         srcset='https://cdn.example.org/other 1x'><p>Total $18.00</p>",
        "A".repeat(4 * 1024 * 1024)
    );
    let m = parse(&html(&page));
    assert!(m.body.contains("Total $18.00"));
    assert!(m.body_images.is_empty());
    assert_eq!(m.embedded_images.byte_len(), 0);
    let layout = m.reader_html.unwrap();
    assert!(layout.contains("Blue hat") && layout.contains("Total $18.00"));
    assert!(!layout.contains("example.org") && !layout.contains("base64"));
}

#[test]
fn embedded_images_obey_byte_and_placement_limits() {
    for length in [MAX_EMBEDDED_IMAGE_BYTES, MAX_EMBEDDED_IMAGE_BYTES + 1] {
        let data = padded_jpeg(length, b' ');
        let msg = parse(&html(&format!(
            "<img src='data:image/jpeg;base64,{}'>",
            STANDARD.encode(data)
        )));
        if length == MAX_EMBEDDED_IMAGE_BYTES {
            assert_eq!(msg.body_images.len(), 1);
            assert_eq!(msg.embedded_images.byte_len(), length);
        } else {
            assert!(msg.body_images.is_empty());
            assert_eq!(msg.embedded_images.byte_len(), 0);
        }
    }
    let many = format!("<img src='data:image/png;base64,{PNG}'>").repeat(65);
    let msg = parse(&html(&many));
    assert_eq!(msg.body_images.len(), 64);
    assert_eq!(msg.reader_html.unwrap().matches("<img ").count(), 64);
    assert_eq!(
        msg.embedded_images.byte_len(),
        STANDARD.decode(PNG).unwrap().len()
    );
}
