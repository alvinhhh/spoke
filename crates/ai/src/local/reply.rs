//! Fixed wording. Only a verified amount and phrases from closed lists can
//! appear in a new reply.
use super::instruction::Command;
use super::text::{plain, signoff, written};
use crate::Message;

/// What a reply can say without inventing anything.
pub(crate) enum Topic<'a> {
    /// The recipient's own current price and optional decision deadline.
    Offer(&'a str, Option<&'static str>),
    /// The recipient named a price, but no single one is certain.
    Price,
    Request,
    Update,
    /// The recipient did not write the latest message.
    FollowUp,
}

/// Only a complete, direct request at the end of the verified offer counts.
/// Never join fragments across a quotation or read a footer as a request.
pub(crate) fn decision_day(
    source: &Message,
    signature: &str,
    amount: &str,
) -> Option<&'static str> {
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let body = super::before_quote(source);
    let new = written(body, signature, false);
    let end = new
        .lines
        .iter()
        .position(|line| signoff(line))
        .unwrap_or(new.lines.len());
    let lines = &new.lines[..end];
    if !body
        .lines()
        .take(end)
        .map(str::trim)
        .eq(lines.iter().copied())
    {
        return None;
    }
    // A sender may close with just their first name on a separate paragraph.
    let lines = match lines {
        [rest @ .., "", name] if source.sender_name.split_whitespace().next() == Some(*name) => {
            rest
        }
        _ => lines,
    };
    let text = lines.join("\n").to_ascii_lowercase().replace('’', "'");
    let text = text.trim_end().strip_suffix(['?', '.'])?;
    let (lead, request) = text.rsplit_once('.').or_else(|| text.rsplit_once('\n'))?;
    // A different subject between the offer and the request could change
    // which decision the sender means. Allow just a note about the breakdown.
    let (_, scope) = lead.rsplit_once(&amount.to_ascii_lowercase())?;
    // The superseded amount can include cents, as in "not USD 800.00".
    if let Some(note) = scope
        .match_indices('.')
        .map(|(at, _)| &scope[at + 1..])
        .find(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
        && !matches!(
            note.trim(),
            "i've attached the updated breakdown"
                | "i've attached the breakdown"
                | "the breakdown is attached"
                | "the updated breakdown is attached"
        )
    {
        return None;
    }
    if lead.contains('?')
        || lead.split(|c: char| !c.is_alphabetic()).any(|word| {
            DAYS.iter()
                .any(|day| word.eq_ignore_ascii_case(day) || word.eq_ignore_ascii_case(&day[..3]))
        })
    {
        return None;
    }
    let request = request.split_whitespace().collect::<Vec<_>>().join(" ");
    let (ask, day) = request.rsplit_once(" by ")?;
    let direct = matches!(
        ask,
        "could you confirm whether you want to go ahead"
            | "can you confirm whether you want to go ahead"
            | "could you confirm whether you'd like to proceed"
            | "can you confirm whether you'd like to proceed"
            | "could you let me know whether you'd like to proceed"
            | "could you let us know whether you'd like to proceed"
            | "can you make a decision"
            | "could you make a decision"
            | "please confirm your decision"
            | "please let me know your decision"
            | "please let us know your decision"
    );
    DAYS.into_iter()
        .find(|name| direct && name.eq_ignore_ascii_case(day))
}

pub(crate) fn answer(topic: &Topic, another: bool) -> String {
    match (topic, another) {
        (Topic::Offer(amount, Some(day)), false) => {
            format!("Thanks for the {amount} quote. What time on {day} do you need a decision?")
        }
        (Topic::Offer(amount, Some(day)), true) => {
            format!("For the {amount} quote, when on {day} do you need my decision?")
        }
        (Topic::Offer(amount, None), false) => {
            format!("Thank you for the quote of {amount}. Could you confirm what it includes?")
        }
        (Topic::Offer(amount, None), true) => {
            format!("Could you share a breakdown of the {amount} quote?")
        }
        (Topic::Price, false) => "Could you confirm the current price and what it includes?".into(),
        (Topic::Price, true) => "Could you send me the current price with a breakdown?".into(),
        (Topic::Request, false) => {
            "Thanks for reaching out. Could you clarify what you need from me and by when?".into()
        }
        (Topic::Request, true) => "Could you clarify the next step and timing?".into(),
        (Topic::Update, false) => {
            "Thank you for the update. Is there anything else I should know?".into()
        }
        (Topic::Update, true) => "Thanks for keeping me updated.".into(),
        (Topic::FollowUp, false) => "I wanted to follow up on this. Do you have any news?".into(),
        (Topic::FollowUp, true) => "Is there any news on this?".into(),
    }
}

/// The text for a request, or None for commands that work on other text.
pub(crate) fn compose(command: &Command, amount: Option<&str>) -> Option<String> {
    Some(match command {
        Command::Hold { what, until, .. } => {
            let amount = amount.map(|a| format!(" of {a}")).unwrap_or_default();
            format!("Could you please hold the {what}{amount}{until}?")
        }
        Command::Send(item) => format!("Could you please send {item}?"),
        Command::About(topic) => format!("Could you tell me more about {topic}?"),
        _ => return None,
    })
}

pub(crate) fn shorten(text: &str) -> String {
    text.trim_start_matches("I just wanted to say that ")
        .replace("at this point in time", "now")
        .replace("in order to", "to")
        .replace("I would appreciate it if you could", "Please")
        .replace("as soon as possible", "soon")
}

/// Splits off a closing such as "Thanks,\nAlex".
fn closing(text: &str) -> (&str, &str) {
    let mut starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1));
    let last = starts.rfind(|&at| text[at..].lines().next().is_some_and(signoff));
    match last {
        Some(at) if text[at..].lines().filter(|s| !s.trim().is_empty()).count() < 5 => {
            (text[..at].trim_end(), &text[at..])
        }
        _ => (text, ""),
    }
}

pub(crate) fn expand(text: &str) -> String {
    const OFFER: &str = "Please let me know if you need any more information.";
    let (message, end) = closing(text);
    if message.is_empty() || message.ends_with(OFFER) {
        return text.to_owned();
    }
    let gap = if end.is_empty() { "" } else { "\n\n" };
    format!("{message}\n\n{OFFER}{gap}{end}")
}

/// Soften a direct request only at a sentence boundary or after a greeting.
/// Keep the request, including any condition or deadline, in the user's words.
fn polite_request(text: &str, name: Option<&str>) -> String {
    let Some(question) = text.strip_suffix('?') else {
        return text.into();
    };
    let greeting = name.filter(|name| !name.is_empty()).and_then(|name| {
        question
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(", "))
            .map(|rest| (name, rest))
    });
    let mut result = if let Some((name, rest)) = greeting {
        format!("Hello {name},\n\n{rest}")
    } else {
        question.to_owned()
    };
    let start = result.rfind(['.', '!', '?', '\n']).map_or(0, |at| at + 1);
    let request = result[start..].trim_start();
    let at = result.len() - request.len();
    if let Some(rest) = request
        .strip_prefix("Can you ")
        .or_else(|| request.strip_prefix("can you "))
        && !rest.is_empty()
    {
        let prefix = if rest.starts_with("please ") {
            "Could you "
        } else {
            "Could you please "
        };
        result.replace_range(at..at + "Can you ".len(), prefix);
    }
    result.push('?');
    result
}

/// Adds a greeting and a closing where the text and signature have none.
pub(crate) fn formal(text: &str, signature: &str, name: Option<&str>) -> String {
    let text = polite_request(text, name);
    let first = plain(text.lines().next().unwrap_or_default());
    let greeted = ["hi", "hello", "hey", "dear", "good", "greetings"]
        .contains(&first.split([' ', ',', '!']).next().unwrap_or_default());
    let closed = !closing(&text).1.is_empty()
        || signature
            .lines()
            .find(|s| !s.trim().is_empty())
            .is_some_and(signoff);
    let start = if greeted { "" } else { "Hello,\n\n" };
    let end = if closed { "" } else { "\n\nKind regards," };
    format!("{start}{text}{end}")
}

#[test]
fn corrected_offer_replies_ask_instead_of_accepting() {
    use crate::{Account, Draft, Route, Settings, Source, Task, suggest};
    use spoke_model::Provider;

    let account = Account {
        id: "work".into(),
        email: "pat@example.test".into(),
        name: "Pat".into(),
        signature: String::new(),
        aliases: vec![],
        sample: true,
        provider: Provider::Graph,
    };
    let mut settings = Settings::new(&account.id);
    settings.route = Route::Local;
    let draft = Draft {
        account_id: account.id.clone(),
        thread_id: Some("t".into()),
        to: "alex@example.test".into(),
        ..Default::default()
    };
    let old = Message {
        id: "original".into(),
        account_id: account.id.clone(),
        thread_id: "t".into(),
        from: draft.to.clone(),
        body: "Quote: USD 800.".into(),
        at: 1,
        ..Default::default()
    };
    let correction = Message {
        id: "correction".into(),
        at: 2,
        body: "Correction: the quote is USD 650, not USD 800.00.\n\
               Could you confirm whether you'd like to proceed by Friday?\n\n\
               On Monday, Alex wrote:\n> Quote: USD 800. Reply with 'I accept' by Tuesday."
            .into(),
        ..old.clone()
    };
    let thread = [correction, old];
    // The quoted original may be the only copy available in a partial thread.
    for messages in [&thread[..1], &thread[..]] {
        for (task, expected) in [
            (
                Task::Reply,
                "Thanks for the USD 650 quote. What time on Friday do you need a decision?",
            ),
            (
                Task::Regenerate,
                "For the USD 650 quote, when on Friday do you need my decision?",
            ),
        ] {
            let reply = suggest(&settings, &account, messages, &draft, task, None, 1).unwrap();
            assert_eq!(reply.sources, [Source::from(&thread[0])]);
            assert_eq!(reply.body, expected);
        }
    }
}
