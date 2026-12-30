use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Decision,
    Action,
    Date,
    Question,
    Quote,
    Excerpt,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub kind: Kind,
    pub text: String,
    pub source: Source,
    /// Who wrote it, for example "Maya Patel (maya@paper.example)" or
    /// "You (alex@northwind.example)".
    #[serde(default)]
    pub sender: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    NeedsReply,
    Automated,
    Update,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub category: Category,
    pub reason: String,
    pub source: Source,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub amount: String,
    pub source: Source,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub summary: Vec<Fact>,
    pub classification: Classification,
    pub quote: Option<Quote>,
}

fn contains_any(s: &str, terms: &[&str]) -> bool {
    terms.iter().any(|term| s.contains(term))
}
fn action(s: &str) -> bool {
    contains_any(
        s,
        &[
            "please ",
            "could you",
            "can you",
            "would you",
            "will you",
            "action required",
            "need you to",
        ],
    )
}
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '/' | '\''))
        .filter(|w| !w.is_empty())
}

fn dated(s: &str) -> bool {
    const NAMES: &str = "monday tuesday wednesday thursday friday saturday sunday today tomorrow \
        january february april june july august september october november december";
    let words: Vec<_> = words(s).collect();
    let digit = |w: Option<&&str>| w.is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()));
    words.iter().enumerate().any(|(at, w)| {
        // "May" and "march" are ordinary words without a day or year.
        let month = matches!(*w, "may" | "march")
            && (digit(words.get(at + 1)) || at > 0 && digit(words.get(at - 1)));
        let numeric = w.contains(['-', '/'])
            && w.split(['-', '/'])
                .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
        month || numeric || NAMES.split(' ').any(|name| name == *w)
    })
}

/// A link can contain a question mark without asking anything.
fn question(line: &str) -> bool {
    line.split_whitespace().any(|w| {
        let link = w.contains("://") || w.starts_with("www.");
        w.contains('?') && (!link || w.trim_end_matches(['"', '\'', ')', '*']).ends_with('?'))
    })
}

fn decided(s: &str) -> bool {
    const OPEN: &str = "not no never nothing none cannot if unless until pending once before \
        whether yet should must needs need when will would";
    s.split_inclusive(['.', '!', '?', ';']).any(|sentence| {
        let mut found = sentence.trim_start().starts_with("decision:");
        for word in words(sentence) {
            if word.ends_with("n't") || OPEN.split(' ').any(|open| open == word) {
                return false;
            }
            found |= matches!(word, "agreed" | "decided" | "approved");
        }
        found
    })
}

fn kind(line: &str, lower: &str) -> Option<Kind> {
    if local::priced(line) {
        Some(Kind::Quote)
    } else if question(line) {
        Some(Kind::Question)
    } else if decided(lower) {
        Some(Kind::Decision)
    } else if action(lower) || contains_any(lower, &[" will ", "owner:", "action:"]) {
        Some(Kind::Action)
    } else {
        dated(lower).then_some(Kind::Date)
    }
}

fn summary_lines<'a>(
    lines: &[&'a str],
    include_prices: bool,
    limit: usize,
) -> Vec<(Kind, &'a str)> {
    let mut lines = lines.iter().copied().filter(|s| !s.is_empty()).peekable();
    let mut excerpt = lines.peek().copied();
    let mut facts = Vec::new();
    for line in lines {
        let lower = local::plain(line);
        let correction = lower
            .trim_start()
            .strip_prefix("correction:")
            .is_some_and(|value| !value.trim().is_empty());
        // Keep the last explicit correction even in a long inline reply.
        if facts.len() == limit && !correction {
            continue;
        }
        let Some(kind) = kind(line, &lower).or(correction.then_some(Kind::Excerpt)) else {
            continue;
        };
        // A superseded price must not come back as the fallback excerpt.
        excerpt = None;
        if kind == Kind::Quote && !include_prices {
            continue;
        }
        if facts.len() == limit {
            facts.pop();
        }
        facts.push((kind, line));
    }
    facts.extend(excerpt.map(|line| (Kind::Excerpt, line)));
    facts
}

/// Fresh text that can support details in a suggestion. Quoted history and
/// signatures are not evidence that a price or deadline still applies.
pub fn source_text(account: &Account, message: &Message) -> String {
    local::written(
        local::before_quote(message),
        &account.signature,
        own(account, message),
    )
    .lines
    .join("\n")
}

fn own(account: &Account, m: &Message) -> bool {
    mailbox(&m.from).is_some_and(|from| own_address(account, from))
}

/// Always shows the address, because anyone can choose any display name.
fn sender(account: &Account, m: &Message) -> String {
    let name = match m.from.split_once('<') {
        Some((name, _)) if m.sender_name.trim().is_empty() => name.trim_matches([' ', '"']),
        _ => m.sender_name.as_str(),
    };
    let name = local::display(name, 60);
    let address = local::display(mailbox(&m.from).unwrap_or(&m.from), 254);
    if own(account, m) {
        format!("You ({address})")
    } else if name.is_empty() || name.contains('@') {
        address
    } else {
        format!("{name} ({address})")
    }
}

fn automated(m: &Message, lines: &[&str]) -> Option<&'static str> {
    if m.auto_submitted {
        return Some("The sender marked this message as automated");
    }
    let from = mailbox(&m.from).unwrap_or(&m.from).to_ascii_lowercase();
    let local = from.split('@').next().unwrap_or_default();
    let name = local.replace(['-', '_', '.'], "");
    if contains_any(
        &name,
        &["noreply", "donotreply", "mailerdaemon", "postmaster"],
    ) || matches!(
        name.as_str(),
        "newsletter" | "notification" | "notifications"
    ) {
        return Some("Sender address looks automated");
    }
    let labelled = m.labels.iter().any(|l| {
        let label = l.to_ascii_lowercase();
        contains_any(&label, &["newsletter", "promotion"])
    });
    let listed = lines
        .iter()
        .any(|line| words(&local::plain(line)).any(|w| w == "unsubscribe"));
    (labelled || listed).then_some("The message looks like a newsletter")
}

/// Sorts a conversation by its latest message.
pub(crate) fn classify(account: &Account, latest: &Message) -> (Category, &'static str) {
    let new = local::written(
        local::before_quote(latest),
        &account.signature,
        own(account, latest),
    );
    let asks = |line: &&str| question(line) || action(&local::plain(line));
    if let Some(reason) = automated(latest, &new.lines) {
        (Category::Automated, reason)
    } else if own(account, latest) {
        (Category::Update, "The last message is from this account")
    } else if new.lines.iter().any(asks) {
        (
            Category::NeedsReply,
            "The latest message contains a question or request",
        )
    } else {
        (Category::Update, "No direct question or request detected")
    }
}

pub fn analyze(settings: &Settings, account: &Account, messages: &[Message]) -> Result<Analysis> {
    settings.check(account)?;
    let ordered = conversation(account, messages)?;
    let latest = *ordered.last().ok_or(Error::Empty)?;
    let readings = local::read(account, &ordered);
    let quote = local::sole(account, &ordered, &readings).map(|(price, source)| Quote {
        amount: price.amount.clone(),
        source: source.into(),
    });

    // Newest message first. Of each sender's prices, only the latest are shown.
    const SUMMARY_LIMIT: usize = 12;
    let mut summary = Vec::new();
    let mut priced = std::collections::HashSet::new();
    for m in ordered.iter().rev() {
        let new = local::written(local::before_quote(m), &account.signature, own(account, m));
        let from = mailbox(&m.from).unwrap_or(&m.from).to_ascii_lowercase();
        let remaining = SUMMARY_LIMIT - summary.len();
        let facts = summary_lines(&new.lines, !priced.contains(&from), remaining);
        if facts.iter().any(|(kind, _)| *kind == Kind::Quote) {
            priced.insert(from);
        }
        summary.extend(facts.into_iter().map(|(kind, line)| Fact {
            kind,
            text: local::display(line, 400),
            source: (*m).into(),
            sender: sender(account, m),
        }));
        if summary.len() == SUMMARY_LIMIT {
            break;
        }
    }

    let (category, reason) = classify(account, latest);
    Ok(Analysis {
        summary,
        classification: Classification {
            category,
            reason: reason.into(),
            source: latest.into(),
        },
        quote,
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    pub from: Option<String>,
    pub unread: bool,
    pub starred: bool,
    pub has_attachment: bool,
    pub text: String,
}

pub fn search_filters(input: &str) -> Filters {
    let mut filters = Filters::default();
    let mut words = input.split_whitespace().peekable();
    let mut residual = Vec::new();
    while let Some(word) = words.next() {
        let lower = word.to_ascii_lowercase();
        match lower.as_str() {
            "unread" | "is:unread" => filters.unread = true,
            "starred" | "is:starred" => filters.starred = true,
            "has:attachment" | "has:attachments" => filters.has_attachment = true,
            "with"
                if words
                    .peek()
                    .is_some_and(|w| w.eq_ignore_ascii_case("attachments")) =>
            {
                words.next();
                filters.has_attachment = true;
            }
            "from"
                if filters.from.is_none()
                    && words.peek().is_some_and(|w| {
                        mailbox(w).is_some()
                            || (w.chars().all(char::is_alphabetic)
                                && !matches!(
                                    w.to_ascii_lowercase().as_str(),
                                    "with" | "unread" | "starred" | "today" | "yesterday"
                                ))
                    }) =>
            {
                filters.from = words.next().map(str::to_owned);
            }
            _ if lower.starts_with("from:") && word.len() > 5 && filters.from.is_none() => {
                filters.from = Some(word[5..].into())
            }
            _ => residual.push(word),
        }
    }
    if filters.unread || filters.starred || filters.has_attachment || filters.from.is_some() {
        let prefix = residual
            .iter()
            .take_while(|word| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "show"
                        | "find"
                        | "me"
                        | "my"
                        | "all"
                        | "email"
                        | "emails"
                        | "mail"
                        | "messages"
                )
            })
            .count();
        residual.drain(..prefix);
    }
    filters.text = residual.join(" ");
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_inline_reply_keeps_the_correction_above_forwarded_history() {
        let mut body = "> Old request?\nPlease check the proof.\n".repeat(100);
        body.push_str(
            "> Correction: USD 800.\nCorrection: USD 650.\n\
             Begin forwarded message:\n-- \nCorrection: USD 900.",
        );
        let new = local::written(&body, "", false);
        let facts = summary_lines(&new.lines, true, 12);
        assert_eq!(facts.len(), 12);
        assert_eq!(facts[11], (Kind::Quote, "Correction: USD 650."));
        assert_eq!(facts[..11], [(Kind::Action, "Please check the proof."); 11]);
    }

    #[test]
    fn superseded_corrections_do_not_displace_other_facts_or_become_excerpts() {
        let old = "Correction: USD 800.";
        assert!(summary_lines(&[old], false, 1).is_empty());
        assert_eq!(
            summary_lines(&["Please check.", old], false, 1),
            [(Kind::Action, "Please check.")]
        );
    }
}
