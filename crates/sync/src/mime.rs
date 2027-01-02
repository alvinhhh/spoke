use super::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use mail_builder::{
    MessageBuilder, encoders::base64::base64_encode_mime, headers::raw::Raw, mime::MimePart,
};
use mail_parser::{Addr, Address};
use serde_json::Value;
use spoke_model::{Account, Attachment, Draft, Message, SendingApp};
use url::Url;

mod formatting;
mod html;
mod parts;

const MAX_MIME: usize = 36 * 1024 * 1024;
const MAX_ATTACHMENTS: usize = 512;
const MAX_HEADER: usize = 8192;
const MAX_ID: usize = 900;
const MAX_REFERENCES: usize = 16 * 1024;
const RECEIPT: &str = "Disposition-Notification-To";
const SENDING_APP: [&str; 2] = ["X-Mailer", "User-Agent"];
const MAX_SENDING_APP: usize = 256;
/// Complete product names in lowercase. Only a version may follow one.
const APPS: [(&str, SendingApp); 11] = [
    ("claude", SendingApp::Claude),
    ("chatgpt", SendingApp::ChatGpt),
    ("codex", SendingApp::Codex),
    ("apple mail", SendingApp::AppleMail),
    ("iphone mail", SendingApp::AppleMail),
    ("ipad mail", SendingApp::AppleMail),
    ("microsoft outlook", SendingApp::Outlook),
    ("microsoft office outlook", SendingApp::Outlook),
    ("microsoft-macoutlook", SendingApp::Outlook),
    ("mozilla thunderbird", SendingApp::Thunderbird),
    ("thunderbird", SendingApp::Thunderbird),
];

/// RFC 3834 also permits extension keywords. Only "no" indicates a manual
/// submission. Ignore parameters and never infer this from subject text.
pub(super) fn automatic(value: &[u8]) -> bool {
    let mut depth = 0;
    let mut escaped = false;
    for (index, &b) in value.iter().enumerate() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match b {
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b'\\' if depth > 0 => escaped = true,
            _ if depth > 0 || b.is_ascii_whitespace() => {}
            _ => {
                let keyword = value[index..]
                    .split(|b| matches!(b, b';' | b'(') || b.is_ascii_whitespace())
                    .next()
                    .unwrap_or_default();
                return !keyword.is_empty() && !keyword.eq_ignore_ascii_case(b"no");
            }
        }
    }
    false
}

/// Reads the only X-Mailer or User-Agent field of a message. Senders choose this
/// text freely, so anything except a known app and its version is ignored.
fn sending_app(value: &[u8]) -> Option<SendingApp> {
    if value.len() > MAX_SENDING_APP {
        return None;
    }
    let mut lines = std::str::from_utf8(value).ok()?.trim_ascii().lines();
    let mut text = lines.next()?.trim_ascii_end().to_ascii_lowercase();
    for line in lines {
        // A line that is not folded would be another field.
        if !line.starts_with([' ', '\t']) {
            return None;
        }
        text.push(' ');
        text.push_str(&line.trim_ascii().to_ascii_lowercase());
    }
    if !text.bytes().all(|b| matches!(b, b' '..=b'~')) {
        return None;
    }
    if thunderbird(&text) {
        return Some(SendingApp::Thunderbird);
    }
    APPS.iter()
        .find(|(name, _)| text.strip_prefix(name).is_some_and(version_suffix))
        .map(|&(_, app)| app)
}

/// Accepts "", "/1.2", " 1.2", " (1.2)" and ", build 1.2".
fn version_suffix(rest: &str) -> bool {
    rest.is_empty()
        || rest
            .strip_prefix(" (")
            .and_then(|s| s.strip_suffix(')'))
            .or_else(|| rest.strip_prefix(", build "))
            .or_else(|| rest.strip_prefix(['/', ' ']))
            .is_some_and(version)
}

fn version(s: &str) -> bool {
    s.len() <= 32
        && s.starts_with(|c: char| c.is_ascii_digit())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

/// Mozilla/5.0 (platform) Gecko/20100101 Thunderbird/102.4.0
fn thunderbird(text: &str) -> bool {
    text.strip_prefix("mozilla/5.0 (")
        .and_then(|s| s.split_once(") gecko/"))
        .and_then(|(platform, s)| Some((platform, s.split_once(" thunderbird/")?)))
        .is_some_and(|(platform, (gecko, release))| {
            !platform.contains(['(', ')', '"']) && version(gecko) && version(release)
        })
}

/// Gmail and Graph list header fields in the same form. Read the original values,
/// because replacing a control could turn unsafe text into a known name.
pub(super) fn listed_sending_app(fields: &[Value]) -> Option<SendingApp> {
    let mut found = fields.iter().filter(|field| {
        field["name"]
            .as_str()
            .is_some_and(|name| SENDING_APP.iter().any(|f| name.eq_ignore_ascii_case(f)))
    });
    let field = found.next()?;
    if found.next().is_some() {
        return None;
    }
    sending_app(field["value"].as_str()?.as_bytes())
}

/// Text output for native plain-text controls. Never pass it to an HTML renderer.
pub fn html_to_text(html: &str) -> String {
    html::to_text(html, &mut html::Images::default(), true)
        .map(|body| body.text)
        .unwrap_or_else(|_| "HTML message too large to display".into())
}

/// Uses one kind of line ending and drops NUL, where some native text would end.
fn newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "")
}

/// Controls that change the order of the text around them.
pub(crate) fn reorders(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn breaks_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn filename(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|&c| !breaks_line(c) && !reorders(c) && !matches!(c, '/' | '\\' | ':' | '"'))
        .take(240)
        .collect();
    if s.trim_matches([' ', '.']).is_empty() {
        "attachment".into()
    } else {
        s
    }
}

fn media_type(mime: &str) -> bool {
    mime.len() <= 127
        && mime.split_once('/').is_some_and(|(kind, subtype)| {
            [kind, subtype].iter().all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
            })
        })
}

/// Largest prefix below the byte limit ending at a character boundary.
fn prefix_bytes(s: &str, limit: usize) -> &str {
    let mut end = s.len().min(limit);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Leave room for a reply prefix within the limit for sent headers.
fn header_text(text: &str) -> String {
    let mut s: String = text
        .chars()
        .filter(|&c| !reorders(c))
        .map(|c| if breaks_line(c) { ' ' } else { c })
        .collect();
    s.truncate(prefix_bytes(&s, MAX_HEADER - 192).len());
    s
}

/// Joins an ID that was folded onto several lines.
fn header_id(id: &str) -> String {
    let id: String = id.split(['\r', '\n']).map(str::trim).collect();
    id.replace(breaks_line, "")
}

pub fn parse_mime(raw: &[u8]) -> Result<Message> {
    if raw.len() > MAX_MIME {
        return Err(Error::TooLarge);
    }
    if raw.trim_ascii().is_empty() {
        return Err(Error::Protocol);
    }
    let mail = parts::Entity::message(raw)?;
    let mut images = html::Images::default();
    let (mut body, attachments) = mail.content(&mut images)?;
    let (reader_html, html_targets) = body.take_reader_html();
    let (body, body_runs, body_images) = body.finish();
    // HTML alternatives share the image collector. Keep only final placements,
    // including those anchored to the selected plain text.
    images.embedded.retain_referenced(&body_images);
    let receipt_requested = mail.receipt_requested;
    let auto_submitted = mail.auto_submitted;
    let sent_with = mail.sent_with;
    let mail = &mail.headers;
    let from = mail.from().and_then(|a| a.first());
    let reply_to = mail.reply_to().and_then(|a| a.first());
    Ok(Message {
        from: from.and_then(header_address).unwrap_or_default(),
        sender_name: header_text(from.and_then(|a| a.name()).unwrap_or_default()),
        to: addresses(mail.all_to()),
        cc: addresses(mail.all_cc()),
        bcc: addresses(mail.all_bcc()),
        reply_to: reply_to.and_then(header_address).unwrap_or_default(),
        at: mail.date().map(|d| d.to_timestamp()).unwrap_or_default(),
        subject: header_text(mail.subject().unwrap_or_default()),
        internet_id: header_id(mail.message_id().unwrap_or_default()),
        in_reply_to: mail
            .in_reply_to()
            .as_text_list()
            .and_then(|ids| ids.last())
            .map(|id| header_id(id))
            .unwrap_or_default(),
        references: mail
            .references()
            .as_text_list()
            .unwrap_or_default()
            .iter()
            .map(|id| header_id(id))
            .collect(),
        body,
        body_runs,
        images_scanned: images.remote > 0 || !attachments.is_empty() || !body_images.is_empty(),
        body_images,
        embedded_images: images.embedded,
        reader_html,
        html_targets,
        html_version: Some(spoke_model::READER_HTML_VERSION),
        html_deferred: false,
        attachments,
        remote_images: images.remote,
        suspected_trackers: images.suspected,
        receipt_requested,
        auto_submitted,
        sent_with,
        ..Default::default()
    })
}

fn addresses<'a>(lists: impl Iterator<Item = &'a Address<'a>>) -> Vec<String> {
    lists
        .flat_map(|a| a.iter())
        .filter_map(header_address)
        .collect()
}

/// A removed character could turn one address into another, so a space takes its
/// place and the address cannot be used.
fn header_address(addr: &Addr<'_>) -> Option<String> {
    addr.address()
        .map(|s| header_text(&s.replace(reorders, " ")))
}

fn header(s: &str) -> Result<()> {
    if s.len() > MAX_HEADER || s.contains(breaks_line) {
        Err(Error::Invalid)
    } else {
        Ok(())
    }
}

pub(crate) fn address(addr: &str) -> Result<()> {
    header(addr)?;
    if !addr.is_ascii()
        || addr.contains([' ', '<', '>', '"', ',', ';', ':', '(', ')', '\\'])
        || !email_address::EmailAddress::is_valid(addr)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(crate) fn recipients(s: &str) -> Result<Vec<&str>> {
    parse_recipients(s, |_, address| address)
}

/// The displayed entry and the exact address that would be used for delivery.
pub fn recipient_entries(s: &str) -> Result<Vec<(&str, &str)>> {
    parse_recipients(s, |item, address| (item, address))
}

fn parse_recipients<'a, T>(s: &'a str, entry: impl Fn(&'a str, &'a str) -> T) -> Result<Vec<T>> {
    header(s)?;
    if s.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut out = vec![];
    let mut quoted = false;
    for item in s.split(|c| {
        if c == '"' {
            quoted = !quoted;
        }
        !quoted && matches!(c, ',' | ';')
    }) {
        let item = item.trim();
        let addr = if let Some((name, rest)) = item.split_once('<') {
            if name.contains(['>', '@']) {
                return Err(Error::Invalid);
            }
            rest.strip_suffix('>').ok_or(Error::Invalid)?.trim()
        } else {
            item
        };
        address(addr)?;
        out.push(entry(item, addr));
    }
    if quoted {
        return Err(Error::Invalid);
    }
    Ok(out)
}

fn bare_id(id: &str) -> &str {
    id.strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(id)
}

pub(crate) fn message_id(id: &str) -> Result<&str> {
    let id = bare_id(id);
    if id.is_empty()
        || id.len() > MAX_ID
        || id.matches('@').count() != 1
        || id.starts_with('@')
        || id.ends_with('@')
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~@".contains(&c))
    {
        return Err(Error::Invalid);
    }
    Ok(id)
}

/// Checks an ID from received mail, where many senders ignore the grammar. An ID
/// that cannot be repeated is left out, but one with controls fails the reply.
pub(super) fn parent_id(id: &str) -> Result<Option<&str>> {
    if id.contains(breaks_line) {
        return Err(Error::Invalid);
    }
    let id = bare_id(id);
    let usable = id.len() <= MAX_ID
        && id
            .split_once('@')
            .is_some_and(|(left, right)| !left.is_empty() && !right.is_empty())
        && id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'));
    Ok(usable.then_some(id))
}

/// Returns the IDs that link a reply to its thread, oldest first.
pub(super) fn references(parent: &Message) -> Result<Vec<&str>> {
    let mut ids = Vec::new();
    for id in &parent.references {
        ids.extend(parent_id(id)?);
    }
    let earlier = parent_id(&parent.in_reply_to)?;
    if ids.is_empty() {
        ids.extend(earlier);
    }
    let last = parent_id(&parent.internet_id)?;
    if ids.last() != last.as_ref() {
        ids.extend(last);
    }
    // A long thread keeps its first message and the newest ones.
    let mut room = MAX_REFERENCES;
    let newest = ids.iter().rev().take_while(|id| {
        room = room.saturating_sub(id.len());
        room > 0
    });
    let start = ids.len() - newest.count();
    if start > 1 {
        ids.drain(1..start);
    }
    Ok(ids)
}

/// Builds a part whose bytes arrive unchanged.
fn file(attachment: &Attachment, picture: Option<String>) -> Result<MimePart<'_>> {
    let data = STANDARD
        .decode(&attachment.data)
        .map_err(|_| Error::Invalid)?;
    // RFC 2046 does not allow base64 for nested messages, so it is a last resort.
    let mime = attachment.mime.as_str();
    let (encoding, data) = if mime.eq_ignore_ascii_case("message/rfc822") && seven_bit(&data) {
        ("7bit", data)
    } else {
        let mut lines = Vec::with_capacity(data.len() / 57 * 78 + 80);
        base64_encode_mime(&data, &mut lines, false).map_err(|_| Error::Invalid)?;
        ("base64", lines)
    };
    let part = MimePart::new(mime, data).transfer_encoding(encoding);
    Ok(if let Some(cid) = picture {
        use mail_builder::headers::content_type::ContentType;
        part.cid(cid).header(
            "Content-Disposition",
            ContentType::new("inline").attribute("filename", attachment.name.as_str()),
        )
    } else {
        part.attachment(attachment.name.as_str())
    })
}

/// True for ASCII text in lines that mail servers pass on as they are.
fn seven_bit(data: &[u8]) -> bool {
    let mut lines = data.split(|&b| b == b'\n');
    let last = lines.next_back().unwrap_or_default();
    let clean = |line: &[u8]| {
        line.len() <= 998
            && line
                .iter()
                .all(|&b| b.is_ascii() && !matches!(b, 0 | b'\r'))
    };
    clean(last) && lines.all(|line| line.strip_suffix(b"\r").is_some_and(clean))
}

pub fn outgoing(
    account: &Account,
    draft: &Draft,
    parent: Option<&Message>,
    internet_id: &str,
) -> Result<Vec<u8>> {
    outgoing_with_options(
        account,
        draft,
        parent,
        internet_id,
        &DeliveryOptions::default(),
    )
}

/// Explicit per-send choices. None is inherited from incoming messages.
#[derive(Clone, Default)]
pub struct DeliveryOptions {
    pub request_receipt: bool,
    pub pixel_url: Option<String>,
    /// Adds a linked "Sent with Spoke" line to the sent copy, never to the draft.
    pub spoke_footer: bool,
}

/// The plain form is what `html_to_text` makes of the HTML form.
const FOOTER: &str = "Sent with Spoke <https://spoke.alvinhua.ng/>";
const FOOTER_HTML: &str = "<span style=\"font-size:12px;color:#70757a\">Sent with <a href=\"https://spoke.alvinhua.ng/\">Spoke</a></span>";
const FORWARDED: &str = "---------- Forwarded message ----------";

/// The plain text that `outgoing` sends for this body when the footer is on.
/// Text that already has the footer in its place is not given another.
pub fn with_spoke_footer(body: &str) -> String {
    let (before, after) = around_footer(&newlines(body));
    [before.as_str(), FOOTER, after.as_str()].concat()
}

/// Splits a body with LF line endings into the text before and after the footer.
fn around_footer(body: &str) -> (String, String) {
    let (own, history) = body.split_at(history_start(body));
    let written = own.trim_end();
    if let Some(before) = written.strip_suffix(FOOTER)
        && (before.is_empty() || before.ends_with('\n'))
    {
        return (before.into(), body[written.len()..].into());
    }
    // Keep the attribution with an existing signature. On its own it
    // occupies the signature position, well clear of the author's last line.
    let signature = written.lines().any(|line| line.trim_end() == "--");
    let separation: usize = if written.is_empty() {
        0
    } else if signature {
        2
    } else {
        4
    };
    let supplied = own[written.len()..].bytes().filter(|&c| c == b'\n').count();
    let gap = "\n".repeat(separation.saturating_sub(supplied));
    let after = if history.is_empty() {
        String::new()
    } else {
        format!("\n\n{history}")
    };
    (format!("{own}{gap}"), after)
}

/// Where a forwarded message or a closing quote with its introduction starts.
/// Anything less certain, such as answers between quotes, counts as the user's text.
fn history_start(body: &str) -> usize {
    // The form in which `compose` starts a forward.
    let forward = body.match_indices(FORWARDED).find(|&(at, _)| {
        let mut lines = body[at..].split('\n');
        (at == 0 || body[..at].ends_with('\n'))
            && lines
                .next()
                .is_some_and(|line| line.trim_end() == FORWARDED)
            && lines.next().is_some_and(|line| line.starts_with("From:"))
            && lines
                .next()
                .is_some_and(|line| line.starts_with("Subject:"))
    });
    if let Some((at, _)) = forward {
        return at;
    }
    let mut end = body.trim_end().len();
    let mut quoted = false;
    for line in body[..end].rsplit('\n') {
        if line.starts_with('>') {
            quoted = true;
        } else if !line.trim_end().is_empty() {
            break;
        }
        end = end.saturating_sub(line.len() + 1);
    }
    let text = body[..end].trim_end();
    if !quoted || !text.ends_with("wrote:") {
        return body.len();
    }
    // Long introductions wrap, but never across an empty line.
    let mut start = text.len() + 1;
    for line in text.rsplit('\n').take(3) {
        start -= line.len() + 1;
        if line.trim_end().is_empty() || line.starts_with('>') {
            break;
        }
        if line.starts_with("On ") {
            let dated = |c: char| c.is_ascii_digit() || matches!(c, '@' | '<');
            if text[start..].contains(dated) {
                return start;
            }
            break;
        }
    }
    body.len()
}

fn check_pixel(src: &str) -> Result<()> {
    if src.len() > 512 {
        return Err(Error::Invalid);
    }
    let url = Url::parse(src).map_err(|_| Error::Invalid)?;
    let token = url
        .path()
        .strip_prefix("/v1/p/")
        .and_then(|s| s.strip_suffix(".gif"))
        .ok_or(Error::Invalid)?;
    // Reconstruct from the origin to reject credentials, query strings, fragments
    // and input the URL parser would silently normalize.
    if url.scheme() != "https"
        || src != format!("{}{}", url.origin().ascii_serialization(), url.path())
        || !src
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":/.-_[]".contains(&b))
        || token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Adds escaped text. `plain` is the size of the whole plain body.
fn escape(html: &mut String, text: &str, plain: usize) -> Result<()> {
    // Stop expansion before a large draft can allocate several times the MIME limit.
    for c in text.chars() {
        escape_char(html, c);
        if html.len() + plain > MAX_MIME {
            return Err(Error::TooLarge);
        }
    }
    Ok(())
}

fn escape_char(html: &mut String, c: char) {
    match c {
        '&' => html.push_str("&amp;"),
        '<' => html.push_str("&lt;"),
        '>' => html.push_str("&gt;"),
        '"' => html.push_str("&quot;"),
        '\'' => html.push_str("&#39;"),
        _ => html.push(c),
    }
}

/// Keep paragraph, signature and quoted line breaks even when a reader drops CSS.
fn plain_lines(html: &mut String, text: &str, plain: usize) -> Result<()> {
    for (index, line) in text.split('\n').enumerate() {
        if index != 0 {
            html.push_str("<br>");
            if html.len() + plain > MAX_MIME {
                return Err(Error::TooLarge);
            }
        }
        escape(html, line, plain)?;
    }
    Ok(())
}

/// The HTML version of a plain body. `after` is the text below the footer, if it has one.
fn body_html(before: &str, after: Option<&str>, pixel: Option<&str>) -> Result<String> {
    if let Some(src) = pixel {
        check_pixel(src)?;
    }
    let plain = before.len() + after.map_or(0, |text| FOOTER.len() + text.len());
    let mut html = String::from("<div style=\"white-space:pre-wrap\">");
    plain_lines(&mut html, before, plain)?;
    if let Some(after) = after {
        html.push_str(FOOTER_HTML);
        plain_lines(&mut html, after, plain)?;
    }
    html.push_str("</div>");
    if let Some(src) = pixel {
        html.push_str("<img width=\"1\" height=\"1\" alt=\"\" src=\"");
        html.push_str(src);
        html.push_str("\">");
    }
    Ok(html)
}

pub fn outgoing_with_options(
    account: &Account,
    draft: &Draft,
    parent: Option<&Message>,
    internet_id: &str,
    options: &DeliveryOptions,
) -> Result<Vec<u8>> {
    outgoing_from(account, &account.email, draft, parent, internet_id, options)
}

/// Encode the user's selected address without changing the signed-in account.
/// Only the provider client can authorize a non-primary address for submission.
pub fn outgoing_from(
    account: &Account,
    sender: &str,
    draft: &Draft,
    parent: Option<&Message>,
    internet_id: &str,
    options: &DeliveryOptions,
) -> Result<Vec<u8>> {
    let primary = account.email.eq_ignore_ascii_case(sender);
    if !primary
        && !((account.sample
            && account
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(sender)))
            || (!account.sample && account.provider == spoke_model::Provider::Gmail))
    {
        return Err(Error::AccountMismatch);
    }
    if account.id.is_empty()
        || draft.account_id != account.id
        || parent.is_some_and(|p| {
            p.account_id != account.id
                || draft.thread_id.as_ref().is_some_and(|t| t != &p.thread_id)
        })
    {
        return Err(Error::AccountMismatch);
    }
    if draft.body.len() > MAX_MIME || draft.attachments.len() > MAX_ATTACHMENTS {
        return Err(Error::TooLarge);
    }
    address(&account.email)?;
    address(sender)?;
    header(&account.name)?;
    header(&draft.subject)?;
    let mut body = newlines(&draft.plain_body().ok_or(Error::Invalid)?);
    let footer = options.spoke_footer.then(|| around_footer(&body));
    if let Some((before, after)) = &footer {
        body = [before.as_str(), FOOTER, after.as_str()].concat();
    }
    // A personal display name need not belong on a shared address.
    let builder = MessageBuilder::new();
    let builder = if primary {
        builder.from((account.name.as_str(), account.email.as_str()))
    } else {
        builder.from(sender)
    };
    let mut builder = builder
        .message_id(message_id(internet_id)?)
        .subject(draft.subject.as_str())
        .text_body(body.as_str());
    if options.request_receipt {
        builder = builder.header(RECEIPT, Raw::new(sender));
    }
    let pixel = options.pixel_url.as_deref();
    if !draft.formatting.is_empty() {
        builder = builder.html_body(formatting::html(draft, options, internet_id, body.len())?);
    } else if let Some((before, after)) = &footer {
        builder = builder.html_body(body_html(before, Some(after), pixel)?);
    } else if pixel.is_some() {
        builder = builder.html_body(body_html(&body, None, pixel)?);
    }
    let to = recipients(&draft.to)?;
    let cc = recipients(&draft.cc)?;
    let bcc = recipients(&draft.bcc)?;
    if !to.is_empty() {
        builder = builder.to(to);
    }
    if !cc.is_empty() {
        builder = builder.cc(cc);
    }
    if !bcc.is_empty() {
        builder = builder.bcc(bcc);
    }
    if let Some(p) = parent {
        let ids = references(p)?;
        if let Some(id) = parent_id(&p.internet_id)? {
            builder = builder.in_reply_to(id);
        }
        if !ids.is_empty() {
            builder = builder.references(ids);
        }
    }
    let mut bytes = draft.body.len();
    let mut related = Vec::new();
    for (index, a) in draft.attachments.iter().enumerate() {
        if a.name != filename(&a.name) || !media_type(&a.mime) {
            return Err(Error::Invalid);
        }
        bytes = bytes.checked_add(a.data.len()).ok_or(Error::TooLarge)?;
        if bytes > MAX_MIME {
            return Err(Error::TooLarge);
        }
        if draft.formatting.iter().any(|f| f.image == Some(index)) {
            if related.is_empty() {
                related.push(builder.html_body.take().ok_or(Error::Invalid)?);
            }
            related.push(file(a, Some(formatting::cid(index, internet_id)))?);
        } else {
            builder
                .attachments
                .get_or_insert_default()
                .push(file(a, None)?);
        }
    }
    if !related.is_empty() {
        builder.html_body = Some(MimePart::new("multipart/related", related));
    }
    let raw = builder.write_to_vec().map_err(|_| Error::Invalid)?;
    if raw.len() > MAX_MIME {
        return Err(Error::TooLarge);
    }
    Ok(raw)
}
