//! Select literal web addresses from the same inert text that a reader sees.
//! No lookups, rewritten URLs, labels from markup or data from other messages.
use serde::Serialize;
use url::{Host, Url};

const MAX_BODY: usize = 256 * 1024;
const MAX_LINK: usize = 2048;
const MAX_LINKS: usize = 32;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebLink {
    /// Native string range. The URL must match this range even after decoding.
    pub start: usize,
    pub length: usize,
    pub host: String,
    pub url: String,
}

/// Keep the authority and path unambiguous across Foundation, URI and System.Uri.
/// The host is for inspection, never a claim that the destination is safe.
fn public_host(text: &str) -> Option<String> {
    if text.len() > MAX_LINK || !text.is_ascii() {
        return None;
    }
    let rest = text.strip_prefix("https://")?;
    let raw = rest.split(['/', '?', '#']).next()?;
    let (domain, suffix) = raw.rsplit_once('.')?;
    if raw.len() > 253
        || domain.is_empty()
        || suffix.len() < 2
        || !suffix.bytes().all(|b| b.is_ascii_alphabetic())
        || raw.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    let mut chars = text.bytes();
    let mut fragment = false;
    while let Some(b) = chars.next() {
        match b {
            b'%' if (0..2).all(|_| chars.next().is_some_and(|c| c.is_ascii_hexdigit())) => (),
            b'#' if !fragment => fragment = true,
            b if b.is_ascii_alphanumeric() || b"-._~:/?@!$&'()*+,;=".contains(&b) => (),
            _ => return None,
        }
    }
    let url = Url::parse(text).ok()?;
    let Host::Domain(host) = url.host()? else {
        return None;
    };
    if !host.eq_ignore_ascii_case(raw)
        || matches!(
            host.rsplit('.').next()?,
            "localhost" | "local" | "internal" | "home" | "lan" | "arpa" | "onion" | "invalid"
        )
    {
        return None;
    }
    // Reject paths changed by resolution of dot segments and any other
    // normalization except case and the optional slash after the authority.
    let tail = &rest[raw.len()..];
    let parsed = &url[url::Position::BeforePath..];
    if parsed != tail && (tail.starts_with('/') || parsed.strip_prefix('/') != Some(tail)) {
        return None;
    }
    Some(host.to_owned())
}

fn literal<'a>(mut text: &'a str, opener: Option<char>, rest: &str) -> Option<&'a str> {
    // The HTML reader writes label <destination>. A missing closing bracket
    // can mean that a long URL was wrapped, so don't offer its first line.
    if opener == Some('<') {
        return rest.starts_with('>').then_some(text);
    }
    let mut spare = text
        .matches(')')
        .count()
        .saturating_sub(text.matches('(').count());
    let mut closing = match opener {
        Some('[') => Some(']'),
        Some('\'') => Some('\''),
        _ => None,
    };
    loop {
        let trimmed = text.trim_end_matches(['.', ',', '!', '?', ';', ':']);
        // A mail client may have shortened a label in front of the real URL.
        if text[trimmed.len()..].contains("..") {
            return None;
        }
        text = trimmed;
        if spare > 0 && text.ends_with(')') {
            spare -= 1;
        } else if closing.is_some_and(|c| text.ends_with(c)) {
            closing = None;
        } else {
            return Some(text);
        }
        text = &text[..text.len() - 1];
    }
}

fn boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn in_body(body: &str) -> Vec<WebLink> {
    let mut links = Vec::new();
    let mut end = 0;
    let mut prior = 0;
    let mut utf16 = 0;
    let limit = boundary(body, body.len().min(MAX_BODY));
    for (start, _) in body[..limit].match_indices("https://") {
        if start < end {
            continue;
        }
        let opener = body[..start].chars().next_back();
        if opener.is_some_and(|c| !c.is_whitespace() && !matches!(c, '<' | '"' | '(' | '[' | '\''))
        {
            continue;
        }
        let stop = boundary(body, limit.min(start + MAX_LINK + 4));
        let found =
            body[start..stop].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'));
        end = start + found.unwrap_or(stop - start);
        if found.is_none() && stop < body.len() {
            continue; // Never offer the prefix of a truncated address.
        }
        let Some(text) = literal(&body[start..end], opener, &body[end..]) else {
            continue;
        };
        let Some(host) = public_host(text) else {
            continue;
        };
        if links.iter().any(|link: &WebLink| link.url == text) {
            continue;
        }
        utf16 += body[prior..start].encode_utf16().count();
        prior = start;
        links.push(WebLink {
            start: utf16,
            length: text.len(), // Only ASCII can pass public_host.
            host,
            url: text.to_string(),
        });
        if links.len() == MAX_LINKS {
            break;
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_ranges_follow_the_visible_utf16_text_in_order() {
        let body = "Review 🖼️\n<https://Press.example.com/a%20b?x=1&y=2#one> \
                    (https://press.example.com/q(1)).\nhttps://press.example.com/q(1) \
                    https://notes.example.com";
        let links = in_body(body);
        let utf16: Vec<_> = body.encode_utf16().collect();
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].start, "Review 🖼️\n<".encode_utf16().count());
        assert_eq!(links[0].host, "press.example.com");
        assert_eq!(links[0].url, "https://Press.example.com/a%20b?x=1&y=2#one");
        assert_eq!(links[1].url, "https://press.example.com/q(1)");
        assert_eq!(links[2].url, "https://notes.example.com");
        for link in links {
            let text = &utf16[link.start..link.start + link.length];
            assert_eq!(String::from_utf16(text).unwrap(), link.url);
        }
    }

    #[test]
    fn only_explicit_destinations_keep_trailing_punctuation() {
        let links = in_body("Plan <https://example.org/end.> https://example.org/?value=1,2,");
        assert_eq!(links[0].url, "https://example.org/end.");
        assert_eq!(links[1].url, "https://example.org/?value=1,2");
        for (text, url) in [
            (
                "See https://press.example.com/brief?set=2.",
                "https://press.example.com/brief?set=2",
            ),
            (
                "(https://press.example.com/brief?set=2).",
                "https://press.example.com/brief?set=2",
            ),
            (
                "(See https://press.example.com/brief.)",
                "https://press.example.com/brief",
            ),
            (
                "[https://press.example.com/b#proofs.]",
                "https://press.example.com/b#proofs",
            ),
            (
                "\"https://press.example.com/brief,\" they said",
                "https://press.example.com/brief",
            ),
            (
                "(see https://press.example.com.)",
                "https://press.example.com",
            ),
            (
                "(https://press.example.com/b(2)).",
                "https://press.example.com/b(2)",
            ),
            (
                "<https://press.example.com/b#proofs.>",
                "https://press.example.com/b#proofs.",
            ),
        ] {
            let links = in_body(text);
            assert_eq!(links.len(), 1, "{text}");
            assert_eq!(links[0].url, url);
        }
    }

    #[test]
    fn never_offer_a_wrapped_destination_or_a_visibly_shortened_label() {
        assert!(in_body("<https://press.example.com/print/\nbrief?set=2>").is_empty());
        assert!(in_body("see <https://press.example.com/repor").is_empty());
        let links =
            in_body("https://shop.example.com/ord... <https://shop.example.com/orders/12345>");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "https://shop.example.com/orders/12345");
    }

    #[test]
    fn do_not_offer_non_web_or_ambiguous_destinations() {
        for text in [
            "http://abc.com",
            "mailto:test@abc.com",
            "file:///tmp/a",
            "javascript:alert(1)",
            "https://a@b.com",
            "https://a:b@c.com",
            "https://@abc.com",
            "https://abc.com:443/",
            "https://abc.com:/",
            "https://abc.com%40else.com",
            "https://abc.com\\@else.com",
            "https://abcd",
            "https://127.0.0.1/",
            "https://0x7f.0x000001",
            "https://[::1]/",
            "https://server.local",
            "https://test.localhost",
            "https://service.internal",
            "https://-abc.net",
            "https://a-.org",
            "https://x..org",
            "https://a.b_/i",
            "https://café.com",
            "https://abc.com/\u{202e}txt",
            "https://abc.com/\u{0}x",
            "https://abc.com/../inner",
            "https://abc.com/%2E%2e/s",
            "https://abc.com/%XY",
            "https://abc.com/%",
            "https://abc.com/%2",
            "https://abc.com/##",
            "prefixhttps://abc.org",
            "https://abc.com:80?url=https://other.example.org",
            "https://a.com/bad{segment}",
            "https://a.co.uk:8443/",
        ] {
            assert!(in_body(text).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn bounded_even_when_the_body_or_address_ends_mid_character() {
        let prefix = "https://press.example.com/";
        let exact = format!("{prefix}{}", "x".repeat(MAX_LINK - prefix.len()));
        assert_eq!(in_body(&exact).len(), 1);
        assert!(in_body(&(exact.clone() + "x")).is_empty());
        assert!(in_body(&(exact + "xx🎞")).is_empty());
        let near_cut = " ".repeat(MAX_BODY - prefix.len() - 1);
        assert!(in_body(&format!("{near_cut}{prefix}✅tail")).is_empty());
        let long = (0..100)
            .map(|i| format!("{prefix}{i} "))
            .collect::<String>();
        assert_eq!(in_body(&long).len(), MAX_LINKS);
    }
}
