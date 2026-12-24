//! Understands a fixed set of instructions. Every word must be recognised, so
//! a request without a template is refused instead of being pasted into mail.
use super::text::plain;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Reply,
    /// The same reply in other words.
    Another,
    Shorten,
    Expand,
    Formal,
    Hold {
        /// For example "corrected quote".
        what: String,
        /// The instruction says that an earlier price was replaced.
        corrected: bool,
        /// For example " through Friday", or empty.
        until: String,
    },
    /// Something to be sent, for example "a receipt".
    Send(String),
    /// A topic, for example "the timing".
    About(String),
}

struct Words<'a>(&'a [&'a str]);

impl Words<'_> {
    /// Takes the longest of the phrases, separated by "|", that comes next.
    fn eat(&mut self, phrases: &'static str) -> Option<&'static str> {
        let next = |p: &str| {
            p.split(' ').count() <= self.0.len() && p.split(' ').zip(self.0).all(|(a, b)| a == *b)
        };
        let found = phrases
            .split('|')
            .filter(|p| next(p))
            .max_by_key(|p| p.len())?;
        self.0 = &self.0[found.split(' ').count()..];
        Some(found)
    }

    /// Takes a name by its full form or first three letters.
    fn name(&mut self, names: &'static str) -> Option<&'static str> {
        let word = *self.0.first()?;
        let found = names.split('|').find(|name| {
            let name = name.to_ascii_lowercase();
            word == name || word == &name[..3]
        })?;
        self.0 = &self.0[1..];
        Some(found)
    }

    /// Takes a day of the month such as "31" or "31st".
    fn day(&mut self) -> Option<u32> {
        let word = *self.0.first()?;
        let digits = word.trim_end_matches(char::is_alphabetic);
        let day = digits.parse().ok().filter(|d| (1..=31).contains(d))?;
        if !matches!(&word[digits.len()..], "" | "st" | "nd" | "rd" | "th") {
            return None;
        }
        self.0 = &self.0[1..];
        Some(day)
    }
}

pub(crate) fn command(text: &str) -> Option<Command> {
    let text = plain(text).replace(',', " ");
    let text = text.trim().trim_end_matches(['.', '!', '?']);
    let all: Vec<&str> = text.split_whitespace().collect();
    let mut words = Words(&all);
    words.eat("please|can you|could you|can you please|could you please");
    [reply, change, hold, ask].iter().find_map(|parse| {
        let mut words = Words(words.0);
        parse(&mut words).filter(|_| words.0.is_empty())
    })
}

/// "Draft a response", "Short reply", "Answer this".
fn reply(w: &mut Words) -> Option<Command> {
    let another = "regenerate|try again|retry|another one|another option|another reply|\
        another suggestion|a different reply|suggest another|suggest another reply";
    if w.eat(another).is_some() {
        return Some(Command::Another);
    }
    let verb = w.eat("suggest|draft|write|compose|create|generate|prepare");
    if verb.is_some() {
        w.eat("me");
    }
    w.eat("a|an|the|my");
    w.eat("short|quick|brief|polite|simple");
    let noun = w.eat("reply|response|answer|respond");
    if noun.is_some() {
        w.eat("to|for");
        w.eat(
            "this|it|them|him|her|me|the sender|this email|this mail|this message|this thread|\
             the email|the message|the thread|the last message|the latest message",
        );
    }
    verb.or(noun).map(|_| Command::Reply)
}

/// "Shorten this", "Make it more formal", "Brief".
fn change(w: &mut Words) -> Option<Command> {
    const TEXT: &str = "it|this|the draft|my draft|this draft|the message|my message|\
        this message|the reply|my reply|this reply|the text|this text|the email|my email|this email";
    if let Some(verb) = w.eat("shorten|trim|condense|tighten|expand|lengthen|formalize|formalise") {
        w.eat(TEXT);
        return Some(match verb {
            "expand" | "lengthen" => Command::Expand,
            "formalize" | "formalise" => Command::Formal,
            _ => Command::Shorten,
        });
    }
    if w.eat("make").is_some() {
        w.eat(TEXT)?;
    }
    w.eat("a bit|a little|much");
    if w.eat("short|shorter|brief|briefer|more brief|concise|more concise")
        .is_some()
    {
        Some(Command::Shorten)
    } else if w.eat("longer|more detailed").is_some() {
        Some(Command::Expand)
    } else {
        w.eat("formal|more formal|professional|more professional")
            .map(|_| Command::Formal)
    }
}

/// "Reply asking", "Write back and ask them". The verb is required, because
/// "reply that they can hold it" grants something instead of requesting it.
fn asking(w: &mut Words) -> Option<()> {
    w.eat(
        "reply|reply and|reply to|respond|respond and|write|write back|write back and|\
         write a reply|draft a reply|draft a response",
    );
    w.eat("ask|asking|to ask|request|requesting|to request")?;
    w.eat("them|her|him|the vendor|the supplier|the sender|the printer");
    Some(())
}

/// "Reply asking whether they can hold the corrected quote through Friday".
fn hold(w: &mut Words) -> Option<Command> {
    if asking(w).is_some() {
        w.eat("whether|if|that|to");
        w.eat("they|she|he|the vendor|the supplier|the sender|the printer");
        w.eat("can|could|would|will|are able to|would be able to");
        w.eat("please");
    }
    w.eat("hold|keep|honor|honour|maintain|extend")?;
    w.eat("the|their|that|this|your");
    let how = w.eat("corrected|revised|updated|new|current|latest|quoted");
    let noun = w.eat("quote|quotation|price|pricing|offer|estimate|rate")?;
    Some(Command::Hold {
        what: how.map_or(noun.into(), |how| format!("{how} {noun}")),
        corrected: matches!(how, Some("corrected" | "revised" | "updated" | "new")),
        until: until(w)?,
    })
}

/// The deadline with a leading space, or an empty string without one.
fn until(w: &mut Words) -> Option<String> {
    let span = w.eat(
        "for a week|for another week|for two weeks|for a few days|for a few more days|for a month",
    );
    if let Some(span) = span {
        return Some(format!(" {span}"));
    }
    let limit = match w.eat("through|thru|until|till") {
        Some("through" | "thru") => "through",
        Some(_) => "until",
        None => return Some(String::new()),
    };
    if let Some(day) = w.eat("today|tomorrow|next week|next month") {
        return Some(format!(" {limit} {day}"));
    }
    if w.eat("end of|the end of").is_some() {
        let period = match w.eat("week|the week|month|the month|the year|next week|next month")? {
            "week" => "the week",
            "month" => "the month",
            period => period,
        };
        return Some(format!(" {limit} the end of {period}"));
    }
    let which = w.eat("this|next").map(|s| format!("{s} "));
    if let Some(day) = w.name("Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday") {
        return Some(format!(" {limit} {}{day}", which.unwrap_or_default()));
    }
    if which.is_some() {
        return None;
    }
    // "31 December" or "December 31"
    let early = w.day();
    let month = w.name(
        "January|February|March|April|May|June|July|August|September|October|November|December",
    )?;
    let day = early.or_else(|| w.day())?;
    Some(format!(" {limit} {month} {day}"))
}

/// "Ask for a receipt", "Ask about timing".
fn ask(w: &mut Words) -> Option<Command> {
    asking(w)?;
    if w.eat("about").is_some() {
        w.eat("the|their");
        let topic = w.eat(
            "timing|timeline|schedule|deadline|delivery|delivery date|shipping|availability|\
             price|pricing|quote|estimate|invoice|contract|agenda|lead time|payment terms|\
             next step|next steps",
        )?;
        return Some(Command::About(format!("the {topic}")));
    }
    w.eat("for|to send|to share")?;
    let article = w.eat("a|an|the|another|their|her|his");
    let how = w.eat(
        "new|updated|revised|corrected|final|signed|full|detailed|itemized|itemised|written|more",
    );
    let one = w.eat(
        "receipt|invoice|quote|estimate|breakdown|contract|agreement|agenda|schedule|timeline|\
         update|copy|file|document|photo|sample|tracking number",
    );
    let noun = match one {
        Some(noun) if how != Some("more") => noun,
        Some(_) => return None,
        None => w.eat("details|information|files|documents|photos|samples")?,
    };
    let what = how.map_or(noun.into(), |how| format!("{how} {noun}"));
    let article = match article {
        Some("their" | "her" | "his") => "your ",
        Some("the") => "the ",
        _ if one.is_none() => "",
        Some("another") => "another ",
        _ if what.starts_with(['a', 'e', 'i', 'o', 'u']) => "an ",
        _ => "a ",
    };
    Some(Command::Send(format!("{article}{what}")))
}
