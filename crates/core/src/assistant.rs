//! Suggestions, summaries and writing style for one mailbox at a time. All of
//! it is kept in that mailbox's encrypted settings and nothing is sent.
use super::*;
use serde::Deserialize;
use spoke_ai::{Route, Settings, StyleProfile, Suggestion, Task};
use spoke_model::{Account, Draft, Message};

const PROPOSALS: &str = "suggestions";
const STYLES: &str = "profiles";

impl From<spoke_ai::Error> for Error {
    fn from(e: spoke_ai::Error) -> Self {
        use spoke_ai::Error as A;
        match e {
            A::Denied | A::Disabled => Self::Denied,
            A::Scope => Self::WrongAccount,
            A::Stale | A::Expired => Self::Conflict,
            A::Limited => Self::RateLimited,
            A::Interrupted => Self::Cancelled,
            _ => Self::Unavailable,
        }
    }
}

/// A suggestion that waits for review. It keeps no copy of the signature or
/// history below the message.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Proposal {
    id: String,
    thread_id: Option<String>,
    /// None for a pre-draft, which fits blank replies to the same message.
    draft_id: Option<String>,
    /// The message that a pre-draft answers.
    answers: Option<String>,
    suggestion: Suggestion,
}

impl Proposal {
    fn warnings(
        &self,
        account: &Account,
        draft: &Draft,
        messages: &[Message],
        body: &str,
        has_files: bool,
    ) -> Vec<device_model::review::Warning> {
        use device_model::{prompt, review};
        // Limit the review to text that contributed to this suggestion.
        // A prior estimate elsewhere in the thread cannot justify an edit.
        let mut context = prompt::Context {
            draft: spoke_ai::message_text(account, &draft.body)
                .chars()
                .take(16_384)
                .collect(),
            subject: draft.subject.chars().take(512).collect(),
            ..Default::default()
        };
        for message in messages {
            if message.account_id == account.id
                && draft.thread_id.as_ref() == Some(&message.thread_id)
                && self.suggestion.sources.iter().any(|source| {
                    // Prepared replies have already matched the current content.
                    // Reading the same message can change just its revision.
                    source.account_id == message.account_id
                        && source.thread_id == message.thread_id
                        && source.message_id == message.id
                        && (self.answers.is_some() || source.revision == message.revision)
                })
            {
                context.mail.push(prompt::Quote {
                    own: false,
                    text: spoke_ai::source_text(account, message)
                        .chars()
                        .take(16_384)
                        .collect(),
                });
            }
        }
        review::warnings(
            body,
            &context,
            &prompt::Order::new(prompt::Task::Write, ""),
            has_files,
        )
    }

    fn view(
        &self,
        account: &Account,
        draft: &Draft,
        messages: &[Message],
        has_files: bool,
    ) -> Value {
        let sources = self.suggestion.sources.iter();
        json!({
            "proposalId": self.id,
            "text": self.suggestion.text(account, draft),
            "message": self.suggestion.body,
            "warnings": self.warnings(account, draft, messages, &self.suggestion.body, has_files || !draft.attachments.is_empty()),
            "sourceIds": sources.map(|s| &s.message_id).collect::<Vec<_>>(),
            "revision": draft.revision,
            "expiresAt": self.suggestion.expires_at,
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Proposals {
    open: Vec<Proposal>,
    /// Messages whose pre-draft was used or dismissed. It is not offered again.
    closed: Vec<String>,
}

impl Proposals {
    fn load(m: &Mailbox) -> Result<Self> {
        Ok(m.get(PROPOSALS)?.unwrap_or_default())
    }

    // Drop prepared text before changing the style. Only the message IDs
    // need to decode, even if an older suggestion format is unreadable.
    fn invalidate_open(m: &Mailbox) -> spoke_store::Result<()> {
        #[derive(Deserialize)]
        struct History {
            #[serde(default)]
            closed: Vec<String>,
        }
        if let Some(History { closed }) = m.get(PROPOSALS)? {
            if closed.is_empty() {
                m.clear(PROPOSALS)?;
            } else {
                let history = Self {
                    open: vec![],
                    closed,
                };
                m.set(PROPOSALS, &history)?;
            }
        }
        Ok(())
    }

    fn add(&mut self, proposal: Proposal, clock: i64) {
        self.open.retain(|p| clock < p.suggestion.expires_at);
        self.open.push(proposal);
        keep_last(&mut self.open, 32);
    }

    fn take(&mut self, id: &str) -> Result<Proposal> {
        let at = self.open.iter().position(|p| p.id == id);
        let proposal = self.open.remove(at.ok_or(Error::Unavailable)?);
        self.closed.extend(proposal.answers.clone());
        keep_last(&mut self.closed, 256);
        Ok(proposal)
    }
}

fn keep_last<T>(items: &mut Vec<T>, count: usize) {
    items.drain(..items.len().saturating_sub(count));
}

fn settings(m: &Mailbox) -> Result<Settings> {
    Ok(m.get::<Settings>("assistant")?
        .filter(|s| s.account_id == m.account.id)
        .unwrap_or_else(|| Settings::new(&m.account.id)))
}

pub fn enabled(m: &Mailbox) -> Result<bool> {
    Ok(settings(m)?.route == Route::Local)
}

pub(crate) fn require(m: &Mailbox) -> Result<Settings> {
    let s = settings(m)?;
    if s.route != Route::Local || s.account_id != m.account.id {
        return Err(Error::Denied);
    }
    Ok(s)
}

fn styles(m: &Mailbox) -> Result<Vec<StyleProfile>> {
    let mut profiles = m.get::<Vec<StyleProfile>>(STYLES)?.unwrap_or_default();
    profiles.retain(|p| p.account_id() == m.account.id);
    Ok(profiles)
}

fn clear_style(m: &Mailbox) -> Result<()> {
    let result = Proposals::invalidate_open(m);
    match result {
        Ok(()) => {}
        // Unreadable history must not prevent explicit deletion. Report the
        // loss of history, and never discard it on a transient storage error.
        Err(spoke_store::Error::Invalid) => m.clear(PROPOSALS)?,
        Err(error) => return Err(error.into()),
    }
    m.clear(STYLES)?;
    result?;
    Ok(())
}

fn conversation(m: &Mailbox, thread_id: Option<&str>) -> Result<Vec<Message>> {
    Ok(thread_id
        .map(|id| m.thread(id))
        .transpose()?
        .unwrap_or_default())
}

fn reply_started(m: &Mailbox, thread_id: &str) -> Result<bool> {
    match m.other_reply(thread_id)? {
        None => Ok(false),
        Some(spoke_store::OtherReply::Drafts) => Ok(m.has_written_reply(thread_id, |body| {
            !spoke_ai::message_text(&m.account, body).trim().is_empty()
        })?),
        // A queued, withdrawn or uncertain reply needs a person's attention.
        Some(_) => Ok(true),
    }
}

enum Review {
    Preview,
    Apply { expected_revision: Option<i64> },
}

/// Runs every check on a suggestion against the stored thread and returns the
/// draft it would produce. Nothing is saved or used up.
fn review(
    m: &Mailbox,
    s: &Settings,
    proposal: &Proposal,
    draft: &Draft,
    clock: i64,
    action: Review,
) -> Result<(Draft, Vec<Message>)> {
    if draft.account_id != m.account.id {
        return Err(Error::WrongAccount);
    }
    m.sender(draft)?;
    let saved = device_model::checked_saved_draft(m, draft)?;
    if let Review::Apply { expected_revision } = action {
        // An edit counter alone cannot distinguish unsaved typing from a
        // different window's intervening save. Confirm the base in save_draft.
        if expected_revision.is_none()
            && saved
                .as_ref()
                .is_some_and(|old| old.revision != draft.revision)
            || !device_model::keeps_files(saved.as_ref(), draft)
        {
            return Err(Error::Conflict);
        }
    }
    if let Some(answer) = &proposal.answers {
        // A blank composer may still be replying to an earlier message
        // from the same person. The recipients alone cannot distinguish it.
        let thread = draft.thread_id.as_deref().ok_or(Error::Conflict)?;
        if reply_started(m, thread)? {
            return Err(Error::Conflict);
        }
        match m.reply_source(thread, &draft.id) {
            Ok((source, 0)) if source.id == *answer => {}
            Ok(_) | Err(spoke_store::Error::Unavailable | spoke_store::Error::Conflict) => {
                return Err(Error::Conflict);
            }
            Err(error) => return Err(error.into()),
        }
    }
    // Read the thread again. Mail may have arrived during the review.
    let messages = conversation(m, draft.thread_id.as_deref())?;
    Ok((
        proposal
            .suggestion
            .apply(s, &m.account, &messages, draft, clock)?,
        messages,
    ))
}

/// The reply that the composer would open for the latest message. Composing it
/// for real would register a sender for a draft that may never exist.
fn blank_reply(account: &Account, thread_id: &str, latest: &Message) -> Draft {
    let to = if latest.reply_to.is_empty() {
        &latest.from
    } else {
        &latest.reply_to
    };
    let body = match account.signature.as_str() {
        signature if signature.trim().is_empty() => String::new(),
        signature => format!("\n\n-- \n{signature}"),
    };
    Draft {
        account_id: account.id.clone(),
        thread_id: Some(thread_id.into()),
        to: to.clone(),
        body,
        ..Default::default()
    }
}

fn predraft(m: &Mailbox, thread_id: String, clock: i64) -> Result<Value> {
    let mut s = require(m)?;
    let messages = m.thread(&thread_id)?;
    let latest = messages.iter().rev().find(|x| x.folder != "drafts");
    let latest = latest
        .filter(|m| !m.is_unsent())
        .ok_or(Error::Unavailable)?;
    let mut proposals = Proposals::load(m)?;
    if reply_started(m, &thread_id)? || proposals.closed.contains(&latest.id) {
        return Err(Error::Unavailable);
    }
    let draft = blank_reply(&m.account, &thread_id, latest);
    let ready = proposals.open.iter().find(|p| {
        p.answers.as_ref() == Some(&latest.id)
            && p.suggestion
                .apply(&s, &m.account, &messages, &draft, clock)
                .is_ok()
    });
    if let Some(ready) = ready {
        return Ok(ready.view(&m.account, &draft, &messages, false));
    }
    let styles = styles(m)?;
    let style = spoke_ai::profile_for(&styles, &m.account, &draft);
    let suggestion =
        spoke_ai::predraft(&mut s, &m.account, &messages, &draft, style, clock, false)?;
    let proposal = Proposal {
        id: spoke_store::random_id(),
        thread_id: Some(thread_id),
        draft_id: None,
        answers: Some(latest.id.clone()),
        suggestion,
    };
    let view = proposal.view(&m.account, &draft, &messages, false);
    let replaced = |p: &Proposal| p.answers.is_some() && p.thread_id == proposal.thread_id;
    proposals.open.retain(|p| !replaced(p));
    proposals.add(proposal, clock);
    // Charge first. If the second write fails, the retry costs nothing.
    m.set("assistant", &s)?;
    m.set(PROPOSALS, &proposals)?;
    Ok(view)
}

fn summary(
    m: &Mailbox,
    thread_id: &str,
    visible: Option<Vec<request::ViewedMessage>>,
) -> Result<Value> {
    let settings = require(m)?;
    let messages = m.thread(thread_id)?;
    // Check the exact snapshot we analyze, including replacements of complete
    // bodies under the same provider revision. Unsent messages aren't cited.
    if let Some(expected) = visible {
        let mut actual = messages.iter().filter(|m| !m.is_unsent());
        for seen in expected {
            let mail = actual.next().ok_or(Error::Conflict)?;
            if seen.id != mail.id
                || seen.revision != mail.revision
                || seen.body_missing != spoke_sync::body_unavailable(mail)
                || seen.content_version.as_deref()
                    != Some(spoke_store::ReaderMessage::content_version(mail)?.as_str())
            {
                return Err(Error::Conflict);
            }
        }
        if actual.next().is_some() {
            return Err(Error::Conflict);
        }
    }
    let analysis = spoke_ai::analyze(&settings, &m.account, &messages)?;
    let mut text = vec![];
    let mut sources: Vec<&String> = vec![];
    for facts in analysis.summary.chunk_by(|a, b| a.source == b.source) {
        let mut block = facts[0].sender.clone();
        for fact in facts {
            block += "\n- ";
            block += &fact.text;
        }
        text.push(block);
        sources.push(&facts[0].source.message_id);
    }
    Ok(json!({
        "text": text.join("\n\n"),
        "sourceIds": sources,
        "revision": 0,
        "classification": analysis.classification,
        "facts": analysis.summary,
    }))
}

pub fn execute(state: &mut State, request: Request, clock: i64) -> Result<Value> {
    use Request::*;
    match request {
        SetLocalAI {
            account_id,
            enabled,
        }
        | SetLocalAi {
            account_id,
            enabled,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let mut s = settings(m)?;
            if enabled {
                if s.route != Route::Local {
                    // Finish any interrupted cleanup before restoring access.
                    clear_style(m)?;
                    s.predraft.enabled = false;
                }
                s.route = Route::Local;
                m.set("assistant", &s)?;
            } else {
                // Each setting is a separate commit. Revoke both permissions first.
                s.route = Route::Disabled;
                s.predraft.enabled = false;
                m.set("assistant", &s)?;
                clear_style(m)?;
            }
        }
        Suggest {
            account_id,
            thread_id,
            instruction,
            draft,
            has_attachments,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let s = require(m)?;
            if draft.account_id != account_id || draft.thread_id != thread_id {
                return Err(Error::WrongAccount);
            }
            m.sender(&draft)?;
            device_model::checked_saved_draft(m, &draft)?;
            let messages = conversation(m, thread_id.as_deref())?;
            let styles = styles(m)?;
            let style = spoke_ai::profile_for(&styles, &m.account, &draft);
            let task = if instruction.trim().is_empty() {
                Task::Reply
            } else {
                Task::Compose(instruction)
            };
            let suggestion =
                spoke_ai::suggest(&s, &m.account, &messages, &draft, task, style, clock)?;
            let proposal = Proposal {
                id: spoke_store::random_id(),
                thread_id,
                draft_id: Some(draft.id.clone()),
                answers: None,
                suggestion,
            };
            let view = proposal.view(&m.account, &draft, &messages, has_attachments);
            let mut proposals = Proposals::load(m)?;
            proposals.add(proposal, clock);
            m.set(PROPOSALS, &proposals)?;
            return Ok(view);
        }
        CheckSuggestion {
            account_id,
            proposal_id,
            draft,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let s = require(m)?;
            let proposals = Proposals::load(m)?;
            let proposal = proposals.open.iter().find(|p| p.id == proposal_id);
            review(
                m,
                &s,
                proposal.ok_or(Error::Unavailable)?,
                &draft,
                clock,
                Review::Preview,
            )?;
        }
        SuggestionWarnings {
            account_id,
            proposal_id,
            draft,
            edited_body,
            has_attachments,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let s = require(m)?;
            if edited_body.chars().nth(16_384).is_some() {
                return Err(Error::Invalid);
            }
            let proposals = Proposals::load(m)?;
            let proposal = proposals
                .open
                .iter()
                .find(|p| p.id == proposal_id)
                .ok_or(Error::Unavailable)?;
            let (_, messages) = review(m, &s, proposal, &draft, clock, Review::Preview)?;
            return value(&proposal.warnings(
                &m.account,
                &draft,
                &messages,
                &edited_body,
                has_attachments,
            ));
        }
        ApplySuggestion {
            account_id,
            expected_revision,
            proposal_id,
            draft,
            edited_body,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let s = require(m)?;
            let mut proposals = Proposals::load(m)?;
            let mut proposal = proposals.take(&proposal_id)?;
            if let Some(body) = edited_body {
                if body.trim().is_empty() {
                    return Err(Error::Invalid);
                }
                proposal.suggestion.body = body;
            }
            let (updated, _) = review(
                m,
                &s,
                &proposal,
                &draft,
                clock,
                Review::Apply { expected_revision },
            )?;
            state.save_draft(&updated, clock, expected_revision, false)?;
            proposals.open.retain(|p| match &p.draft_id {
                Some(id) => *id != draft.id,
                None => p.thread_id != draft.thread_id,
            });
            state
                .store
                .mailbox(&account_id)?
                .set(PROPOSALS, &proposals)?;
            return value(&updated);
        }
        CancelSuggestion {
            account_id,
            proposal_id,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let mut proposals = Proposals::load(m)?;
            proposals.take(&proposal_id)?;
            m.set(PROPOSALS, &proposals)?;
        }
        Summary {
            account_id,
            thread_id,
            messages,
        } => return summary(state.store.mailbox(&account_id)?, &thread_id, messages),
        SearchFilters { account_id, text } => {
            require(state.store.mailbox(&account_id)?)?;
            return value(&spoke_ai::search_filters(&text));
        }
        Style {
            account_id,
            message_ids,
            recipient,
            consent,
        } => {
            let m = state.store.mailbox(&account_id)?;
            require(m)?;
            if !consent || message_ids.len() > 50 {
                return Err(Error::Denied);
            }
            let selected = message_ids
                .iter()
                .map(|id| m.message(id))
                .collect::<spoke_store::Result<Vec<_>>>()?;
            let profile =
                StyleProfile::derive(&m.account, &selected, recipient.as_deref(), consent)?;
            let mut all = styles(m)?;
            all.retain(|p| p.recipient() != profile.recipient());
            all.push(profile.clone());
            keep_last(&mut all, 50);
            Proposals::invalidate_open(m)?;
            m.set(STYLES, &all)?;
            return value(&profile);
        }
        EditStyle {
            account_id,
            profile,
        } => {
            let m = state.store.mailbox(&account_id)?;
            require(m)?;
            if profile.account_id() != account_id {
                return Err(Error::WrongAccount);
            }
            let person = |p: &StyleProfile| p.recipient().map(str::to_lowercase);
            let mut all = styles(m)?;
            let saved = all.iter_mut().find(|p| person(p) == person(&profile));
            let saved = saved.ok_or(Error::Unavailable)?;
            // Examples come from mail the person selected. An edit adds none.
            saved.greeting = profile.greeting;
            saved.paragraph_break = profile.paragraph_break;
            let edited = value(saved)?;
            Proposals::invalidate_open(m)?;
            m.set(STYLES, &all)?;
            return Ok(edited);
        }
        ClearStyle { account_id } => {
            let m = state.store.mailbox(&account_id)?;
            clear_style(m)?;
        }
        GetAI { account_id } => return value(&settings(state.store.mailbox(&account_id)?)?),
        GetStyle { account_id } => {
            let m = state.store.mailbox(&account_id)?;
            if !enabled(m)? {
                return Ok(Value::Null);
            }
            let all = styles(m)?;
            let Some(latest) = all.last() else {
                return Ok(Value::Null);
            };
            let mut out = value(latest)?;
            out["profiles"] = value(&all)?;
            return Ok(out);
        }
        SetPredraft {
            account_id,
            enabled,
            paused,
            daily_limit,
            excluded_senders,
        } => {
            let m = state.store.mailbox(&account_id)?;
            let mut s = require(m)?;
            let excluded: Vec<String> = excluded_senders
                .iter()
                .map(|entry| entry.trim().to_owned())
                .filter(|entry| !entry.is_empty())
                .collect();
            let valid = excluded.iter().all(|e| spoke_ai::valid_exclusion(e));
            if daily_limit > 100 || excluded.len() > 500 || !valid {
                return Err(Error::Invalid);
            }
            s.predraft.enabled = enabled;
            s.predraft.paused = paused;
            s.predraft.daily_limit = daily_limit;
            s.predraft.excluded_senders = excluded;
            m.set("assistant", &s)?;
        }
        Predraft {
            account_id,
            thread_id,
        } => return predraft(state.store.mailbox(&account_id)?, thread_id, clock),
        _ => return Err(Error::Invalid),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_model::{Attachment, Page};

    const NOW: i64 = 1_800_000_000;
    const SIGNED: &str = "\n\n-- \nBest,\nAlex Chen\nNorthwind Studio";
    const HOLD: &str = "Reply asking whether they can hold the corrected quote through Friday.";

    fn open(dir: &tempfile::TempDir) -> State {
        let mut store = Store::open(dir.path(), &[7; 32]).unwrap();
        sample::install(&mut store, NOW).unwrap();
        State {
            store,
            reconnects: Default::default(),
            version: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1)),
            history: VecDeque::new(),
            arrivals: Default::default(),
        }
    }

    fn at(state: &mut State, clock: i64, input: Value) -> Result<Value> {
        execute(state, serde_json::from_value(input).unwrap(), clock)
    }

    fn run(state: &mut State, input: Value) -> Value {
        at(state, NOW, input).unwrap()
    }

    /// Both sample mailboxes with assistance turned on.
    fn ready(dir: &tempfile::TempDir) -> State {
        let mut state = open(dir);
        for account in ["work", "personal"] {
            run(
                &mut state,
                json!({"op":"setLocalAI","accountId":account,"enabled":true}),
            );
        }
        state
    }

    fn compose(state: &State, account: &str, thread: &str) -> Draft {
        let m = state.store.mailbox(account).unwrap();
        compose::compose(m, Some(thread.into()), Mode::Reply, None, NOW).unwrap()
    }

    fn suggest(state: &mut State, draft: &Draft, instruction: &str) -> Result<Value> {
        at(
            state,
            NOW,
            json!({"op":"suggest","accountId":draft.account_id,"threadId":draft.thread_id,
                "instruction":instruction,"draft":draft}),
        )
    }

    fn apply(state: &mut State, clock: i64, id: &Value, draft: &Draft) -> Result<Draft> {
        let input = json!({"op":"applySuggestion","accountId":draft.account_id,
            "proposalId":id,"draft":draft});
        at(state, clock, input).map(|v| serde_json::from_value(v).unwrap())
    }

    fn deliver(state: &mut State, mail: Message) {
        let page = Page {
            messages: vec![mail],
            ..Default::default()
        };
        let m = state.store.mailbox_mut("work").unwrap();
        m.apply(&page, None).unwrap();
    }

    fn vendor(id: &str, body: &str) -> Message {
        Message {
            account_id: "work".into(),
            id: id.into(),
            thread_id: "quote".into(),
            from: "maya@paper.example".into(),
            sender_name: "Maya Patel".into(),
            to: vec!["alex@northwind.example".into()],
            subject: "Re: Print quote".into(),
            body: body.into(),
            at: NOW + 1,
            folder: "inbox".into(),
            revision: "1".into(),
            ..Default::default()
        }
    }

    fn saved(state: &State) -> Vec<Draft> {
        state.store.mailbox("work").unwrap().drafts().unwrap()
    }

    #[test]
    fn a_reviewed_suggestion_changes_only_the_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        let proposal = suggest(&mut state, &draft, HOLD).unwrap();
        let line = "Could you please hold the corrected quote of USD 650 through Friday?";
        assert_eq!(proposal["text"], format!("{line}{SIGNED}"));
        assert_eq!(proposal["message"], line);
        assert_eq!(proposal["sourceIds"], json!(["q2"]));
        assert_eq!(proposal["revision"], 0);
        assert_eq!(proposal["expiresAt"], NOW + 900);
        assert!(saved(&state).is_empty());

        // Edits made during the review were never saved and must survive.
        draft.subject = "Unsaved subject".into();
        draft.attachments = vec![Attachment {
            name: "plan.txt".into(),
            mime: "text/plain".into(),
            data: "cGxhbg==".into(),
        }];
        draft.send_at = Some(NOW + 5000);
        draft.remind_at = Some(NOW + 9000);
        draft.revision = 3;
        let updated = apply(&mut state, NOW + 1, &proposal["proposalId"], &draft).unwrap();
        let expected = Draft {
            body: format!("{line}{SIGNED}"),
            revision: 4,
            ..draft.clone()
        };
        assert_eq!(updated, expected);
        assert_eq!(saved(&state), [expected]);
        let outbox = state.store.mailbox("work").unwrap().outbox().unwrap();
        assert!(outbox.is_empty());
        // A proposal can be used once.
        assert_eq!(
            apply(&mut state, NOW + 2, &proposal["proposalId"], &updated),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn accepting_a_suggestion_requires_the_last_acknowledged_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut mine = compose(&state, "work", "quote");
        mine.revision = 1;
        let mailbox = state.store.mailbox("work").unwrap();
        mailbox.save(&mine, NOW).unwrap();
        let mut theirs = mine.clone();
        mine.revision = 18;
        mine.body = "Would Tuesday work?".into();
        let id = suggest(&mut state, &mine, "").unwrap()["proposalId"].clone();
        theirs.revision = 2;
        theirs.body = "Please keep my new text".into();
        state
            .store
            .mailbox("work")
            .unwrap()
            .save(&theirs, NOW)
            .unwrap();
        let stale = json!({"op":"applySuggestion","accountId":"work","proposalId":id,
            "draft":mine, "expectedRevision":1});
        assert_eq!(apply(&mut state, NOW, &id, &mine), Err(Error::Conflict));
        assert!(matches!(
            at(&mut state, NOW, stale),
            Err(Error::Store(spoke_store::Error::Conflict))
        ));
        let m = state.store.mailbox("work").unwrap();
        assert_eq!(m.draft(&mine.id).unwrap(), Some(theirs));
        assert!(Proposals::load(m).unwrap().open.iter().any(|p| p.id == id));
    }

    #[test]
    fn a_suggestion_needs_only_file_presence_to_review_an_attachment_reference() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        draft.body = "Can you review the attached plan?".into();
        let check = |state: &mut State, has_files| {
            run(
                state,
                json!({
                    "op":"suggest", "accountId":"work", "threadId":"quote", "instruction":"formal",
                    "draft":draft, "hasAttachments":has_files
                }),
            )
        };
        let missing = check(&mut state, false);
        let attached = check(&mut state, true);
        assert!(missing["message"].as_str().unwrap().contains("attached"));
        assert_eq!(missing["message"], attached["message"]);
        assert_eq!(missing["warnings"][0]["kind"], "attachment");
        assert_eq!(attached["warnings"], json!([]));
        assert!(saved(&state).is_empty());
    }

    #[test]
    fn edited_suggestion_warnings_use_the_cited_correction_and_do_not_consume_the_offer() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let draft = compose(&state, "work", "quote");
        let proposal = suggest(&mut state, &draft, "").unwrap();
        let id = &proposal["proposalId"];
        assert_eq!(proposal["warnings"], json!([]));
        let request = |text: &str| {
            json!({
                "op":"suggestionWarnings", "accountId":"work", "proposalId":id,
                "draft":draft, "editedBody":text
            })
        };
        let bad = run(&mut state, request("Is EUR 650 or USD 800 due on Monday?"));
        for text in ["EUR 650", "USD 800", "Monday"] {
            assert!(
                bad.as_array().unwrap().iter().any(|w| w["text"] == text),
                "{bad}"
            );
        }
        assert_eq!(
            run(&mut state, request("Is USD 650 due on Friday?")),
            json!([])
        );
        assert!(saved(&state).is_empty());
        assert_eq!(
            at(&mut state, NOW, request(&"x".repeat(16_385))),
            Err(Error::Invalid)
        );
        let mut wrong = request("USD 650");
        wrong["draft"]["accountId"] = json!("personal");
        assert_eq!(at(&mut state, NOW, wrong), Err(Error::WrongAccount));
        assert!(at(&mut state, NOW + 901, request("USD 650")).is_err());
        deliver(&mut state, vendor("q3", "The estimate has changed."));
        assert_eq!(
            at(&mut state, NOW + 1, request("USD 650")),
            Err(Error::Conflict)
        );
        assert!(saved(&state).is_empty());
    }

    #[test]
    fn an_edited_reply_cannot_reuse_the_old_price_from_the_correction_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut offer = state.store.mailbox("work").unwrap().message("q2").unwrap();
        offer.body = "Updated quote: USD 650 (was USD 800).".into();
        deliver(&mut state, offer);
        let draft = compose(&state, "work", "quote");
        let proposal = suggest(
            &mut state,
            &draft,
            "Reply asking whether they can hold the corrected quote through Friday.",
        )
        .unwrap();
        assert_eq!(proposal["sourceIds"], json!(["q2"]));
        assert!(proposal["message"].as_str().unwrap().contains("USD 650"));
        let edit = |text: &str| {
            json!({
                "op":"suggestionWarnings", "accountId":"work", "proposalId":proposal["proposalId"],
                "draft":draft, "editedBody":text
            })
        };
        assert_eq!(
            run(&mut state, edit("Can you hold USD 800?")),
            json!([{"kind":"amount", "text":"USD 800"}])
        );
        assert_eq!(run(&mut state, edit("Can you hold USD 650?")), json!([]));
        assert!(saved(&state).is_empty());
    }

    #[test]
    fn edited_text_keeps_one_signature() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        for edited in [
            "Can you hold it?".to_owned(),
            format!("Can you hold it?{SIGNED}"),
        ] {
            let draft = compose(&state, "work", "quote");
            let id = suggest(&mut state, &draft, "").unwrap()["proposalId"].clone();
            let request = |body: &str| {
                json!({"op":"applySuggestion","accountId":"work","proposalId":id,
                    "draft":draft,"editedBody":body})
            };
            assert_eq!(at(&mut state, NOW, request(" \n")), Err(Error::Invalid));
            let updated = run(&mut state, request(&edited));
            assert_eq!(updated["body"], format!("Can you hold it?{SIGNED}"));
        }
    }

    #[test]
    fn stale_expired_or_foreign_proposals_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let draft = compose(&state, "work", "quote");
        let id = suggest(&mut state, &draft, HOLD).unwrap()["proposalId"].clone();
        assert_eq!(
            apply(&mut state, NOW + 900, &id, &draft),
            Err(Error::Conflict)
        );
        let typed = Draft {
            body: format!("Typed during the review.{SIGNED}"),
            revision: 1,
            ..draft.clone()
        };
        assert_eq!(apply(&mut state, NOW, &id, &typed), Err(Error::Conflict));
        let copied = Draft {
            cc: "boss@northwind.example".into(),
            ..draft.clone()
        };
        assert_eq!(apply(&mut state, NOW, &id, &copied), Err(Error::Conflict));

        // The other mailbox cannot see, use or cancel it.
        let other = compose(&state, "personal", "renewal");
        assert_eq!(apply(&mut state, NOW, &id, &other), Err(Error::Unavailable));
        for op in ["applySuggestion", "cancelSuggestion"] {
            let input = json!({"op":op,"accountId":"personal","proposalId":id,"draft":draft});
            assert!(at(&mut state, NOW, input).is_err());
        }
        let moved = Draft {
            account_id: "personal".into(),
            ..draft.clone()
        };
        assert!(apply(&mut state, NOW, &id, &moved).is_err());

        // The same reply in another composer window is a different draft.
        let twin = compose(&state, "work", "quote");
        assert_eq!(apply(&mut state, NOW, &id, &twin), Err(Error::Conflict));

        deliver(&mut state, vendor("q3", "That offer no longer stands."));
        assert_eq!(
            apply(&mut state, NOW + 2, &id, &draft),
            Err(Error::Conflict)
        );
        assert!(saved(&state).is_empty());
        let again = suggest(&mut state, &draft, HOLD).unwrap();
        assert_eq!(
            again["message"],
            "Could you please hold the corrected quote through Friday?"
        );
        assert_eq!(again["sourceIds"], json!([]));
    }

    #[test]
    fn a_check_reports_what_applying_would_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        draft.revision = 1;
        draft.attachments = vec![Attachment {
            name: "plan.txt".into(),
            mime: "text/plain".into(),
            data: "cGxhbg==".into(),
        }];
        let m = state.store.mailbox("work").unwrap();
        m.save(&draft, NOW).unwrap();
        let id = suggest(&mut state, &draft, HOLD).unwrap()["proposalId"].clone();
        let check = |state: &mut State, clock, account: &str, draft: &Draft| {
            let input = json!({"op":"checkSuggestion","accountId":account,
                "proposalId":id,"draft":draft});
            at(state, clock, input)
        };
        let stored = |state: &State| {
            let m = state.store.mailbox("work").unwrap();
            m.get::<Value>(PROPOSALS).unwrap()
        };
        let before = stored(&state);
        // It can be repeated, and a copy without files is enough to check.
        let light = Draft {
            attachments: vec![],
            ..draft.clone()
        };
        for copy in [&draft, &light, &draft] {
            assert_eq!(check(&mut state, NOW + 1, "work", copy), Ok(Value::Null));
        }
        let typed = Draft {
            body: "Typed during the check".into(),
            revision: 2,
            ..draft.clone()
        };
        let unsaved = Draft {
            body: "Typed during the check".into(),
            ..draft.clone()
        };
        for copy in [&typed, &unsaved] {
            let result = check(&mut state, NOW + 1, "work", copy);
            assert_eq!(result, Err(Error::Conflict));
        }
        let late = check(&mut state, NOW + 900, "work", &draft);
        assert_eq!(late, Err(Error::Conflict));
        assert!(check(&mut state, NOW + 1, "personal", &draft).is_err());
        assert_eq!(stored(&state), before);
        assert_eq!(saved(&state), [draft.clone()]);

        // New mail and withdrawn consent both end it.
        deliver(&mut state, vendor("q3", "One more thing."));
        let stale = check(&mut state, NOW + 2, "work", &draft);
        assert_eq!(stale, Err(Error::Conflict));
        run(
            &mut state,
            json!({"op":"setLocalAI","accountId":"work","enabled":false}),
        );
        let denied = check(&mut state, NOW + 2, "work", &draft);
        assert_eq!(denied, Err(Error::Denied));
        assert_eq!(saved(&state), [draft]);
    }

    #[test]
    fn same_revision_cannot_undo_a_saved_subject_or_schedule() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        draft.revision = 1;
        draft.send_at = Some(NOW + 3600);
        draft.remind_at = Some(NOW + 7200);
        state
            .store
            .mailbox("work")
            .unwrap()
            .save(&draft, NOW)
            .unwrap();
        let id = suggest(&mut state, &draft, HOLD).unwrap()["proposalId"].clone();
        for stale in [
            Draft {
                subject: String::new(),
                ..draft.clone()
            },
            Draft {
                send_at: None,
                ..draft.clone()
            },
            Draft {
                remind_at: None,
                ..draft.clone()
            },
        ] {
            assert_eq!(apply(&mut state, NOW, &id, &stale), Err(Error::Conflict));
        }
        assert_eq!(saved(&state), [draft.clone()]);
        apply(&mut state, NOW, &id, &draft).unwrap();
    }

    #[test]
    fn an_unsaved_edit_cannot_empty_an_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        draft.revision = 1;
        draft.attachments.push(Attachment {
            name: "plan.txt".into(),
            mime: "text/plain".into(),
            data: "cGxhbg==".into(),
        });
        state
            .store
            .mailbox("work")
            .unwrap()
            .save(&draft, NOW)
            .unwrap();
        let mut edited = draft.clone();
        edited.revision += 1;
        edited.attachments[0].data.clear();
        let id = suggest(&mut state, &edited, HOLD).unwrap()["proposalId"].clone();
        let accept = |state: &mut State, draft: &Draft| {
            at(
                state,
                NOW,
                json!({"op":"applySuggestion","accountId":"work",
                "proposalId":id,"draft":draft,"expectedRevision":1}),
            )
        };
        assert_eq!(accept(&mut state, &edited), Err(Error::Conflict));
        assert_eq!(saved(&state), [draft]);
        edited.attachments.clear();
        assert_eq!(
            accept(&mut state, &edited).unwrap()["attachments"],
            json!([])
        );
    }

    #[test]
    fn background_review_requires_the_message_this_composer_answers() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 2, json!([])).unwrap();
        let older = compose(&state, "work", "quote");
        deliver(
            &mut state,
            Message {
                unread: true,
                ..vendor("q3", "Can you confirm the delivery date?")
            },
        );
        let current = compose(&state, "work", "quote");
        assert_eq!(older.to, current.to);
        let offer = run(
            &mut state,
            json!({"op":"predraft","accountId":"work","threadId":"quote"}),
        );
        let id = &offer["proposalId"];
        assert_eq!(apply(&mut state, NOW, id, &older), Err(Error::Conflict));
        assert!(saved(&state).is_empty());
        apply(&mut state, NOW, id, &current).unwrap();
    }

    #[test]
    fn background_review_stops_when_another_window_has_written_a_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 2, json!([])).unwrap();
        let proposal = run(
            &mut state,
            json!({"op":"predraft","accountId":"work","threadId":"launch"}),
        );
        let draft = compose(&state, "work", "launch");
        let mut started = compose(&state, "work", "launch");
        started.body = "I can make Tuesday.".into();
        started.revision = 1;
        state
            .store
            .mailbox("work")
            .unwrap()
            .save(&started, NOW)
            .unwrap();
        assert_eq!(
            apply(&mut state, NOW, &proposal["proposalId"], &draft),
            Err(Error::Conflict)
        );
        assert_eq!(saved(&state), [started]);
    }

    #[test]
    fn disabled_or_foreign_settings_cannot_expose_profiles_or_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let profile = learn_greeting(&mut state);
        let m = state.store.mailbox("personal").unwrap();
        m.set(STYLES, &[profile]).unwrap();
        let get = json!({"op":"getStyle","accountId":"personal"});
        assert_eq!(run(&mut state, get.clone()), Value::Null);
        let m = state.store.mailbox("personal").unwrap();
        let mut foreign = require(state.store.mailbox("work").unwrap()).unwrap();
        foreign
            .predraft
            .excluded_senders
            .push("private.example".into());
        m.set("assistant", &foreign).unwrap();
        assert!(!enabled(m).unwrap());
        let settings = run(&mut state, json!({"op":"getAI","accountId":"personal"}));
        assert_eq!(settings, json!(Settings::new("personal")));
        let m = state.store.mailbox("personal").unwrap();
        m.set("assistant", &Settings::new("personal")).unwrap();
        m.set(
            STYLES,
            &[
                json!({"accountId":"personal","recipient":"friend@example.test",
            "greeting":"hi","paragraphBreak":false,"examples":[]}),
            ],
        )
        .unwrap();
        assert_eq!(run(&mut state, get), Value::Null);
    }

    #[test]
    fn saved_work_wins_over_an_older_or_incomplete_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let mut draft = compose(&state, "work", "quote");
        draft.revision = 1;
        draft.attachments = vec![Attachment {
            name: "plan.txt".into(),
            mime: "text/plain".into(),
            data: "cGxhbg==".into(),
        }];
        let store = |state: &State, d: &Draft| {
            state.store.mailbox("work").unwrap().save(d, NOW).unwrap();
        };
        store(&state, &draft);
        // Clients ask without attachments, and must not apply that copy.
        let light = Draft {
            attachments: vec![],
            ..draft.clone()
        };
        let id = suggest(&mut state, &light, HOLD).unwrap()["proposalId"].clone();
        assert_eq!(apply(&mut state, NOW, &id, &light), Err(Error::Conflict));
        assert_eq!(saved(&state), [draft.clone()]);
        let newer = Draft {
            subject: "Edited elsewhere".into(),
            revision: 2,
            ..draft.clone()
        };
        store(&state, &newer);
        assert_eq!(apply(&mut state, NOW, &id, &draft), Err(Error::Conflict));
        assert_eq!(saved(&state).as_slice(), std::slice::from_ref(&newer));
        let updated = apply(&mut state, NOW, &id, &newer).unwrap();
        assert_eq!(updated.revision, 3);
        assert_eq!(updated.attachments, draft.attachments);
        assert_eq!(updated.subject, "Edited elsewhere");
    }

    #[test]
    fn proposals_survive_a_restart_and_end_when_dismissed_or_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let draft = compose(&state, "work", "quote");
        let first = suggest(&mut state, &draft, HOLD).unwrap()["proposalId"].clone();
        let second = suggest(&mut state, &draft, "").unwrap()["proposalId"].clone();
        let third = suggest(&mut state, &draft, "").unwrap()["proposalId"].clone();
        assert!(first != second && second != third);
        drop(state);
        let mut state = open(&dir);
        let cancel = json!({"op":"cancelSuggestion","accountId":"work","proposalId":first});
        assert_eq!(run(&mut state, cancel.clone()), Value::Null);
        assert_eq!(at(&mut state, NOW, cancel), Err(Error::Unavailable));
        assert_eq!(
            apply(&mut state, NOW, &first, &draft),
            Err(Error::Unavailable)
        );
        let updated = apply(&mut state, NOW, &second, &draft).unwrap();
        assert!(updated.body.ends_with(SIGNED));
        // The remaining suggestion was for text that is now replaced.
        assert_eq!(
            apply(&mut state, NOW, &third, &updated),
            Err(Error::Unavailable)
        );

        let id = suggest(&mut state, &updated, "Shorten").unwrap()["proposalId"].clone();
        for on in [false, true] {
            run(
                &mut state,
                json!({"op":"setLocalAI","accountId":"work","enabled":on}),
            );
            assert!(apply(&mut state, NOW, &id, &updated).is_err());
        }
        assert_eq!(saved(&state), [updated]);
    }

    #[test]
    fn only_supported_instructions_produce_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let draft = compose(&state, "work", "quote");
        for instruction in [
            "Tell them our ceiling is USD 1,200",
            "Reply that we decline",
            "Accept the quote",
            "Do not quote a price",
            "Hold the quote and accept it",
            "Translate to French",
        ] {
            assert_eq!(
                suggest(&mut state, &draft, instruction),
                Err(Error::Unavailable),
                "{instruction}"
            );
        }
        let offer = "Thanks for the USD 650 quote. What time on Friday do you need a decision?";
        for instruction in ["", "Short reply", "Draft a response"] {
            let proposal = suggest(&mut state, &draft, instruction).unwrap();
            assert_eq!(proposal["message"], offer, "{instruction}");
            assert_eq!(proposal["sourceIds"], json!(["q2"]));
        }
        assert_eq!(
            suggest(&mut state, &draft, "Shorten"),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn styles_stay_with_their_recipient_and_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        for (id, to, body) in [
            ("s1", "maya@paper.example", "Hey Maya,\n\nThanks."),
            ("s2", "maya@paper.example", "Hey Maya,\n\nSounds good."),
            ("s3", "june@field.example", "Hello June,\n\nThanks."),
        ] {
            deliver(
                &mut state,
                Message {
                    from: "alex@northwind.example".into(),
                    to: vec![to.into()],
                    thread_id: id.into(),
                    folder: "sent".into(),
                    ..vendor(id, body)
                },
            );
        }
        let learn = |ids: Value, person: Value, consent: bool| {
            json!({"op":"style","accountId":"work","messageIds":ids,"recipient":person,
                "consent":consent})
        };
        let get = json!({"op":"getStyle","accountId":"work"});
        assert_eq!(run(&mut state, get.clone()), Value::Null);
        let draft = compose(&state, "work", "quote");
        let text = |state: &mut State, d: &Draft| {
            let found = suggest(state, d, "").unwrap()["message"].clone();
            found.as_str().unwrap().to_owned()
        };
        let unstyled = text(&mut state, &draft);
        let refused = learn(json!(["s1"]), Value::Null, false);
        assert_eq!(at(&mut state, NOW, refused), Err(Error::Denied));
        run(&mut state, learn(json!(["s3"]), Value::Null, true));
        let maya = run(
            &mut state,
            learn(json!(["s1", "s2"]), json!("maya@paper.example"), true),
        );
        let all = run(&mut state, get.clone());
        assert_eq!(all["recipient"], "maya@paper.example");
        assert_eq!(all["profiles"].as_array().unwrap().len(), 2);

        // Maya's greeting is for Maya alone. Everyone else gets the general one.
        assert!(text(&mut state, &draft).starts_with("Hey,\n\n"));
        let copied = Draft {
            cc: "june@field.example".into(),
            ..draft.clone()
        };
        let shared = text(&mut state, &copied);
        assert!(shared.starts_with("Hello,\n\n") && !shared.contains("USD"));
        let other = compose(&state, "work", "launch");
        assert!(text(&mut state, &other).starts_with("Hello,\n\n"));
        let personal = compose(&state, "personal", "renewal");
        assert!(!text(&mut state, &personal).starts_with("He"));

        // Only the greeting and spacing of a saved profile can be edited.
        let mut edit = maya.clone();
        edit["greeting"] = json!("hi");
        edit["examples"] = json!([]);
        let request = |profile: &Value, account: &str| json!({"op":"editStyle","accountId":account,"profile":profile});
        let edited = run(&mut state, request(&edit, "work"));
        assert_eq!(edited["greeting"], "hi");
        assert_eq!(edited["examples"], maya["examples"]);
        assert!(text(&mut state, &draft).starts_with("Hi,"));
        assert_eq!(
            at(&mut state, NOW, request(&edit, "personal")),
            Err(Error::WrongAccount)
        );
        edit["recipient"] = json!("stranger@field.example");
        assert_eq!(
            at(&mut state, NOW, request(&edit, "work")),
            Err(Error::Unavailable)
        );
        run(&mut state, json!({"op":"clearStyle","accountId":"work"}));
        assert_eq!(run(&mut state, get), Value::Null);
        assert_eq!(text(&mut state, &draft), unstyled);
    }

    fn opt_in(state: &mut State, paused: bool, limit: u32, excluded: Value) -> Result<Value> {
        at(
            state,
            NOW,
            json!({"op":"setPredraft","accountId":"work","enabled":true,"paused":paused,
                "dailyLimit":limit,"excludedSenders":excluded}),
        )
    }

    fn learn_greeting(state: &mut State) -> Value {
        deliver(
            state,
            Message {
                from: "alex@northwind.example".into(),
                to: vec!["june@field.example".into()],
                thread_id: "greeting".into(),
                folder: "sent".into(),
                ..vendor("greeting", "Hello June,\n\nThanks.")
            },
        );
        run(
            state,
            json!({"op":"style","accountId":"work","messageIds":["greeting"],
                "recipient":null,"consent":true}),
        )
    }

    #[test]
    fn style_changes_replace_waiting_text_and_keep_dismissals_and_usage() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 3, json!(["elsewhere.example"])).unwrap();
        let ask = |thread: &str| json!({"op":"predraft","accountId":"work","threadId":thread});
        deliver(
            &mut state,
            Message {
                thread_id: "ignored".into(),
                at: NOW - 1,
                unread: true,
                ..vendor("ignored", "Can you confirm the date?")
            },
        );
        let ignored = run(&mut state, ask("ignored"));
        run(
            &mut state,
            json!({"op":"cancelSuggestion","accountId":"work","proposalId":ignored["proposalId"]}),
        );
        let other = compose(&state, "personal", "renewal");
        let personal = suggest(&mut state, &other, "").unwrap();
        let draft = compose(&state, "work", "quote");
        let mut waiting = run(&mut state, ask("launch"));
        let original = waiting["message"].clone();
        let stored = |state: &State| {
            let m = state.store.mailbox("work").unwrap();
            m.get::<Value>("assistant").unwrap().unwrap()
        };
        // Two messages have counted towards the limit. Further preparations
        // must leave that last slot free. At the cap even retries are paused.
        let before = stored(&state);
        assert_eq!(before["predraft"]["used"], 2);
        let mut profile = Value::Null;
        for change in ["style", "editStyle", "clearStyle"] {
            let manual = suggest(&mut state, &draft, HOLD).unwrap();
            match change {
                "style" => profile = learn_greeting(&mut state),
                "editStyle" => {
                    profile["greeting"] = json!("hi");
                    run(
                        &mut state,
                        json!({"op":change,"accountId":"work","profile":profile}),
                    );
                }
                _ => {
                    run(&mut state, json!({"op":change,"accountId":"work"}));
                }
            }
            assert_eq!(
                apply(&mut state, NOW, &manual["proposalId"], &draft),
                Err(Error::Unavailable)
            );
            assert_eq!(at(&mut state, NOW, ask("ignored")), Err(Error::Unavailable));
            let next = run(&mut state, ask("launch"));
            assert_ne!(next["proposalId"], waiting["proposalId"]);
            assert_ne!(next["message"], waiting["message"]);
            assert_eq!(stored(&state), before);
            waiting = next;
        }
        assert_eq!(waiting["message"], original);
        let toggle = |on: bool| json!({"op":"setLocalAI","accountId":"work","enabled":on});
        run(&mut state, toggle(true));
        assert_eq!(run(&mut state, ask("launch")), waiting);
        run(&mut state, toggle(false));
        run(&mut state, toggle(true));
        opt_in(&mut state, false, 3, json!(["elsewhere.example"])).unwrap();
        assert_eq!(at(&mut state, NOW, ask("ignored")), Err(Error::Unavailable));
        assert_eq!(stored(&state), before);
        deliver(
            &mut state,
            Message {
                thread_id: "third".into(),
                unread: true,
                ..vendor("third", "Can you confirm part three?")
            },
        );
        run(&mut state, ask("third"));
        run(&mut state, json!({"op":"clearStyle","accountId":"work"}));
        assert_eq!(at(&mut state, NOW, ask("launch")), Err(Error::RateLimited));
        run(
            &mut state,
            json!({"op":"checkSuggestion","accountId":"personal",
                "proposalId":personal["proposalId"],"draft":other}),
        );
    }

    #[test]
    fn cleanup_failure_leaves_assistance_off_and_retries_before_enable() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 1, json!([])).unwrap();
        let profile = learn_greeting(&mut state);
        let ask = json!({"op":"predraft","accountId":"work","threadId":"launch"});
        run(&mut state, ask.clone());
        let m = state.store.mailbox("work").unwrap();
        let pending = m.get::<Value>(PROPOSALS).unwrap().unwrap();
        let mut broken = pending.clone();
        broken["closed"] = json!(false);
        m.set(PROPOSALS, &broken).unwrap();
        let toggle = |enabled| Request::SetLocalAi {
            account_id: "work".into(),
            enabled,
        };
        assert!(execute(&mut state, toggle(false), NOW).is_err());
        drop(state);
        let mut state = open(&dir);
        let s = settings(state.store.mailbox("work").unwrap()).unwrap();
        assert!(s.route == Route::Disabled && !s.predraft.enabled);
        assert_eq!(at(&mut state, NOW, ask.clone()), Err(Error::Denied));
        let m = state.store.mailbox("work").unwrap();
        assert!(m.get::<Value>(STYLES).unwrap().is_none());
        assert!(m.get::<Value>(PROPOSALS).unwrap().is_none());

        // Simulate interruption just after committing both permissions off.
        m.set(STYLES, &[profile]).unwrap();
        m.set(PROPOSALS, &pending).unwrap();
        execute(&mut state, toggle(true), NOW).unwrap();
        let m = state.store.mailbox("work").unwrap();
        assert!(m.get::<Value>(STYLES).unwrap().is_none());
        assert!(m.get::<Value>(PROPOSALS).unwrap().is_none());
        assert!(!require(m).unwrap().predraft.enabled);
        assert_eq!(at(&mut state, NOW, ask), Err(Error::Unavailable));
    }

    #[test]
    fn reading_a_prepared_question_preserves_its_cited_amount() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 1, json!([])).unwrap();
        let mut question = Message {
            unread: true,
            ..vendor("q3", "Can you confirm the new quote of USD 625?")
        };
        deliver(&mut state, question.clone());
        let ask = json!({"op":"predraft","accountId":"work","threadId":"quote"});
        let first = run(&mut state, ask.clone());
        assert_eq!(first["sourceIds"], json!(["q3"]));
        question.unread = false;
        question.revision = "read".into();
        deliver(&mut state, question);
        let again = run(&mut state, ask);
        assert_eq!(again, first);
        let draft = compose(&state, "work", "quote");
        let warnings = run(
            &mut state,
            json!({"op":"suggestionWarnings","accountId":"work",
            "proposalId":first["proposalId"],"draft":draft,"editedBody":"Can you hold USD 625?"}),
        );
        assert_eq!(warnings, json!([]));
        apply(&mut state, NOW, &first["proposalId"], &draft).unwrap();
    }

    #[test]
    fn a_predraft_is_charged_once_and_not_offered_after_dismissal() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let ask = json!({"op":"predraft","accountId":"work","threadId":"launch"});
        assert_eq!(at(&mut state, NOW, ask.clone()), Err(Error::Unavailable));
        assert_eq!(
            opt_in(&mut state, false, 1, json!(["not an entry"])),
            Err(Error::Invalid)
        );
        opt_in(&mut state, true, 1, json!([])).unwrap();
        assert_eq!(at(&mut state, NOW, ask.clone()), Err(Error::Unavailable));
        opt_in(&mut state, false, 0, json!([])).unwrap();
        assert_eq!(at(&mut state, NOW, ask.clone()), Err(Error::RateLimited));

        opt_in(&mut state, false, 1, json!([" ", "elsewhere.example"])).unwrap();
        let first = run(&mut state, ask.clone());
        assert!(first["text"].as_str().unwrap().ends_with(SIGNED));
        // Asking again returns the same proposal, even at the limit.
        assert_eq!(at(&mut state, NOW + 5, ask.clone()).unwrap(), first);
        assert!(saved(&state).is_empty());

        // It fits the reply that is opened later, but not a started one.
        let draft = compose(&state, "work", "launch");
        let started = Draft {
            body: format!("My own words{SIGNED}"),
            ..draft.clone()
        };
        assert!(apply(&mut state, NOW, &first["proposalId"], &started).is_err());
        opt_in(&mut state, true, 1, json!([])).unwrap();
        assert!(apply(&mut state, NOW, &first["proposalId"], &draft).is_err());
        opt_in(&mut state, false, 1, json!([])).unwrap();
        let updated = apply(&mut state, NOW + 9, &first["proposalId"], &draft).unwrap();
        assert_eq!(json!(updated.body), first["text"]);
        opt_in(&mut state, false, 5, json!([])).unwrap();
        assert_eq!(at(&mut state, NOW, ask.clone()), Err(Error::Unavailable));

        // A new question in the thread is new work.
        let mail = Message {
            thread_id: "launch".into(),
            unread: true,
            ..vendor("w9", "Could you also confirm the venue?")
        };
        deliver(&mut state, mail);
        assert_eq!(
            at(&mut state, NOW + 2, ask.clone()),
            Err(Error::Unavailable)
        );
        let m = state.store.mailbox_mut("work").unwrap();
        m.discard(&updated.id).unwrap();
        let next = at(&mut state, NOW + 2, ask.clone()).unwrap();
        assert_ne!(next["proposalId"], first["proposalId"]);
        let cancel = json!({"op":"cancelSuggestion","accountId":"work",
            "proposalId":next["proposalId"]});
        run(&mut state, cancel);
        assert_eq!(at(&mut state, NOW + 3, ask), Err(Error::Unavailable));
    }

    #[test]
    fn an_expired_predraft_is_prepared_again_without_a_second_charge() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        opt_in(&mut state, false, 2, json!([])).unwrap();
        let ask = |thread: &str| json!({"op":"predraft","accountId":"work","threadId":thread});
        let first = run(&mut state, ask("launch"));
        let again = at(&mut state, NOW + 1000, ask("launch")).unwrap();
        assert_ne!(first["proposalId"], again["proposalId"]);
        // Turning assistance off and on does not reset the count.
        for on in [false, true] {
            let toggle = json!({"op":"setLocalAI","accountId":"work","enabled":on});
            run(&mut state, toggle);
        }
        opt_in(&mut state, false, 2, json!([])).unwrap();
        let mail = |id: &str| Message {
            thread_id: id.into(),
            unread: true,
            ..vendor(id, "Can you confirm the date?")
        };
        deliver(&mut state, mail("n1"));
        deliver(&mut state, mail("n2"));
        at(&mut state, NOW + 1001, ask("n1")).unwrap();
        assert_eq!(
            at(&mut state, NOW + 1002, ask("n2")),
            Err(Error::RateLimited)
        );
    }

    #[test]
    fn summaries_use_the_messages_that_were_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        let reader = |state: &mut State| {
            let thread = serde_json::to_value(
                state
                    .store
                    .mailbox("work")
                    .unwrap()
                    .reader_thread("quote")
                    .unwrap(),
            )
            .unwrap();
            thread.as_array().unwrap().iter()
                .map(|m| json!({"id":m["id"], "revision":m["revision"], "contentVersion":m["contentVersion"]}))
                .collect::<Vec<_>>()
        };
        let visible = reader(&mut state);
        let ask = |messages: &[Value]| json!({"op":"summary","accountId":"work","threadId":"quote","messages":messages});
        let summary = run(&mut state, ask(&visible));
        assert!(summary["text"].as_str().unwrap().contains("650"));
        assert_eq!(at(&mut state, NOW, ask(&[])), Err(Error::Conflict));
        assert_eq!(
            at(&mut state, NOW, ask(&visible[1..])),
            Err(Error::Conflict)
        );
        for (field, replacement) in [
            ("bodyMissing", json!(true)),
            ("contentVersion", Value::Null),
            ("contentVersion", json!("stale")),
            ("revision", json!("old")),
            ("id", json!("other")),
        ] {
            let mut stale = visible.clone();
            stale[0][field] = replacement;
            assert_eq!(at(&mut state, NOW, ask(&stale)), Err(Error::Conflict));
        }
        // A provider can update a cached body without changing its revision.
        let mut changed = state
            .store
            .mailbox("work")
            .unwrap()
            .thread("quote")
            .unwrap()
            .into_iter()
            .find(|m| m.id == "q2")
            .unwrap();
        changed.body = "Correction: USD 625.".into();
        deliver(&mut state, changed);
        assert_eq!(at(&mut state, NOW, ask(&visible)), Err(Error::Conflict));
        let visible = reader(&mut state);
        assert!(
            run(&mut state, ask(&visible))["text"]
                .as_str()
                .unwrap()
                .contains("625")
        );
        deliver(&mut state, vendor("update", "The time has changed."));
        assert_eq!(at(&mut state, NOW, ask(&visible)), Err(Error::Conflict));
    }

    #[test]
    fn summaries_name_the_sender_of_each_fact() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = ready(&dir);
        deliver(
            &mut state,
            Message {
                from: "alex@northwind.example".into(),
                to: vec!["june@northwind.example".into()],
                folder: "sent".into(),
                ..vendor("own", "Our budget is USD 500.")
            },
        );
        let summary = run(
            &mut state,
            json!({"op":"summary","accountId":"work","threadId":"quote"}),
        );
        let text = summary["text"].as_str().unwrap();
        let blocks: Vec<_> = text.split("\n\n").collect();
        assert_eq!(
            blocks[0],
            "You (alex@northwind.example)\n- Our budget is USD 500."
        );
        assert!(blocks[1].starts_with("Maya Patel (maya@paper.example)\n- "));
        assert!(blocks[1].contains("USD 650") && !text.contains("800"));
        let sources = summary["sourceIds"].as_array().unwrap();
        assert_eq!(sources.len(), blocks.len());
        assert_eq!(sources[..2], [json!("own"), json!("q2")]);
        assert_eq!(summary["revision"], 0);
        assert!(summary["classification"]["category"].is_string());

        // The amount from our own message never reaches the vendor.
        let draft = compose(&state, "work", "quote");
        let maya = Draft {
            to: "maya@paper.example".into(),
            ..draft
        };
        let proposal = suggest(&mut state, &maya, HOLD).unwrap();
        assert!(!proposal["text"].as_str().unwrap().contains("USD"));
    }
}
