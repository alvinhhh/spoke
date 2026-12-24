//! Fixed wording. The only parts that vary are an amount that passed every
//! check and phrases from the instruction tables.
use super::instruction::Command;
use super::text::{plain, signoff};

/// What a reply can say without inventing anything.
pub(crate) enum Topic<'a> {
    /// The recipient's own current price.
    Offer(&'a str),
    /// The recipient named a price, but no single one is certain.
    Price,
    Request,
    Update,
    /// The recipient did not write the latest message.
    FollowUp,
}

pub(crate) fn answer(topic: &Topic, another: bool) -> String {
    match (topic, another) {
        (Topic::Offer(amount), false) => {
            format!("Thank you for the quote of {amount}. Could you confirm what it includes?")
        }
        (Topic::Offer(amount), true) => {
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
    let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1));
    let last = starts
        .filter(|&at| text[at..].lines().next().is_some_and(signoff))
        .last();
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

/// Adds a greeting and a closing where the text and signature have none.
pub(crate) fn formal(text: &str, signature: &str) -> String {
    let first = plain(text.lines().next().unwrap_or_default());
    let greeted = ["hi", "hello", "hey", "dear", "good", "greetings"]
        .contains(&first.split([' ', ',', '!']).next().unwrap_or_default());
    let closed = !closing(text).1.is_empty()
        || signature
            .lines()
            .find(|s| !s.trim().is_empty())
            .is_some_and(signoff);
    let start = if greeted { "" } else { "Hello,\n\n" };
    let end = if closed { "" } else { "\n\nKind regards," };
    format!("{start}{text}{end}")
}
