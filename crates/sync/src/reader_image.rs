//! Fetches one remote image for a message the user has allowed. The caller owns
//! consent, account and message identity, scheduling and visibility checks, and
//! must have settled all of them before calling [`fetch`].
//!
//! Errors never carry the URL. They describe the image host, not the mail
//! account, so callers must not feed them into account state.

use crate::{Error, Result};
use percent_encoding::percent_decode_str;
use reqwest::{
    Method, StatusCode,
    blocking::{Client, Request},
    header::{ACCEPT, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use url::Url;

// The same destination policy as open tracking, from the same source file.
// This copy has its own lookup limit, so slow image hosts cannot starve it.
#[allow(clippy::duplicate_mod)]
#[path = "opens/destination.rs"]
mod destination;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_URL: usize = 8 * 1024;
/// Covers name resolution, connection, TLS and the complete body.
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
}

/// Downloads one PNG, JPEG, GIF or WebP image of at most 4 MiB over HTTPS.
/// Blocks for up to 15 seconds. Call only from a blocking worker, because the
/// blocking client panics inside an async runtime.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    let url = target(url)?;
    let host = url.domain().ok_or(Error::Invalid)?;
    // Every answer must be public. Pinning them leaves no second lookup to
    // rebind, while the original name still drives SNI, Host and verification.
    let addresses = destination::resolve(host, deadline)?;
    let client = Client::builder()
        .resolve_to_addrs(host, &addresses)
        .use_rustls_tls()
        .https_only(true)
        .http1_only()
        .no_proxy()
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_deflate()
        .no_brotli()
        .no_zstd()
        .build()
        .map_err(|_| Error::Offline)?;
    let mut request = request(url);
    // A request timeout also covers the body, so a server that trickles bytes
    // cannot restart the budget with each read.
    *request.timeout_mut() = Some(
        deadline
            .checked_duration_since(Instant::now())
            .ok_or(Error::Offline)?,
    );
    let response = client.execute(request).map_err(|_| Error::Offline)?;
    let headers = response.headers().clone();
    interpret(response.status(), &headers, response)
}

/// Checks the size and signature of image bytes from any source, including
/// attachments. This does not decode the image or limit its pixel dimensions.
pub fn validate(bytes: &[u8]) -> Result<()> {
    checked_format(bytes).map(|_| ())
}

fn checked_format(bytes: &[u8]) -> Result<Format> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    sniff(bytes).ok_or(Error::Unsupported)
}

fn sniff(bytes: &[u8]) -> Option<Format> {
    match bytes {
        // The signature, then the header chunk that must come first.
        [
            0x89,
            b'P',
            b'N',
            b'G',
            b'\r',
            b'\n',
            0x1a,
            b'\n',
            0,
            0,
            0,
            13,
            b'I',
            b'H',
            b'D',
            b'R',
            ..,
        ] => Some(Format::Png),
        // Start of image, then the first byte of another valid marker.
        [0xff, 0xd8, 0xff, 0xc0..=0xfe, ..] => Some(Format::Jpeg),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some(Format::Gif),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            b'V',
            b'P',
            b'8',
            b' ' | b'L' | b'X',
            ..,
        ] => Some(Format::WebP),
        _ => None,
    }
}

/// Data URIs have no separate MIME part. Check their declared type, framing
/// and intrinsic size before keeping any bytes. Native readers decode pixels.
pub(crate) fn embedded_raster(kind: &str, bytes: &[u8]) -> bool {
    let dimensions = match (kind, sniff(bytes)) {
        ("image/png", Some(Format::Png)) => png_dimensions(&bytes[8..]),
        ("image/jpeg", Some(Format::Jpeg)) => jpeg_dimensions(&bytes[2..]),
        _ => None,
    };
    // Apply the same tiny-image cutoff as the HTML parser and stay within
    // the most restrictive native reader's source dimensions.
    dimensions.is_some_and(|(w, h)| {
        (3..=16_384).contains(&w) && (3..=16_384).contains(&h) && w * h <= 25_000_000
    })
}

// The signature and first chunk type/length were checked by sniff.
fn png_dimensions(mut rest: &[u8]) -> Option<(u32, u32)> {
    let mut size = None;
    let mut indexed = false;
    let mut palette = false;
    let mut compressed = 0;
    while !rest.is_empty() {
        let (length, tail) = rest.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        let (chunk, tail) = tail.split_at_checked(len.checked_add(4)?)?;
        let (crc, tail) = tail.split_first_chunk::<4>()?;
        if png_crc(chunk) != u32::from_be_bytes(*crc) {
            return None;
        }
        let (name, data) = chunk.split_first_chunk::<4>()?;
        match name {
            b"IHDR" if size.is_none() => {
                let (w, data) = data.split_first_chunk::<4>()?;
                let (h, fields) = data.split_first_chunk::<4>()?;
                let &[depth, color, 0, 0, 0..=1] = fields else {
                    return None;
                };
                match (color, depth) {
                    (3, 1 | 2 | 4 | 8) => indexed = true,
                    (0, 1 | 2 | 4) | (0 | 2 | 4 | 6, 8 | 16) => {}
                    _ => return None,
                }
                size = Some((u32::from_be_bytes(*w), u32::from_be_bytes(*h)));
            }
            b"PLTE" if !palette && compressed == 0 => {
                if !(3..=768).contains(&len) || !len.is_multiple_of(3) {
                    return None;
                }
                palette = true;
            }
            b"IDAT" if !indexed || palette => compressed += len,
            b"IEND" if len == 0 && compressed >= 8 && tail.is_empty() => return size,
            _ if name[0].is_ascii_lowercase() => {} // Ancillary chunk.
            _ => return None,
        }
        rest = tail;
    }
    None
}

fn png_crc(chunk: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in chunk {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
        }
    }
    !crc
}

// Walk marker boundaries so a thumbnail or an EOI inside metadata cannot
// stand in for the main image. Progressive JPEGs can have several scans.
fn jpeg_dimensions(mut rest: &[u8]) -> Option<(u32, u32)> {
    let mut size = None;
    let mut scanned = false;
    let mut quantization = false;
    let mut huffman = false;
    while !rest.is_empty() {
        rest = rest.strip_prefix(&[0xff])?;
        while let Some(tail) = rest.strip_prefix(&[0xff]) {
            rest = tail;
        }
        let (&marker, tail) = rest.split_first()?;
        if marker == 0xd9 {
            return if scanned && tail.is_empty() {
                size
            } else {
                None
            };
        }
        let (length, tail) = tail.split_first_chunk::<2>()?;
        let len = usize::from(u16::from_be_bytes(*length)).checked_sub(2)?;
        let (segment, tail) = tail.split_at_checked(len)?;
        rest = tail;
        match marker {
            0xc0..=0xc2 if size.is_none() => {
                let &[8, h1, h2, w1, w2, components @ 1..=4, ..] = segment else {
                    return None;
                };
                if len != 6 + 3 * usize::from(components) {
                    return None;
                }
                let width = u16::from_be_bytes([w1, w2]);
                let height = u16::from_be_bytes([h1, h2]);
                size = Some((u32::from(width), u32::from(height)));
            }
            0xdb if len >= 65 => quantization = true,
            0xc4 if len >= 18 => huffman = true,
            0xdd if len == 2 => {} // Restart interval.
            0xe0..=0xef | 0xfe => {}
            0xda if size.is_some() && quantization && huffman => {
                let &components = segment.first()?;
                if !(1..=4).contains(&components) || len != 4 + 2 * usize::from(components) {
                    return None;
                }
                let start = rest.len();
                loop {
                    let at = rest.iter().position(|&b| b == 0xff)?;
                    rest = &rest[at..];
                    // Escaped data bytes and restart markers stay in the scan.
                    if !matches!(rest.get(1)?, 0x00 | 0xd0..=0xd7) {
                        break;
                    }
                    rest = &rest[2..];
                }
                if start == rest.len() {
                    return None;
                }
                scanned = true;
            }
            _ => return None,
        }
    }
    None
}

/// Checks the image URL without resolving the host or making a request.
/// Consent and the public addresses of the host are checked separately.
pub fn eligible_url(url: &str) -> bool {
    target(url).is_ok()
}

pub(crate) fn suspected_tracker(url: &Url) -> bool {
    const TRACKERS: &[&str] = &[
        "emltrk.com",
        "mailtrack.io",
        "readnotify.com",
        "sidekickopen.com",
    ];
    const HINTS: &[&str] = &[
        "pixel",
        "beacon",
        "open",
        "track",
        "tracking",
        "tracker",
        "1x1",
        "openpixel",
        "trackingpixel",
        "spacer",
        "transparent",
        "webbug",
    ];
    let host = url.domain().unwrap_or_default().trim_end_matches('.');
    if TRACKERS.iter().any(|&domain| {
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }) {
        return true;
    }
    let path = percent_decode_str(url.path()).decode_utf8_lossy();
    let hints = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| HINTS.iter().any(|hint| word.eq_ignore_ascii_case(hint)))
    };
    // A transparent logo and a parcel-tracking button are common in receipts.
    // Only exempt the asset name itself. Still inspect the host, containing
    // directories, query, fragment and the dimensions declared in the mail.
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let asset = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp"
        ) && matches!(
            stem.to_ascii_lowercase().replace('_', "-").as_str(),
            "logo-transparent" | "transparent-logo" | "track-order" | "track-shipment"
        )
    });
    (path.starts_with("/v1/p/") && path.ends_with(".gif"))
        || hints(&percent_decode_str(&url[..url::Position::BeforePath]).decode_utf8_lossy())
        || hints(if asset { directory } else { &path })
        || hints(&percent_decode_str(&url[url::Position::AfterPath..]).decode_utf8_lossy())
}

pub(crate) fn target(raw: &str) -> Result<Url> {
    // The parser silently repairs these, so the host it finds could differ from
    // the one the caller showed or approved.
    if raw.len() > MAX_URL || raw.chars().any(|c| c.is_control() || c == '\\') {
        return Err(Error::Invalid);
    }
    let (_, rest) = raw.split_once("://").ok_or(Error::Invalid)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', '%']) || raw.contains(['"', '<', '>']) {
        return Err(Error::Invalid);
    }
    let mut url = Url::parse(raw).map_err(|_| Error::Invalid)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Invalid);
    }
    // Rejects IP literals in every spelling, single labels and local suffixes.
    destination::origin(&url.origin().ascii_serialization())?;
    let host = url.domain().ok_or(Error::Invalid)?;
    if [
        ".localhost",
        ".local",
        ".internal",
        ".lan",
        ".home.arpa",
        ".onion",
    ]
    .iter()
    .any(|suffix| host.ends_with(suffix))
        || suspected_tracker(&url)
        || percent_decode_str(url.as_str())
            .decode_utf8_lossy()
            .contains(|c: char| c.is_control() || crate::mime::reorders(c))
    {
        return Err(Error::Invalid);
    }
    let path = percent_decode_str(url.path()).decode_utf8_lossy();
    if let Some((_, ext)) = path.rsplit_once('.')
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "svg" | "svgz" | "html" | "htm" | "xml" | "pdf" | "js"
        )
    {
        return Err(Error::Invalid);
    }
    url.set_fragment(None);
    Ok(url)
}

fn request(url: Url) -> Request {
    let mut request = Request::new(Method::GET, url);
    request.headers_mut().insert(
        ACCEPT,
        HeaderValue::from_static("image/png,image/jpeg,image/gif,image/webp"),
    );
    request
}

fn interpret(status: StatusCode, headers: &HeaderMap, body: impl Read) -> Result<Vec<u8>> {
    match status.as_u16() {
        200 => {}
        404 | 410 => return Err(Error::NotFound),
        408 | 429 | 500..=599 => return Err(Error::Server),
        // Includes redirects and partial content. An image host's 401 must not
        // look like an expired mail sign-in.
        _ => return Err(Error::Protocol),
    }
    let declared = declared_format(headers)?;
    if headers.contains_key(CONTENT_ENCODING) {
        return Err(Error::Protocol);
    }
    if headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Err(Error::TooLarge);
    }
    let mut bytes = Vec::new();
    body.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Offline)?;
    if checked_format(&bytes)? != declared {
        return Err(Error::Protocol);
    }
    Ok(bytes)
}

fn declared_format(headers: &HeaderMap) -> Result<Format> {
    let mut values = headers.get_all(CONTENT_TYPE).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Err(Error::Protocol);
    };
    let value = value.to_str().map_err(|_| Error::Protocol)?;
    let kind = value.split(';').next().unwrap_or_default().trim();
    match kind.to_ascii_lowercase().as_str() {
        "image/png" => Ok(Format::Png),
        // The second spelling is unregistered but common.
        "image/jpeg" | "image/jpg" => Ok(Format::Jpeg),
        "image/gif" => Ok(Format::Gif),
        "image/webp" => Ok(Format::WebP),
        _ => Err(Error::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io,
        net::{IpAddr, SocketAddr},
    };

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0";
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0";
    const WEBP: &[u8] = b"RIFF\x1a\0\0\0WEBPVP8L\x0d\0\0\0";

    fn headers(kind: &str) -> HeaderMap {
        HeaderMap::from_iter([(CONTENT_TYPE, HeaderValue::from_str(kind).unwrap())])
    }

    fn reply(status: u16, kind: &str, body: &[u8]) -> Result<Vec<u8>> {
        interpret(StatusCode::from_u16(status).unwrap(), &headers(kind), body)
    }

    #[test]
    fn unsafe_urls_stop_before_any_lookup() {
        for bad in [
            "",
            "logo.png",
            "//images.example.org/a.png",
            "http://images.example.org/a.png",
            "file:///etc/hosts",
            "data:image/png;base64,AAAA",
            "cid:logo",
            "https://images.example.org:8443/a.png",
            "https://images.example.org:0/a.png",
            "https://images.example.org:80/a.png",
            "https://user@images.example.org/a.png",
            "https://:secret@images.example.org/a.png",
            "https://localhost/a.png",
            "https://router/a.png",
            "https://printer.local/a.png",
            "https://db.internal/a.png",
            "https://images.example.org./a.png",
            "https://images..example.org/a.png",
            "https://127.0.0.1/a.png",
            "https://127.1/a.png",
            "https://0x7f000001/a.png",
            "https://2130706433/a.png",
            "https://0177.0.0.1/a.png",
            "https://%31%32%37.0.0.1/a.png",
            "https://\u{ff11}27.0.0.1/a.png",
            "https://8.8.8.8/a.png",
            "https://[::1]/a.png",
            "https://[::ffff:10.0.0.1]/a.png",
            "https://images.example.org\\@evil.example.com/a.png",
            "https://images.exam\nple.org/a.png",
            "https://images.example.org/a\t.png",
        ] {
            assert!(!eligible_url(bad), "{bad:?}");
            assert_eq!(fetch(bad), Err(Error::Invalid), "{bad:?}");
        }
        let long = format!("https://images.example.org/{}", "a".repeat(MAX_URL));
        assert_eq!(fetch(&long), Err(Error::Invalid));
    }

    #[test]
    fn tracker_policy_applies_to_complete_host_labels_and_decoded_urls() {
        for bad in [
            "https://EMLTRK.com/r.png",
            "https://a.b.emltrk.com/r.png",
            "https://mailtrack.io/r.png",
            "https://t.sidekickopen.com/e1.jpg",
            "https://cdn.example.org/%70ixel.png",
            "https://cdn.example.org/transparent.png",
            "https://cdn.example.org/track-order.png?open=123",
            "https://tracking.example.org/logo-transparent.png",
            "https://cdn.example.org/%70ixel/logo-transparent.png",
            "https://emltrk.com/track-order.png",
            "https://cdn.example.org/r?id=trackingpixel",
            "https://cdn.example.org/v1/p/id.gif",
            "https://cdn.example.org/hat.%73vg",
            "https://cdn.example.org/%E2%80%AE.png",
            "https://@cdn.example.org/hat.png",
        ] {
            assert!(!eligible_url(bad), "{bad}");
            assert_eq!(target(bad), Err(Error::Invalid), "{bad}");
        }
        for good in [
            "https://notemltrk.com/r.png",
            "https://emltrk.com.example.org/r.png",
            "https://cdn.example.org/hat.jpg?size=64",
            "https://cdn.example.org/logo-transparent.png",
            "https://cdn.example.org/Track_Order.webp?size=160",
        ] {
            assert!(eligible_url(good), "{good}");
        }
    }

    #[test]
    fn ordinary_urls_keep_their_path_and_query_but_not_the_fragment() {
        let url = target("HTTPS://Images.Example.ORG:443/r/a b.png?id=1&x=%2F#top").unwrap();
        assert_eq!(
            url.as_str(),
            "https://images.example.org/r/a%20b.png?id=1&x=%2F"
        );
    }

    #[test]
    fn requests_carry_no_identifying_headers() {
        let request = request(target("https://images.example.org/a.png").unwrap());
        assert_eq!(request.method(), Method::GET);
        assert!(request.body().is_none());
        assert_eq!(request.headers().keys().collect::<Vec<_>>(), [ACCEPT]);
    }

    #[test]
    fn one_nonpublic_answer_rejects_the_whole_host() {
        let checked = |ips: &[&str]| {
            destination::checked(
                ips.iter()
                    .map(|ip| SocketAddr::new(ip.parse::<IpAddr>().unwrap(), 0)),
            )
        };
        let public = ["93.184.215.14", "2606:4700::1111"];
        assert_eq!(checked(&public).unwrap().len(), 2);
        assert_eq!(checked(&[]), Err(Error::Offline));
        for bad in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.31.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::7f00:1",
            "::ffff:127.0.0.1",
            "::ffff:93.184.215.14",
            "64:ff9b::a00:1",
            "64:ff9b:1::a00:1",
            "2001::1",
            "2001:db8::1",
            "2002:a00:1::",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert_eq!(checked(&[bad]), Err(Error::Forbidden), "{bad}");
            assert_eq!(checked(&[public[0], bad]), Err(Error::Forbidden), "{bad}");
        }
    }

    #[test]
    fn matching_raster_images_are_returned_unchanged() {
        for (kind, body) in [
            ("image/png", PNG),
            ("IMAGE/JPEG", JPEG),
            ("image/jpg", JPEG),
            ("image/gif", GIF),
            ("image/gif", b"GIF87a\x01\0"),
            ("image/webp ; q=1", WEBP),
        ] {
            assert_eq!(reply(200, kind, body), Ok(body.to_vec()), "{kind}");
            assert_eq!(validate(body), Ok(()));
        }
    }

    #[test]
    fn active_unknown_or_truncated_data_is_rejected() {
        for bad in [
            &b""[..],
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"<?xml version=\"1.0\"?><svg/>",
            b"<!doctype html>",
            b"%PDF-1.7",
            b"\0\0\0\x20ftypavif",
            b"BM\0\0\0\0",
            b"II*\0",
            b"GIF88a\x01\0",
            b"RIFF\0\0\0\0WAVEfmt ",
            b"\x89PNG\r\n\x1a\n\0\0\0\x0dIDAT",
            b" \xff\xd8\xff\xe0",
            &PNG[..15],
            &JPEG[..3],
            &GIF[..5],
            &WEBP[..15],
        ] {
            assert_eq!(validate(bad), Err(Error::Unsupported), "{bad:?}");
            assert_eq!(reply(200, "image/png", bad), Err(Error::Unsupported));
        }
    }

    #[test]
    fn the_declared_type_must_be_single_allowed_and_true() {
        for kind in [
            "image/svg+xml",
            "text/html",
            "application/octet-stream",
            "image/*",
            "",
        ] {
            assert_eq!(reply(200, kind, PNG), Err(Error::Unsupported), "{kind}");
        }
        assert_eq!(reply(200, "image/jpeg", PNG), Err(Error::Protocol));
        assert_eq!(
            interpret(StatusCode::OK, &HeaderMap::new(), PNG),
            Err(Error::Protocol)
        );
        let mut twice = headers("image/png");
        twice.append(CONTENT_TYPE, HeaderValue::from_static("text/html"));
        assert_eq!(interpret(StatusCode::OK, &twice, PNG), Err(Error::Protocol));
        let mut packed = headers("image/png");
        packed.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        assert_eq!(
            interpret(StatusCode::OK, &packed, PNG),
            Err(Error::Protocol)
        );
    }

    struct Untouched;
    impl Read for Untouched {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("body must not be read")
        }
    }

    #[test]
    fn other_statuses_never_read_the_body() {
        for (status, error) in [
            (204, Error::Protocol),
            (206, Error::Protocol),
            (302, Error::Protocol),
            (401, Error::Protocol),
            (403, Error::Protocol),
            (404, Error::NotFound),
            (410, Error::NotFound),
            (429, Error::Server),
            (503, Error::Server),
        ] {
            let status = StatusCode::from_u16(status).unwrap();
            let result = interpret(status, &headers("image/png"), Untouched);
            assert_eq!(result, Err(error), "{status}");
        }
    }

    #[test]
    fn size_is_bounded_with_or_without_a_declared_length() {
        let mut exact = PNG.to_vec();
        exact.resize(MAX_BYTES, 0);
        assert_eq!(validate(&exact), Ok(()));
        assert_eq!(reply(200, "image/png", &exact).unwrap().len(), MAX_BYTES);
        exact.push(0);
        assert_eq!(validate(&exact), Err(Error::TooLarge));

        let kind = headers("image/png");
        let endless = PNG.chain(io::repeat(0));
        assert_eq!(
            interpret(StatusCode::OK, &kind, endless),
            Err(Error::TooLarge)
        );
        let mut declared = kind;
        declared.insert(CONTENT_LENGTH, HeaderValue::from(MAX_BYTES + 1));
        assert_eq!(
            interpret(StatusCode::OK, &declared, Untouched),
            Err(Error::TooLarge)
        );
    }

    #[test]
    fn an_interrupted_body_is_not_an_image() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::UnexpectedEof.into())
            }
        }
        assert_eq!(
            interpret(StatusCode::OK, &headers("image/png"), PNG.chain(Broken)),
            Err(Error::Offline)
        );
    }
}
