use super::*;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub message_id: String,
    pub at: i64,
    pub folder: String,
    pub earlier: bool,
    /// The first body hit belongs to quoted or forwarded history. This is
    /// independent of which message matched and survives sentence clipping.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quoted: bool,
    pub field: MatchField,
    pub text: String,
    pub highlights: Vec<MatchRange>,
    /// The first visible hit in the original plain-text body. Omitted if
    /// normalization changed the matched text or the passage cut it short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_range: Option<MatchRange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchField {
    Body,
    Subject,
    Filename,
    /// Returned by the provider while the body is unavailable. No passage
    /// or highlight is inferred for these results.
    Provider,
    Sender,
    Recipients,
}

/// Offsets in UTF-16 units, like the reader's formatting runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchRange {
    pub start: usize,
    pub length: usize,
}

const MAX_UNITS: usize = 180;
const FIELD_BYTES: usize = 64 * 1024;
const PAGE_COMPARISONS: usize = 300_000;
const TOKENS: &str = "SELECT token, start, end FROM temp.terms WHERE input=?";
const FIELDS: [(MatchField, SearchField, &str); 5] = [
    (MatchField::Body, SearchField::Any, "body"),
    (MatchField::Subject, SearchField::Subject, "subject"),
    (MatchField::Filename, SearchField::Filename, "filename"),
    (MatchField::Sender, SearchField::Sender, "sender"),
    (
        MatchField::Recipients,
        SearchField::Recipients,
        "recipients",
    ),
];

impl Mailbox {
    pub(crate) fn add_excerpts(
        &self,
        rows: &mut [Row],
        filter: &Filter,
        cancel: &Arc<AtomicBool>,
    ) -> Result<()> {
        // Budget across the unified page, including accounts handled by other
        // calls. One dense body must not crowd out another result's passage.
        let allowance = PAGE_COMPARISONS / rows.len().max(1);
        let mut positions: BTreeMap<_, _> = rows
            .iter_mut()
            .filter(|r| r.account_id == self.account.id && r.search_match.is_none())
            .map(|r| (r.thread_id.as_str(), &mut r.search_match))
            .collect();
        if positions.is_empty() {
            return Ok(());
        }
        let local = positions.keys().copied().collect::<Vec<_>>();
        let mut args = vec![Value::Text(json(&local)?)];
        // Scan postings once for all visible threads. As in the reader, a
        // delivered message takes precedence over a draft when both match.
        let mut sql = String::from(
            "WITH candidates AS MATERIALIZED (
            SELECT messages.rowid AS rid,tid,sent_at,uid,folder FROM json_each(?) AS ids
            CROSS JOIN messages INDEXED BY conversation ON messages.tid=ids.value WHERE 1",
        );
        filter.metadata(&mut sql, &mut args);
        sql.push_str(
            "), chosen AS MATERIALIZED (
            SELECT rid FROM (SELECT rid,row_number() OVER(
                PARTITION BY tid ORDER BY folder='drafts',sent_at DESC,uid DESC
            ) AS pos FROM candidates ",
        );
        if !filter.text.is_empty() {
            args.push(filter.expression().into());
            sql.push_str("WHERE rid IN (SELECT rowid FROM search WHERE search MATCH ?
                AND rowid BETWEEN (SELECT min(rid) FROM candidates) AND (SELECT max(rid) FROM candidates))");
        }
        sql.push_str(
            ") WHERE pos=1)
            SELECT uid,sent_at,folder,folder<>'drafts' AND
            messages.rowid<>(SELECT newest FROM threads WHERE tid=messages.tid),
            CASE WHEN preview_version=? THEN preview END,tid,chosen.rid",
        );
        args.push(mail::PREVIEW_VERSION.into());
        let fields: Vec<_> = FIELDS
            .iter()
            .filter(|(_, field, _)| {
                filter
                    .text
                    .iter()
                    .any(|(scope, _)| *scope == SearchField::Any || scope == field)
            })
            .collect();
        for (_, _, column) in &fields {
            // Byte slicing handles embedded NULs. The last UTF-8 scalar may be incomplete.
            sql.push_str(&format!(
                ",substr(CAST(search.{column} AS BLOB),1,{FIELD_BYTES})"
            ));
        }
        // Read formatting only for the chosen messages on this page and
        // only for searches that can match the body.
        if fields
            .iter()
            .any(|(field, _, _)| *field == MatchField::Body)
        {
            sql.push_str(",json_extract(messages.payload,'$.bodyRuns') AS runs");
        }
        sql.push_str(" FROM chosen CROSS JOIN messages ON messages.rowid=chosen.rid");
        if !fields.is_empty() {
            sql.push_str(" CROSS JOIN search ON search.rowid=chosen.rid");
        }
        self.cancellable(cancel.clone(), || {
            let mut matcher = Matcher::new(&self.db, filter)?;
            let mut stmt = self.db.prepare_cached(&sql)?;
            let mut candidates = stmt.query(rusqlite::params_from_iter(&args))?;
            while let Some(r) = candidates.next()? {
                if cancel.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                let tid = r.get::<_, String>("tid")?;
                let slot = positions.remove(tid.as_str()).ok_or(Error::Storage)?;
                let mut source = SearchMatch {
                    message_id: r.get(0)?,
                    at: r.get(1)?,
                    folder: r.get(2)?,
                    earlier: r.get(3)?,
                    quoted: false,
                    text: String::new(),
                    field: MatchField::Body,
                    highlights: vec![],
                    body_range: None,
                };
                matcher.remaining = allowance;
                for (i, &&(field, scope, _)) in fields.iter().enumerate() {
                    let Some(tail) = r
                        .get_ref(i + 7)?
                        .as_blob_or_null()
                        .map_err(|_| Error::Storage)?
                    else {
                        continue;
                    };
                    let value = match std::str::from_utf8(tail) {
                        Ok(s) => s,
                        Err(e) if e.error_len().is_none() => {
                            std::str::from_utf8(&tail[..e.valid_up_to()])
                                .map_err(|_| Error::Storage)?
                        }
                        Err(_) => continue,
                    };
                    // Keep room for a subject or an address after a long body.
                    let reserve = (fields.len() - i - 1) * (allowance / 12);
                    let runs = if field == MatchField::Body {
                        r.get::<_, Option<String>>("runs")?
                    } else {
                        None
                    };
                    if let Some(found) =
                        matcher.find(scope, value, runs.as_deref(), reserve, cancel)?
                    {
                        source.field = field;
                        source.text = found.text;
                        source.highlights = found.highlights;
                        source.body_range = found.body_range;
                        source.quoted = found.quoted;
                        break;
                    }
                }
                if source.highlights.is_empty() {
                    let preview = match r.get::<_, Option<String>>(4)? {
                        Some(preview) => preview,
                        None => self.legacy_preview(r.get(6)?)?,
                    };
                    source.text = passage(&preview, &[]).0;
                }
                *slot = Some(source);
            }
            Ok(())
        })
    }
}

// FTS5 snippet() scores every occurrence against every other occurrence.
// A single short prefix in a repetitive email can stall the entire list.
// Iterate the same unicode61 tokens and byte offsets once, and only far
// enough to show the first passage. Membership always comes from FTS5.
struct Passage {
    text: String,
    quoted: bool,
    highlights: Vec<MatchRange>,
    body_range: Option<MatchRange>,
}

struct Matcher<'db> {
    stmt: rusqlite::CachedStatement<'db>,
    phrases: Vec<(SearchField, Vec<String>)>,
    related: bool,
    remaining: usize,
}

impl<'db> Matcher<'db> {
    fn new(db: &'db Connection, filter: &Filter) -> Result<Self> {
        let mut stmt = db.prepare_cached(TOKENS)?;
        let mut phrases = Vec::new();
        let related = !filter.alternatives.is_empty();
        // Show the actual words that made this a related result, even if
        // an ordinary term or a sender filter matched earlier in the mail.
        if related {
            for word in filter.alternatives.values().flat_map(|group| &group.terms) {
                phrases.push((
                    SearchField::Any,
                    word.split_ascii_whitespace().map(str::to_owned).collect(),
                ));
            }
        } else {
            for (field, word) in &filter.text {
                let tokens = stmt
                    .query_map([word], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                if !tokens.is_empty() {
                    phrases.push((*field, tokens));
                }
            }
        }
        Ok(Self {
            stmt,
            phrases,
            related,
            remaining: 0,
        })
    }

    fn find(
        &mut self,
        field: SearchField,
        text: &str,
        runs: Option<&str>,
        reserve: usize,
        cancel: &AtomicBool,
    ) -> Result<Option<Passage>> {
        if text.is_empty()
            || self.remaining <= reserve
            || self.related && matches!(field, SearchField::Sender | SearchField::Recipients)
        {
            return Ok(None);
        }
        let phrases: Vec<_> = self
            .phrases
            .iter()
            .filter(|(scope, _)| *scope == SearchField::Any || *scope == field)
            .map(|(_, words)| words)
            .collect();
        let Some(window) = phrases.iter().map(|p| p.len()).max() else {
            return Ok(None);
        };
        let mut history = std::collections::VecDeque::<(usize, String)>::new();
        let mut hits: Vec<Range<usize>> = Vec::new();
        let mut input = self.stmt.query([text])?;
        let mut until = text.len();
        while let Some(r) = input.next()? {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let start = r.get::<_, u32>(1)? as usize;
            if self.remaining <= reserve || start >= until {
                break;
            }
            let end = r.get::<_, u32>(2)? as usize;
            if text.get(start..end).is_none() {
                return Ok(None);
            }
            let token = r.get_ref(0)?.as_str().map_err(|_| Error::Storage)?;
            for phrase in &phrases {
                // The index uses a prefix for the final token of a literal.
                self.remaining = self.remaining.saturating_sub(1);
                let Some((last, earlier)) = phrase.split_last() else {
                    continue;
                };
                let matches = if self.related {
                    token == last
                } else {
                    token.starts_with(last)
                };
                if !matches || earlier.len() > history.len() {
                    continue;
                }
                self.remaining = self.remaining.saturating_sub(earlier.len());
                if !earlier
                    .iter()
                    .rev()
                    .zip(history.iter().rev())
                    .all(|(term, (_, word))| term == word)
                {
                    continue;
                }
                let from = history
                    .get(history.len() - earlier.len())
                    .map_or(start, |item| item.0);
                until = until.min(from + MAX_UNITS * 4);
                let mut span = from..end;
                while let Some(other) = hits.pop_if(|last| last.end > span.start) {
                    span.start = span.start.min(other.start);
                }
                hits.push(span);
            }
            if window > 1 {
                if history.len() == window - 1 {
                    history.pop_front();
                }
                history.push_back((start, token.to_owned()));
            }
        }
        let Some(first) = hits.first() else {
            return Ok(None);
        };
        let (region, quoted) = if field == SearchField::Any {
            let runs: Vec<spoke_model::BodyRun> = runs.map(parse).transpose()?.unwrap_or_default();
            crate::mail::preview::passage_region(text, &runs, first.start)
        } else {
            (0..text.len(), false)
        };
        let (display, highlights) = if region == (0..text.len()) {
            passage(text, &hits)
        } else {
            let relative = hits
                .iter()
                .take_while(|hit| hit.start < region.end)
                .map(|hit| hit.start - region.start..hit.end.min(region.end) - region.start)
                .collect::<Vec<_>>();
            passage(&text[region], &relative)
        };
        let body_range = if field == SearchField::Any {
            let raw = &text[first.clone()];
            highlights.first().and_then(|hit| {
                let length = raw.encode_utf16().count();
                (length == hit.length
                    && raw
                        .encode_utf16()
                        .eq(display.encode_utf16().skip(hit.start).take(hit.length)))
                .then(|| MatchRange {
                    start: text[..first.start].encode_utf16().count(),
                    length,
                })
            })
        } else {
            None
        };
        Ok(Some(Passage {
            text: display,
            quoted,
            highlights,
            body_range,
        }))
    }
}

// Keep the beginning of a nearby sentence. "The first estimate for ..."
// can change the meaning of an amount shown beside the current subject.
// Bound the look-behind even for a mail body consisting of one long word.
fn passage_start(text: &str, first: usize) -> (usize, bool) {
    let mut units = 0;
    let mut fallback = first;
    let mut after_space = false;
    let mut next_line = None;
    for (i, ch) in text[..first].char_indices().rev() {
        if matches!(ch, '\0' | '\u{2028}' | '\u{2029}' | '。' | '！' | '？')
            || (after_space && matches!(ch, '.' | '!' | '?'))
        {
            return (i + ch.len_utf8(), false);
        }
        // Plain mail often wraps mid-sentence. Only a blank line (possibly
        // quoted) ends a paragraph. Count CRLF once, at the LF in reverse.
        if ch == '\n' || (ch == '\r' && !text[i + 1..first].starts_with('\n')) {
            if let Some(start) = next_line {
                return (start, false);
            }
            next_line = Some(i + 1);
        } else if !ch.is_whitespace() && ch != '>' {
            next_line = None;
        }
        units += ch.len_utf16();
        if units > 64 {
            break;
        }
        if units <= 44 {
            fallback = i;
        }
        after_space = ch.is_whitespace();
        if i == 0 {
            return (0, false);
        }
    }
    if text[..fallback].ends_with(char::is_alphanumeric)
        && text[fallback..].starts_with(char::is_alphanumeric)
        && let Some(space) = text[fallback..first].find(char::is_whitespace)
    {
        fallback += space;
    }
    (fallback, fallback != 0)
}

fn passage(text: &str, hits: &[Range<usize>]) -> (String, Vec<MatchRange>) {
    let first = hits.first().map_or(0, |hit| hit.start);
    let (from, clipped) = passage_start(text, first);
    let mut display = String::new();
    if clipped {
        display.push('…');
    }
    let mut units = display.encode_utf16().count();
    let mut space = false;
    let mut active = None;
    let mut highlights = Vec::new();
    let mut hits = hits.iter().peekable();
    for (i, ch) in text[from..].char_indices() {
        let i = i + from;
        if hits.peek().is_some_and(|span| span.end <= i) {
            hits.next();
            if let Some(start) = active.take() {
                highlights.push(MatchRange {
                    start,
                    length: units - start,
                });
            }
        }
        if ch.is_whitespace()
            || ch.is_control()
            || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        {
            space = units > usize::from(clipped);
            continue;
        }
        if units + usize::from(space) + ch.len_utf16() >= MAX_UNITS {
            if let Some(start) = active.take() {
                highlights.push(MatchRange {
                    start,
                    length: units - start,
                });
            }
            display.push('…');
            break;
        }
        if space {
            display.push(' ');
            units += 1;
            space = false;
        }
        if hits.peek().is_some_and(|span| span.contains(&i)) {
            active.get_or_insert(units);
        }
        display.push(ch);
        units += ch.len_utf16();
    }
    if let Some(start) = active {
        highlights.push(MatchRange {
            start,
            length: units - start,
        });
    }
    (display, highlights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_sentence_keeps_context_and_utf16_positions() {
        for (prefix, expected) in [
            ("Hi Alex,\r\n\r\n", "The first offer was €6.50 per box — "),
            (
                "We ordered paper.  ",
                "The first offer was €6.50 per box — ",
            ),
            ("先月。", "🪷 新しい金額は "),
        ] {
            let text = format!("{prefix}{expected}800 units.");
            let start = text.find("800").unwrap();
            let (excerpt, hits) = passage(&text, std::slice::from_ref(&(start..start + 3)));
            assert_eq!(excerpt, format!("{expected}800 units."));
            assert_eq!(hits[0].start, expected.encode_utf16().count());
            assert_eq!(hits[0].length, 3);
        }
    }

    #[test]
    fn wrapped_prices_keep_the_negation_and_literal_quote_markers() {
        for newline in ["\r\n", "\n", "\r"] {
            for quote in ["", "> ", "> > "] {
                let line = format!("{quote}🪷 We can no longer offer the price of");
                let text =
                    format!("Previous note.{newline}{line}{newline}{quote}800 for this order.");
                let first = text.find("800").unwrap();
                let (excerpt, hits) = passage(&text, std::slice::from_ref(&(first..first + 3)));
                let prefix = format!("{line} {quote}");
                assert_eq!(excerpt, format!("{prefix}800 for this order."));
                assert_eq!(
                    hits,
                    [MatchRange {
                        start: prefix.encode_utf16().count(),
                        length: 3
                    }]
                );
            }
        }
    }

    #[test]
    fn blank_lines_end_wrapped_paragraphs() {
        for newline in ["\r\n", "\n", "\r"] {
            for blank in ["", " \t ", "> ", " > > "] {
                let text = format!("Old price{newline}{blank}{newline}> New price{newline}> 800");
                let first = text.find("800").unwrap();
                let (excerpt, _) = passage(&text, std::slice::from_ref(&(first..text.len())));
                assert_eq!(excerpt, "> New price > 800");
            }
        }
    }

    #[test]
    fn wrapped_context_beyond_the_budget_is_marked_as_clipped() {
        let text = format!("{}800", "> 🪷 words\r\n".repeat(1000));
        let first = text.find("800").unwrap();
        let (excerpt, hits) = passage(&text, std::slice::from_ref(&(first..text.len())));
        assert!(excerpt.starts_with('…'));
        assert!(excerpt.ends_with("words 800"));
        assert!(hits[0].start <= 45);
        assert_eq!(hits[0].start + 3, excerpt.encode_utf16().count());
    }

    #[test]
    fn no_nearby_sentence_still_leaves_room_for_the_search_term() {
        let text = format!("{}verylongword needle", "🪷 ".repeat(1000));
        let first = text.find("needle").unwrap();
        let (excerpt, hits) = passage(&text, std::slice::from_ref(&(first..text.len())));
        assert!(excerpt.starts_with('…'));
        assert!(excerpt.ends_with("verylongword needle"));
        assert!(hits[0].start <= 45);
    }
}
