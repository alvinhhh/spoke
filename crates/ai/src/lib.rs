//! Optional, account-scoped mail assistance. No transport or mailbox permissions.
pub mod codex;
mod extract;
mod local;
pub mod mcp;
pub mod plan;
mod style;

pub use extract::*;
pub use local::superseded_usd_cents;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spoke_model::{Account, Draft, Message};
pub use style::*;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("Assistance is off for this account")]
    Disabled,
    #[error("This route has not been verified")]
    Unavailable,
    #[error("Account, recipient or thread mismatch")]
    Scope,
    #[error("Approval required")]
    Denied,
    #[error("The draft or thread changed")]
    Stale,
    #[error("Approval or suggestion expired")]
    Expired,
    #[error("This operation is unavailable with local templates")]
    Unsupported,
    #[error("No matching content")]
    Empty,
    #[error("Pre-drafting is paused or excluded")]
    Skipped,
    #[error("Usage limit reached")]
    Limited,
    #[error("Invalid protocol message")]
    Protocol,
    #[error("Generation interrupted")]
    Interrupted,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    #[default]
    Disabled,
    Local,
    ChatGptPlan,
    Codex,
    ClaudeCode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Predraft {
    pub enabled: bool,
    pub paused: bool,
    pub daily_limit: u32,
    pub excluded_senders: Vec<String>,
    day: Option<i64>,
    used: u32,
    /// Digests of the messages that were already charged.
    seen: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub account_id: String,
    #[serde(default)]
    pub route: Route,
    #[serde(default)]
    pub predraft: Predraft,
}

impl Settings {
    pub fn new(account_id: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            route: Route::Disabled,
            predraft: Predraft::default(),
        }
    }

    fn check(&self, account: &Account) -> Result<()> {
        if account.id.trim().is_empty() || self.account_id != account.id {
            return Err(Error::Scope);
        }
        match self.route {
            Route::Local => Ok(()),
            Route::Disabled => Err(Error::Disabled),
            _ => Err(Error::Unavailable),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    Formal,
    Brief,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Task {
    Reply,
    Compose(String),
    Shorten,
    Expand,
    Tone(Tone),
    Regenerate,
    Translate(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub account_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub revision: String,
}

impl From<&Message> for Source {
    fn from(m: &Message) -> Self {
        Self {
            account_id: m.account_id.clone(),
            thread_id: m.thread_id.clone(),
            message_id: m.id.clone(),
            revision: m.revision.clone(),
        }
    }
}

fn thread<'a>(account: &Account, messages: &'a [Message]) -> Result<Vec<&'a Message>> {
    let first = messages.first().ok_or(Error::Empty)?;
    let mut ids = std::collections::HashSet::new();
    if account.id.trim().is_empty()
        || first.thread_id.trim().is_empty()
        || messages.iter().any(|m| {
            m.account_id != account.id
                || m.thread_id != first.thread_id
                || m.id.trim().is_empty()
                || !ids.insert(&m.id)
        })
    {
        return Err(Error::Scope);
    }
    let mut sorted: Vec<_> = messages.iter().collect();
    sorted.sort_unstable_by_key(|m| (m.at, &m.id));
    Ok(sorted)
}

/// The thread without unsent mail, which nobody else has seen. Suggestions and
/// summaries never use text from it.
fn conversation<'a>(account: &Account, messages: &'a [Message]) -> Result<Vec<&'a Message>> {
    let mut ordered = thread(account, messages)?;
    ordered.retain(|m| !m.is_unsent());
    if ordered.is_empty() {
        return Err(Error::Empty);
    }
    Ok(ordered)
}

fn body_unavailable(message: &Message) -> bool {
    message
        .labels
        .iter()
        .any(|label| label == "spoke:body-unavailable")
}

/// Binds an approval to the whole draft and thread as they are now.
fn snapshot(account: &Account, messages: &[Message], draft: &Draft) -> Result<[u8; 32]> {
    digest(account, messages, draft, draft, thread, None)
}

/// Binds a suggestion to the recipients, text and conversation it was made for.
/// The subject, attachments and schedule may be edited while it is reviewed. A
/// pre-draft comes before its draft, so it has no ID or text to be bound to.
fn binding(
    account: &Account,
    messages: &[Message],
    draft: &Draft,
    prepared_sources: Option<&[Source]>,
) -> Result<[u8; 32]> {
    let text = prepared_sources
        .is_none()
        .then_some((&draft.id, &draft.body));
    let people = (&draft.to, &draft.cc, &draft.bcc);
    // A message can leave spam before its body is available again. Tracking
    // only its ID would make those two states look identical during review.
    let mut excluded: Vec<_> = messages
        .iter()
        .map(|m| (&m.id, local::discarded(m), body_unavailable(m)))
        .filter(|&(_, discarded, unavailable)| discarded || unavailable)
        .collect();
    excluded.sort_unstable();
    let bound = (&draft.thread_id, people, text, excluded);
    digest(
        account,
        messages,
        draft,
        &bound,
        conversation,
        prepared_sources,
    )
}

type Select = for<'a> fn(&Account, &'a [Message]) -> Result<Vec<&'a Message>>;

// Keep only a digest, never a copy of the input draft, credentials or message
// bodies in a proposal.
fn digest(
    account: &Account,
    messages: &[Message],
    draft: &Draft,
    bound: &impl Serialize,
    select: Select,
    prepared_sources: Option<&[Source]>,
) -> Result<[u8; 32]> {
    if draft.account_id != account.id || account.id.trim().is_empty() {
        return Err(Error::Scope);
    }
    let ordered = match draft.thread_id.as_deref() {
        None if messages.is_empty() => Vec::new(),
        Some(id) if messages.first().is_some_and(|m| m.thread_id == id) => {
            select(account, messages)?
        }
        _ => return Err(Error::Scope),
    };
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, &(account, bound)).map_err(|_| Error::Protocol)?;
    if let Some(sources) = prepared_sources {
        // Pin the original citations, even if another message in this thread
        // has identical text. Opening the thread can advance live revisions.
        serde_json::to_writer(&mut digest, sources).map_err(|_| Error::Protocol)?;
    }
    for m in ordered {
        if prepared_sources.is_some() {
            serde_json::to_writer(
                &mut digest,
                &(
                    &m.internet_id,
                    &m.in_reply_to,
                    &m.references,
                    &m.bcc,
                    local::discarded(m),
                    body_unavailable(m),
                ),
            )
            .map_err(|_| Error::Protocol)?;
        }
        // Attachment bytes are never needed as message context.
        serde_json::to_writer(
            &mut digest,
            &(
                &m.account_id,
                &m.thread_id,
                &m.id,
                prepared_sources.is_none().then_some(&m.revision),
                m.at,
                &m.from,
                &m.reply_to,
                &m.to,
                &m.cc,
                &m.subject,
                &m.body,
                &m.sender_name,
                local::before_quote(m).len(),
            ),
        )
        .map_err(|_| Error::Protocol)?;
    }
    Ok(digest.finalize().into())
}

/// The part of a draft that suggestions replace. A signature, a forwarded
/// message and quoted history stay below it.
pub fn message_text<'a>(account: &Account, body: &'a str) -> &'a str {
    local::split(body, &account.signature).0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    /// The message alone, without the signature or history of the draft.
    pub body: String,
    pub sources: Vec<Source>,
    pub expires_at: i64,
    created_at: i64,
    #[serde(default)]
    draft_revision: i64,
    original: [u8; 32],
    route: Route,
    background: bool,
}

impl Suggestion {
    /// The whole body to show for review. Text that already has its own copy
    /// of the signature or history is used as it is.
    pub fn text(&self, account: &Account, draft: &Draft) -> String {
        local::place(&self.body, &draft.body, &account.signature)
    }

    /// Returns the draft with only its body and revision changed.
    pub fn apply(
        &self,
        settings: &Settings,
        account: &Account,
        messages: &[Message],
        draft: &Draft,
        now: i64,
    ) -> Result<Draft> {
        settings.check(account)?;
        if self.route != settings.route {
            return Err(Error::Denied);
        }
        if now < self.created_at || now >= self.expires_at {
            return Err(Error::Expired);
        }
        let prepared_sources = self.background.then_some(self.sources.as_slice());
        if !self.background && draft.revision < self.draft_revision
            || binding(account, messages, draft, prepared_sources)? != self.original
        {
            return Err(Error::Stale);
        }
        if self.sources.iter().any(|source| {
            !messages.iter().any(|m| {
                source.account_id == m.account_id
                    && source.thread_id == m.thread_id
                    && source.message_id == m.id
                    && (self.background || source.revision == m.revision)
            })
        }) {
            return Err(Error::Scope);
        }
        if self.background {
            let last = settings.predraft.eligible(account, messages, draft)?;
            if classify(account, last).0 != Category::NeedsReply {
                return Err(Error::Skipped);
            }
        }
        if self.body.trim().is_empty() {
            return Err(Error::Empty);
        }
        let mut updated = draft.clone();
        updated.revision = draft.revision.checked_add(1).ok_or(Error::Stale)?;
        updated.body = self.text(account, draft);
        Ok(updated)
    }
}

/// The one person a draft is for, unless that is this account itself.
fn recipient<'a>(account: &Account, draft: &'a Draft) -> Option<&'a str> {
    let alone = draft.cc.trim().is_empty() && draft.bcc.trim().is_empty();
    mailbox(&draft.to).filter(|to| alone && !own_address(account, to))
}

/// A reply to the latest message. The only amount it can contain is the
/// recipient's own current price. What anyone else wrote, or what was meant
/// for other people, never gets into a draft.
fn reply(
    account: &Account,
    messages: &[Message],
    draft: &Draft,
    another: bool,
) -> Result<(String, Source)> {
    use local::Topic;
    let ordered = conversation(account, messages)?;
    let (&latest, earlier) = ordered.split_last().ok_or(Error::Empty)?;
    if body_unavailable(latest) {
        return Err(Error::Unavailable);
    }
    let readings = local::read(account, &ordered);
    let person = recipient(account, draft);
    if let Some((price, source)) =
        person.and_then(|p| local::standing(account, &ordered, &readings, p))
    {
        // A later acknowledgement may leave the price standing, but it can
        // change whether the sender still needs a decision.
        let decision_by = if earlier.iter().all(|m| m.at < source.at) {
            local::decision_day(source, &account.signature, &price.amount)
        } else {
            None
        };
        let topic = Topic::Offer(&price.amount, decision_by);
        return Ok((local::answer(&topic, another), source.into()));
    }
    let people: Vec<&str> = [&draft.to, &draft.cc, &draft.bcc]
        .iter()
        .flat_map(|list| list.split([',', ';']))
        .filter_map(mailbox)
        .collect();
    let among = |address: &str| {
        mailbox(address).is_some_and(|a| people.iter().any(|p| p.eq_ignore_ascii_case(a)))
    };
    let priced = ordered.iter().zip(&readings).any(|(m, r)| {
        let from = mailbox(&m.from);
        r.priced() && from.is_some_and(|a| person.is_some_and(|p| p.eq_ignore_ascii_case(a)))
    });
    let topic = if !people.is_empty() && !among(&latest.from) && !among(&latest.reply_to) {
        Topic::FollowUp
    } else if priced {
        Topic::Price
    } else if classify(account, latest).0 == Category::NeedsReply {
        Topic::Request
    } else {
        Topic::Update
    };
    Ok((local::answer(&topic, another), latest.into()))
}

pub fn suggest(
    settings: &Settings,
    account: &Account,
    messages: &[Message],
    draft: &Draft,
    task: Task,
    profile: Option<&StyleProfile>,
    now: i64,
) -> Result<Suggestion> {
    use local::Command;
    settings.check(account)?;
    let original = binding(account, messages, draft, None)?;
    if let Some(style) = profile {
        style.check(account, draft)?;
    }
    let command = match task {
        Task::Reply => Command::Reply,
        Task::Regenerate => Command::Another,
        Task::Shorten | Task::Tone(Tone::Brief) => Command::Shorten,
        Task::Expand => Command::Expand,
        Task::Tone(Tone::Formal) => Command::Formal,
        Task::Translate(_) => return Err(Error::Unsupported),
        Task::Compose(text) if text.trim().is_empty() => return Err(Error::Empty),
        Task::Compose(text) => local::command(&text).ok_or(Error::Unsupported)?,
    };
    let current = message_text(account, &draft.body).trim();
    let mut sources = Vec::new();
    let body = match &command {
        Command::Reply | Command::Another => {
            let another = command == Command::Another;
            let (line, source) = reply(account, messages, draft, another)?;
            sources.push(source);
            style::format_body(&line, profile)
        }
        Command::Shorten | Command::Expand | Command::Formal if current.is_empty() => {
            return Err(Error::Empty);
        }
        Command::Shorten => local::shorten(current),
        Command::Expand => local::expand(current),
        Command::Formal => {
            let ordered = conversation(account, messages).unwrap_or_default();
            let person = recipient(account, draft);
            // A name can only be reformatted if it already opens the user's text.
            let name = person.and_then(|recipient| {
                ordered
                    .iter()
                    .rev()
                    .find(|m| {
                        mailbox(&m.from).is_some_and(|from| from.eq_ignore_ascii_case(recipient))
                    })
                    .and_then(|m| m.sender_name.split_whitespace().next())
            });
            if let Some(person) = person {
                let readings = local::read(account, &ordered);
                if let Some((price, source)) = local::standing(account, &ordered, &readings, person)
                    && price.matches_draft(current)
                {
                    sources.push(source.into());
                }
            }
            local::formal(current, &account.signature, name)
        }
        Command::Hold { corrected, .. } => {
            let ordered = conversation(account, messages).unwrap_or_default();
            let readings = local::read(account, &ordered);
            // "The corrected quote" needs a price that was in fact corrected.
            let offer = recipient(account, draft)
                .and_then(|p| local::standing(account, &ordered, &readings, p))
                .filter(|(price, _)| price.corrected || !corrected);
            sources.extend(offer.map(|(_, source)| Source::from(source)));
            let amount = offer.map(|(price, _)| price.amount.as_str());
            let line = local::compose(&command, amount).ok_or(Error::Unsupported)?;
            style::format_body(&line, profile)
        }
        Command::Send(_) | Command::About(_) => {
            let line = local::compose(&command, None).ok_or(Error::Unsupported)?;
            style::format_body(&line, profile)
        }
    };
    Ok(Suggestion {
        body,
        sources,
        created_at: now,
        draft_revision: draft.revision,
        expires_at: now.saturating_add(900),
        original,
        route: settings.route,
        background: false,
    })
}

/// Whether an entry is an address or a domain that can be excluded.
pub fn valid_exclusion(entry: &str) -> bool {
    mailbox(entry).is_some() || domain(entry).is_some()
}

fn domain(entry: &str) -> Option<&str> {
    let name = entry.trim();
    let name = name.strip_prefix('@').unwrap_or(name);
    let label = |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '-') && !s.starts_with('-')
    };
    (name.contains('.') && name.split('.').all(label)).then_some(name)
}

/// An entry that cannot be read blocks every sender instead of being ignored.
fn excludes(entry: &str, address: &str) -> bool {
    if let Some(blocked) = mailbox(entry) {
        return blocked.eq_ignore_ascii_case(address);
    }
    let (Some(blocked), Some((_, host))) = (domain(entry), address.rsplit_once('@')) else {
        return true;
    };
    let (blocked, host) = (blocked.to_lowercase(), host.to_lowercase());
    host.strip_suffix(&blocked)
        .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
}

impl Predraft {
    fn eligible<'a>(
        &self,
        account: &Account,
        messages: &'a [Message],
        draft: &Draft,
    ) -> Result<&'a Message> {
        let ordered = conversation(account, messages)?;
        let last = ordered.last().ok_or(Error::Empty)?;
        let target = if last.reply_to.is_empty() {
            &last.from
        } else {
            &last.reply_to
        };
        let addressed = mailbox(target)
            .zip(recipient(account, draft))
            .is_some_and(|(target, to)| target.eq_ignore_ascii_case(to));
        let blocked = |m: &&Message| {
            [m.from.as_str(), m.reply_to.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .any(|s| {
                    let mut entries = self.excluded_senders.iter();
                    entries.any(|entry| mailbox(s).is_none_or(|a| excludes(entry, a)))
                })
        };
        if !self.enabled
            || self.paused
            || !addressed
            || body_unavailable(last)
            || !message_text(account, &draft.body).trim().is_empty()
            || !last.folder.eq_ignore_ascii_case("inbox")
            || !mailbox(&last.from).is_some_and(|from| !own_address(account, from))
            || ordered.iter().any(blocked)
        {
            return Err(Error::Skipped);
        }
        Ok(last)
    }
}

/// Identical text can arrive twice. Keep the delivery identity separate from
/// mutable provider flags and revision numbers.
fn charge_key(fields: impl Serialize) -> Result<u64> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &fields).map_err(|_| Error::Protocol)?;
    let digest = hash.finalize();
    Ok(digest.iter().take(8).fold(0, |n, b| n << 8 | u64::from(*b)))
}

/// Prepares a reply before anyone asks. Each incoming message counts once
/// towards the daily limit, however often its reply is prepared.
#[allow(clippy::too_many_arguments)]
pub fn predraft(
    settings: &mut Settings,
    account: &Account,
    messages: &[Message],
    draft: &Draft,
    profile: Option<&StyleProfile>,
    now: i64,
    foreground_busy: bool,
) -> Result<Suggestion> {
    settings.check(account)?;
    let p = &settings.predraft;
    let last = p.eligible(account, messages, draft)?;
    if foreground_busy || !last.unread {
        return Err(Error::Skipped);
    }
    let day = now.div_euclid(86400);
    if p.day.is_some_and(|saved| day < saved) {
        return Err(Error::Expired);
    }
    let used = if p.day == Some(day) { p.used } else { 0 };
    if used >= p.daily_limit {
        return Err(Error::Limited);
    }
    if classify(account, last).0 != Category::NeedsReply {
        return Err(Error::Skipped);
    }
    let mut proposal = suggest(
        settings,
        account,
        messages,
        draft,
        Task::Reply,
        profile,
        now,
    )?;
    proposal.background = true;
    proposal.original = binding(account, messages, draft, Some(&proposal.sources))?;
    let content = charge_key((&last.from, last.at, &last.subject, &last.body))?;
    let key = charge_key((&last.id, content))?;
    let p = &mut settings.predraft;
    p.day = Some(day);
    p.used = used;
    // Legacy content-only charges still count towards today's limit. They
    // cannot prove which delivery was charged, so only an exact key is free.
    if !p.seen.contains(&key) {
        p.used += 1;
        p.seen.push(key);
        let extra = p.seen.len().saturating_sub(256);
        p.seen.drain(..extra);
    }
    Ok(proposal)
}

#[cfg(test)]
mod tests;
