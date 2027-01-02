//! Read canonical text and an optional inert fragment from the same token stream.
use super::{newlines, reorders};
use crate::{Error, Result};
use mail_parser::decoders::{charsets::map::charset_decoder, html::add_html_token};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use std::borrow::Cow;
use url::Url;

mod body;
mod fragment;
mod images;
pub(super) use body::Body;
use fragment::WhiteSpace;
pub(super) use images::Images;

const MAX_HTML: usize = 4 * 1024 * 1024;
const MAX_TAGS: usize = 100_000;
const MAX_DEPTH: usize = 256;
const MAX_NAME: usize = 32;
const MAX_LINK: usize = 8192;

/// Characters that could end or disguise a link in plain text.
const LINK: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'<').add(b'>');

const ATTRIBUTES: [&str; 19] = [
    "align",
    "bgcolor",
    "color",
    "colspan",
    "rowspan",
    "valign",
    "alt",
    "aria-hidden",
    "aria-label",
    "hidden",
    "height",
    "href",
    "src",
    "srcset",
    "style",
    "title",
    "type",
    "value",
    "width",
];

// Absolute CSS lengths use 96 pixels per inch. Estimate font-relative
// lengths at the default font size, since we do not lay out the message.
fn tiny(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    let Ok(n) = number.trim().parse::<f64>() else {
        return false;
    };
    let scale = match &value[number.len()..] {
        "" | "px" => 1.0,
        "pt" => 96.0 / 72.0,
        "pc" | "em" | "rem" => 16.0,
        "ex" | "ch" => 8.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "%" | "vh" | "vw" | "vmin" | "vmax" => return (0.0..=1.0).contains(&n),
        _ => return false,
    };
    (0.0..=2.0).contains(&(n * scale))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Visibility {
    Visible,
    LocalOnly,
    Hidden,
}

fn visibility(tag: &Tag, style: &str) -> Visibility {
    // Table boxes expand to fit their contents, even with height=1.
    // The tokenizer maps th to td. Still honor explicit limits and opacity.
    let flexible = matches!(tag.name.as_str(), "table" | "tbody" | "tr" | "td");
    // A rule is normally only a pixel high. Its width still matters.
    let thin_rule = tag.name == "hr";
    if !flexible
        && (tag.get("width").is_some_and(|s| tiny(&s))
            || (!thin_rule && tag.get("height").is_some_and(|s| tiny(&s))))
    {
        return Visibility::Hidden;
    }
    let mut visibility = Visibility::Visible;
    for rule in style.split(';') {
        let Some((key, value)) = rule.split_once(':') else {
            continue;
        };
        let value = value.split('!').next().unwrap_or_default().trim();
        let hidden = match key.trim().to_ascii_lowercase().as_str() {
            "width" | "inline-size" => !flexible && tiny(value),
            "height" | "block-size" => !flexible && !thin_rule && tiny(value),
            "max-width" | "max-height" | "max-inline-size" | "max-block-size" => tiny(value),
            "opacity" => value
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .is_ok_and(|n| n <= 0.0),
            "content-visibility" => value.eq_ignore_ascii_case("hidden"),
            // Outlook-only hiding often surrounds a standard button or table.
            // Show the contents without permitting new image requests.
            "mso-hide" if value.eq_ignore_ascii_case("all") => {
                visibility = Visibility::LocalOnly;
                continue;
            }
            _ => continue,
        };
        if hidden {
            return Visibility::Hidden;
        }
    }
    visibility
}

fn inline_style<'a>(tag: &Tag<'a>) -> Cow<'a, str> {
    let style = tag.get("style").unwrap_or_default();
    if !style.contains("/*") {
        return style;
    }
    let mut clean = String::with_capacity(style.len());
    let mut rest = style.as_ref();
    while let Some((before, comment)) = rest.split_once("/*") {
        clean.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, tail)| tail);
    }
    clean.push_str(rest);
    Cow::Owned(clean)
}

// A few inline photos can exceed the markup limit before the end of a
// short letter. Only discount encoded picture payloads in actual image
// tags. Keep a hard limit on total input and the normal tag count.
fn markup_prefix(html: &str) -> &str {
    if html.len() <= MAX_HTML {
        return html;
    }
    if html.len() <= super::MAX_MIME && html.match_indices('<').nth(MAX_TAGS).is_none() {
        let mut left = html.len() - MAX_HTML;
        let mut reader = Reader { rest: html };
        while let Some(token) = reader.next() {
            let Token::Start(tag) = token else { continue };
            match tag.name.as_str() {
                "plaintext" => break,
                name if unseen(name) || matches!(name, "textarea" | "xmp") => {
                    reader.raw(name);
                }
                "img" => {
                    if let Some(src) = tag.get("src")
                        && let Some((_, payload)) = images::encoded_image(src.trim_ascii())
                        && payload.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || b.is_ascii_whitespace()
                                || matches!(b, b'+' | b'/' | b'=')
                        })
                    {
                        left = left.saturating_sub(payload.len());
                        if left == 0 {
                            return html;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    super::prefix_bytes(html, MAX_HTML)
}

pub(super) fn to_text(html: &str, images: &mut Images, show: bool) -> Result<Body> {
    // Large alternate versions must not prevent reading a usable plain body.
    // Inspect only their bounded prefix, ending before any incomplete tag.
    let prefix = markup_prefix(html);
    let end = prefix
        .match_indices('<')
        .nth(MAX_TAGS)
        .map_or(prefix.len(), |(n, _)| n);
    if show && end < html.len() {
        return Err(Error::TooLarge);
    }
    let truncated = end < html.len();
    let input = &prefix[..end];
    let html = if input.contains(['\r', '\0']) {
        Cow::Owned(newlines(input))
    } else {
        Cow::Borrowed(input)
    };
    let mut reader = Reader { rest: &html };
    let mut page = Page {
        suppress_images: truncated,
        fragment: (!truncated).then(fragment::Fragment::default),
        ..Page::default()
    };
    let mut fallback = Page::default();
    while let Some(token) = reader.next() {
        match token {
            Token::Text(text) => {
                if show || page.fragment.is_some() {
                    let text = decode(text, true);
                    // Indentation between rows and cells is not part of a
                    // label, even inside a pre-wrapped mail template.
                    if page.open.last().is_some_and(|e| {
                        matches!(e.name.as_str(), "table" | "colgroup" | "tbody" | "tr")
                    }) && text.bytes().all(|c| c.is_ascii_whitespace())
                    {
                        // Some senders put text directly in a row. Keep a
                        // word boundary there without preserving indentation.
                        if show && page.hidden == 0 {
                            page.space(Gap::Space);
                        }
                        if page
                            .fragment
                            .as_ref()
                            .is_some_and(fragment::Fragment::has_inline_text)
                        {
                            page.visible_text(" ");
                        }
                        continue;
                    }
                    if show {
                        page.text(&text);
                    }
                    page.visible_text(&text);
                }
            }
            Token::End(name) => page.end(&name),
            Token::Start(tag) => {
                let name = tag.name.as_str();
                // SVG and MathML have no elements that hold only text.
                let raw = page.foreign().is_none();
                if raw && unseen(name) {
                    reader.raw(name);
                    continue;
                }
                page.start(&tag, images, show, &mut fallback);
                if matches!(name, "pre" | "textarea") {
                    reader.rest = reader.rest.strip_prefix('\n').unwrap_or(reader.rest);
                }
                match name {
                    "textarea" | "xmp" | "plaintext" if raw => {
                        let text = if name == "plaintext" {
                            reader.take(reader.rest.len())
                        } else {
                            reader.raw(name)
                        };
                        if show {
                            if name == "textarea" {
                                page.text(&decode(text, true));
                            } else {
                                page.text(text);
                            }
                        }
                        if name != "textarea" {
                            page.visible_text(text);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    page.end_link();
    page.truncate(0);
    if !fallback.body.text.is_empty() && page.body.text.trim().is_empty() {
        page.body = fallback.body;
    }
    page.body.fragment = page.fragment.and_then(fragment::Fragment::finish);
    Ok(page.body.trimmed())
}

#[expect(
    clippy::large_enum_variant,
    reason = "One token at a time is cheaper than allocating a box for every start tag"
)]
enum Token<'a> {
    Text(&'a str),
    Start(Tag<'a>),
    End(String),
}

struct Tag<'a> {
    name: String,
    /// Preserve heading levels and table header semantics before normalization.
    presentation: Option<&'static str>,
    values: [Option<&'a str>; ATTRIBUTES.len()],
    /// Written as `<name/>`, which only SVG and MathML treat as complete.
    closed: bool,
}

impl<'a> Tag<'a> {
    fn get(&self, name: &str) -> Option<Cow<'a, str>> {
        let index = ATTRIBUTES.iter().position(|a| *a == name)?;
        self.values[index].map(|value| decode(value, false))
    }

    fn label(&self) -> Option<Cow<'a, str>> {
        fn contains_data_uri(label: &str) -> bool {
            const SCHEME: &[u8] = b"data:";
            const IMAGE: &[u8] = b"image/";
            let bytes = label.as_bytes();
            let separator = bytes.iter().rposition(|&b| b == b',');
            bytes.windows(SCHEME.len()).enumerate().any(|(i, s)| {
                if !s.eq_ignore_ascii_case(SCHEME) {
                    return false;
                }
                let start = i + SCHEME.len();
                let rest = &bytes[start..];
                // Keep prose like "Data: 42, 43" but reject even incomplete image URIs.
                rest.trim_ascii_start()
                    .get(..IMAGE.len())
                    .is_some_and(|kind| kind.eq_ignore_ascii_case(IMAGE))
                    || (!rest.starts_with(b" ") && separator.is_some_and(|end| end >= start))
            })
        }

        ["alt", "aria-label", "title"]
            .iter()
            .filter_map(|name| self.get(name))
            .find(|label| {
                // Captions also become plain text for image-only bodies and links.
                !label.trim().is_empty() && !contains_data_uri(label)
            })
    }

    fn hidden(&self) -> bool {
        unseen(&self.name)
            || matches!(
                self.name.as_str(),
                "annotation" | "annotation-xml" | "datalist" | "svg" | "template"
            )
            || self.get("hidden").is_some()
    }
}

/// Splits HTML into tags and text. Every step moves forward, so the work is
/// proportional to the input even when quotes, comments or tags never end.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> &'a str {
        let (taken, rest) = self.rest.split_at(len);
        self.rest = rest;
        taken
    }

    fn skip(&mut self, len: Option<usize>) {
        self.take(len.unwrap_or(self.rest.len()));
    }

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let markup = self.rest.as_bytes().windows(2).position(|w| {
                w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!' | b'?'))
            });
            if markup != Some(0) {
                let text = self.take(markup.unwrap_or(self.rest.len()));
                return (!text.is_empty()).then_some(Token::Text(text));
            }
            let end = self.rest.starts_with("</");
            let body = &self.rest[if end { 2 } else { 1 }..];
            if body.starts_with(|c: char| c.is_ascii_alphabetic()) {
                self.rest = body;
                // Browsers also drop a tag that never ends, with all that follows.
                let Some(mut tag) = self.tag() else {
                    self.rest = "";
                    return None;
                };
                if end {
                    if tag.name != "br" {
                        return Some(Token::End(tag.name));
                    }
                    // Browsers read </br> as a line break without attributes.
                    tag.values.fill(None);
                }
                return Some(Token::Start(tag));
            }
            if let Some(comment) = body.strip_prefix("!--") {
                self.rest = comment;
                let end = comment.match_indices('>').find(|&(n, _)| {
                    let before = &comment[..n];
                    matches!(before, "" | "-") || before.ends_with("--") || before.ends_with("--!")
                });
                self.skip(end.map(|(n, _)| n + 1));
            } else {
                self.skip(self.rest.find('>').map(|n| n + 1));
            }
        }
    }

    fn tag(&mut self) -> Option<Tag<'a>> {
        let space = |c: char| c.is_ascii_whitespace();
        let end = self
            .rest
            .find(|c: char| space(c) || matches!(c, '/' | '>'))?;
        let name = self.take(end).chars().take(MAX_NAME).collect::<String>();
        let original = name.to_ascii_lowercase();
        let mut tag = Tag {
            name: category(&original).to_owned(),
            presentation: fragment::element(&original),
            values: [None; ATTRIBUTES.len()],
            closed: false,
        };
        loop {
            let gap = self.rest.find(|c: char| !space(c) && c != '/')?;
            tag.closed = self.take(gap).ends_with('/');
            if self.rest.starts_with('>') {
                self.take(1);
                return Some(tag);
            }
            // An equals sign in first place is part of the name.
            let first = self.rest.chars().next()?.len_utf8();
            let len = self.rest[first..].find(|c: char| space(c) || matches!(c, '/' | '>' | '='));
            let name = self.take(first + len?);
            self.take(self.rest.find(|c: char| !space(c))?);
            let mut value = "";
            if self.rest.starts_with('=') {
                self.take(1);
                self.take(self.rest.find(|c: char| !space(c))?);
                if let quote @ ('"' | '\'') = self.rest.chars().next()? {
                    self.take(1);
                    value = self.take(self.rest.find(quote)?);
                    self.take(1);
                } else {
                    value = self.take(self.rest.find(|c: char| space(c) || c == '>')?);
                }
            }
            let known = ATTRIBUTES.iter().position(|a| a.eq_ignore_ascii_case(name));
            if let Some(n) = known {
                tag.values[n].get_or_insert(value);
            }
        }
    }

    /// Takes the contents of an element that holds only text. In a script, an
    /// end tag that follows both `<!--` and `<script` does not close it.
    fn raw(&mut self, name: &str) -> &'a str {
        let opens = |text: &str| {
            text.get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
                && text[name.len()..]
                    .starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
        };
        let (mut comment, mut nested) = (false, false);
        let end = self.rest.match_indices(['<', '>']).find(|&(n, c)| {
            let (before, after) = (&self.rest[..n], &self.rest[n + 1..]);
            if c == ">" {
                if before.ends_with("--") {
                    (comment, nested) = (false, false);
                }
            } else if after.starts_with("!--") {
                comment = name == "script";
            } else if after.strip_prefix('/').is_some_and(opens) {
                return !std::mem::take(&mut nested);
            } else if comment && opens(after) {
                nested = true;
            }
            false
        });
        self.take(end.map_or(self.rest.len(), |(n, _)| n))
    }
}

// Elements that share parsing and line boundary rules.
fn category(name: &str) -> &str {
    match name {
        "h2" | "h3" | "h4" | "h5" | "h6" => "h1",
        "listing" => "pre",
        "dt" => "dd",
        "th" => "td",
        "thead" | "tfoot" => "tbody",
        other => other,
    }
}

/// White space owed before the next character. The largest one asked for wins.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    #[default]
    None,
    Space,
    // A styled line also followed by <br> only needs one newline.
    SoftLine,
    Line,
    Blank,
}

struct Element {
    name: String,
    presentation: Option<&'static str>,
    own_line: bool,
    white_space: Option<WhiteSpace>,
    omit: bool,
    tiny_text: bool,
    style: u8,
    hidden: bool,
    image_visibility: Visibility,
    foreign: bool,
    scope: bool,
    special: bool,
}

struct Link {
    url: String,
    /// Where the text of the link starts.
    start: usize,
    /// The link ends with the table cell around it, even without an end tag.
    depth: usize,
    /// Used if the link has no text.
    label: Option<String>,
    image: bool,
}

#[derive(Default)]
struct Page {
    body: Body,
    fragment: Option<fragment::Fragment>,
    gap: Gap,
    open: Vec<Element>,
    /// How many open elements hide their contents or are foreign.
    hidden: usize,
    suppress_images: bool,
    in_head: bool,
    foreign: usize,
    link: Option<Link>,
    /// Where the last link destination ended.
    linked: usize,
}

impl Page {
    fn white_space(&self) -> WhiteSpace {
        self.open
            .iter()
            .rev()
            .find_map(|e| e.white_space)
            .unwrap_or_default()
    }

    fn start(&mut self, tag: &Tag, images: &mut Images, render: bool, fallback: &mut Page) {
        let name = tag.name.as_str();
        // The first HTML element ends a drawing that was left open.
        if let Some(n) = self.foreign()
            && (special(name) || format(name) || matches!(name, "br" | "img" | "span"))
            && !matches!(name, "a" | "font")
        {
            self.truncate(n);
        }
        self.imply(name);
        let style = inline_style(tag);
        // Presentation tables and decorative art can be marked aria-hidden
        // even when they carry the only visible receipt. Show their local
        // contents, but never authorize a remote request on that basis.
        let aria_hidden = tag
            .get("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        let display = inline_display(&style);
        let hidden = tag.hidden()
            || display == Display::Hidden
            || (aria_hidden && !matches!(name, "table" | "tbody" | "tr" | "td" | "img"));
        let shown = !hidden && self.hidden == 0;
        let mut visibility = visibility(tag, &style);
        if aria_hidden {
            visibility = visibility.max(Visibility::LocalOnly);
        }
        let omit = !shown
            || self.in_head
            || self.open.last().is_some_and(|e| e.omit)
            || visibility == Visibility::Hidden
            || fragment::omit(tag, &style);
        // The tokenizer maps th to td and all row groups to tbody. Only
        // visible cells directly under either need an implicit row.
        if name == "td"
            && !omit
            && self
                .open
                .last()
                .is_some_and(|e| matches!(e.name.as_str(), "table" | "tbody"))
        {
            let row = Tag {
                name: "tr".into(),
                presentation: Some("tr"),
                values: [None; ATTRIBUTES.len()],
                closed: false,
            };
            self.start(&row, images, render, fallback);
        }
        // Account for a picture's leading break before recording its position.
        let own_line = display == Display::Block
            && !block(name)
            && match name {
                "img" => !omit,
                "source" | "link" | "meta" | "base" => false,
                _ => true,
            };
        if shown {
            self.surround(name, own_line);
        }
        if matches!(name, "img" | "source")
            || (name == "input"
                && tag
                    .get("type")
                    .is_some_and(|s| s.eq_ignore_ascii_case("image")))
        {
            let pictures = self
                .open
                .iter()
                .fold(visibility, |level, e| level.max(e.image_visibility));
            let concealed = !shown || pictures != Visibility::Visible;
            let suspicious = images.inspect(tag, concealed);
            if name != "source" {
                let mut describe = !concealed;
                if name == "img"
                    && shown
                    && pictures != Visibility::Hidden
                    && !self.suppress_images
                    && !self.in_head
                    && !suspicious
                    && self.body.image_room()
                    && let Some(source) = images.source(tag, &style, omit)
                    && (!concealed || matches!(source, spoke_model::ImageSource::Attachment(_)))
                {
                    let alt = images::alt(tag);
                    let slot = self
                        .fragment
                        .as_mut()
                        .filter(|_| !omit)
                        .and_then(|f| f.image(tag, &style, &alt));
                    if render {
                        fallback.space(Gap::Line);
                        fallback.body.image(
                            fallback.image_offset(),
                            alt.clone(),
                            source.clone(),
                            slot,
                        );
                    }
                    self.body.image(self.image_offset(), alt, source, slot);
                    describe = true;
                } else if name == "img" && !omit && !self.suppress_images {
                    // A product name can look like a tracker. Keep the caption
                    // of a visibly sized photo without retaining its URL.
                    let alt = images::alt(tag);
                    if !alt.is_empty()
                        && !fragment::url_label(&alt)
                        && ((!suspicious && !concealed)
                            || ["width", "height"]
                                .into_iter()
                                .filter_map(|key| fragment::image_dimension(tag, &style, key))
                                .min()
                                .is_some_and(|size| size >= 24))
                    {
                        self.visible_caption(&alt);
                        if render && (suspicious || concealed) && self.link.is_none() {
                            fallback.space(Gap::Line);
                            fallback.text(&alt);
                        }
                    }
                }
                if render && describe {
                    self.image(tag, suspicious, fallback);
                }
            }
        }
        match name {
            "head" => {
                self.in_head = true;
                return;
            }
            "html" | "body" => {
                self.in_head = false;
                self.suppress_images |= hidden || visibility != Visibility::Visible;
                if hidden || visibility == Visibility::Hidden || fragment::omit(tag, &style) {
                    self.fragment = None;
                }
                return;
            }
            // Browsers ignore these outside a table.
            "caption" | "colgroup" | "tbody" | "td" | "tr" if !self.open.iter().any(table) => {
                return;
            }
            "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr" => {
                if !omit && let Some(fragment) = &mut self.fragment {
                    fragment.separator(name);
                }
                if shown && render {
                    self.empty(tag);
                }
                if own_line {
                    self.surround(name, true);
                }
                return;
            }
            _ => {}
        }
        let foreign = matches!(name, "svg" | "math");
        if tag.closed && (foreign || self.foreign().is_some()) {
            return;
        }
        if self.open.len() < MAX_DEPTH {
            if self.open.len() >= fragment::MAX_DEPTH {
                self.fragment = None;
            }
            let tiny_text = fragment::tiny_text(&style)
                .unwrap_or_else(|| self.open.last().is_some_and(|e| e.tiny_text));
            let mut presentation = tag
                .presentation
                .filter(|&tag| !omit && !(tiny_text && tag == "span"));
            // Links retain a destination index but no inline style.
            let spacing = presentation.and_then(|_| fragment::white_space(&style));
            let pre = matches!(name, "plaintext" | "pre" | "textarea" | "xmp");
            if let Some(fragment) = &mut self.fragment {
                if name == "a" && !omit {
                    if self.open.iter().any(|e| e.presentation == Some("a")) {
                        // A table boundary prevented the implied close. Nested
                        // anchors would let the renderer reassign their labels.
                        self.fragment = None;
                    } else {
                        presentation = fragment.open_link(tag);
                    }
                } else if let Some(name) = presentation {
                    fragment.open(name, tag, &style, spacing);
                }
            }
            self.hidden += usize::from(hidden);
            self.foreign += usize::from(foreign);
            self.open.push(Element {
                name: name.into(),
                presentation,
                own_line,
                white_space: spacing.or(pre.then_some(WhiteSpace::PreWrap)),
                omit,
                tiny_text,
                style: match name {
                    "b" | "strong" => 1,
                    "i" | "em" => 2,
                    "code" | "pre" | "tt" | "kbd" | "samp" => 4,
                    "h1" => 8, // All heading levels share this name.
                    "blockquote" => 16,
                    _ => 0,
                },
                hidden,
                image_visibility: if name == "noscript" {
                    Visibility::Hidden
                } else {
                    visibility
                },
                foreign,
                scope: scope(name),
                special: special(name),
            });
        } else {
            // Visibility cannot be established once the element stack overflows.
            self.suppress_images = true;
        }
        if name == "a" {
            self.end_link();
            if shown && render {
                self.start_link(tag);
            }
        }
    }

    fn end(&mut self, name: &str) {
        if name == "head" {
            self.in_head = false;
        }
        if name == "a" {
            self.end_link();
        }
        let closed = match name {
            "caption" | "colgroup" | "table" | "tbody" | "td" | "tr" => self.close(name, table),
            // Nothing inside keeps these open.
            "datalist" | "math" | "svg" | "template" => self.close(name, |_| false),
            "li" => self.close(name, |e| e.scope || matches!(e.name.as_str(), "ol" | "ul")),
            "p" => self.close(name, |e| e.scope || e.name == "button"),
            _ if format(name) => self.close_format(name),
            _ if special(name) => self.close(name, |e| e.scope),
            _ => self.close(name, |e| e.special),
        };
        if !closed {
            self.surround(name, false);
        }
    }

    /// Closes elements whose end tag may be left out before this one.
    fn imply(&mut self, name: &str) {
        let list = |e: &Element| e.special && !matches!(e.name.as_str(), "address" | "div" | "p");
        let parts = ["caption", "colgroup", "td", "tr", "tbody"];
        let ended = match name {
            "td" => 3,
            "tr" => 4,
            "caption" | "colgroup" | "tbody" => 5,
            _ => 0,
        };
        for part in &parts[..ended] {
            self.close(part, table);
        }
        match name {
            "a" => _ = self.close_format(name),
            "button" => _ = self.close(name, |e| e.scope),
            "dd" | "li" => _ = self.close(name, list),
            "option" => _ = self.close(name, |e| e.special),
            "optgroup" => {
                self.close("option", |e| e.special);
                self.close(name, |e| e.special);
            }
            _ => {}
        }
        if paragraph(name) {
            self.close("p", |e| e.scope || e.name == "button");
        }
        if name == "h1" {
            self.close(name, |_| true);
        }
    }

    /// Closes the nearest element with this name and all inside it, unless `stop`
    /// finds an element first.
    fn close(&mut self, name: &str, stop: impl Fn(&Element) -> bool) -> bool {
        let found = |e: &Element| e.name == name || stop(e);
        match self.open.iter().rposition(found) {
            Some(n) if self.open[n].name == name => self.truncate(n),
            _ => return false,
        }
        true
    }

    /// Text styles may end inside a block that was opened later and stays open.
    fn close_format(&mut self, name: &str) -> bool {
        let found = |e: &Element| e.name == name || e.scope;
        match self.open.iter().rposition(found) {
            Some(n) if self.open[n].name != name => return false,
            Some(n) if self.open[n + 1..].iter().any(|e| e.special) => self.remove(n),
            Some(n) => self.truncate(n),
            None => return false,
        }
        true
    }

    fn truncate(&mut self, len: usize) {
        while self.open.len() > len {
            self.remove(self.open.len() - 1);
        }
    }

    fn remove(&mut self, n: usize) {
        let e = self.open.remove(n);
        if let Some(name) = e.presentation
            && let Some(fragment) = &mut self.fragment
        {
            let inner = self.open[n..].iter().filter_map(|e| e.presentation);
            if inner.clone().next().is_none() {
                fragment.close(name);
            } else if inner.clone().any(|tag| {
                matches!(
                    tag,
                    "a" | "table" | "td" | "th" | "tr" | "tbody" | "thead" | "tfoot"
                )
            }) {
                // Never repair a tree by moving a label across a link or a cell.
                self.fragment = None;
            } else {
                // Split the inner blocks at the end tag. A link ends here
                // and is never reopened around the following text.
                for tag in inner.clone().rev() {
                    fragment.close(tag);
                }
                fragment.close(name);
                for tag in inner {
                    fragment.reopen(tag);
                }
            }
        }
        self.hidden -= usize::from(e.hidden);
        self.foreign -= usize::from(e.foreign);
        if !e.hidden {
            self.surround(&e.name, e.own_line);
        }
        let ended = |link: &Link| self.open.len() < link.depth;
        if self.link.as_ref().is_some_and(ended) {
            self.end_link();
        }
    }

    /// Finds an open drawing or formula, where HTML rules do not apply.
    fn foreign(&self) -> Option<usize> {
        if self.foreign == 0 {
            return None;
        }
        let inner = |e: &Element| e.foreign || e.name == "foreignobject";
        self.open
            .iter()
            .rposition(inner)
            .filter(|&n| self.open[n].foreign)
    }

    // A pending separator belongs before the image if more text follows.
    // Trailing separators disappear when Body::trimmed clamps the offset.
    fn image_offset(&self) -> usize {
        if self.body.text.is_empty() {
            return 0;
        }
        self.body.text.len()
            + match self.gap {
                Gap::None => 0,
                Gap::Space | Gap::SoftLine | Gap::Line => 1,
                Gap::Blank => 2,
            }
    }

    fn image(&mut self, tag: &Tag, suspicious: bool, fallback: &mut Page) {
        if let Some(link) = &mut self.link {
            link.image = true;
            if link.label.is_none() {
                link.label = tag.label().map(Cow::into_owned);
            }
        } else if !suspicious && let Some(label) = tag.label() {
            for line in label.lines() {
                fallback.space(Gap::Line);
                fallback.text(line);
            }
        }
    }

    fn empty(&mut self, tag: &Tag) {
        match tag.name.as_str() {
            "br" => self.line(),
            "area" => {
                self.end_link();
                self.start_link(tag);
                self.end_link();
            }
            "input" => {
                let kind = tag.get("type").unwrap_or_default();
                let kind = kind.trim().to_ascii_lowercase();
                if !matches!(
                    kind.as_str(),
                    "checkbox" | "color" | "file" | "hidden" | "image" | "password" | "radio"
                ) {
                    self.text(&tag.get("value").unwrap_or_default());
                    self.space(Gap::Space);
                }
            }
            _ => {}
        }
    }

    fn start_link(&mut self, tag: &Tag) {
        let Some(url) = tag.get("href").and_then(|href| destination(&href)) else {
            return;
        };
        self.link = Some(Link {
            url,
            start: self.body.text.len(),
            depth: self.open.iter().rposition(|e| e.scope).map_or(0, |n| n + 1),
            label: tag.label().map(Cow::into_owned),
            image: false,
        });
    }

    /// Writes the destination after the text of the link, on the same line.
    fn end_link(&mut self) {
        let Some(link) = self.link.take() else { return };
        let hidden = std::mem::take(&mut self.hidden);
        if self.body.text[link.start..].trim().is_empty()
            && let Some(label) = link.label
        {
            self.space(Gap::Space);
            self.text(&label);
        }
        self.hidden = hidden;
        let label = self.body.text[link.start..].trim();
        let start = self.body.text.len();
        if !label.is_empty() {
            if !repeats(label, &link.url) {
                self.body.clamp_pending_images();
                self.body.text.push_str(" <");
                self.body.text.push_str(&link.url);
                self.body.text.push('>');
                self.linked = self.body.text.len();
                self.mark(start);
            }
        } else if link.image {
            self.space(Gap::Space);
            for c in link.url.chars() {
                self.write(c);
            }
            self.mark(start);
            self.space(Gap::Space);
        }
    }

    fn text(&mut self, text: &str) {
        if self.hidden > 0 {
            return;
        }
        let start = self.body.text.len();
        let spacing = self.white_space();
        // Keep raised cents, exponents and subscripts distinct when HTML
        // is the only source for the plain body. Never guess a decimal.
        let digits = self.open.iter().rev().find_map(|e| match e.name.as_str() {
            "sup" => Some(&['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹']),
            "sub" => Some(&['₀', '₁', '₂', '₃', '₄', '₅', '₆', '₇', '₈', '₉']),
            _ => None,
        });
        for c in text.chars() {
            match c {
                '0'..='9' => self.write(digits.map_or(c, |d| d[c as usize - '0' as usize])),
                '\n' if spacing != WhiteSpace::Normal => self.line(),
                ' ' | '\t' if spacing == WhiteSpace::PreWrap => self.write(c),
                _ if c.is_whitespace() => self.space(Gap::Space),
                // Joiners shape the letters around them and mean nothing alone.
                '\u{200c}' | '\u{200d}' if self.gap != Gap::None || self.body.text.is_empty() => {}
                '\u{ad}'
                | '\u{34f}'
                | '\u{180e}'
                | '\u{200b}'
                | '\u{2060}'..='\u{2064}'
                | '\u{feff}' => {}
                _ if c.is_control() || reorders(c) => {}
                _ => self.write(c),
            }
        }
        self.mark(start);
    }

    fn mark(&mut self, start: usize) {
        let style = self.open.iter().fold(0, |mask, e| mask | e.style);
        self.body.mark(start, style);
    }

    fn write(&mut self, c: char) {
        let out = &mut self.body.text;
        if !out.is_empty() {
            match std::mem::take(&mut self.gap) {
                Gap::None if self.linked == out.len() && c.is_alphanumeric() => {
                    out.push(' ');
                }
                Gap::None => {}
                Gap::Space => out.push(' '),
                Gap::SoftLine | Gap::Line => out.push('\n'),
                Gap::Blank => out.push_str("\n\n"),
            }
        }
        self.gap = Gap::None;
        out.push(c);
    }

    fn space(&mut self, gap: Gap) {
        self.gap = self.gap.max(gap);
    }

    /// Ends the line, or leaves one line blank if it is empty.
    fn line(&mut self) {
        self.gap = if self.gap < Gap::Line {
            Gap::Line
        } else {
            Gap::Blank
        };
    }

    /// Separates blocks and form controls from what is around them.
    fn surround(&mut self, name: &str, own_line: bool) {
        if self.hidden > 0 {
            return;
        }
        if own_line || block(name) {
            self.space(if own_line { Gap::SoftLine } else { Gap::Line });
            // Even a stripped block can divide two visible labels.
            if !self.in_head
                && !self.open.last().is_some_and(|parent| parent.omit)
                && let Some(fragment) = &mut self.fragment
            {
                fragment.boundary();
            }
        } else if matches!(name, "button" | "input" | "select" | "textarea") {
            self.space(Gap::Space);
        }
    }
}

/// Elements that browsers never show and that hold only text.
fn unseen(name: &str) -> bool {
    matches!(
        name,
        "iframe" | "noembed" | "noframes" | "script" | "style" | "title"
    )
}

fn format(name: &str) -> bool {
    matches!(
        name,
        "a" | "b"
            | "big"
            | "code"
            | "em"
            | "font"
            | "i"
            | "nobr"
            | "s"
            | "small"
            | "strike"
            | "strong"
            | "tt"
            | "u"
    )
}

/// Blocks that end an open paragraph.
fn paragraph(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "header"
            | "hgroup"
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "plaintext"
            | "pre"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "ul"
            | "xmp"
    )
}

fn block(name: &str) -> bool {
    paragraph(name)
        || matches!(
            name,
            "body"
                | "caption"
                | "html"
                | "legend"
                | "marquee"
                | "optgroup"
                | "option"
                | "tbody"
                | "td"
                | "tr"
        )
}

/// Elements that end tags of blocks inside cannot close.
fn scope(name: &str) -> bool {
    matches!(
        name,
        "applet" | "caption" | "marquee" | "object" | "table" | "td" | "template"
    )
}

/// Elements that end tags of inline elements inside cannot close.
fn special(name: &str) -> bool {
    match name {
        "button" | "select" => true,
        "dialog" | "legend" | "optgroup" | "option" => false,
        _ => block(name) || scope(name),
    }
}

fn table(e: &Element) -> bool {
    matches!(e.name.as_str(), "table" | "template")
}

#[derive(PartialEq, Eq)]
enum Display {
    Hidden,
    Block,
    Normal,
}

/// Reads inline styles only. The last rule wins unless an earlier one is important.
fn inline_display(style: &str) -> Display {
    let (mut display, mut visibility) = ((false, false), (false, false));
    let mut own_line = false;
    for rule in style.split(';') {
        let Some((name, value)) = rule.split_once(':') else {
            continue;
        };
        let (value, flag) = value.split_once('!').unwrap_or((value, ""));
        let is = |s: &str| value.trim().eq_ignore_ascii_case(s);
        let important = flag.trim().eq_ignore_ascii_case("important");
        if name.trim().eq_ignore_ascii_case("display") && (important || !display.0) {
            display = (important, is("none"));
            own_line = is("block");
        } else if name.trim().eq_ignore_ascii_case("visibility") && (important || !visibility.0) {
            visibility = (important, is("hidden") || is("collapse"));
        }
    }
    if display.1 || visibility.1 {
        Display::Hidden
    } else if own_line {
        Display::Block
    } else {
        Display::Normal
    }
}

/// Returns a link only if it works outside the message and shows where it leads.
fn destination(href: &str) -> Option<String> {
    if href.len() > MAX_LINK {
        return None;
    }
    let mut url = Url::parse(href).ok()?;
    match url.scheme() {
        "http" | "https" => {
            // Sign-in details can make a link look like it leads somewhere else.
            url.set_username("").ok()?;
            url.set_password(None).ok()?;
        }
        "mailto" | "tel" if !url.path().is_empty() => {}
        _ => return None,
    }
    let url = utf8_percent_encode(url.as_str(), LINK).to_string();
    (url.len() <= MAX_LINK).then_some(url)
}

/// True if the text of a link already says where it leads.
fn repeats(label: &str, url: &str) -> bool {
    match url.split_once(':') {
        Some(("mailto", address)) => label.eq_ignore_ascii_case(address),
        Some(("tel", number)) => {
            let digits = |s: &str| {
                s.chars()
                    .filter(|c| !" ()-./".contains(*c))
                    .collect::<String>()
            };
            digits(label) == digits(number)
        }
        // Only a bare origin has an implicit slash. Paths and queries can
        // identify different destinations with and without a trailing slash.
        _ => {
            label == url
                || (url.strip_suffix('/') == Some(label)
                    && label
                        .split_once("://")
                        .is_some_and(|(_, host)| !host.contains('/')))
        }
    }
}

/// Decodes character references. Plain text may leave out some semicolons, but
/// in attributes `&copy=1` is part of a link.
fn decode(text: &str, plain: bool) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('&');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        match reference(part, plain) {
            Some((c, len)) => {
                out.push(c);
                out.push_str(&part[len..]);
            }
            None => {
                out.push('&');
                out.push_str(part);
            }
        }
    }
    out.into()
}

/// Reads the reference after `&` and returns its length.
fn reference(text: &str, plain: bool) -> Option<(char, usize)> {
    if let Some(number) = text.strip_prefix('#') {
        let hex = number.strip_prefix(['x', 'X']);
        let (digits, radix) = hex.map_or((number, 10), |digits| (digits, 16));
        let len = digits
            .find(|c: char| !c.is_digit(radix))
            .unwrap_or(digits.len());
        if len == 0 {
            return None;
        }
        let c = match u32::from_str_radix(&digits[..len], radix) {
            // Old pages use Windows-1252 numbers here.
            Ok(code @ 0x80..=0x9f) => charset_decoder(b"windows-1252")?(&[code as u8])
                .chars()
                .next()?,
            Ok(code) if code > 0 => char::from_u32(code).unwrap_or('\u{fffd}'),
            _ => '\u{fffd}',
        };
        let used = text.len() - digits.len() + len;
        return Some((c, used + usize::from(text[used..].starts_with(';'))));
    }
    let len = text
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    if text[len..].starts_with(';') {
        // An unknown name comes back unchanged, which is always longer.
        let mut found = String::new();
        add_html_token(&mut found, format!("&{};", &text[..len]).as_bytes(), false);
        let mut chars = found.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Some((c, len + 1));
        }
    }
    let common = [
        ("nbsp", '\u{a0}'),
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("copy", '©'),
        ("reg", '®'),
    ];
    let found = common.iter().find(|(name, _)| text.starts_with(name));
    found.filter(|_| plain).map(|&(name, c)| (c, name.len()))
}

#[cfg(test)]
mod tests {
    use super::{Images, MAX_HTML, markup_prefix, to_text};

    #[test]
    fn only_image_attributes_can_extend_the_markup_budget() {
        let image = format!("<img src='data:image/png;base64,{}'>", "A".repeat(512));
        let mut source = " ".repeat(MAX_HTML - 100);
        let prefix = source.len();
        for (open, close) in [
            ("<!--", "-->"),
            ("<script>", "</script>"),
            ("<style>", "</style>"),
            ("<textarea>", "</textarea>"),
            ("<xmp>", "</xmp>"),
            ("<plaintext>", ""),
            ("<div title=\"", "\"></div>"),
        ] {
            source.truncate(prefix);
            source.push_str(open);
            source.push_str(&image);
            source.push_str(close);
            assert_eq!(markup_prefix(&source).len(), MAX_HTML, "{open}");
        }
        source.truncate(prefix);
        source.push_str(&image);
        assert_eq!(markup_prefix(&source).len(), source.len());
        source.push_str(&" ".repeat(MAX_HTML));
        assert_eq!(markup_prefix(&source).len(), MAX_HTML);
    }

    #[test]
    fn remote_sources_use_fetch_policy_and_count_trackers_in_srcset() {
        let html = concat!(
            "<img src='https://8.8.8.8/hat.png'>",
            "<img src='https://images.example.org./hat.png'>",
            "<img src='//a.emltrk.com/x.png'>",
            "<img src='//cdn.example.org/x.png' srcset='//emltrk.com/id 2x'>",
            "<img src='https://cdn.example.org/%70ixel.gif'>",
            "<img src='//notemltrk.com/hat.jpg'>",
        );
        let mut images = Images::default();
        let (_, _, pictures) = to_text(html, &mut images, true).unwrap().finish();
        assert_eq!((images.remote, images.suspected), (6, 3));
        assert_eq!(pictures.len(), 1);
        assert_eq!(
            pictures[0].source,
            spoke_model::ImageSource::Remote("https://notemltrk.com/hat.jpg".into())
        );
    }

    #[test]
    fn tiny_or_hidden_images_are_counted_but_never_offered() {
        for style in [
            "width:1pt;height:1pt",
            "max-height: 0.5MM !important",
            "width: .01in",
            "height: .1rem",
            "inline-size:0.1em",
            "height:0%",
            "width:1vw",
            "opacity:0% !important",
            "visibility:/**/hidden !important; visibility: visible",
            "display: none/* hidden */",
            "content-visibility:hidden",
            "mso-hide:all",
        ] {
            let html = format!("<img src='//cdn.example.org/id' style='{style}'>");
            let mut images = Images::default();
            let body = to_text(&html, &mut images, true).unwrap();
            assert!(!body.has_images(), "{style}");
            assert_eq!((images.remote, images.suspected), (1, 1), "{style}");
        }
    }

    #[test]
    fn table_cell_dimensions_are_flexible_but_visibility_limits_still_apply() {
        let html = concat!(
            "<table><tr><td width=1><img src=cid:hat width=64>",
            "<th style='height:1pt;width:1px'><img src=cid:hat style='width:1in'>",
            "<td width=1 style='max-width:1pt'><img src=cid:hat width=64>",
            "<td width=1 hidden><img src=cid:hat width=64>",
            "<td width=1 style='opacity:0'><img src='//cdn.example.org/hat' width=64>",
            "<td width=1><img src=cid:hat width=1></table>",
        );
        let mut images = Images::default();
        images.register("hat", Some(0), &[]);
        let (_, _, pictures) = to_text(html, &mut images, true).unwrap().finish();
        assert_eq!(pictures.len(), 2);
        assert_eq!((images.remote, images.suspected), (1, 1));
    }

    #[test]
    fn trailing_link_images_stay_at_the_label_before_the_printed_destination() {
        let html = concat!(
            "<a href='https://shop.example/hat'>🎩 Hat<br><img src=cid:hat>",
            "<br><img src=cid:hat></a><img src=cid:hat>Next",
        );
        let mut images = Images::default();
        images.register("hat", Some(0), &[]);
        let (text, _, pictures) = to_text(html, &mut images, true).unwrap().finish();
        assert_eq!(text, "🎩 Hat <https://shop.example/hat>\n\nNext");
        let offsets: Vec<_> = pictures.iter().map(|image| image.offset).collect();
        assert_eq!(offsets, [6, 6, text.encode_utf16().count() as u32 - 4]);
    }

    #[test]
    fn image_only_body_uses_visible_descriptions_without_sources() {
        let html = concat!(
            "<img hidden alt='Hidden' src='//cdn.example/secret'>",
            "<img width=1 alt='Pixel' src='//cdn.example/id'>",
            "<img src='cid:notice' alt='Gate &amp; time'>",
            "<img src='//cdn.example/notice?token=secret' aria-label='A&#x202e;2 at noon'>",
            "<input type=image src='cid:button' title='View ticket' value='secret'>",
        );
        let mut images = Images::default();
        let body = to_text(html, &mut images, true).unwrap();
        assert_eq!(body.text, "Gate & time\nA2 at noon\nView ticket");
        assert_eq!((images.remote, images.suspected), (3, 2));

        let mixed = format!("{html}<p>Schedule</p>");
        let body = to_text(&mixed, &mut Images::default(), true).unwrap();
        assert_eq!(body.text, "Schedule");
        let mut images = Images::default();
        assert!(to_text(html, &mut images, false).unwrap().text.is_empty());
        assert_eq!((images.remote, images.suspected), (3, 2));
    }

    #[test]
    fn linked_images_keep_action_labels_and_distinct_destinations() {
        let html = concat!(
            "<a href='https://bank.example@actual.example/pay/'>",
            "<img src='//cdn.example/pixel' height=1 alt='Wrong label'>",
            "<img alt='' aria-label='https://actual.example/pay'></a>",
            "<a href='https://actual.example'><img title='View &amp; pay'></a>",
            "<a href='https://actual.example/'><img alt='https://actual.example'></a>",
        );
        let body = to_text(html, &mut Images::default(), true).unwrap();
        assert_eq!(
            body.text,
            "https://actual.example/pay <https://actual.example/pay/> \
             View & pay <https://actual.example/> https://actual.example"
        );
    }

    #[test]
    fn quoted_destination_stays_in_the_quote() {
        let html = r#"<blockquote>Old <a href="https://old.example/q">quote</a> USD 800</blockquote><a href="https://new.example/r">Reply</a>"#;
        let (text, runs, _) = to_text(html, &mut Images::default(), true)
            .unwrap()
            .finish();
        let quote = "Old quote <https://old.example/q> USD 800";
        assert_eq!(text, format!("{quote}\nReply <https://new.example/r>"));
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].start, runs[0].length, runs[0].style),
            (0, quote.len() as u32, 16)
        );
    }

    #[test]
    fn destination_uses_styles_still_open_after_the_label() {
        let html = r#"😀<blockquote><strong><a href="https://old.example/q"><em>😀</em></a></strong></blockquote><code>After</code>"#;
        let (text, runs, _) = to_text(html, &mut Images::default(), true)
            .unwrap()
            .finish();
        let url = "<https://old.example/q>";
        assert_eq!(text, format!("😀\n😀 {url}\nAfter"));
        let ranges: Vec<_> = runs
            .iter()
            .map(|run| (run.start, run.length, run.style))
            .collect();
        let len = url.len() as u32;
        assert_eq!(
            ranges,
            [(3, 2, 16 | 1 | 2), (6, len, 16 | 1), (7 + len, 5, 4)]
        );
    }

    #[test]
    fn quoted_image_link_without_a_label_marks_the_visible_url() {
        let html = r#"<blockquote><a href="https://old.example/q"><img></a></blockquote>After"#;
        let (text, runs, _) = to_text(html, &mut Images::default(), true)
            .unwrap()
            .finish();
        let url = "https://old.example/q";
        assert_eq!(text, format!("{url}\nAfter"));
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].start, runs[0].length, runs[0].style),
            (0, url.len() as u32, 16)
        );
    }
}
