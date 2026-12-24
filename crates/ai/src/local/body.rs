//! Keeps the signature and history of a draft out of reach of suggestions.
use super::text::{attribution, divider, header};

fn begins(lines: &[&str], signature: &[&str]) -> bool {
    let line = lines[0];
    let lower = line.to_ascii_lowercase();
    line == "--"
        || line.starts_with('>')
        || history(lines)
        || lower.starts_with("begin forwarded message")
        || !signature.is_empty()
            && lines.len() >= signature.len()
            && lines.iter().zip(signature).all(|(a, b)| a == b)
}

fn history(lines: &[&str]) -> bool {
    let lower = lines[0].to_ascii_lowercase();
    lower.starts_with("---")
        && (lower.contains("forwarded message") || lower.contains("original message"))
        || attribution(lines).is_some()
        || header(lines)
        || divider(lines[0])
            && lines[1..]
                .iter()
                .position(|s| !s.is_empty())
                .is_some_and(|next| header(&lines[next + 1..]))
}

/// Splits a draft into the message and what the composer keeps below it. The
/// parts always join back to the input. The first boundary wins, so text that
/// follows a signature is kept rather than replaced.
pub(crate) fn split<'a>(body: &'a str, signature: &str) -> (&'a str, &'a str) {
    let lines: Vec<&str> = body.split('\n').map(str::trim_end).collect();
    let signature: Vec<&str> = signature.trim().lines().map(str::trim_end).collect();
    let Some(first) = (0..lines.len()).find(|&i| begins(&lines[i..], &signature)) else {
        return (body, "");
    };
    let (mut offset, mut end) = (0, 0);
    for raw in body.split('\n').take(first) {
        if !raw.trim().is_empty() {
            end = offset + raw.trim_end().len();
        }
        offset += raw.len() + 1;
    }
    body.split_at(end)
}

/// Whether reviewed text already has its own copy of the kept part. Look for
/// how a block starts, so a trimmed signature or history is not added twice.
fn carries(text: &str, kept: &str) -> bool {
    fn filled(s: &str) -> Vec<&str> {
        s.lines().map(str::trim).filter(|s| !s.is_empty()).collect()
    }
    let (lines, kept) = (filled(text), filled(kept));
    let has = |from: usize| {
        let start = &kept[from..kept.len().min(from + 2)];
        lines.windows(start.len()).any(|part| part == start)
    };
    let below = (1..kept.len()).find(|&i| history(&kept[i..]) || kept[i].starts_with('>'));
    kept[0] == "--" && lines.contains(&"--") || has(0) || below.is_some_and(has)
}

/// Puts text above the signature and history of `body`.
pub(crate) fn place(text: &str, body: &str, signature: &str) -> String {
    let (_, kept) = split(body, signature);
    if kept.is_empty() || carries(text, kept) {
        return text.to_owned();
    }
    let gap = if kept
        .trim_start_matches([' ', '\t'])
        .starts_with(['\r', '\n'])
    {
        ""
    } else {
        "\n\n"
    };
    format!("{}{gap}{kept}", text.trim_end())
}
