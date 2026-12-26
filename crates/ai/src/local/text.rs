//! Separates what a sender wrote from the history and signatures around it.

use crate::Message;

// HTML blockquotes can lose every visible quote marker. BodyRun offsets are
// UTF-16 code units, so a byte slice at the raw offset could split a character.
pub(crate) fn before_quote(message: &Message) -> &str {
    const QUOTE: u8 = 16;
    let Some(mut remaining) = message
        .body_runs
        .iter()
        .filter(|run| run.style & QUOTE != 0 && run.length > 0)
        .map(|run| run.start as usize)
        .min()
    else {
        return &message.body;
    };
    for (byte, ch) in message.body.char_indices() {
        if remaining < ch.len_utf16() {
            return &message.body[..byte];
        }
        remaining -= ch.len_utf16();
    }
    &message.body
}

/// One message, split by who the words belong to.
#[derive(Default)]
pub(crate) struct Written<'a> {
    /// New text in order. Empty entries are paragraph breaks.
    pub lines: Vec<&'a str>,
    /// Quoted history, signatures and everything below an unmarked boundary.
    pub rest: Vec<&'a str>,
}

/// Characters that hide text or change the order in which it appears.
fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{feff}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
        || (c.is_control() && !c.is_whitespace())
}

/// Lowercase text for matching. Look-alike punctuation becomes ASCII.
pub(crate) fn plain(text: &str) -> String {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !hidden(*c)) {
        let c = match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{2018}' | '\u{2019}' | '\u{2bc}' => '\'',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '→' | '⇒' => {
                out.push_str("->");
                continue;
            }
            c if c.is_whitespace() => ' ',
            c => c,
        };
        out.extend(c.to_lowercase());
    }
    out
}

/// Text for review. Cuts at a word so that a shortened line never ends in a
/// shortened number.
pub(crate) fn display(text: &str, limit: usize) -> String {
    let clean: String = text.chars().filter(|c| !hidden(*c)).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = clean.char_indices().nth(limit) else {
        return clean;
    };
    let end = clean[..end].rfind(' ').unwrap_or(end);
    format!("{} …", &clean[..end])
}

/// A line such as "Kind regards," that ends the message above it.
pub(crate) fn signoff(line: &str) -> bool {
    let line = plain(line);
    matches!(
        line.trim_matches([' ', ',', '.', '!', '-']),
        "best"
            | "best regards"
            | "best wishes"
            | "all the best"
            | "regards"
            | "kind regards"
            | "warm regards"
            | "warmest regards"
            | "many thanks"
            | "thanks"
            | "thanks again"
            | "thanks so much"
            | "thank you"
            | "cheers"
            | "sincerely"
            | "yours sincerely"
            | "yours truly"
            | "yours"
            | "warmly"
            | "respectfully"
            | "take care"
            | "talk soon"
    )
}

pub(crate) fn quoted(line: &str) -> bool {
    line.trim_start().starts_with(['>', '|', '<'])
}

/// A line of dashes or similar. Writers use these inside their own text.
pub(crate) fn divider(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() > 2
        && line
            .chars()
            .all(|c| matches!(c, '-' | '_' | '=' | '*' | '~' | '#' | '–' | '—' | '•' | '·'))
}

/// How many lines introduce quoted text here, such as "On Monday, Maya wrote:".
pub(crate) fn attribution(lines: &[&str]) -> Option<usize> {
    let first = lines.first()?.trim();
    let lower = first.to_ascii_lowercase();
    if lower.ends_with("wrote:") || lower.starts_with("on ") && lower.contains(" wrote:") {
        return Some(1);
    }
    if first
        .strip_suffix([':', '：'])
        .is_some_and(|author| crate::style::localized_attribution(plain(author).trim()))
    {
        return Some(1);
    }
    let dated = first.contains(|c: char| c.is_ascii_digit() || c == '@');
    if lower.starts_with("on ") && dated && !lower.ends_with(['.', '!', '?']) {
        for (index, line) in lines.iter().enumerate().take(3).skip(1) {
            if line.trim().is_empty() {
                break;
            }
            if line.trim().to_ascii_lowercase().ends_with("wrote:") {
                return Some(index + 1);
            }
        }
    }
    let quotes = || {
        let next = lines[1..].iter().find(|s| !s.trim().is_empty());
        next.is_some_and(|s| s.trim_start().starts_with('>'))
    };
    (lower.ends_with(':') && dated && quotes()).then_some(1)
}

// Match adjacent fields in the same language. Routes and date ranges also
// use "De" and "Da", so require a mail-specific field or an address.
fn localized_header(lines: &[&str]) -> bool {
    fn field(line: &str) -> Option<(String, &str)> {
        let (key, value) = line.trim_start_matches('*').split_once(':')?;
        let value = value.trim_start_matches('*').trim();
        (key.len() <= 24 && !value.is_empty()).then(|| (plain(key.trim_end()), value))
    }

    let Some(first) = lines.first() else {
        return false;
    };
    let first = first.trim_start().trim_start_matches('*');
    if !first.starts_with(['v', 'V', 'd', 'D']) {
        return false;
    }
    let Some((key, sender)) = field(first) else {
        return false;
    };
    let (fields, other): (&[&str], &[&str]) = match key.as_str() {
        "von" => (&["gesendet", "betreff"], &["an", "cc", "datum"]),
        "da" => (
            &["inviato", "inviata", "inviato il", "oggetto"],
            &["a", "cc", "data"],
        ),
        "de" => (
            &[
                "envoyé",
                "envoyé le",
                "objet",
                "enviado",
                "enviado el",
                "asunto",
            ],
            &["à", "para", "cc", "date", "fecha"],
        ),
        _ => return false,
    };
    for line in lines.iter().skip(1).take(5) {
        let Some((key, value)) = field(line.trim()) else {
            break;
        };
        if fields.contains(&key.as_str()) {
            return true;
        }
        if !other.contains(&key.as_str()) {
            break;
        }
        if sender.contains('@') || value.contains('@') {
            return true;
        }
    }
    false
}

/// The header block that some clients put above unmarked history.
pub(crate) fn header(lines: &[&str]) -> bool {
    let starts = |line: &str, names: &[&str]| {
        let line = line.trim().trim_start_matches('*').as_bytes();
        names.iter().any(|name| {
            line.get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name.as_bytes()))
        })
    };
    localized_header(lines)
        || lines.first().is_some_and(|s| starts(s, &["from:"]))
            && lines[1..]
                .iter()
                .filter(|s| !s.trim().is_empty())
                .take(5)
                .any(|s| starts(s, &["sent:", "date:", "to:", "cc:", "subject:"]))
}

fn boundary(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    (line.starts_with("--") || line.starts_with("___")) && !divider(line)
        || lower.starts_with("begin forwarded message")
        || lower.starts_with("get outlook for")
        || lower.starts_with("sent from ") && lower.split_whitespace().count() <= 8
}

/// Marked quotes are skipped, since a reply can continue below them. Unmarked
/// history cannot be told apart from new text, so nothing after it counts.
pub(crate) fn written<'a>(text: &'a str, signature: &str, own: bool) -> Written<'a> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let block: Vec<&str> = signature
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    // Other people share common sign-offs, so only our whole signature counts.
    let signed = |from: &[&str]| {
        let filled = from.iter().filter(|s| !s.is_empty());
        block.first() == Some(&from[0])
            && (own || block.len() > 1 && filled.take(block.len()).eq(block.iter()))
    };
    let mut out = Written::default();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        if line.is_empty() {
            out.lines.push(line);
        } else if quoted(line) {
            out.rest.push(line);
        } else if let Some(count) = attribution(&lines[at..]) {
            let below = lines[at + count..].iter().find(|s| !s.is_empty());
            if !below.is_some_and(|s| quoted(s)) {
                break;
            }
            out.rest.extend(&lines[at..at + count]);
            at += count;
            continue;
        } else if header(&lines[at..]) || boundary(line) || signed(&lines[at..]) {
            break;
        } else if !divider(line) {
            out.lines.push(line);
        }
        at += 1;
    }
    out.rest
        .extend(lines[at..].iter().filter(|s| !s.is_empty()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_attribution_only_skips_the_marked_quote_when_a_reply_continues() {
        let marker = "Le 2 juin, Maya a écrit\u{a0}:";
        let body = format!("My first line\n{marker}\n> USD 900\nMy last line");
        let parts = written(&body, "", false);
        assert_eq!(parts.lines, ["My first line", "My last line"]);
        assert_eq!(parts.rest, [marker, "> USD 900"]);
    }

    #[test]
    fn unmarked_commitments_belong_to_history_only_after_a_header_block() {
        let body = "Von: Berlin\nAn: Hamburg\nI accept USD 700.\n\
                    Von: Maya <maya@paper.example>\nAn: Pat\nI accept USD 900.";
        for own in [true, false] {
            let parts = written(body, "", own);
            assert_eq!(
                parts.lines,
                ["Von: Berlin", "An: Hamburg", "I accept USD 700."]
            );
            assert_eq!(
                parts.rest,
                [
                    "Von: Maya <maya@paper.example>",
                    "An: Pat",
                    "I accept USD 900."
                ]
            );
        }
    }
}
