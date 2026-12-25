use spoke_model::{BodyRun, MAX_BODY_RUNS};

/// Keep byte offsets until the displayed text is final. A MIME separator, a
/// decoded entity or a printed link destination can all shift later ranges.
struct Span {
    start: usize,
    end: usize,
    style: u8,
}

pub struct Body {
    pub text: String,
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
            spans: Some(Vec::new()),
        }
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
        if let Some(spans) = &mut self.spans {
            for span in spans {
                // Every span starts with a non-whitespace character.
                span.start -= removed;
                span.end = (span.end - removed).min(self.text.len());
            }
        }
        self
    }

    pub fn append(&mut self, other: Self) {
        if self.text.is_empty() {
            *self = other;
            return;
        }
        self.text.push('\n');
        let offset = self.text.len();
        self.text.push_str(&other.text);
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

    pub fn finish(self) -> (String, Vec<BodyRun>) {
        // UTF-16 needs at most one code unit per UTF-8 byte.
        if self.text.len() > u32::MAX as usize {
            return (self.text, Vec::new());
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
        (self.text, runs)
    }
}
