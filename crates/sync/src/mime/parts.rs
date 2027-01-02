//! Splits a message into headers, body text and files.
//! Every part stays a slice of the message, so files keep their exact bytes and
//! nesting never repeats work over the rest of the message.
use super::{
    MAX_ATTACHMENTS, MAX_HEADER, RECEIPT, SENDING_APP, bare_id, filename, html, media_type,
    newlines, recipients, sending_app,
};
use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use mail_parser::{
    Message as Headers, MessageParser, MimeHeaders, decoders::charsets::map::charset_decoder,
};
use spoke_model::{Attachment, SendingApp};
use std::borrow::Cow;

const MAX_DEPTH: usize = 32;
const MAX_PARTS: usize = 2 * MAX_ATTACHMENTS;
const MAX_RECIPIENTS: usize = 1024 * 1024;
const MAX_RECIPIENT: usize = 2048;

/// Fields that are read once, with the bytes kept of each. The last one wins.
const CONTENT: [(&str, usize); 4] = [
    ("Content-Disposition", 8192),
    ("Content-ID", MAX_HEADER),
    ("Content-Transfer-Encoding", 256),
    ("Content-Type", 8192),
];
const ENVELOPE: [(&str, usize); 7] = [
    ("Date", 256),
    ("From", 8192),
    ("In-Reply-To", 65536),
    ("Message-ID", 8192),
    ("References", 256 * 1024),
    ("Reply-To", 8192),
    ("Subject", 8192),
];
const RECIPIENTS: [&str; 3] = ["To", "Cc", "Bcc"];

pub(super) struct Entity<'a> {
    pub headers: Headers<'static>,
    pub receipt_requested: bool,
    pub auto_submitted: bool,
    pub sent_with: Option<SendingApp>,
    body: &'a [u8],
    duplicate_id: bool,
}

impl<'a> Entity<'a> {
    pub fn message(raw: &'a [u8]) -> Result<Self> {
        Self::read(raw, &[&ENVELOPE, &CONTENT], &RECIPIENTS)
    }

    fn part(raw: &'a [u8]) -> Result<Self> {
        Self::read(raw, &[&CONTENT], &[])
    }

    fn is_attachment(&self) -> bool {
        self.headers
            .content_disposition()
            .is_some_and(|d| d.is_attachment())
    }

    fn read(raw: &'a [u8], single: &[&[(&str, usize)]], lists: &[&str]) -> Result<Self> {
        let (head, body) = split(raw);
        let (block, receipt_requested, auto_submitted, sent_with, duplicate_id) =
            relevant(head, single, lists);
        let headers = MessageParser::new()
            .parse_headers(&block)
            .ok_or(Error::Protocol)?
            .into_owned();
        Ok(Self {
            headers,
            body,
            receipt_requested,
            auto_submitted,
            sent_with,
            duplicate_id,
        })
    }

    /// Returns the text to show and every file, including files inside versions
    /// of the text that are not shown.
    pub fn content(&self, images: &mut html::Images) -> Result<(html::Body, Vec<Attachment>)> {
        let root = Node::new(
            self,
            Place::First,
            false,
            0,
            &mut { MAX_PARTS },
            &mut Vec::new(),
        )?;
        let mut files = Vec::new();
        root.files(&mut files, images)?;
        Ok((root.text(images, true)?, files))
    }
}

/// Length of the first line, including its ending.
fn line(text: &[u8]) -> usize {
    text.iter()
        .position(|&b| b == b'\n')
        .map_or(text.len(), |n| n + 1)
}

fn folded(text: &[u8]) -> bool {
    text.starts_with(b" ") || text.starts_with(b"\t")
}

/// Splits a header field into its name and value.
fn field(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = text.iter().position(|&b| b == b':')?;
    let name = text[..colon].trim_ascii_end();
    let valid = !name.is_empty() && name.iter().all(u8::is_ascii_graphic);
    valid.then_some((name, &text[colon + 1..]))
}

/// Separates the header from the body. If the blank line is missing or follows
/// text that is not a header, the body starts after the last header field. A
/// delimiter is never part of a header.
fn split(raw: &[u8]) -> (&[u8], &[u8]) {
    let (mut at, mut last) = (0, 0);
    while at < raw.len() {
        let start = at;
        at += line(&raw[at..]);
        let text = &raw[start..at];
        let blank = matches!(text, b"\r\n" | b"\n");
        if blank || text.starts_with(b"--") {
            let body = if blank && last == start { at } else { last };
            return (&raw[..last], &raw[body..]);
        }
        let continues = folded(text) && start > 0 && last == start;
        if continues || (!folded(text) && field(text).is_some()) {
            last = at;
        }
    }
    raw.split_at(last)
}

/// Copies the wanted fields. Encoded words are costly to retry when malformed,
/// so single fields are capped and recipients are read one at a time.
fn relevant(
    head: &[u8],
    single: &[&[(&str, usize)]],
    lists: &[&str],
) -> (Vec<u8>, bool, bool, Option<SendingApp>, bool) {
    // The header reader returns nothing for an empty block.
    let mut block = b"MIME-Version: 1.0\r\n".to_vec();
    let mut add = |name: &str, value: &[u8], limit: usize| {
        block.extend_from_slice(name.as_bytes());
        block.extend_from_slice(b": ");
        block.extend_from_slice(value[..value.len().min(limit)].trim_ascii());
        block.extend_from_slice(b"\r\n");
    };
    let mut found: Vec<(&str, usize, &[u8])> = Vec::new();
    let mut receipt: Option<&[u8]> = None;
    let mut automatic = false;
    let mut app: Option<&[u8]> = None;
    let mut duplicate_id = false;
    let mut room = MAX_RECIPIENTS;
    let mut rest = head;
    while !rest.is_empty() {
        let mut end = line(rest);
        while folded(&rest[end..]) {
            end += line(&rest[end..]);
        }
        let (text, tail) = rest.split_at(end);
        rest = tail;
        let Some((name, value)) = field(text) else {
            continue;
        };
        let known = |wanted: &str| name.eq_ignore_ascii_case(wanted.as_bytes());
        if !lists.is_empty() && known("Auto-Submitted") {
            automatic |= super::automatic(value);
        } else if !lists.is_empty() && SENDING_APP.iter().any(|f| known(f)) {
            // Several declarations are ambiguous, even if they agree.
            app = Some(if app.is_none() { value } else { b"" });
        } else if !lists.is_empty() && known(RECEIPT) {
            // RFC 8098 allows one request in the message header. Never retain
            // a return address or treat the request as permission to reply.
            receipt = Some(if receipt.is_none() { value } else { b"" });
        } else if let Some(&(wanted, limit)) = single.iter().copied().flatten().find(|f| known(f.0))
        {
            duplicate_id |= wanted == "Content-ID" && found.iter().any(|f| f.0 == wanted);
            found.retain(|f| f.0 != wanted);
            found.push((wanted, limit, value));
        } else if let Some(wanted) = lists.iter().find(|f| known(f)) {
            for entry in entries(value) {
                room = room.saturating_sub(entry.len() + 1);
                if room == 0 {
                    break;
                }
                add(wanted, entry, MAX_RECIPIENT);
            }
        }
    }
    for (name, limit, value) in found {
        add(name, value, limit);
    }
    (
        block,
        receipt.is_some_and(valid_request),
        automatic,
        app.and_then(sending_app),
        duplicate_id,
    )
}

fn valid_request(value: &[u8]) -> bool {
    if value.len() > MAX_HEADER {
        return false;
    }
    let Ok(value) = std::str::from_utf8(value) else {
        return false;
    };
    let unfolded = value
        .lines()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\t', " ");
    !unfolded.contains(';') && recipients(&unfolded).is_ok_and(|addresses| !addresses.is_empty())
}

/// Splits a recipient list at commas outside quotes and comments.
fn entries(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    let (mut quoted, mut escaped, mut comments) = (false, false, 0usize);
    list.split(move |&b| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match b {
            b'\\' => escaped = quoted || comments > 0,
            b'"' if comments == 0 => quoted = !quoted,
            b'(' if !quoted => comments += 1,
            b')' if !quoted => comments = comments.saturating_sub(1),
            _ => {}
        }
        b == b',' && !quoted && comments == 0
    })
}

/// Returns the parts between delimiter lines, or none if the boundary is unused.
/// Parts after a closing delimiter are kept because some senders reuse a boundary.
fn delimited<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let mut parts = Vec::new();
    let mut start = None;
    let mut at = 0;
    while at < body.len() && parts.len() <= MAX_PARTS {
        let next = at + line(&body[at..]);
        if let Some(rest) = body[at..next]
            .strip_prefix(b"--")
            .and_then(|s| s.strip_prefix(boundary.as_bytes()))
        {
            let closing = rest.starts_with(b"--");
            if rest[if closing { 2 } else { 0 }..].trim_ascii().is_empty() {
                if let Some(start) = start {
                    // The line ending before a delimiter belongs to the delimiter.
                    let part = &body[start..at];
                    let part = part.strip_suffix(b"\n").unwrap_or(part);
                    parts.push(part.strip_suffix(b"\r").unwrap_or(part));
                }
                start = (!closing).then_some(next);
            }
        }
        at = next;
    }
    parts.extend(start.map(|start| &body[start..]));
    parts
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    First,
    Later,
    Version,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Plain,
    Html,
    File,
}

enum Transfer {
    Identity,
    Base64,
    QuotedPrintable,
}

struct Leaf<'a> {
    role: Role,
    id: Option<String>,
    inline: bool,
    scope: Vec<usize>,
    mime: String,
    name: Option<String>,
    charset: Option<String>,
    transfer: Transfer,
    data: &'a [u8],
}

#[derive(Clone, Copy, PartialEq)]
enum GroupKind {
    Alternative,
    Related,
    Mixed,
    Other,
}

enum Node<'a> {
    Leaf(Leaf<'a>),
    Group {
        kind: GroupKind,
        id: Option<String>,
        nodes: Vec<Node<'a>>,
    },
}

impl<'a> Node<'a> {
    fn new(
        entity: &Entity<'a>,
        place: Place,
        digest: bool,
        depth: usize,
        room: &mut usize,
        scope: &mut Vec<usize>,
    ) -> Result<Self> {
        *room = room.checked_sub(1).ok_or(Error::TooLarge)?;
        let headers = &entity.headers;
        let id = headers
            .content_id()
            .filter(|id| id.len() <= super::MAX_ID)
            .map(str::to_owned);
        let declared = headers.content_type();
        let (kind, subtype) = match declared {
            Some(c) => (c.ctype(), c.subtype()),
            None if digest => ("message", Some("rfc822")),
            None => ("text", None),
        };
        // An explicit attachment covers the entire multipart, including its resources.
        let attached = entity.is_attachment();
        let mut parts = Vec::new();
        if kind == "multipart"
            && !attached
            && depth < MAX_DEPTH
            && let Some(boundary) = declared.and_then(|c| c.attribute("boundary"))
            && !boundary.trim_end().is_empty()
        {
            parts = delimited(entity.body, boundary.trim_end());
        }
        if !parts.is_empty() {
            let kind = match subtype {
                Some("alternative") => GroupKind::Alternative,
                Some("related") => GroupKind::Related,
                Some("mixed") => GroupKind::Mixed,
                _ => GroupKind::Other,
            };
            let versions = kind == GroupKind::Alternative;
            let related = kind == GroupKind::Related;
            let start = declared
                .and_then(|c| c.attribute("start"))
                .map(|id| bare_id(id.trim()))
                .filter(|id| !id.is_empty());
            let mut root = None;
            let mut fallback = None;
            let mut nodes = Vec::new();
            // Each remaining-part count uniquely identifies a subtree. Resources
            // in a related group or an alternative belong only to that subtree.
            if related {
                scope.push(*room);
            }
            for part in parts {
                let part = Entity::part(part)?;
                let requested = related && start.is_some() && part.headers.content_id() == start;
                let place = match place {
                    _ if versions => Place::Version,
                    _ if requested => Place::First,
                    Place::Later => Place::Later,
                    _ if related || nodes.is_empty() => Place::First,
                    _ => Place::Later,
                };
                let digest = subtype == Some("digest");
                if versions {
                    scope.push(*room);
                }
                let node = Self::new(&part, place, digest, depth + 1, room, scope)?;
                if versions {
                    scope.pop();
                }
                if related && node.shows(|role| role != Role::File) {
                    fallback.get_or_insert(nodes.len());
                    if requested {
                        root.get_or_insert(nodes.len());
                    }
                }
                nodes.push(node);
            }
            // The related root's Content-ID can appear after its resources. Fall
            // back to the first displayable part without reordering the files.
            if related {
                scope.pop();
                let root = root.or(fallback);
                for (index, node) in nodes.iter_mut().enumerate() {
                    if Some(index) != root {
                        node.make_resource();
                    }
                }
            }
            return Ok(Self::Group { kind, id, nodes });
        }
        let name = headers.attachment_name();
        let file = (place == Place::Later && name.is_some()) || attached;
        let role = match (kind, subtype) {
            _ if file => Role::File,
            ("text", None | Some("plain")) => Role::Plain,
            ("text", Some("html")) => Role::Html,
            // A group without usable parts still holds what the sender wrote.
            ("multipart", _) if depth < MAX_DEPTH => Role::Plain,
            _ => Role::File,
        };
        let mime = subtype.map_or_else(String::new, |s| format!("{kind}/{s}"));
        Ok(Self::Leaf(Leaf {
            role,
            id,
            inline: !entity.duplicate_id
                && headers.content_disposition().is_none_or(|d| d.is_inline()),
            scope: scope.clone(),
            mime: if media_type(&mime) && kind != "multipart" {
                mime
            } else {
                "application/octet-stream".into()
            },
            name: name.map(str::to_owned),
            charset: declared
                .and_then(|c| c.attribute("charset"))
                .map(|c| c.trim().to_ascii_lowercase()),
            transfer: Transfer::new(headers.content_transfer_encoding().unwrap_or_default()),
            data: entity.body,
        }))
    }

    fn make_resource(&mut self) {
        match self {
            Self::Leaf(leaf) => leaf.role = Role::File,
            Self::Group { nodes, .. } => nodes.iter_mut().for_each(Self::make_resource),
        }
    }

    fn shows(&self, wanted: impl Fn(Role) -> bool + Copy) -> bool {
        match self {
            Self::Leaf(leaf) => wanted(leaf.role),
            Self::Group { nodes, .. } => nodes.iter().any(|n| n.shows(wanted)),
        }
    }

    fn text(&self, images: &mut html::Images, show: bool) -> Result<html::Body> {
        match self {
            Self::Leaf(leaf) => leaf.text(images, show),
            Self::Group { kind, nodes, .. } if *kind != GroupKind::Alternative => {
                // Count body parts before suppressing plain text. A separate note
                // disqualifies a mixed alternative, but attached files do not.
                let mixed_bodies = nodes
                    .iter()
                    .filter(|n| *kind == GroupKind::Mixed && n.shows(|role| role != Role::File))
                    .take(3)
                    .count();
                let keep = show || *kind == GroupKind::Related || mixed_bodies == 1;
                let mut body = html::Body::default();
                for node in nodes {
                    // Inspect images even in versions we won't display.
                    let part = node.text(images, show)?;
                    if keep
                        && (!part.text.trim().is_empty()
                            || part.has_images()
                            || part.has_fragment())
                    {
                        let footer = mixed_bodies == 2
                            && matches!(node, Self::Leaf(leaf) if leaf.role == Role::Plain && leaf.mime == "text/plain");
                        body.append(part, footer);
                    }
                }
                Ok(body)
            }
            Self::Group { nodes, .. } => {
                // Prefer the sender's plain text, then the last and fullest version.
                let html = |n: &&Node| n.shows(|role| role == Role::Html);
                let mut selected = html::Body::default();
                for node in nodes.iter().filter(|n| !html(n)) {
                    let part = node.text(images, show && selected.text.is_empty())?;
                    if !part.text.trim().is_empty() {
                        selected = part;
                    }
                }
                let plain = !selected.text.is_empty();
                // Each alternative starts with the same surrounding pictures.
                // Keep counting remote images across all parts, but a discarded
                // version must not exhaust the selected version's local slots.
                let inherited = images.embedded.clone();
                for node in nodes.iter().rev().filter(html) {
                    let previous = std::mem::replace(&mut images.embedded, inherited.clone());
                    let part = node.text(images, show && selected.text.is_empty())?;
                    if !part.text.trim().is_empty() {
                        selected = part;
                        continue;
                    } else if !selected.has_images() && (part.has_images() || part.has_fragment()) {
                        if plain {
                            selected.use_images(part);
                            continue;
                        } else if selected.text.is_empty()
                            && (part.has_images() || !selected.has_fragment())
                        {
                            selected = part;
                            continue;
                        }
                    }
                    images.embedded = previous;
                }
                Ok(selected)
            }
        }
    }

    fn files(&self, out: &mut Vec<Attachment>, images: &mut html::Images) -> Result<()> {
        match self {
            Self::Leaf(leaf) => {
                if let Some(id) = &leaf.id {
                    let displayable = leaf.role == Role::File
                        && leaf.inline
                        && matches!(
                            leaf.mime.as_str(),
                            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
                        );
                    images.register(id, displayable.then_some(out.len()), &leaf.scope);
                }
                if leaf.role != Role::File {
                    return Ok(());
                }
                if out.len() >= MAX_ATTACHMENTS {
                    return Err(Error::TooLarge);
                }
                out.push(Attachment {
                    name: filename(leaf.name.as_deref().unwrap_or("attachment")),
                    mime: leaf.mime.clone(),
                    data: STANDARD.encode(leaf.transfer.decode(leaf.data)),
                });
                Ok(())
            }
            Self::Group { nodes, id, .. } => {
                if let Some(id) = id {
                    images.register(id, None, &[]);
                }
                nodes.iter().try_for_each(|n| n.files(out, images))
            }
        }
    }
}

impl Leaf<'_> {
    fn text(&self, images: &mut html::Images, show: bool) -> Result<html::Body> {
        if self.role == Role::File || (!show && self.role == Role::Plain) {
            return Ok(html::Body::default());
        }
        let bytes = self.transfer.decode(self.data);
        let text = match self.charset.as_deref() {
            // Mail labelled as ASCII, or not at all, is usually UTF-8 or Windows-1252.
            None | Some("" | "ascii" | "us-ascii") => match std::str::from_utf8(&bytes) {
                Ok(text) => text.to_owned(),
                Err(_) => decode(&bytes, "windows-1252"),
            },
            Some(charset) => decode(&bytes, charset),
        };
        let text = text.trim_start_matches('\u{feff}');
        match self.role {
            Role::Html => {
                images.scope.clone_from(&self.scope);
                html::to_text(text, images, show)
            }
            _ => Ok(html::Body::plain(newlines(text))),
        }
    }
}

fn decode(bytes: &[u8], charset: &str) -> String {
    charset_decoder(charset.as_bytes()).map_or_else(
        || String::from_utf8_lossy(bytes).into_owned(),
        |decoder| decoder(bytes),
    )
}

impl Transfer {
    fn new(name: &str) -> Self {
        let name = name
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        if name.eq_ignore_ascii_case("base64") {
            Self::Base64
        } else if name.eq_ignore_ascii_case("quoted-printable") {
            Self::QuotedPrintable
        } else {
            Self::Identity
        }
    }

    fn decode<'a>(&self, data: &'a [u8]) -> Cow<'a, [u8]> {
        match self {
            Self::Identity => data.into(),
            Self::Base64 => base64(data),
            Self::QuotedPrintable => quoted_printable(data).into(),
        }
    }
}

/// Skips characters outside the alphabet, as RFC 2045 requires. If there are many
/// of them, the data was never base64 and stays as it is.
fn base64(data: &[u8]) -> Cow<'_, [u8]> {
    let value = |b: &u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let foreign = |b: &&u8| value(b).is_none() && !matches!(b, b'\r' | b'\n');
    let mut runs = data.split(|&b| b == b'=');
    let first = runs.next().unwrap_or_default();
    if first.iter().filter(foreign).count() > first.len() / 16 {
        return data.into();
    }
    // Some senders pad every line. Other text after padding, such as a footer
    // that was added in transit, is not part of the data.
    let later = runs.take_while(|run| run.iter().find(foreign).is_none());
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 2);
    for run in std::iter::once(first).chain(later) {
        let (mut chunk, mut bits) = (0u32, 0);
        for value in run.iter().filter_map(value) {
            chunk = chunk << 6 | u32::from(value);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((chunk >> bits) as u8);
            }
        }
    }
    out.into()
}

fn quoted_printable(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut rest = data;
    while !rest.is_empty() {
        let (line, tail) = rest.split_at(line(rest));
        rest = tail;
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        let ending = &line[text.len()..];
        // Space before a line ending was added in transit.
        let kept = text
            .iter()
            .rposition(|b| !matches!(b, b' ' | b'\t'))
            .map_or(0, |n| n + 1);
        let (mut text, ending) = match text[..kept].strip_suffix(b"=") {
            Some(text) => (text, &b""[..]),
            None => (&text[..kept], ending),
        };
        while let Some((&b, tail)) = text.split_first() {
            text = tail;
            if b == b'='
                && let [high, low, tail @ ..] = tail
                && let (Some(high), Some(low)) = (hex(*high), hex(*low))
            {
                out.push(high << 4 | low);
                text = tail;
            } else {
                out.push(b);
            }
        }
        out.extend_from_slice(ending);
    }
    out
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|n| n as u8)
}

#[cfg(test)]
mod tests {
    use crate::parse_mime;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn inline_jpg_alias_resolves_to_its_attachment() {
        let raw = concat!(
            "Content-Type: multipart/related; boundary=r\r\n\r\n",
            "--r\r\nContent-Type: text/html\r\n\r\n",
            "<table><tr><td width=1><img src=cid:hat width=64></td></tr></table>\r\n",
            "--r\r\nContent-Type: image/jpg\r\nContent-ID: <hat>\r\n",
            "Content-Disposition: inline; filename=hat.jpg\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n/9j/4A==\r\n--r--\r\n",
        );
        let message = parse_mime(raw.as_bytes()).unwrap();
        assert_eq!(message.body_images.len(), 1);
        assert_eq!(
            message.body_images[0].source,
            spoke_model::ImageSource::Attachment(0)
        );
        assert_eq!(message.attachments[0].name, "hat.jpg");
    }

    #[test]
    fn related_start_selects_the_named_html_body_after_inline_resources() {
        let raw = concat!(
            "Content-Type: multipart/related; boundary=r; type=\"text/html\";\r\n",
            " start=\"<Body@example.test>\"\r\n\r\n",
            "--r\r\nContent-Type: text/html; name=preview.html\r\n",
            "Content-ID: <preview@example.test>\r\n\r\n",
            "<p>Preview</p><img src=https://preview.invalid/photo>\r\n",
            "--r\r\nContent-Type: image/png\r\nContent-ID: <logo@example.test>\r\n",
            "Content-Disposition: inline; filename=logo.png\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\nAP8B\r\n",
            "--r\r\nContent-Type: text/html; charset=windows-1252\r\n",
            "Content-ID: <Body@example.test>\r\n",
            "Content-Transfer-Encoding: quoted-printable\r\n\r\n",
            "<p>R=E9sum=E9 <b>=80</b></p><img src=3Dcid:logo@example.test>",
            "<img width=3D1 src=3Dhttps://remote.invalid/id>\r\n--r--\r\n"
        );
        let message = parse_mime(raw.as_bytes()).unwrap();
        assert_eq!(message.body, "Résumé €");
        assert_eq!(
            message.body_runs,
            [spoke_model::BodyRun {
                start: 7,
                length: 1,
                style: 1,
            }]
        );
        assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
        assert_eq!(message.attachments.len(), 2);
        let preview = &message.attachments[0];
        assert_eq!(preview.name, "preview.html");
        assert_eq!(
            STANDARD.decode(&preview.data).unwrap(),
            b"<p>Preview</p><img src=https://preview.invalid/photo>"
        );
        assert_eq!(message.attachments[1].name, "logo.png");
        assert_eq!(message.attachments[1].data, "AP8B");
    }

    #[test]
    fn related_root_can_be_an_alternative_with_a_hidden_tracker() {
        let raw = concat!(
            "Content-Type: multipart/related; boundary=r; start=\"main@example.test\"\r\n\r\n",
            "--r\r\nContent-Type: text/plain; name=notes.txt\r\n\r\nNotes\r\n",
            "--r\r\nContent-Type: multipart/alternative; boundary=a\r\n",
            "Content-ID: <main@example.test>\r\n\r\n",
            "--a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n会議 📅\r\n",
            "--a\r\nContent-Type: text/html\r\n\r\n",
            "<p>Meeting</p><img hidden src=//remote.invalid/id>\r\n--a--\r\n",
            "--r\r\nContent-Type: text/html\r\n",
            "Content-Disposition: attachment; filename=invoice.html\r\n\r\n",
            "<img src=https://file.invalid/pixel>\r\n--r--\r\n"
        );
        let message = parse_mime(raw.as_bytes()).unwrap();
        assert_eq!(message.body, "会議 📅");
        assert_eq!((message.remote_images, message.suspected_trackers), (1, 1));
        assert_eq!(message.attachments.len(), 2);
        assert_eq!(message.attachments[0].name, "notes.txt");
        assert_eq!(message.attachments[1].name, "invoice.html");
    }

    #[test]
    fn unusable_related_start_keeps_the_first_displayable_part() {
        for id in ["missing", "picture", "file"] {
            let raw = format!(
                "Content-Type: multipart/related; boundary=r; start=\"<{id}@example.test>\"\r\n\r\n\
                 --r\r\nContent-Type: image/png\r\nContent-ID: <picture@example.test>\r\n\r\nPNG\r\n\
                 --r\r\nContent-Type: text/plain\r\n\r\nMessage\r\n\
                 --r\r\nContent-Type: text/html\r\nContent-ID: <file@example.test>\r\n\
                 Content-Disposition: attachment; filename=file.html\r\n\r\n\
                 <img src=https://file.invalid/pixel>\r\n--r--\r\n"
            );
            let message = parse_mime(raw.as_bytes()).unwrap();
            assert_eq!(message.body, "Message");
            assert_eq!((message.remote_images, message.suspected_trackers), (0, 0));
            assert_eq!(message.attachments.len(), 2);
            assert_eq!(message.attachments[1].name, "file.html");
        }
    }
}
