//! The editable body is always text. A draft may also describe how to display
//! parts of it. Never persist HTML, an attributed-string archive or a file URL.
use super::{BodyImage, BodyRun, Draft, ImageSource};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, ops::Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftFont {
    Arial,
    Verdana,
    Georgia,
    Times,
    Trebuchet,
    Courier,
    Tahoma,
    Garamond,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftAlignment {
    Left,
    Center,
    Right,
}

/// Sorted, disjoint UTF-16 ranges, matching the native text editor. Colors
/// are 24-bit sRGB. A picture occupies a single object replacement character.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftFormat {
    pub start: u32,
    pub length: u32,
    pub style: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<DraftFont>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alignment: Option<DraftAlignment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<usize>,
}

impl DraftFormat {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKE: u8 = 8;
    pub const QUOTE: u8 = 16;

    fn moving(mut self, edit: &Range<u32>, shift: i32) -> [Option<Self>; 2] {
        if self
            == (Self {
                start: self.start,
                length: self.length,
                ..Default::default()
            })
        {
            return [None, None];
        }
        let end = self.start.saturating_add(self.length);
        if end <= edit.start {
            return [Some(self), None];
        }
        if self.start >= edit.end {
            self.start = self.start.saturating_add_signed(shift);
            return [Some(self), None];
        }
        let before = (self.start < edit.start).then(|| Self {
            length: edit.start - self.start,
            ..self.clone()
        });
        let after = (end > edit.end).then(|| Self {
            start: edit.end.saturating_add_signed(shift),
            length: end - edit.end,
            ..self
        });
        [before, after]
    }
}

impl Draft {
    /// Keep the styling of the unchanged prefix and suffix when a writing
    /// tool replaces text. An illustration displaced by a rewrite stays in
    /// the file list. Only an explicit editor deletion removes the file.
    pub fn with_body(mut self, body: String) -> Self {
        if !self.formatting.is_empty() && self.body != body {
            let (edit, shift) = replacement(&self.body, &body);
            // One link can span several type styles. If the edit changes
            // its label, remove the destination from the entire label.
            for label in self.formatting.chunk_by_mut(|a, b| {
                a.link.is_some()
                    && a.link == b.link
                    && a.start.checked_add(a.length) == Some(b.start)
            }) {
                let last = &label[label.len() - 1];
                if label[0].link.is_some()
                    && label[0].start < edit.end
                    && last.start.saturating_add(last.length) > edit.start
                {
                    for run in label {
                        run.link = None;
                    }
                }
            }
            self.formatting = self
                .formatting
                .into_iter()
                .flat_map(|run| run.moving(&edit, shift))
                .flatten()
                .collect();
        }
        self.body = body;
        self
    }

    /// Walk the string once. Reject stale indices, including those landing
    /// halfway through a surrogate pair, instead of styling the wrong words.
    pub fn format_ranges(&self) -> Option<Vec<(Range<usize>, &DraftFormat)>> {
        if self.formatting.len() > 8192 {
            return None;
        }
        let mut byte = 0;
        let mut units = 0;
        let mut boundary = |target: u32| {
            while units < target {
                let c = self.body[byte..].chars().next()?;
                units += c.len_utf16() as u32;
                byte += c.len_utf8();
            }
            (target == units
                && !(self.body[..byte].ends_with('\r') && self.body[byte..].starts_with('\n')))
            .then_some(byte)
        };
        let mut result = Vec::with_capacity(self.formatting.len());
        let mut link_bytes = 0;
        for f in &self.formatting {
            if f.length == 0
                || f.style > 31
                || f.size.is_some_and(|s| !matches!(s, 10 | 13 | 18 | 26))
                || f.color.is_some_and(|v| v > 0xffffff)
                || f.highlight.is_some_and(|v| v > 0xffffff)
                || f.indent.is_some_and(|v| v > 8)
            {
                return None;
            }
            let range = boundary(f.start)?..boundary(f.start.checked_add(f.length)?)?;
            if let Some(url) = &f.link {
                link_bytes += url.len();
                if url.len() > 2048
                    || link_bytes > 1024 * 1024
                    || url.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
                    || !["https://", "http://", "mailto:"].iter().any(|prefix| url.starts_with(prefix) && url.len() > prefix.len())
                {
                    return None;
                }
            }
            if let Some(index) = f.image {
                let file = self.attachments.get(index)?;
                if &self.body[range.clone()] != "\u{fffc}"
                    || !matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/gif")
                    || file.name.len() > 512
                    || file.name.contains(char::is_control)
                {
                    return None;
                }
            }
            result.push((range, f));
        }
        Some(result)
    }

    /// Text-only readers and the provider's editable draft copy both need
    /// the destination of each link. A change of emphasis doesn't end a link.
    pub fn plain_body(&self) -> Option<Cow<'_, str>> {
        self.project_text(|_, _, _| {})
    }

    /// Some SMTP servers never return a Sent copy. Position the reader's
    /// styles and pictures in the same text that gets indexed, after link
    /// destinations and picture names have been added.
    pub fn local_body(&self) -> Option<(String, Vec<BodyRun>, Vec<BodyImage>)> {
        let mut runs = Vec::new();
        let mut images = Vec::new();
        let (mut byte, mut units) = (0, 0);
        let body = self.project_text(|text, range, format| {
            units += text[byte..range.start].encode_utf16().count();
            let length = text[range.clone()].encode_utf16().count();
            let start = units as u32;
            byte = range.end;
            units += length;
            // Underline and strike occupy the reader's code and heading bits.
            let style =
                format.style & (DraftFormat::BOLD | DraftFormat::ITALIC | DraftFormat::QUOTE);
            if style != 0 {
                runs.push(BodyRun {
                    start,
                    length: length as u32,
                    style,
                });
            }
            if let Some(index) = format.image {
                images.push(BodyImage {
                    offset: start,
                    alt: self.attachments[index].name.clone(),
                    source: ImageSource::Attachment(index),
                });
            }
        })?;
        u32::try_from(units).ok()?;
        Some((body.into_owned(), runs, images))
    }

    fn project_text(
        &self,
        mut record: impl FnMut(&str, Range<usize>, &DraftFormat),
    ) -> Option<Cow<'_, str>> {
        if self.formatting.is_empty() {
            return Some(Cow::Borrowed(&self.body));
        }
        let runs = self.format_ranges()?;
        let mut result = String::with_capacity(self.body.len());
        let mut end = 0;
        let mut link_start = None;
        for (i, (range, f)) in runs.iter().enumerate() {
            result.push_str(&self.body[end..range.start]);
            let start = result.len();
            if let Some(index) = f.image {
                result.push('[');
                result.push_str(&self.attachments[index].name);
                result.push(']');
            } else {
                result.push_str(&self.body[range.clone()]);
            }
            record(&result, start..result.len(), f);
            end = range.end;
            if let Some(url) = &f.link {
                let start = *link_start.get_or_insert(range.start);
                if runs
                    .get(i + 1)
                    .is_some_and(|(next, n)| next.start == end && n.link == f.link)
                {
                    continue;
                }
                if &self.body[start..end] != url {
                    result.push_str(" <");
                    result.push_str(url);
                    result.push('>');
                }
                link_start = None;
            }
        }
        result.push_str(&self.body[end..]);
        Some(Cow::Owned(result))
    }
}

/// Match the native editor at scalar boundaries, measuring spans in UTF-16.
/// Combining marks and different newline conventions must not move links.
fn replacement(old: &str, new: &str) -> (Range<u32>, i32) {
    let mut prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let mut suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let splits_line = |s: &str, at: usize| s[..at].ends_with('\r') && s[at..].starts_with('\n');
    if splits_line(old, prefix) || splits_line(new, prefix) {
        prefix -= 1;
    }
    if splits_line(old, old.len() - suffix) || splits_line(new, new.len() - suffix) {
        suffix -= 1;
    }
    let start = old[..prefix].encode_utf16().count() as u32;
    let removed = old[prefix..old.len() - suffix].encode_utf16().count() as u32;
    let added = new[prefix..new.len() - suffix].encode_utf16().count() as i32;
    (start..start + removed, added - removed as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_at_a_style_boundary_breaks_only_the_edited_link() {
        let link = |start, length, style| DraftFormat {
            start,
            length,
            style,
            link: Some("https://example.test/map".into()),
            ..Default::default()
        };
        let draft = Draft {
            body: "😀roadmap + map".into(),
            formatting: vec![link(2, 4, DraftFormat::BOLD), link(6, 3, 0), link(12, 3, 0)],
            ..Default::default()
        };
        let edited = draft.with_body("😀road & map + map".into());
        let mut bold = link(2, 4, DraftFormat::BOLD);
        bold.link = None;
        assert_eq!(edited.formatting, [bold, link(15, 3, 0)]);
        assert_eq!(
            edited.plain_body().unwrap(),
            "😀road & map + map <https://example.test/map>"
        );
    }

    #[test]
    fn rewriting_newlines_and_combining_marks_keeps_utf16_boundaries() {
        let mut draft = Draft {
            body: "😀cafe\u{301}\r\nmap".into(),
            formatting: vec![DraftFormat {
                start: 9,
                length: 3,
                style: DraftFormat::ITALIC,
                ..Default::default()
            }],
            ..Default::default()
        };
        for (text, start) in [
            ("😀cafe\u{301}\nmap", 8),
            ("😀café\r\nmap", 8),
            ("😀café\rmap", 7),
        ] {
            draft = draft.with_body(text.into());
            assert_eq!(draft.formatting[0].start, start);
            assert_eq!(
                &draft.body[draft.format_ranges().unwrap()[0].0.clone()],
                "map"
            );
        }
    }
}
