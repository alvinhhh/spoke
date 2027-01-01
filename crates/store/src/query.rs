use super::*;

mod contact;
mod excerpt;
mod follow_up;
mod related;
#[cfg(test)]
mod tests;
pub use contact::{ContactContext, ContactThread};
pub use excerpt::{MatchField, MatchRange, SearchMatch};
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Serialize, Deserialize, Debug, Copy, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum View {
    #[default]
    Inbox,
    UnreadInbox,
    All,
    Starred,
    Sent,
    Trash,
    Snoozed,
    Important,
    NeedsReply,
    Waiting,
    Newsletters,
    Reminders,
    FollowUps,
    Archive,
    Unread,
    Spam,
}
#[derive(Copy, Clone, Eq, PartialEq)]
pub enum SearchField {
    Any,
    Sender,
    Recipients,
    Subject,
    Filename,
}

impl SearchField {
    fn column(self) -> &'static str {
        match self {
            Self::Any => "",
            Self::Sender => "sender:",
            Self::Recipients => "recipients:",
            Self::Subject => "subject:",
            Self::Filename => "filename:",
        }
    }
}

/// A single parsed query drives both the encrypted index and provider search.
/// Values are literals. Only the index builds column expressions.
#[derive(Clone, Default)]
pub struct Filter {
    pub text: Vec<(SearchField, String)>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub files: bool,
    pub unread: bool,
    pub starred: bool,
    pub folder: Option<String>,
    pub label: Option<String>,
    // Only unquoted free text can be expanded. Provider plans always use text.
    include_related: bool,
    expandable: Vec<usize>,
    alternatives: BTreeMap<usize, related::Expansion>,
}
fn date(v: &str) -> Result<i64> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    Ok(time::Date::parse(v, &format)
        .map_err(|_| Error::Invalid)?
        .midnight()
        .assume_utc()
        .unix_timestamp())
}
fn tokens(input: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    input
        .split(move |c: char| {
            if c == '"' {
                quoted = !quoted;
            }
            c.is_whitespace() && !quoted
        })
        .filter(|v| !v.is_empty())
}
impl Filter {
    pub(crate) fn for_query(input: &str) -> Result<Option<Self>> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(None);
        }
        let filter = Self::parse(input)?;
        // Turning on Related before typing leaves the current view in place.
        if filter.include_related
            && tokens(input).all(|term| term.eq_ignore_ascii_case("is:related"))
        {
            return Ok(None);
        }
        Ok(Some(filter))
    }

    fn related_terms(&self) -> impl Iterator<Item = (usize, related::Expansion)> + '_ {
        self.expandable.iter().filter_map(|&i| {
            // Context comes only from ordinary words. An address, a quoted
            // phrase or a filter must never change the meaning of other terms.
            let context = self.expandable.iter().map(|&j| self.text[j].1.as_str());
            related::neighbors(&self.text[i].1, context).map(|terms| (i, terms))
        })
    }

    pub(crate) fn can_try_related(&self) -> bool {
        !self.include_related && self.related_terms().next().is_some()
    }

    // Only after an empty Related search. Keep the original words and their
    // order, prefer dropping the last word, and never guess at filter syntax.
    pub(crate) fn shorter_match(
        &self,
        query: &str,
        accounts: &[&Mailbox],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<String>> {
        if !self.include_related {
            return Ok(None);
        }
        let mut words: Vec<_> = tokens(query).collect();
        let Some(flag) = words
            .iter()
            .position(|s| s.eq_ignore_ascii_case("is:related"))
        else {
            return Ok(None);
        };
        words.remove(flag);
        if !(3..=5).contains(&words.len())
            || words
                .iter()
                .any(|s| s.len() < 3 || !s.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return Ok(None);
        }
        for index in (0..words.len()).rev() {
            let mut shorter = words.clone();
            shorter.remove(index);
            let candidate = shorter.join(" ");
            if candidate.len() > 48 {
                continue;
            }
            let expression = Self::parse(&candidate)?.expression();
            // Use the open read snapshots. Stop at the first matching
            // message without reading bodies or assembling conversation rows.
            for mailbox in accounts {
                let found = mailbox.cancellable(cancel.clone(), || {
                    Ok(mailbox
                        .db
                        .prepare_cached("SELECT EXISTS(SELECT 1 FROM search WHERE search MATCH ?)")?
                        .query_row([&expression], |r| r.get::<_, bool>(0))?)
                })?;
                if found {
                    return Ok(Some(candidate));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn expanded(&self) -> Option<Self> {
        if !self.include_related {
            return None;
        }
        let alternatives: BTreeMap<_, _> = self.related_terms().take(6).collect();
        (!alternatives.is_empty()).then(|| Self {
            alternatives,
            ..self.clone()
        })
    }

    fn expression(&self) -> String {
        self.text
            .iter()
            .enumerate()
            .map(|(i, (field, word))| {
                let Some(words) = self.alternatives.get(&i) else {
                    return format!("{}\"{word}\"*", field.column());
                };
                // A term can match literally anywhere as before. Model terms
                // are whole words in content, never addresses or sender names.
                let choices = words.choices();
                let prefix = if words.travel { "" } else { "*" };
                format!(
                    "({}\"{word}\"{prefix} OR {{subject body filename}} : ({choices}))",
                    field.column()
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    // Membership and the passage shown under a conversation must refer to
    // one message satisfying the same complete query.
    fn metadata(&self, sql: &mut String, values: &mut Vec<Value>) {
        if let Some(d) = self.after {
            sql.push_str(" AND sent_at>=?");
            values.push(d.into())
        }
        if let Some(d) = self.before {
            sql.push_str(" AND sent_at<?");
            values.push(d.into())
        }
        if self.files {
            sql.push_str(" AND has_files=1")
        }
        if self.unread {
            sql.push_str(" AND unread=1")
        }
        if self.starred {
            sql.push_str(" AND starred=1")
        }
        if let Some(v) = &self.folder {
            sql.push_str(" AND folder=?");
            values.push(v.clone().into())
        }
        if let Some(v) = &self.label {
            sql.push_str(crate::rules::LABEL_FILTER);
            values.push(v.clone().into());
            values.push(v.to_lowercase().into());
        }
    }

    fn plain_search(&self) -> Option<String> {
        let Self {
            text,
            after: None,
            before: None,
            files: false,
            unread: false,
            starred: false,
            folder: None,
            label: None,
            ..
        } = self
        else {
            return None;
        };
        let [(SearchField::Any, word)] = text.as_slice() else {
            return None;
        };
        Some(if self.alternatives.is_empty() {
            format!("\"{word}\"*")
        } else {
            self.expression()
        })
    }

    // Date clauses are conjunctive. Keep even an empty intersection so
    // message selection and excerpts agree regardless of operator order.
    fn intersect_dates(&mut self, start: Option<i64>, end: Option<i64>) {
        self.after = self.after.into_iter().chain(start).max();
        self.before = self.before.into_iter().chain(end).min();
    }

    pub fn parse(input: &str) -> Result<Self> {
        if input.len() > 2048 || input.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        let mut f = Self::default();
        for raw in tokens(input) {
            if raw.eq_ignore_ascii_case("is:related") {
                f.include_related = true;
                continue;
            }
            // Read the key before removing quotes. "from:Maya Chen" is a
            // literal phrase, while from:"Maya Chen" scopes it to the sender.
            let prefix = raw.split_once(':').map_or("", |(key, _)| key);
            let part = raw.replace('"', "");
            let word = part
                .split_once(':')
                .map_or(part.as_str(), |(_, value)| value);
            let field = match prefix.to_ascii_lowercase().as_str() {
                "from" | "sender" => SearchField::Sender,
                "to" | "recipient" => SearchField::Recipients,
                "subject" => SearchField::Subject,
                "file" | "filename" => SearchField::Filename,
                "after" | "since" => {
                    f.intersect_dates(Some(date(word)?), None);
                    continue;
                }
                "before" => {
                    f.intersect_dates(None, Some(date(word)?));
                    continue;
                }
                "date" => {
                    let d = date(word)?;
                    f.intersect_dates(Some(d), Some(d + 86_400));
                    continue;
                }
                "has"
                    if word.eq_ignore_ascii_case("attachment")
                        || word.eq_ignore_ascii_case("attachments") =>
                {
                    f.files = true;
                    continue;
                }
                "is" if word.eq_ignore_ascii_case("unread") => {
                    f.unread = true;
                    continue;
                }
                "is" if word.eq_ignore_ascii_case("starred") => {
                    f.starred = true;
                    continue;
                }
                "in" | "folder" => {
                    if word.is_empty() {
                        return Err(Error::Invalid);
                    }
                    f.folder = Some(word.to_owned());
                    continue;
                }
                "label" => {
                    if word.is_empty() {
                        return Err(Error::Invalid);
                    }
                    f.label = Some(word.to_owned());
                    continue;
                }
                _ => SearchField::Any,
            };
            let term = if field == SearchField::Any {
                part.as_str()
            } else {
                word
            };
            if !term.chars().any(char::is_alphanumeric) {
                return Err(Error::Invalid);
            }
            if field == SearchField::Any && !raw.contains('"') {
                f.expandable.push(f.text.len());
            }
            // Prefix on the final token gives incremental search without exposing FTS syntax.
            f.text.push((field, term.to_owned()));
        }
        if f.text.len() > 48 {
            return Err(Error::Invalid);
        }
        Ok(f)
    }
}
const ROWS: &str = "SELECT t.tid,m.sender,m.subject,CASE WHEN m.preview_version=? THEN m.preview END,
             t.sent_at,t.unread,t.starred,t.total,t.has_files,
             coalesce(t.corrected,t.category),CASE WHEN t.corrected IS NULL THEN t.reason ELSE 'You chose this group' END,m.folder,
             EXISTS (SELECT 1 FROM origins o JOIN drafts d ON d.id=o.id
                     WHERE o.tid=t.tid AND d.conflict<>3
                     AND NOT EXISTS (SELECT 1 FROM outbox q WHERE q.id=d.id)),t.newest,t.inbox
             ";
const THREADS: &str = " FROM threads t";
const ORDER: &str = " ORDER BY t.sent_at DESC,t.tid ASC LIMIT ?";

// A conversation matches if *any* message in it does, even an old one.
// Take entire threads in exactly the order used for the final page. The
// rowid bounds narrow FTS work without assuming insertion order is time order.
const RECENT: &str = "
    WITH recent AS MATERIALIZED (
        SELECT tid,sent_at FROM threads INDEXED BY chronological
        ORDER BY sent_at DESC,tid ASC LIMIT 512
    ), candidates AS MATERIALIZED (
        SELECT messages.tid AS tid, messages.rowid AS rid
        FROM recent CROSS JOIN messages INDEXED BY conversation ON messages.tid=recent.tid
    ) ";
const MATCH_RECENT: &str = "
    INDEXED BY chronological JOIN messages m ON m.rowid=t.newest
    WHERE t.sent_at >= (SELECT min(sent_at) FROM recent)
      AND t.tid IN (
        SELECT tid FROM candidates WHERE rid IN (
            SELECT rowid FROM search WHERE search MATCH ?
              AND rowid BETWEEN (SELECT min(rid) FROM candidates) AND (SELECT max(rid) FROM candidates)
        )
      )";

impl Mailbox {
    pub fn list(
        &self,
        view: View,
        query: &str,
        now: i64,
        limit: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Row>> {
        let filter = Filter::for_query(query)?;
        let mut rows = self.list_filtered(view, filter.as_ref(), now, limit, cancel.clone())?;
        if rows.len() < limit
            && let Some(related) = filter.as_ref().and_then(Filter::expanded)
        {
            let extra = self.related_rows(&rows, &related, now, limit, cancel)?;
            rows.extend(extra.into_iter().take(limit - rows.len()));
        }
        Ok(rows)
    }

    pub(crate) fn related_rows(
        &self,
        exact: &[Row],
        expanded: &Filter,
        now: i64,
        limit: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Row>> {
        let known: std::collections::BTreeSet<_> = exact
            .iter()
            .filter(|row| row.account_id == self.account.id)
            .map(|row| &row.thread_id)
            .collect();
        let mut rows = self.list_filtered(View::All, Some(expanded), now, limit, cancel)?;
        rows.retain(|row| !known.contains(&row.thread_id));
        for row in &mut rows {
            row.related = true;
        }
        Ok(rows)
    }

    pub(crate) fn list_filtered(
        &self,
        view: View,
        filter: Option<&Filter>,
        now: i64,
        limit: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Row>> {
        self.cancellable(cancel, || self.list_inner(view, filter, now, limit))
    }

    fn cancellable<T>(
        &self,
        cancel: Arc<AtomicBool>,
        read: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        self.db
            .progress_handler(1500, Some(move || cancel.load(Ordering::Acquire)))?;
        let result = read();
        self.db.progress_handler(0, None::<fn() -> bool>)?;
        result
    }

    fn list_inner(
        &self,
        view: View,
        filter: Option<&Filter>,
        now: i64,
        limit: usize,
    ) -> Result<Vec<Row>> {
        let mut chronological = filter.is_some();
        if let Some(expression) = filter.and_then(Filter::plain_search)
            // Include the extra row used to detect another page of 100.
            && (1..=101).contains(&limit)
        {
            // Count only enough hits to choose a plan. Never truncate the results.
            let hits: i64 = self.db.prepare_cached(
                "SELECT count(*) FROM (SELECT rowid FROM search WHERE search MATCH ? LIMIT 513)"
            )?.query_row([&expression], |r| r.get(0))?;
            match hits {
                0 => return Ok(vec![]),
                // Look up a handful of matching IDs instead of walking the entire timeline.
                1..=64 => chronological = false,
                513 => {
                    let sql = [RECENT, ROWS, THREADS, MATCH_RECENT, ORDER].concat();
                    let rows = self.read_rows(
                        &sql,
                        params![mail::PREVIEW_VERSION, expression, limit as i64],
                    )?;
                    if rows.len() == limit {
                        return Ok(rows);
                    }
                    // Too few matches, including the caller's extra pagination row.
                    // Re-run over all mail so older hits remain reachable.
                }
                _ => {}
            }
        }
        let mut sql = [ROWS, THREADS].concat();
        // For broad matches, use the narrow timeline in display order to avoid
        // decrypting thousands of message previews before LIMIT can apply.
        if chronological {
            sql.push_str(" INDEXED BY chronological");
        }
        sql.push_str(" JOIN messages m ON m.rowid=t.newest WHERE ");
        let mut values: Vec<Value> = vec![mail::PREVIEW_VERSION.into()];
        let view = if filter.is_none() { view } else { View::All };
        sql.push_str(match view {
            View::Inbox | View::UnreadInbox => {
                values.push(now.into());
                if view == View::UnreadInbox {
                    "t.inbox=1 AND t.snooze<=? AND t.unread=1"
                } else {
                    "t.inbox=1 AND t.snooze<=?"
                }
            }
            View::All => "1",
            View::Snoozed => {
                values.push(now.into());
                "t.snooze>?"
            }
            View::Starred => "t.starred=1",
            View::Unread => "t.unread=1",
            View::Sent => "t.sent=1",
            View::Trash => "t.trash=1",
            View::Spam => "m.folder='spam'",
            // Clearing leaves sent replies in Sent. Membership belongs to
            // the conversation, and any Inbox message brings it back.
            View::Archive => {
                "t.inbox=0 AND EXISTS (
                    SELECT 1 FROM messages archived
                    WHERE archived.tid=t.tid AND archived.folder='archive'
                )"
            }
            View::Reminders => return self.list_follow_ups(Some(now), limit),
            View::FollowUps => return self.list_follow_ups(None, limit),
            View::Important => "coalesce(t.corrected,t.category)='important'",
            View::Newsletters => "coalesce(t.corrected,t.category)='newsletters'",
            View::NeedsReply => "coalesce(t.corrected,t.category)='needsReply'",
            View::Waiting => "coalesce(t.corrected,t.category)='waiting'",
        });
        if let Some(f) = filter {
            sql.push_str(" AND t.tid IN (SELECT messages.tid FROM ");
            if f.text.is_empty() {
                sql.push_str("messages INDEXED BY message_filter WHERE 1");
            } else {
                // Start with FTS hits and look up their covering index entries directly.
                // A nested IN would build another temporary tree of every matching rowid.
                sql.push_str(
                    "search CROSS JOIN messages INDEXED BY message_filter
                     ON messages.rowid=search.rowid WHERE search MATCH ?",
                );
                values.push(f.expression().into());
            }
            f.metadata(&mut sql, &mut values);
            sql.push(')');
        }
        sql.push_str(ORDER);
        values.push((limit as i64).into());
        self.read_rows(&sql, rusqlite::params_from_iter(values))
    }

    fn read_rows(&self, sql: &str, values: impl rusqlite::Params) -> Result<Vec<Row>> {
        let mut stmt = self.db.prepare_cached(sql)?;
        let rows = stmt.query_and_then(values, |r| self.read_row(r))?;
        rows.collect()
    }

    fn read_row(&self, r: &rusqlite::Row<'_>) -> Result<Row> {
        Ok(Row {
            account_id: self.account.id.clone(),
            thread_id: r.get(0)?,
            sender: r.get(1)?,
            subject: r.get(2)?,
            preview: match r.get(3)? {
                Some(preview) => preview,
                None => self.legacy_preview(r.get(13)?)?,
            },
            at: r.get(4)?,
            unread: r.get(5)?,
            starred: r.get(6)?,
            count: r.get(7)?,
            has_attachments: r.get(8)?,
            category: r.get(9)?,
            reason: r.get(10)?,
            folder: r.get(11)?,
            has_draft: r.get(12)?,
            in_inbox: r.get(14)?,
            inbox_arrival: None,
            inbox_through: None,
            inbox_candidate: None,
            search_match: None,
            related: false,
            follow_up: None,
        })
    }

    /// Keep provider-only hits visible during a failed content fetch. An
    /// exact local match for the same conversation always wins. Header,
    /// label and date constraints still apply to the very same message.
    pub(crate) fn provider_rows(
        &self,
        filter: &Filter,
        limit: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Row>> {
        let name = match self.account.provider {
            spoke_model::Provider::Graph => "Outlook",
            spoke_model::Provider::Gmail => "Gmail",
            _ => return Ok(vec![]),
        };
        // A placeholder has neither text nor attachment metadata. Both
        // providers apply attachment predicates before listing the ID.
        // Still verify every known clause locally on that same message.
        // A skipped provider term (such as a backslash) is never evidence.
        let attachment_query = filter.files
            || filter
                .text
                .iter()
                .any(|(field, _)| *field == SearchField::Filename);
        if (!attachment_query
            && !filter
                .text
                .iter()
                .any(|(field, _)| *field == SearchField::Any))
            || filter.text.iter().any(|(_, term)| term.contains('\\'))
        {
            return Ok(vec![]);
        }
        let mut required = filter.clone();
        required.files = false;
        required
            .text
            .retain(|(field, _)| !matches!(field, SearchField::Any | SearchField::Filename));
        let missing = if attachment_query {
            "Attachment details unavailable"
        } else {
            "Message text unavailable"
        };
        let mut values = vec![];
        let mut sql = String::from(
            "WITH hits AS (
                SELECT messages.uid,tid,sent_at,folder,messages.rowid AS rid,
                    row_number() OVER (
                        PARTITION BY tid ORDER BY folder='drafts',sent_at DESC,messages.uid DESC
                    ) AS pos
                FROM provider_matches p CROSS JOIN messages ON messages.uid=p.uid
                WHERE json_extract(messages.payload,'$.revision')=p.revision
                  AND json_extract(messages.payload,'$.body')=''
                  AND has_files=0
                  AND NOT EXISTS(SELECT 1 FROM retained_content c WHERE c.uid=p.uid)",
        );
        if !required.text.is_empty() {
            sql.push_str(" AND messages.rowid IN (SELECT rowid FROM search WHERE search MATCH ?)");
            values.push(required.expression().into());
        }
        required.metadata(&mut sql, &mut values);
        sql.push_str(") ");
        sql.push_str(ROWS);
        values.push(mail::PREVIEW_VERSION.into());
        sql.push_str(",h.uid,h.sent_at,h.folder,h.folder<>'drafts' AND h.rid<>t.newest");
        sql.push_str(THREADS);
        sql.push_str(
            " JOIN messages m ON m.rowid=t.newest JOIN hits h ON h.tid=t.tid WHERE h.pos=1",
        );
        sql.push_str(ORDER);
        values.push((limit as i64).into());
        self.cancellable(cancel, || {
            let mut stmt = self.db.prepare_cached(&sql)?;
            let rows =
                stmt.query_and_then(rusqlite::params_from_iter(values), |r| -> Result<Row> {
                    let mut row = self.read_row(r)?;
                    row.search_match = Some(SearchMatch {
                        message_id: r.get(15)?,
                        at: r.get(16)?,
                        folder: r.get(17)?,
                        earlier: r.get(18)?,
                        quoted: false,
                        field: MatchField::Provider,
                        text: format!("{name} match · {missing}"),
                        highlights: vec![],
                        body_range: None,
                    });
                    Ok(row)
                })?;
            rows.collect()
        })
    }
}
