use super::{Page, fragment};
use spoke_model::{BodyImage, BodyRun, ImageSource, MAX_BODY_RUNS};

const MAX_IMAGES: usize = 64;

struct Picture {
    at: usize,
    alt: String,
    source: ImageSource,
    /// Byte position of the generated image ordinal, before plain-text sorting.
    slot: Option<usize>,
}

/// Keep byte offsets until the displayed text is final. A MIME separator, a
/// decoded entity or a printed link destination can all shift later ranges.
struct Span {
    start: usize,
    end: usize,
    style: u8,
}

pub struct Body {
    pub text: String,
    pub(super) fragment: Option<(String, Vec<String>)>,
    pictures: Vec<Picture>,
    /// None discards formatting for the entire message after the limit is hit.
    spans: Option<Vec<Span>>,
}

impl Default for Body {
    fn default() -> Self {
        Self::plain(String::new())
    }
}

impl Body {
    pub fn plain(text: String) -> Self {
        Self {
            text,
            fragment: None,
            pictures: Vec::new(),
            spans: Some(Vec::new()),
        }
    }

    pub fn has_images(&self) -> bool {
        !self.pictures.is_empty()
    }

    pub(super) fn image_room(&self) -> bool {
        self.pictures.len() < MAX_IMAGES
    }

    pub(super) fn image(
        &mut self,
        at: usize,
        alt: String,
        source: ImageSource,
        slot: Option<usize>,
    ) {
        self.pictures.push(Picture {
            at,
            alt,
            source,
            slot,
        });
    }

    pub fn has_fragment(&self) -> bool {
        self.fragment.is_some()
    }

    /// Only generated slots can become image references. Sender text resembling
    /// a placeholder is never searched or replaced.
    pub fn take_reader_html(&mut self) -> (Option<String>, Vec<String>) {
        let Some((fragment, targets)) = self.fragment.take() else {
            return Default::default();
        };
        let mut slots: Vec<_> = self
            .pictures
            .iter()
            .enumerate()
            .filter_map(|(index, picture)| Some((picture.slot?, index)))
            .collect();
        if slots.is_empty() {
            return (Some(fragment), targets);
        }
        slots.sort_unstable();
        let mut out = String::with_capacity(fragment.len() + slots.len() * 2);
        let mut start = 0;
        for (end, index) in slots {
            out.push_str(&fragment[start..end]);
            out.push_str(&index.to_string());
            start = end;
        }
        out.push_str(&fragment[start..]);
        if out.len() > super::fragment::MAX_BYTES {
            return Default::default();
        }
        (Some(out), targets)
    }

    /// A printed link destination goes before any pending line breaks.
    /// Keep images at the end of the label outside the appended URL.
    pub(super) fn clamp_pending_images(&mut self) {
        for picture in self.pictures.iter_mut().rev() {
            if picture.at <= self.text.len() {
                break;
            }
            picture.at = self.text.len();
        }
    }

    /// A plain alternative may mention the same products in the same order.
    /// Only anchor to an unambiguous label. Leave unmatched pictures at the end.
    pub fn use_images(&mut self, other: Self) {
        let preferred = self.has_fragment();
        if !preferred {
            self.fragment = other.fragment;
        }
        // Avoid repeated scans of multi-megabyte plain alternatives.
        let anchor = self.text.len() <= 256 * 1024;
        let mut cursor = 0;
        for mut picture in other.pictures {
            if preferred {
                // A different, preferred alternative supplied the presentation.
                picture.slot = None;
            }
            let label = picture.alt.as_str();
            picture.at = self.text.len();
            if anchor && !label.is_empty() {
                let mut matches = self.text[cursor..].match_indices(label);
                if let Some((at, _)) = matches.next()
                    && matches.next().is_none()
                {
                    picture.at = cursor + at;
                    cursor = picture.at + label.len();
                }
            }
            self.pictures.push(picture);
        }
        self.pictures.sort_by_key(|p| p.at);
    }

    /// Mark only the characters the reader actually emitted. A pending gap
    /// belongs between styles, or inside a single continuous style.
    pub(super) fn mark(&mut self, start: usize, style: u8) {
        let Some(spans) = &mut self.spans else { return };
        let end = self.text.len();
        if style == 0 || start == end {
            return;
        }
        if let Some(last) = spans.last_mut()
            && last.style == style
            && last.end == start
        {
            last.end = end;
            return;
        }
        let start = end - self.text[start..].trim_start().len();
        if start == end {
            return;
        }
        if spans.len() == MAX_BODY_RUNS {
            self.spans = None;
        } else {
            spans.push(Span { start, end, style });
        }
    }

    pub(super) fn trimmed(mut self) -> Self {
        let removed = self.text.len() - self.text.trim_start().len();
        self.text = self.text.trim().to_owned();
        for picture in &mut self.pictures {
            picture.at = picture.at.saturating_sub(removed).min(self.text.len());
        }
        if let Some(spans) = &mut self.spans {
            for span in spans {
                // Every span starts with a non-whitespace character.
                span.start -= removed;
                span.end = (span.end - removed).min(self.text.len());
            }
        }
        self
    }

    pub fn append(&mut self, other: Self, plain_footer: bool) {
        if self.text.is_empty() && !self.has_images() && !self.has_fragment() {
            *self = other;
            return;
        }
        // Only a trailing plain part can extend a complete fragment without
        // changing image slots or link targets. Always keep the native body.
        if let Some((html, _)) = &mut self.fragment
            && (!plain_footer || !append_footer(html, &other.text))
        {
            self.fragment = None;
        }
        if !self.text.is_empty() && !other.text.is_empty() {
            self.text.push('\n');
        }
        let offset = self.text.len();
        self.text.push_str(&other.text);
        let room = MAX_IMAGES - self.pictures.len();
        self.pictures
            .extend(other.pictures.into_iter().take(room).map(|mut p| {
                p.at += offset;
                p
            }));
        match (&mut self.spans, other.spans) {
            (Some(spans), Some(next)) if spans.len() + next.len() <= MAX_BODY_RUNS => {
                spans.extend(next.into_iter().map(|s| Span {
                    start: offset + s.start,
                    end: offset + s.end,
                    style: s.style,
                }));
            }
            _ => self.spans = None,
        }
    }

    pub fn finish(self) -> (String, Vec<BodyRun>, Vec<BodyImage>) {
        // UTF-16 needs at most one code unit per UTF-8 byte.
        if self.text.len() > u32::MAX as usize {
            return (self.text, Vec::new(), Vec::new());
        }
        let mut runs = Vec::new();
        let (mut byte, mut units) = (0, 0);
        for span in self.spans.unwrap_or_default() {
            let start = units + self.text[byte..span.start].encode_utf16().count() as u32;
            let length = self.text[span.start..span.end].encode_utf16().count() as u32;
            runs.push(BodyRun {
                start,
                length,
                style: span.style,
            });
            byte = span.end;
            units = start + length;
        }
        let mut images = Vec::with_capacity(self.pictures.len());
        let (mut byte, mut units) = (0, 0);
        for picture in self.pictures {
            units += self.text[byte..picture.at].encode_utf16().count() as u32;
            byte = picture.at;
            images.push(BodyImage {
                offset: units,
                alt: picture.alt,
                source: picture.source,
            });
        }
        (self.text, runs, images)
    }
}

fn append_footer(html: &mut String, text: &str) -> bool {
    if html.len() + text.len() > fragment::MAX_BYTES {
        return false;
    }
    // Use the same character filter and escaping as HTML text nodes. Never
    // parse plain text as markup or turn its URLs into links.
    let mut page = Page {
        fragment: Some(fragment::Fragment::default()),
        ..Page::default()
    };
    for (index, line) in text.split('\n').enumerate() {
        if index > 0
            && let Some(fragment) = &mut page.fragment
        {
            fragment.separator("br");
        }
        page.visible_text(line);
    }
    let Some((footer, _)) = page.fragment.and_then(fragment::Fragment::finish) else {
        return false;
    };
    if html.len() + "<div></div>".len() + footer.len() > fragment::MAX_BYTES {
        return false;
    }
    html.push_str("<div>");
    html.push_str(&footer);
    html.push_str("</div>");
    true
}
