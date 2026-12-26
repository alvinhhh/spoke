//! Plain-text attachment previews are inert. The reader never opens a
//! document converter, a web view, or a copy in a temporary directory.
use super::{Attachment, Error, Result};

pub(super) const LIMIT: i64 = 256 * 1024;

#[derive(PartialEq, Eq)]
enum Charset {
    Utf8,
    Ascii,
}

fn allowed(item: &Attachment, bytes: i64) -> Option<Charset> {
    let name = &item.name;
    if !(0..=LIMIT).contains(&bytes)
        || name.len() <= 4
        || name.len() > 1024
        || !name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".txt")
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch,'/'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    let mut params = item.mime.split(';').map(str::trim);
    if !params.next()?.eq_ignore_ascii_case("text/plain") || item.mime.chars().any(char::is_control)
    {
        return None;
    }
    let Some(param) = params.next() else {
        return Some(Charset::Utf8);
    };
    let (attr, value) = param.split_once('=')?;
    if params.next().is_some() || !attr.trim().eq_ignore_ascii_case("charset") {
        return None;
    }
    let value = value.trim();
    let unquoted = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    if unquoted.eq_ignore_ascii_case("utf-8") {
        Some(Charset::Utf8)
    } else if unquoted.eq_ignore_ascii_case("us-ascii") {
        Some(Charset::Ascii)
    } else {
        None
    }
}

pub(super) fn supported(item: &Attachment, bytes: i64) -> bool {
    allowed(item, bytes).is_some()
}

pub(super) fn decode(item: &Attachment, data: Vec<u8>) -> Result<String> {
    let charset = allowed(item, data.len() as i64).ok_or(Error::Invalid)?;
    if charset == Charset::Ascii && !data.is_ascii() {
        return Err(Error::Invalid);
    }
    let mut text = String::from_utf8(data).map_err(|_| Error::Invalid)?;
    if text.starts_with('\u{feff}') {
        text.drain(..3);
    }
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
    {
        return Err(Error::Invalid);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, mime: &str) -> Attachment {
        Attachment {
            name: name.into(),
            mime: mime.into(),
            data: String::new(),
        }
    }
    #[test]
    fn only_small_plain_text_can_request_a_preview() {
        for mime in [
            "TEXT/PLAIN",
            "text/plain; charset=\"utf-8\"",
            "text/plain;charset=US-ASCII",
        ] {
            let item = file("合同.TXT", mime);
            assert!(supported(&item, 0));
            assert!(supported(&item, LIMIT));
            assert!(!supported(&item, -1));
            assert!(!supported(&item, LIMIT + 1));
            assert_eq!(
                decode(&item, vec![b'a'; LIMIT as usize + 1]),
                Err(Error::Invalid)
            );
        }
        for mime in [
            "",
            "text/html",
            "application/octet-stream",
            "text/plain; charset=latin1",
            "text/plain; charset=utf-8; charset=us-ascii",
            "text/plain\n",
        ] {
            assert!(!supported(&file("offer.txt", mime), 1));
        }
        for name in [
            ".txt",
            "../offer.txt",
            r"C:\site.txt",
            "screen\u{202e}.txt",
            "a.txt.html",
            "a\0.txt",
        ] {
            assert!(!supported(&file(name, "text/plain"), 1));
        }
    }
    #[test]
    fn preview_preserves_literal_text_and_rejects_malformed_content() {
        let item = file("quote.txt", "text/plain");
        let text = "<img src='https://invalid.example'>\r\n👩‍💻\t漢字\n[go](file:///x)";
        let bytes = format!("\u{feff}{text}").into_bytes();
        assert_eq!(decode(&item, bytes).unwrap(), text);
        for bytes in [vec![0xff], vec![0], vec![0x1b], vec![127], vec![0xc2, 0x80]] {
            assert_eq!(decode(&item, bytes), Err(Error::Invalid));
        }
        let ascii = file("quote.txt", "text/plain; charset=US-ASCII");
        assert_eq!(
            decode(&ascii, text.as_bytes().to_owned()),
            Err(Error::Invalid)
        );
    }
}
