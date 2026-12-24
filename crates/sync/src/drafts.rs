//! Converts remote drafts. The caller may save the result again, so anything that
//! cannot be carried over exactly is refused instead of dropped.
use crate::{Error, Result, mime, outgoing, parse_mime};
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use mail_parser::{
    Encoding, HeaderName, HeaderValue, MessageParser, MessagePart, MimeHeaders, PartType,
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

type Source<'a> = mail_parser::Message<'a>;

/// Compares what the recipients would get: addresses, subject, text and files.
/// IDs, thread, schedule, file types and trailing space are not compared.
pub fn same_draft(a: &Draft, b: &Draft) -> bool {
    let text = |s: &str| {
        let lines: Vec<&str> = s.lines().map(str::trim_end).collect();
        lines.join("\n").trim_end().to_owned()
    };
    same_recipients(&a.to, &b.to)
        && same_recipients(&a.cc, &b.cc)
        && same_recipients(&a.bcc, &b.bcc)
        && a.subject.trim() == b.subject.trim()
        && text(&a.body) == text(&b.body)
        && same_files(&a.attachments, &b.attachments)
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
    let source = MessageParser::default()
        .parse(raw)
        .ok_or(Error::Unsupported)?;
    let parts = source
        .parts
        .iter()
        .filter_map(|p| exact(&source, p).transpose())
        .collect::<Result<Vec<_>>>()?;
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

/// Decodes a part without tolerance for damage. Containers have no bytes themselves.
fn exact<'a>(source: &'a Source<'_>, part: &MessagePart<'_>) -> Result<Option<Cow<'a, [u8]>>> {
    if matches!(part.body, PartType::Multipart(_)) {
        return Ok(None);
    }
    let raw = source
        .raw_message
        .get(part.offset_body as usize..part.offset_end as usize)
        .ok_or(Error::Unsupported)?;
    let container = part
        .content_type()
        .is_some_and(|c| c.ctype().eq_ignore_ascii_case("multipart"));
    if container || (part.is_encoding_problem && !raw.is_empty()) {
        return Err(Error::Unsupported);
    }
    Ok(Some(match part.encoding {
        Encoding::None => raw.into(),
        Encoding::QuotedPrintable => quoted_printable_decode(raw)
            .ok_or(Error::Unsupported)?
            .into(),
        Encoding::Base64 => {
            let text: Vec<u8> = raw
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            WIRE.decode(text).map_err(|_| Error::Unsupported)?.into()
        }
    }))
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
        } else if source
            .raw_message
            .get(header.offset_start as usize..header.offset_end as usize)
            .is_none_or(|raw| !raw.trim_ascii().is_empty())
        {
            return Err(Error::Unsupported);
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
