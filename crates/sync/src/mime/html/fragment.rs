//! A small output language. Only fixed tags, bounded numbers, validated color
//! literals and escaped text can reach the fragment. Image slots are filled once
//! MIME selection has established the final order of the native images.
use super::{Page, Tag, reorders, tiny};
use crate::mime::escape_char;
use spoke_model::reader_links::{MAX_TARGETS, valid_target};
use std::fmt::Write;

pub(super) const MAX_BYTES: usize = 512 * 1024;
pub(super) const MAX_DEPTH: usize = 64;

pub(super) fn element(name: &str) -> Option<&'static str> {
    const ALLOWED: &[&str] = &[
        "p",
        "div",
        "span",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "blockquote",
        "ul",
        "ol",
        "li",
        "dl",
        "dt",
        "dd",
        "pre",
        "code",
        "kbd",
        "samp",
        "b",
        "strong",
        "i",
        "em",
        "s",
        "del",
        "u",
        "sub",
        "sup",
        "small",
        "table",
        "caption",
        "thead",
        "tbody",
        "tfoot",
        "tr",
        "td",
        "th",
    ];
    match name {
        "center" | "section" | "article" | "main" | "header" | "footer" | "address" | "figure"
        | "figcaption" => Some("div"),
        "font" => Some("span"),
        "strike" => Some("s"),
        "listing" | "plaintext" | "xmp" => Some("pre"),
        _ => ALLOWED.iter().copied().find(|&tag| tag == name),
    }
}

pub(super) fn omit(tag: &Tag, style: &str) -> bool {
    matches!(
        tag.name.as_str(),
        "math"
            | "svg"
            | "noscript"
            | "object"
            | "applet"
            | "audio"
            | "video"
            | "button"
            | "select"
            | "textarea"
            | "option"
            | "dialog"
    ) || style.split(';').any(|rule| {
        let Some((key, value)) = rule.split_once(':') else {
            return false;
        };
        let value = value.split('!').next().unwrap_or_default().trim();
        key.trim().eq_ignore_ascii_case("color") && value.eq_ignore_ascii_case("transparent")
    })
}

/// Zero-size type is often used to remove gaps between inline receipt columns.
/// Images still display, and a nested cell can restore the text size.
pub(super) fn tiny_text(style: &str) -> Option<bool> {
    style.rsplit(';').find_map(|rule| {
        let (key, value) = rule.split_once(':')?;
        let value = value.split('!').next().unwrap_or_default();
        if key.trim().eq_ignore_ascii_case("font-size") {
            Some(tiny(value))
        } else if key.trim().eq_ignore_ascii_case("font") {
            font_size(value).map(tiny)
        } else {
            None
        }
    })
}

// In a shorthand like "italic 700 16px/1.4 Arial", 700 is a weight.
// Recognize only a numeric CSS size, never the sender's font family.
fn font_size(value: &str) -> Option<&str> {
    value.split_ascii_whitespace().find_map(|word| {
        let word = word.split('/').next()?;
        let number = word.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
        let size = number.parse::<f64>().ok()?;
        (size.is_finite() && size >= 0. && (size == 0. || number.len() != word.len()))
            .then_some(word)
    })
}

impl Page {
    pub(super) fn visible_text(&mut self, text: &str) {
        self.fragment_text(text, false);
    }

    pub(super) fn visible_caption(&mut self, alt: &str) {
        self.fragment_text(alt, true);
    }

    fn fragment_text(&mut self, text: &str, caption: bool) {
        if self.in_head
            || self.hidden != 0
            || self.open.last().is_some_and(|e| e.omit || e.tiny_text)
        {
            return;
        }
        let preserve_lines = self.white_space() != WhiteSpace::Normal;
        let Some(fragment) = &mut self.fragment else {
            return;
        };
        let mut last = None;
        for c in text.chars() {
            if fragment.html.len() > MAX_BYTES {
                self.fragment = None;
                return;
            }
            if reorders(c)
                || (c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
                || matches!(
                    c,
                    '\u{ad}' | '\u{34f}' | '\u{180e}' | '\u{200b}' | '\u{2060}'
                        ..='\u{2064}' | '\u{feff}'
                )
            {
                continue;
            }
            // Only the first retained character can touch the previous run.
            if let Line::Word { end, caption: prev } = fragment.line {
                // Keep literal columns inside a preformatted block. A
                // wrapped span can still sit flush against a missing photo.
                if (prev || caption)
                    && c.is_alphanumeric()
                    && !(preserve_lines && self.open.iter().any(|e| e.name == "pre"))
                {
                    fragment.insert_separator(end, " ");
                }
                fragment.line = Line::Content;
            }
            last = Some(c);
            if preserve_lines && c == '\n' {
                fragment.line = Line::Empty;
            } else if (!matches!(fragment.line, Line::Content) || fragment.pending_link.is_some())
                && !c.is_whitespace()
                && !matches!(c, '\u{200c}' | '\u{200d}')
            {
                fragment.mark_visible();
            }
            escape_char(&mut fragment.html, c);
        }
        if last.is_some_and(char::is_alphanumeric) {
            fragment.line = Line::Word {
                end: fragment.html.len(),
                caption,
            };
        }
    }
}

#[derive(Default)]
pub(super) struct Fragment {
    html: String,
    visible: bool,
    line: Line,
    targets: Vec<String>,
    pending_link: Option<PendingLink>,
}

// The next visible run may start with a link or a picture. Defer the break
// until then so an intervening paragraph, cell or <br> does not add a blank row.
#[derive(Default)]
enum Line {
    #[default]
    Empty,
    Content,
    Word {
        end: usize,
        caption: bool,
    },
    Break(usize),
}

struct PendingLink {
    start: usize,
    index: usize,
    new_target: Option<String>,
}

impl Fragment {
    pub(super) fn has_inline_text(&self) -> bool {
        matches!(self.line, Line::Content | Line::Word { .. })
    }

    pub(super) fn boundary(&mut self) {
        if self.has_inline_text() {
            self.line = Line::Break(self.html.len());
        }
    }

    fn insert_separator(&mut self, mut at: usize, separator: &str) {
        if let Some(link) = &mut self.pending_link {
            at = at.min(link.start);
            link.start += separator.len();
        }
        self.html.insert_str(at, separator);
    }

    // Only a block that actually reaches the reader supplies its own break.
    fn emitted(&mut self, name: &str) {
        if name == "br" || super::block(super::category(name)) {
            self.line = Line::Empty;
        }
    }

    pub(super) fn finish(self) -> Option<(String, Vec<String>)> {
        (self.visible && self.html.len() <= MAX_BYTES).then_some((self.html, self.targets))
    }

    pub(super) fn open_link(&mut self, tag: &Tag) -> Option<&'static str> {
        let href = tag.get("href").filter(|href| valid_target(href))?;
        let index = self
            .targets
            .iter()
            .position(|s| s == href.as_ref())
            .unwrap_or(self.targets.len());
        if index >= MAX_TARGETS {
            return None;
        }
        self.pending_link = Some(PendingLink {
            start: self.html.len(),
            index,
            new_target: (index == self.targets.len()).then(|| href.into_owned()),
        });
        Some("a")
    }

    // Wait for actual text or an image before consuming a slot. Insert before
    // any child formatting, and before recording the first child image offset.
    fn mark_visible(&mut self) {
        self.visible = true;
        let line = std::mem::replace(&mut self.line, Line::Content);
        if let Line::Break(at) = line {
            self.insert_separator(at, "<br>");
        }
        if let Some(link) = self.pending_link.take() {
            if let Some(target) = link.new_target {
                self.targets.push(target);
            }
            self.html.insert_str(
                link.start,
                &format!("<a data-spoke-link=\"{}\">", link.index),
            );
        }
    }

    pub(super) fn separator(&mut self, name: &str) {
        if self.html.len() <= MAX_BYTES {
            self.emitted(name);
            match name {
                "br" => self.html.push_str("<br>"),
                "hr" => self.html.push_str("<hr>"),
                _ => {}
            }
        }
    }

    pub(super) fn open(
        &mut self,
        name: &'static str,
        tag: &Tag,
        style: &str,
        spacing: Option<WhiteSpace>,
    ) {
        if self.html.len() > MAX_BYTES {
            return;
        }
        self.emitted(name);
        let out = &mut self.html;
        let _ = write!(out, "<{name}");
        if matches!(name, "td" | "th") {
            for key in ["colspan", "rowspan"] {
                if let Some(size) = tag.get(key).and_then(|v| v.trim().parse::<u8>().ok())
                    && (2..=16).contains(&size)
                {
                    let _ = write!(out, " {key}=\"{size}\"");
                }
            }
        }
        let css = presentation(tag, style, spacing);
        if !css.is_empty() {
            let _ = write!(out, " style=\"{css}\"");
        }
        out.push('>');
    }

    pub(super) fn close(&mut self, name: &'static str) {
        if name == "a" && self.pending_link.take().is_some() {
            return;
        }
        if self.html.len() <= MAX_BYTES {
            let _ = write!(self.html, "</{name}>");
            self.emitted(name);
            if let Line::Break(at) | Line::Word { end: at, .. } = &mut self.line {
                *at = self.html.len();
            }
        }
    }

    pub(super) fn reopen(&mut self, name: &'static str) {
        if self.html.len() <= MAX_BYTES {
            self.emitted(name);
            let _ = write!(self.html, "<{name}>");
        }
    }

    pub(super) fn image(&mut self, tag: &Tag, style: &str, alt: &str) -> Option<usize> {
        if self.html.len() > MAX_BYTES {
            return None;
        }
        self.mark_visible();
        self.html.push_str("<img src=\"spoke-image://local/");
        let slot = self.html.len();
        self.html.push_str("\" alt=\"");
        if !url_label(alt) {
            for c in alt.chars() {
                escape_char(&mut self.html, c);
            }
        }
        self.html.push('"');
        for key in ["width", "height"] {
            if let Some(n) = image_dimension(tag, style, key) {
                let _ = write!(self.html, " {key}=\"{n}\"");
            }
        }
        self.html.push('>');
        Some(slot)
    }
}

pub(super) fn url_label(alt: &str) -> bool {
    alt.contains("//")
        || alt.split_whitespace().any(|word| {
            word.split_once(':').is_some_and(|(scheme, rest)| {
                !rest.is_empty()
                    && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    && scheme
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
            })
        })
}

fn pixels(value: &str) -> Option<u16> {
    let value = value.trim().to_ascii_lowercase();
    let digits = value.strip_suffix("px").unwrap_or(&value);
    digits.parse().ok()
}

pub(super) fn image_dimension(tag: &Tag, style: &str, key: &str) -> Option<u16> {
    let mut size = tag.get(key).and_then(|v| pixels(&v));
    let mut maximum = None;
    for (property, value, _) in declarations(style) {
        if property.eq_ignore_ascii_case(key) {
            size = pixels(value).or(size);
        } else if property
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("max-"))
            && property[4..].eq_ignore_ascii_case(key)
        {
            maximum = pixels(value);
        }
    }
    size.into_iter()
        .chain(maximum)
        .min()
        .map(|n| n.clamp(3, 1024))
}

fn declarations(style: &str) -> impl Iterator<Item = (&str, &str, bool)> {
    style.split(';').take(64).filter_map(|rule| {
        let (key, value) = rule.split_once(':')?;
        let (value, flag) = value.split_once('!').unwrap_or((value, ""));
        (key.len() <= 40 && value.len() <= 64).then_some((
            key.trim(),
            value.trim(),
            flag.trim().eq_ignore_ascii_case("important"),
        ))
    })
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum WhiteSpace {
    #[default]
    Normal,
    PreLine,
    PreWrap,
}

// Resolve one rule for both the plain text and the inert fragment. Never
// forward a sender's no-wrap rule to a narrow reader.
pub(super) fn white_space(style: &str) -> Option<WhiteSpace> {
    let mut spacing = None;
    let mut important = false;
    for (key, value, priority) in declarations(style) {
        if !key.eq_ignore_ascii_case("white-space") || (important && !priority) {
            continue;
        }
        spacing = match value.to_ascii_lowercase().as_str() {
            "normal" | "initial" | "nowrap" => Some(WhiteSpace::Normal),
            "pre" | "pre-wrap" => Some(WhiteSpace::PreWrap),
            "pre-line" => Some(WhiteSpace::PreLine),
            "inherit" | "unset" => None,
            _ => continue,
        };
        important = priority;
    }
    spacing
}

fn presentation(tag: &Tag, style: &str, spacing: Option<WhiteSpace>) -> String {
    let mut css = String::new();
    if tag.name == "center" {
        css.push_str("text-align:center;");
    }
    for (attribute, key) in [
        ("align", "text-align"),
        ("valign", "vertical-align"),
        ("bgcolor", "background-color"),
        ("color", "color"),
    ] {
        if let Some(value) = tag.get(attribute)
            && value.len() <= 16
        {
            property(&mut css, key, &value.to_ascii_lowercase());
        }
    }
    for (key, value, _) in declarations(style) {
        property(
            &mut css,
            &key.to_ascii_lowercase(),
            &value.to_ascii_lowercase(),
        );
    }
    if let Some(spacing) = spacing {
        css.push_str(match spacing {
            WhiteSpace::Normal => "white-space:normal;",
            WhiteSpace::PreLine => "white-space:pre-line;",
            WhiteSpace::PreWrap => "white-space:pre-wrap;",
        });
    }
    css
}

fn property(out: &mut String, key: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    match key {
        "text-align" if matches!(value, "left" | "center" | "right" | "justify") => {}
        "vertical-align" if matches!(value, "top" | "middle" | "bottom" | "baseline") => {}
        "font-weight"
            if matches!(
                value,
                "normal" | "bold" | "400" | "500" | "600" | "700" | "800" | "900"
            ) => {}
        "font-style" if value == "italic" => {}
        "text-decoration" if matches!(value, "underline" | "line-through") => {}
        "color" | "background-color"
            if value.strip_prefix('#').is_some_and(|hex| {
                matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit())
            }) => {}
        "font" => {
            if let Some(size) = font_size(value) {
                property(out, "font-size", size);
            }
            return;
        }
        "font-size" => {
            if let Some(size) = pixels(value).filter(|&n| n > 2) {
                let _ = write!(out, "font-size:{}px;", size.clamp(12, 40));
            }
            return;
        }
        "padding" | "padding-top" | "padding-bottom" | "padding-left" | "padding-right"
        | "margin" | "margin-top" | "margin-bottom" | "margin-left" | "margin-right" => {
            let limit = if matches!(key, "margin" | "padding") {
                4
            } else {
                1
            };
            let start = out.len();
            let _ = write!(out, "{key}:");
            for (i, part) in value.split_ascii_whitespace().enumerate() {
                let Some(n) = pixels(part).filter(|_| i < limit) else {
                    out.truncate(start);
                    return;
                };
                if i > 0 {
                    out.push(' ');
                }
                let _ = write!(out, "{}px", n.min(48));
            }
            out.push(';');
            return;
        }
        _ => return,
    }
    let _ = write!(out, "{key}:{value};");
}
