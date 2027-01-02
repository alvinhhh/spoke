//! Converts remote drafts. The caller may save the result again, so anything that
//! cannot be carried over exactly is refused instead of dropped.
use crate::{Error, Result, mime, outgoing, parse_mime};
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use mail_parser::{
    HeaderName, HeaderValue, MessageParser, MimeHeaders,
    decoders::quoted_printable::quoted_printable_decode,
};
use serde_json::Value;
use spoke_model::{Account, Attachment, Draft, Message};
use std::borrow::Cow;

/// Padding is optional in practice. Any other deviation means damaged data.
const WIRE: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// More than the headers of any draft that could be saved again. Malformed ones are
/// slow to read, so their size has to be limited.
const MAX_HEAD: usize = 128 * 1024;
const MAX_DEPTH: usize = 16;

type Source<'a> = mail_parser::Message<'a>;

#[derive(Clone, Copy)]
pub(crate) enum Purpose<'a> {
    Import,
    Compare([u8; 32], &'a str),
}

/// A discarded reply keeps only a fingerprint until provider cleanup. Use
/// exactly the identifiers that the MIME writer emits, including truncation.
pub fn reply_stamp(parent: Option<&Message>) -> Result<[u8; 32]> {
    let expected = parent
        .map(|m| mime::parent_id(&m.internet_id))
        .transpose()?
        .flatten();
    let references = parent
        .map(mime::references)
        .transpose()?
        .unwrap_or_default();
    stamp(expected, &references)
}

fn stamp(parent: Option<&str>, references: &[impl serde::Serialize]) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let data = serde_json::to_vec(&(parent, references)).map_err(|_| Error::Invalid)?;
    Ok(Sha256::digest(data).into())
}

/// A fresh version number alone is not evidence that another client edited the
/// draft. Before treating a new version as ours, rule out changes the editor
/// cannot represent. Saved drafts have a single plain body and optional files.
/// HTML used for a tracking pixel is added at submission, never at draft save.
pub(crate) fn check_source(raw: &[u8], expected_from: &str, expected: [u8; 32]) -> Result<()> {
    let (head, body) = split(raw);
    let source = headers(head)?;
    let mut from = false;
    let mut sender = false;
    for h in source.headers() {
        let seen = match h.name {
            HeaderName::From => &mut from,
            HeaderName::Sender => &mut sender,
            HeaderName::ReplyTo
            | HeaderName::DispositionNotificationTo
            | HeaderName::ResentFrom
            | HeaderName::ResentSender
            | HeaderName::ResentTo
            | HeaderName::ResentCc
            | HeaderName::ResentBcc => {
                return Err(Error::Conflict);
            }
            _ => continue,
        };
        let HeaderValue::Address(list) = &h.value else {
            return Err(Error::Conflict);
        };
        let mut addresses = list.iter();
        let matches = addresses
            .next()
            .and_then(|a| a.address())
            .is_some_and(|a| a.eq_ignore_ascii_case(expected_from));
        if *seen || !matches || addresses.next().is_some() {
            return Err(Error::Conflict);
        }
        *seen = true;
    }
    if !from {
        return Err(Error::Conflict);
    }
    let ids = |header, value: &HeaderValue<'_>| -> Result<Vec<String>> {
        if !source.headers().iter().any(|h| h.name == header) {
            return Ok(vec![]);
        }
        let list = value
            .as_text_list()
            .filter(|v| !v.is_empty())
            .ok_or(Error::Conflict)?;
        Ok(list.iter().map(ToString::to_string).collect())
    };
    let parent = ids(HeaderName::InReplyTo, source.in_reply_to())?;
    let references = ids(HeaderName::References, source.references())?;
    if parent.len() > 1 || stamp(parent.first().map(String::as_str), &references)? != expected {
        return Err(Error::Conflict);
    }
    if plain(&source) {
        return Ok(());
    }
    let kind = source.content_type().ok_or(Error::Conflict)?;
    if !kind.ctype().eq_ignore_ascii_case("multipart")
        || !kind
            .subtype()
            .is_some_and(|s| s.eq_ignore_ascii_case("mixed"))
    {
        return Err(Error::Conflict);
    }
    let boundary = kind.attribute("boundary").unwrap_or_default().trim_end();
    if boundary.is_empty() {
        return Err(Error::Conflict);
    }
    let parts = delimited(body, boundary)?;
    let (first, rest) = parts.split_first().ok_or(Error::Conflict)?;
    if !plain(&headers(split(first).0)?) {
        return Err(Error::Conflict);
    }
    for part in rest {
        let head = headers(split(part).0)?;
        // Spoke writes one body followed by individual files. A nested
        // multipart can contain alternatives that the editor cannot reproduce.
        if !head
            .content_disposition()
            .is_some_and(|d| d.is_attachment())
            || head
                .content_type()
                .is_some_and(|t| t.ctype().eq_ignore_ascii_case("multipart"))
        {
            return Err(Error::Conflict);
        }
    }
    Ok(())
}

fn headers(head: &[u8]) -> Result<Source<'_>> {
    if head.len() > MAX_HEAD {
        return Err(Error::Unsupported);
    }
    let source = MessageParser::default()
        .parse_headers(head)
        .ok_or(Error::Unsupported)?;
    let mut seen = std::collections::HashSet::new();
    for header in source.headers() {
        if matches!(
            header.name,
            HeaderName::ContentType
                | HeaderName::ContentDisposition
                | HeaderName::ContentTransferEncoding
                | HeaderName::Subject
                | HeaderName::InReplyTo
                | HeaderName::References
                | HeaderName::MessageId
        ) && !seen.insert(header.name.id())
        {
            return Err(Error::Conflict);
        }
    }
    Ok(source)
}

fn plain(source: &Source<'_>) -> bool {
    !source
        .content_disposition()
        .is_some_and(|d| d.is_attachment())
        && source.content_type().is_none_or(|t| {
            t.ctype().eq_ignore_ascii_case("text")
                && t.subtype().is_some_and(|s| s.eq_ignore_ascii_case("plain"))
                // In flowed text a trailing space can join two lines. Draft
                // comparison ignores those spaces and our writer emits fixed text.
                && !t
                    .attribute("format")
                    .is_some_and(|f| f.trim().eq_ignore_ascii_case("flowed"))
        })
}

pub(crate) fn check_graph_envelope(item: &Value, account: &Account) -> Result<()> {
    // Some mailboxes omit sender properties in the draft resource. The MIME
    // source must always identify the mailbox, including in that case.
    for field in ["from", "sender"] {
        if !item[field].is_null()
            && !item[field]["emailAddress"]["address"]
                .as_str()
                .is_some_and(|a| a.eq_ignore_ascii_case(&account.email))
        {
            return Err(Error::Conflict);
        }
    }
    if (!item["replyTo"].is_null() && !item["replyTo"].as_array().is_some_and(Vec::is_empty))
        || !item["body"]["contentType"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("text"))
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// Compares what the recipients would get: addresses, subject, text and files.
/// IDs, thread, schedule, file types and trailing space are not compared.
pub fn same_draft(a: &Draft, b: &Draft) -> bool {
    let text = |s: &str| {
        // `outgoing` makes the same changes to line endings and NUL.
        let s = s
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\0', "");
        let lines: Vec<&str> = s.lines().map(str::trim_end).collect();
        lines.join("\n").trim_end().to_owned()
    };
    let (Some(a_text), Some(b_text)) = (a.plain_body(), b.plain_body()) else {
        return false;
    };
    same_envelope(a, b)
        && a.subject.trim() == b.subject.trim()
        && text(&a_text) == text(&b_text)
        && same_files(&a.attachments, &b.attachments)
}

/// Compare each visible and blind recipient field using the same parser as delivery.
pub fn same_envelope(a: &Draft, b: &Draft) -> bool {
    same_recipients(&a.to, &b.to)
        && same_recipients(&a.cc, &b.cc)
        && same_recipients(&a.bcc, &b.bcc)
}

fn same_recipients(a: &str, b: &str) -> bool {
    match (mime::recipients(a), mime::recipients(b)) {
        (Ok(a), Ok(b)) => folded(a) == folded(b),
        // An unfinished list has no addresses to compare.
        _ => a.trim() == b.trim(),
    }
}

/// Turns a list into a set without regard to case. Servers can merge duplicates.
pub(crate) fn folded<S: AsRef<str>>(list: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut all: Vec<_> = list
        .into_iter()
        .map(|a| a.as_ref().to_ascii_lowercase())
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Compares names and bytes in any order. Servers rewrite types and encodings.
pub(crate) fn same_files(a: &[Attachment], b: &[Attachment]) -> bool {
    let files = |list: &[Attachment]| {
        let mut all: Vec<_> = list
            .iter()
            .map(|f| {
                let bytes = WIRE.decode(&f.data);
                (f.name.clone(), bytes.map_err(|_| f.data.clone()))
            })
            .collect();
        all.sort();
        all
    };
    a.len() == b.len() && files(a) == files(b)
}

/// Threads keep their parent. A new message must not become a reply to itself.
pub(crate) fn is_reply(message: &Message) -> bool {
    !message.in_reply_to.is_empty() || !message.references.is_empty()
}

/// Reads a MIME draft and reports whether it is a reply.
pub(crate) fn from_mime(raw: &[u8]) -> Result<(Draft, bool)> {
    let message = parse_mime(raw)?;
    let mut parts = Vec::new();
    decode(raw, MAX_DEPTH, &mut parts)?;
    let source = MessageParser::default()
        .parse_headers(split(raw).0)
        .ok_or(Error::Unsupported)?;
    let mut attachments = Vec::new();
    for file in &message.attachments {
        let bytes = STANDARD
            .decode(&file.data)
            .map_err(|_| Error::Unsupported)?;
        // Display tolerates damaged files. Here a strict decoder has to agree.
        if !parts.iter().any(|p| **p == *bytes) {
            return Err(Error::Unsupported);
        }
        attachments.push(attachment(&file.name, &file.mime, &bytes));
    }
    let reply = is_reply(&message);
    let draft = Draft {
        to: listed(&source, HeaderName::To)?,
        cc: listed(&source, HeaderName::Cc)?,
        bcc: listed(&source, HeaderName::Bcc)?,
        // The display form of a subject can be shortened.
        subject: line(source.subject().unwrap_or_default()),
        body: message.body,
        attachments,
        ..Default::default()
    };
    Ok((draft, reply))
}

/// Decodes every part without tolerance, so that damaged or missing bytes are
/// noticed. Attached messages are files and stay closed, because their nesting is
/// up to whoever wrote them.
fn decode<'a>(raw: &'a [u8], depth: usize, out: &mut Vec<Cow<'a, [u8]>>) -> Result<()> {
    let (head, body) = split(raw);
    if head.len() > MAX_HEAD {
        return Err(Error::Unsupported);
    }
    let headers = MessageParser::default().parse_headers(head);
    let kind = headers.as_ref().and_then(|h| h.content_type());
    if let Some(kind) = kind.filter(|k| k.ctype().eq_ignore_ascii_case("multipart")) {
        let boundary = kind.attribute("boundary").unwrap_or_default().trim_end();
        if depth == 0 || boundary.is_empty() {
            return Err(Error::Unsupported);
        }
        return delimited(body, boundary)?
            .into_iter()
            .try_for_each(|part| decode(part, depth - 1, out));
    }
    let encoding = headers
        .as_ref()
        .and_then(|h| h.content_transfer_encoding())
        .unwrap_or_default();
    out.push(match encoding.trim().to_ascii_lowercase().as_str() {
        "" | "7bit" | "8bit" | "binary" => body.into(),
        "quoted-printable" => quoted_printable_decode(body)
            .ok_or(Error::Unsupported)?
            .into(),
        "base64" => {
            let text: Vec<u8> = body
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            WIRE.decode(text).map_err(|_| Error::Unsupported)?.into()
        }
        _ => return Err(Error::Unsupported),
    });
    Ok(())
}

/// Separates the header from the body at the first empty line.
fn split(raw: &[u8]) -> (&[u8], &[u8]) {
    let mut at = 0;
    for line in raw.split_inclusive(|&b| b == b'\n') {
        if matches!(line, b"\r\n" | b"\n") {
            return (&raw[..at], &raw[at + line.len()..]);
        }
        at += line.len();
    }
    (raw, &[])
}

/// Returns the parts of a group. If it is not closed, its end was cut off.
fn delimited<'a>(body: &'a [u8], boundary: &str) -> Result<Vec<&'a [u8]>> {
    let mut parts = Vec::new();
    let mut start = None;
    let mut at = 0;
    for line in body.split_inclusive(|&b| b == b'\n') {
        let next = at + line.len();
        if let Some(rest) = line
            .strip_prefix(b"--")
            .and_then(|l| l.strip_prefix(boundary.as_bytes()))
        {
            let (closing, rest) = match rest.strip_prefix(b"--") {
                Some(rest) => (true, rest),
                None => (false, rest),
            };
            if rest.trim_ascii().is_empty() {
                if let Some(start) = start {
                    // The line ending before a delimiter belongs to the delimiter.
                    let part = &body[start..at];
                    let part = part.strip_suffix(b"\n").unwrap_or(part);
                    parts.push(part.strip_suffix(b"\r").unwrap_or(part));
                }
                if closing {
                    return Ok(parts);
                }
                start = Some(next);
            }
        }
        at = next;
    }
    Err(Error::Unsupported)
}

/// Collects every recipient of a header, which may be repeated. An entry without
/// an address, such as a name still being typed, must not disappear.
fn listed(source: &Source<'_>, name: HeaderName<'_>) -> Result<String> {
    let mut all = Vec::new();
    for header in source.headers().iter().filter(|h| h.name == name) {
        if let HeaderValue::Address(list) = &header.value {
            for entry in list.iter() {
                all.push(entry.address().ok_or(Error::Unsupported)?);
            }
        }
    }
    joined(all)
}

fn joined(addresses: Vec<&str>) -> Result<String> {
    if addresses.iter().any(|a| mime::address(a).is_err()) {
        return Err(Error::Unsupported);
    }
    Ok(addresses.join(", "))
}

/// Reads a message resource that includes its recipients, body and attachments.
pub(crate) fn from_graph(item: &Value) -> Result<Draft> {
    let list = |key: &str| {
        let entries = item
            .get(key)
            .and_then(Value::as_array)
            .ok_or(Error::Protocol)?;
        joined(
            entries
                .iter()
                .map(|e| {
                    let address = e["emailAddress"]["address"].as_str();
                    address.ok_or(Error::Unsupported)
                })
                .collect::<Result<_>>()?,
        )
    };
    let body = &item["body"];
    let content = body["content"].as_str().ok_or(Error::Protocol)?;
    let body = match body["contentType"].as_str() {
        Some(kind) if kind.eq_ignore_ascii_case("text") => content.replace("\r\n", "\n"),
        // An oversized body is an error here. The display helper would replace it.
        Some(kind) if kind.eq_ignore_ascii_case("html") => {
            let html = format!("Content-Type: text/html; charset=utf-8\r\n\r\n{content}");
            parse_mime(html.as_bytes())?.body
        }
        _ => return Err(Error::Protocol),
    };
    let files = item
        .get("attachments")
        .and_then(Value::as_array)
        .ok_or(Error::Protocol)?;
    if item.get("attachments@odata.nextLink").is_some() {
        return Err(Error::Unsupported);
    }
    let mut attachments = Vec::new();
    for file in files {
        // Outlook items and cloud links carry no bytes that could be kept.
        let ("#microsoft.graph.fileAttachment", Some(data)) = (
            file["@odata.type"].as_str().unwrap_or_default(),
            file["contentBytes"].as_str(),
        ) else {
            return Err(Error::Unsupported);
        };
        attachments.push(attachment(
            file["name"].as_str().unwrap_or_default(),
            file["contentType"].as_str().unwrap_or_default(),
            &WIRE.decode(data).map_err(|_| Error::Unsupported)?,
        ));
    }
    Ok(Draft {
        to: list("toRecipients")?,
        cc: list("ccRecipients")?,
        bcc: list("bccRecipients")?,
        subject: line(item["subject"].as_str().unwrap_or_default()),
        body,
        attachments,
        ..Default::default()
    })
}

fn line(text: &str) -> String {
    text.replace(
        |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
        " ",
    )
}

/// Adjusts names and types to what `outgoing` accepts. The bytes stay as they are.
fn attachment(name: &str, mime: &str, bytes: &[u8]) -> Attachment {
    let name: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '"' | '/' | '\\' | ':' | '\u{2028}' | '\u{2029}')
                && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(240)
        .collect();
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    let known = mime.len() <= 127
        && mime
            .split_once('/')
            .is_some_and(|(kind, subtype)| token(kind) && token(subtype));
    Attachment {
        name: if name.trim_matches([' ', '.']).is_empty() {
            "attachment".into()
        } else {
            name
        },
        mime: if known {
            mime.into()
        } else {
            "application/octet-stream".into()
        },
        data: STANDARD.encode(bytes),
    }
}

/// Binds a draft to its account and proves that it could be saved again.
pub(crate) fn checked(account: &Account, mut draft: Draft) -> Result<Draft> {
    draft.account_id = account.id.clone();
    match outgoing(account, &draft, None, "draft@spoke.invalid") {
        Ok(_) => Ok(draft),
        Err(Error::TooLarge) => Err(Error::TooLarge),
        Err(_) => Err(Error::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(raw: &str) -> Result<()> {
        check_source(raw.as_bytes(), "me@example.test", reply_stamp(None)?)
    }

    #[test]
    fn flowed_lines_cannot_confirm_a_fixed_text_upload() {
        let local = Draft {
            body: "First\nSecond".into(),
            ..Default::default()
        };
        let fixed = "From: me@example.test\r\nContent-Type: text/plain; format=fixed\r\n\r\n\
            First \r\nSecond";
        assert_eq!(compare(fixed), Ok(()));
        let flowed = fixed.replace("fixed", "flowed");
        let (copy, _) = from_mime(flowed.as_bytes()).unwrap();
        assert!(same_draft(&local, &copy));
        assert_eq!(compare(&flowed), Err(Error::Conflict));
    }

    #[test]
    fn mixed_drafts_require_a_fixed_body_and_individual_files() {
        let mixed = "From: me@example.test\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n\
            --B\r\nContent-Type: text/plain\r\n\r\nFirst \r\nSecond\r\n\
            --B\r\nContent-Disposition: attachment; filename=note.txt\r\n\
            Content-Type: text/plain\r\n\r\nNote\r\n--B--\r\n";
        assert_eq!(compare(mixed), Ok(()));
        let flowed = mixed.replacen("text/plain", "text/plain; format=\"Flowed\"; delsp=yes", 1);
        assert_eq!(compare(&flowed), Err(Error::Conflict));

        let nested = mixed.replace(
            "text/plain\r\n\r\nNote",
            "multipart/alternative; boundary=C\r\n\r\n\
             --C\r\nContent-Type: text/plain\r\n\r\nNote\r\n\
             --C\r\nContent-Type: text/html\r\n\r\n<b>Edited elsewhere</b>\r\n--C--",
        );
        let local = Draft {
            body: "First\nSecond\nNote".into(),
            ..Default::default()
        };
        assert!(matches!(
            from_mime(nested.as_bytes()),
            Err(Error::Unsupported)
        ));
        assert_eq!(compare(&nested), Err(Error::Conflict));

        // Without a disposition the selected alternative is visible in the
        // body. Matching that text alone cannot authorize an overwrite.
        let inline = nested.replace("Content-Disposition: attachment; filename=note.txt\r\n", "");
        let (copy, _) = from_mime(inline.as_bytes()).unwrap();
        assert!(same_draft(&local, &copy));
        assert_eq!(compare(&inline), Err(Error::Conflict));
    }
}
