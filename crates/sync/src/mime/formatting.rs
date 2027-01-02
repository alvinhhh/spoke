//! Render only the editor's finite set of styles. User strings are always
//! text or validated link destinations, never markup or CSS.
use super::{
    DeliveryOptions, Error, FOOTER_HTML, MAX_MIME, Result, Url, around_footer, check_pixel, escape,
    newlines,
};
use sha2::{Digest, Sha256};
use spoke_model::{Draft, DraftAlignment, DraftFont, DraftFormat};
use std::{borrow::Cow, fmt::Write, ops::Range};

pub(super) fn cid(index: usize, id: &str) -> String {
    let digest = Sha256::digest(id.as_bytes());
    format!("photo-{index}.{digest:x}@spoke.alvinhua.ng")
}

fn check_link(value: &str) -> Result<()> {
    let url = Url::parse(value).map_err(|_| Error::Invalid)?;
    let allowed = match url.scheme() {
        "https" | "http" => url.has_host() && url.username().is_empty() && url.password().is_none(),
        "mailto" => {
            url.query().is_none()
                && url.fragment().is_none()
                && !value.contains('%')
                && super::address(url.path()).is_ok()
        }
        _ => false,
    };
    if allowed { Ok(()) } else { Err(Error::Invalid) }
}

type Run<'a> = (Range<usize>, &'a DraftFormat);

/// Normalize line endings after resolving the editor's offsets.
fn content(draft: &Draft) -> Result<(Cow<'_, str>, Vec<Run<'_>>)> {
    let mut runs = draft.format_ranges().ok_or(Error::Invalid)?;
    for (_, f) in &runs {
        if let Some(url) = &f.link {
            check_link(url)?;
        }
    }
    if !draft.body.contains(['\0', '\r']) {
        return Ok((Cow::Borrowed(&draft.body), runs));
    }
    let mut text = String::with_capacity(draft.body.len());
    let mut end = 0;
    for (range, _) in &mut runs {
        text.push_str(&newlines(&draft.body[end..range.start]));
        end = range.end;
        let start = text.len();
        text.push_str(&newlines(&draft.body[range.clone()]));
        *range = start..text.len();
    }
    text.push_str(&newlines(&draft.body[end..]));
    Ok((Cow::Owned(text), runs))
}

pub(super) fn html(
    draft: &Draft,
    options: &DeliveryOptions,
    id: &str,
    plain: usize,
) -> Result<String> {
    let (text, runs) = content(draft)?;
    let mut renderer = Renderer {
        html: String::from("<div style=\"white-space:pre-wrap\">"),
        draft,
        id,
        plain,
        runs: &runs,
    };
    if options.spoke_footer {
        let (before, after) = around_footer(&text);
        renderer.lines(&before, 0)?;
        renderer.html.push_str("<div>");
        renderer.html.push_str(FOOTER_HTML);
        renderer.html.push_str("</div>");
        // The footer and its blank line have no offsets in the draft.
        // Anchor the quote to the original text, even when it starts at 0.
        let mut rest = after.strip_prefix('\n').unwrap_or(&after);
        if let Some(history) = rest.strip_prefix('\n') {
            renderer.html.push_str("<div><br></div>");
            rest = history;
        }
        let prefix = text.strip_suffix(rest).ok_or(Error::Invalid)?;
        renderer.lines(rest, prefix.len())?;
    } else {
        renderer.lines(&text, 0)?;
    }
    renderer.html.push_str("</div>");
    if let Some(src) = &options.pixel_url {
        check_pixel(src)?;
        write!(
            renderer.html,
            "<img width=\"1\" height=\"1\" alt=\"\" src=\"{src}\">"
        )
        .unwrap();
    }
    Ok(renderer.html)
}

struct Renderer<'a> {
    html: String,
    draft: &'a Draft,
    id: &'a str,
    plain: usize,
    runs: &'a [Run<'a>],
}

impl Renderer<'_> {
    fn lines(&mut self, text: &str, mut offset: usize) -> Result<()> {
        for line in text.split_terminator('\n') {
            if line.is_empty() {
                // Blank lines inserted for the footer must not consume a
                // range belonging to the first character of quoted mail.
                self.html.push_str("<div><br>");
            } else {
                self.advance(offset);
                let style = self
                    .runs
                    .first()
                    .filter(|(r, _)| r.contains(&offset))
                    .map(|(_, f)| *f);
                paragraph(&mut self.html, style);
                self.row(line, offset)?;
            }
            self.html.push_str("</div>");
            if self.html.len() + self.plain > MAX_MIME {
                return Err(Error::TooLarge);
            }
            offset += line.len() + 1;
        }
        Ok(())
    }

    fn advance(&mut self, offset: usize) {
        while self
            .runs
            .first()
            .is_some_and(|(range, _)| range.end <= offset)
        {
            self.runs = &self.runs[1..];
        }
    }

    fn row(&mut self, line: &str, offset: usize) -> Result<()> {
        let mut pos = offset;
        let end = offset + line.len();
        let mut open = None;
        while pos < end {
            self.advance(pos);
            let (next, format) = match self.runs.first() {
                Some((range, f)) if range.contains(&pos) => (range.end.min(end), Some(*f)),
                Some((range, _)) => (range.start.min(end), None),
                None => (end, None),
            };
            let link = format.and_then(|f| f.link.as_deref());
            if open != link {
                if open.is_some() {
                    self.html.push_str("</a>");
                }
                if let Some(url) = link {
                    self.html.push_str("<a href=\"");
                    escape(&mut self.html, url, self.plain)?;
                    self.html.push_str("\">");
                }
                open = link;
            }
            let value = line
                .get(pos - offset..next - offset)
                .ok_or(Error::Invalid)?;
            if let Some(f) = format {
                if let Some(index) = f.image {
                    let src = cid(index, self.id);
                    write!(
                        self.html,
                        "<img style=\"max-width:100%;height:auto\" src=\"cid:{src}\" alt=\""
                    )
                    .unwrap();
                    escape(
                        &mut self.html,
                        &self.draft.attachments[index].name,
                        self.plain,
                    )?;
                    self.html.push_str("\">");
                } else {
                    let css = inline(f);
                    if !css.is_empty() {
                        write!(self.html, "<span style=\"{css}\">").unwrap();
                    }
                    escape(&mut self.html, value, self.plain)?;
                    if !css.is_empty() {
                        self.html.push_str("</span>");
                    }
                }
            } else {
                escape(&mut self.html, value, self.plain)?;
            }
            pos = next;
        }
        if open.is_some() {
            self.html.push_str("</a>");
        }
        Ok(())
    }
}

fn paragraph(html: &mut String, style: Option<&DraftFormat>) {
    let Some(f) = style.filter(|f| {
        f.alignment.is_some() || f.indent.is_some() || f.style & DraftFormat::QUOTE != 0
    }) else {
        html.push_str("<div>");
        return;
    };
    html.push_str("<div style=\"");
    if let Some(align) = f.alignment {
        html.push_str(match align {
            DraftAlignment::Left => "text-align:left;",
            DraftAlignment::Center => "text-align:center;",
            DraftAlignment::Right => "text-align:right;",
        });
    }
    if let Some(level) = f.indent {
        write!(html, "margin-left:{}px;", u16::from(level) * 24).unwrap();
    }
    if f.style & DraftFormat::QUOTE != 0 {
        html.push_str("border-left:2px solid #bbb;padding-left:12px;");
    }
    html.push_str("\">");
}

fn inline(f: &DraftFormat) -> String {
    let mut css = String::new();
    if let Some(font) = f.font {
        let family = match font {
            DraftFont::Arial => "Arial,sans-serif",
            DraftFont::Verdana => "Verdana,sans-serif",
            DraftFont::Georgia => "Georgia,serif",
            DraftFont::Times => "Times New Roman,serif",
            DraftFont::Trebuchet => "Trebuchet MS,sans-serif",
            DraftFont::Courier => "Courier New,monospace",
            DraftFont::Tahoma => "Tahoma,sans-serif",
            DraftFont::Garamond => "Garamond,serif",
        };
        write!(css, "font-family:{family};").unwrap();
    }
    if let Some(size) = f.size {
        write!(css, "font-size:{size}px;").unwrap();
    }
    if let Some(color) = f.color {
        write!(css, "color:#{color:06x};").unwrap();
    }
    if let Some(highlight) = f.highlight {
        write!(css, "background-color:#{highlight:06x};").unwrap();
    }
    if f.style & DraftFormat::BOLD != 0 {
        css.push_str("font-weight:bold;");
    }
    if f.style & DraftFormat::ITALIC != 0 {
        css.push_str("font-style:italic;");
    }
    match (
        f.style & DraftFormat::UNDERLINE != 0,
        f.style & DraftFormat::STRIKE != 0,
    ) {
        (true, true) => css.push_str("text-decoration:underline line-through;"),
        (true, false) => css.push_str("text-decoration:underline;"),
        (false, true) => css.push_str("text-decoration:line-through;"),
        _ => {}
    }
    css
}
