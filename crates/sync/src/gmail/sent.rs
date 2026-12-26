use super::*;

/// A negative match is only useful if metadata really ruled out this ID.
/// Gmail can rewrite Message-ID. Either field can prove a match, but a
/// missing pair, duplicate field or malformed value cannot prove a miss.
fn sent_identity(message: &Value, id: &str) -> Result<Option<bool>> {
    if !labelled(message, "SENT")?
        || labelled(message, "DRAFT")?
        || message.get("payload").is_none()
    {
        return Ok(None);
    }
    let fields = array(&message["payload"], "headers")?;
    let mut matched = None;
    for name in IDENTIFIERS {
        let mut values = fields.iter().filter(|h| {
            h["name"]
                .as_str()
                .is_some_and(|key| key.eq_ignore_ascii_case(name))
        });
        let Some(header) = values.next() else {
            continue;
        };
        let Some(value) = header["value"].as_str() else {
            return Ok(None);
        };
        let Ok(identifier) = mime::message_id(value.trim()) else {
            return Ok(None);
        };
        if values.next().is_some() {
            return Ok(None);
        }
        matched = Some(matched.unwrap_or(false) || identifier == id);
    }
    Ok(matched)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass<'a> {
    Exact,
    Head,
    History(&'a str),
    All,
}

/// Negative and unavailable reads are different kinds of progress. Rotate
/// a few unavailable IDs on each pass, leaving most of the budget for
/// previously unseen results, including older positive evidence.
#[derive(Default)]
struct Scan {
    excluded: HashSet<String>,
    pending: HashSet<String>,
    order: Vec<String>,
    retry: HashSet<String>,
    seen: HashSet<String>,
    reads: usize,
    initial: usize,
}

impl Scan {
    fn resume(saved: Option<&SentProgress>) -> Self {
        let Some(saved) = saved else {
            return Self::default();
        };
        let mut order = saved.unresolved.clone();
        let n = order.len().min(4);
        let retry = order.iter().take(n).cloned().collect();
        order.rotate_left(n);
        Self {
            excluded: saved.checked.iter().cloned().collect(),
            pending: order.iter().cloned().collect(),
            order,
            retry,
            initial: saved.len(),
            ..Self::default()
        }
    }

    fn needs_read(&mut self, key: &str, pass: Pass<'_>) -> bool {
        self.seen.insert(key.to_owned())
            && (pass == Pass::Exact || !self.excluded.contains(key))
            && (!self.pending.contains(key) || self.retry.contains(key))
    }

    fn defer(&mut self, key: &str) {
        self.excluded.remove(key);
        if self.pending.insert(key.to_owned()) {
            self.order.push(key.to_owned());
        }
    }

    fn finish(self, end: End) -> Result<SentLookup<String>> {
        let mut checked: Vec<_> = self.excluded.into_iter().collect();
        checked.sort_unstable();
        let unresolved = self
            .order
            .into_iter()
            .filter(|k| self.pending.contains(k))
            .collect();
        let progress = SentProgress {
            checked,
            unresolved,
        };
        if progress.len() > 50_000 {
            return Err(Error::TooLarge);
        }
        if !matches!(end, End::Complete) {
            if matches!(end, End::More) && progress.len() <= self.initial {
                return Err(Error::Protocol);
            }
            Ok(SentLookup::Continue(progress))
        } else if progress.unresolved.is_empty() {
            Ok(SentLookup::Missing(progress))
        } else {
            Ok(SentLookup::Inconclusive(progress))
        }
    }
}

fn history_hits<'a>(
    page: &'a Value,
    cursor: &str,
    previous_end: &mut u64,
    last_event: &mut u64,
) -> Result<Vec<&'a str>> {
    let number = |s: &str| {
        s.parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::Protocol)
    };
    let start = number(cursor)?;
    let end = number(required(page, "historyId")?)?;
    if end < start || end < *previous_end {
        return Err(Error::Protocol);
    }
    *previous_end = end;
    for entry in array(page, "history")? {
        let at = number(required(entry, "id")?)?;
        if at < *last_event
            || at <= start
            || at > end
            || ![
                "messages",
                "messagesAdded",
                "messagesDeleted",
                "labelsAdded",
                "labelsRemoved",
            ]
            .into_iter()
            .any(|k| entry[k].as_array().is_some_and(|v| !v.is_empty()))
        {
            return Err(Error::Protocol);
        }
        *last_event = at;
    }
    history_ids(page)
}

const READ_LIMIT: usize = 32;

enum End {
    Complete,
    More,
    Restart,
}

impl<T: Transport> Client<T> {
    fn sent_cursor(&self) -> Result<u64> {
        let profile = self.json(self.request(Method::GET, &["profile"])?)?;
        required(&profile, "historyId")?
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::Protocol)
    }

    pub(crate) fn gmail_reconcile(
        &self,
        id: &str,
        sender: &str,
        search: Option<SentSearch<'_>>,
    ) -> Result<SentLookup<String>> {
        let mut scan = Scan::resume(search.and_then(|s| s.progress));
        let initial = scan.initial;
        let pages = if initial == 0 { 10 } else { 100 };
        let mut previous_end = 0;
        let mut last_event = 0;
        // New writes start from a provider history ID captured before
        // submission. Missing or expired history requires the full Sent list.
        // Neither internalDate nor a local clock can prove a negative.
        let mut passes = vec![Pass::Exact];
        match search {
            None => passes.push(Pass::Head),
            Some(SentSearch {
                gmail_history: Some(cursor),
                ..
            }) => {
                passes.extend([Pass::Head, Pass::History(cursor), Pass::All]);
            }
            Some(_) => passes.push(Pass::All),
        }
        'passes: for pass in passes {
            let limit = match pass {
                Pass::Exact => 10,
                Pass::Head => 1,
                _ => pages,
            };
            let mut fence = None;
            let mut next: Option<String> = None;
            for _ in 0..limit {
                let mut req = match pass {
                    Pass::History(cursor) => self
                        .request(Method::GET, &["history"])?
                        .query("startHistoryId", cursor)
                        .query("labelId", "SENT")
                        // An unrelated purge of older Sent mail cannot add
                        // evidence of this submission. Still inspect every
                        // returned addition, even if it since disappeared.
                        .query("historyTypes", "messageAdded")
                        .query("historyTypes", "labelAdded")
                        .query("maxResults", "500"),
                    _ => self
                        .request(Method::GET, &["messages"])?
                        .query("labelIds", "SENT")
                        .query("includeSpamTrash", "true")
                        .query(
                            "maxResults",
                            if pass == Pass::All && initial > 0 {
                                "500"
                            } else {
                                "10"
                            },
                        ),
                };
                if pass == Pass::Exact {
                    req = req.query("q", &format!("in:sent rfc822msgid:<{id}>"));
                }
                if let Some(token) = &next {
                    req = req.query("pageToken", token);
                }
                let page = match self.json(req) {
                    Err(Error::NotFound) if matches!(pass, Pass::History(_)) => continue 'passes,
                    result => result?,
                };
                next = gmail_token(&page, next.as_deref())?;
                // The first page tells us whether a fallback list spans
                // multiple requests. Re-read it inside the same history
                // interval so a deletion cannot shift a hit past a cursor.
                if pass == Pass::All && next.is_some() && fence.is_none() {
                    fence = Some(self.sent_cursor()?);
                    next = None;
                    continue;
                }
                let hits = match pass {
                    Pass::History(cursor) => {
                        history_hits(&page, cursor, &mut previous_end, &mut last_event)?
                    }
                    _ => array(&page, "messages")?
                        .iter()
                        .map(|hit| required(hit, "id"))
                        .collect::<Result<_>>()?,
                };
                for key in hits {
                    if key.len() > 256 {
                        return Err(Error::Protocol);
                    }
                    if !scan.needs_read(key, pass) {
                        continue;
                    }
                    if scan.reads >= READ_LIMIT {
                        return scan.finish(End::More);
                    }
                    scan.reads += 1;
                    let message = match self.gmail_summary("messages", key, "metadata") {
                        Err(Error::NotFound) => {
                            if search.is_some() {
                                scan.defer(key);
                            }
                            continue;
                        }
                        other => other?,
                    };
                    match sent_identity(&message, id)? {
                        Some(true) => {
                            if headers(&message, "From")?.len() != 1
                                || !envelope(&message)?.from.eq_ignore_ascii_case(sender)
                            {
                                // A wrong sender cannot settle this attempt or
                                // hide a later match from the bound sender.
                                if search.is_some() {
                                    scan.defer(key);
                                    continue;
                                }
                                return Err(Error::Ambiguous);
                            }
                            return Ok(SentLookup::Found(key.to_owned()));
                        }
                        Some(false) if pass != Pass::Exact => {
                            scan.pending.remove(key);
                            scan.excluded.insert(key.to_owned());
                        }
                        // Direct hits with different headers are inconclusive.
                        _ if search.is_some() => scan.defer(key),
                        _ => {}
                    }
                }
                if next.is_none() {
                    break;
                }
            }
            if pass == Pass::Head {
                continue;
            }
            if next.is_some() && search.is_some() {
                return scan.finish(End::More);
            }
            if let Some(before) = fence
                && self.sent_cursor()? != before
            {
                return scan.finish(End::Restart);
            }
            if matches!(pass, Pass::History(_)) {
                break;
            }
        }
        scan.finish(End::Complete)
    }
}
