//! Makes the model's text fit to show, and points out what the user has to check in it.
use super::prompt::{Context, Order, Task, visible};
use serde::Serialize;
use spoke_model::Account;
use std::collections::{HashMap, HashSet};

/// Longest text to accept from the model, in characters.
const MAX_TEXT: usize = 16_384;
/// More than this and nobody reads any of them.
const MAX_WARNINGS: usize = 12;

/// The email in the model's reply, or `None` if it holds none.
pub fn clean(text: &str, account: &Account, marker: &str) -> Option<String> {
    const SUBJECT: &str = "subject:|betreff:|objet:|asunto:|oggetto:|assunto:|onderwerp:|ämne:|\
        emne:|件名|主题|主題|제목";
    if text.chars().count() > MAX_TEXT {
        return None;
    }
    let text = visible(text, true);
    let mut lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.retain(|line| !line.contains(marker));
    let first = lines.iter().position(|line| !line.is_empty())?;
    let titled = SUBJECT
        .split('|')
        .any(|name| lines[first].to_lowercase().starts_with(name));
    let text = lines[first + usize::from(titled)..].join("\n");
    // The draft keeps its own signature and quoted mail.
    let message = spoke_ai::message_text(account, &text).trim();
    (!message.is_empty()).then(|| message.into())
}

/// Puts a message above the signature and quoted mail of a draft, just as the composer does. The
/// app compares the two, so that the user gets exactly the text they accepted.
pub fn place(message: &str, kept: &str) -> String {
    // Nothing to add, or it is there already.
    if message.trim_end().ends_with(kept.trim()) {
        return message.into();
    }
    // Spaces at the end of the old text went with it.
    let breaks = |c: char| matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let kept = kept.trim_start_matches(|c: char| c.is_whitespace() && !breaks(c));
    let gap = if kept.starts_with(breaks) { "" } else { "\n\n" };
    format!("{}{gap}{kept}", message.trim_end())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A price that is not the current one.
    Amount,
    /// A number or day that nobody mentioned.
    Detail,
    /// A detail in the original draft that could not be matched in a rewrite.
    OriginalDetail,
    /// Talk of a file, and the draft has none.
    Attachment,
    /// A decision that the user didn't state.
    Commitment,
    /// A link or address that the user didn't give.
    Link,
    /// Something the user still has to fill in.
    Placeholder,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub kind: Kind,
    /// The words to check, from the draft for OriginalDetail and the suggestion otherwise.
    pub text: String,
}

/// What the message says without support from the text it was made from. This can only find what
/// it knows to look for, so it helps the user to review and never replaces that.
pub fn warnings(message: &str, context: &Context, order: &Order, files: bool) -> Vec<Warning> {
    let own = format!("{}\n{}", order.instruction, context.draft);
    let mut mail = vec![context.subject.as_str()];
    mail.extend(context.mail.iter().map(|quote| quote.text.as_str()));
    let given = format!("{own}\n{}", mail.join("\n"));

    let mut found = Vec::new();
    let mut add = |kind, text: &str| {
        let text: String = text.chars().take(80).collect();
        let warning = Warning { kind, text };
        if found.contains(&warning) {
            return;
        }
        if found.len() == MAX_WARNINGS {
            // A list of invented numbers must not hide a later price or commitment.
            if found.iter().any(|w| w.kind == kind) {
                return;
            }
            let Some(extra) = (1..found.len())
                .rev()
                .find(|&i| found[..i].iter().any(|w| w.kind == found[i].kind))
            else {
                return;
            };
            found.remove(extra);
        }
        found.push(warning);
    };

    let known = Known::new(&order.instruction, &context.draft, &mail);
    let proposed = numbers(message);
    let mut new_amount = false;
    let mut new_number = false;
    for number in &proposed {
        if !known.covers(number) {
            if number.currency == Currency::None {
                new_number = true;
                add(Kind::Detail, number.text);
            } else {
                new_amount = true;
                add(Kind::Amount, number.text);
            }
        }
    }
    // A new reply need not restate the conversation. A rewrite should preserve the user's
    // details. Ask for a comparison, since a model can spell out a number or use a weekday
    // in a language the calendar below doesn't recognize.
    let calendar_words: Vec<_> = calendar(message).collect();
    if order.task != Task::Write {
        let mut matched: HashSet<_> = calendar_words.iter().map(|&(day, _)| day).collect();
        for (day, text) in calendar(&context.draft) {
            if day < WEEKDAYS.len() && matched.insert(day) {
                add(Kind::OriginalDetail, text);
            }
        }
        // Compare normalized prices separately from quantities. A changed price already
        // has a warning on the replacement. Avoid a second warning for the same change.
        let mut retained = Known::default();
        retained.record(proposed, false, &HashSet::new());
        for number in numbers(&context.draft) {
            let warned = match number.currency {
                Currency::Code(_) => new_amount,
                Currency::None => new_number,
                Currency::Ambiguous => continue,
            };
            if !warned && !retained.covers(&number) {
                add(Kind::OriginalDetail, number.text);
            }
        }
    }
    // Translated month names and ordinary words can coincide.
    let translated = order.task == Task::Translate;
    if !translated {
        let days: HashSet<usize> = calendar(&given).map(|(day, _)| day).collect();
        for (day, text) in calendar_words {
            if !days.contains(&day) {
                add(Kind::Detail, text);
            }
        }
    }
    if !files {
        for text in files_mentioned(message) {
            add(Kind::Attachment, text);
        }
    }
    if !translated {
        let mut stated: HashMap<_, _> = decisions(&context.draft, Source::Draft)
            .into_iter()
            .map(|(verb, intent, _)| (verb, intent))
            .collect();
        for (verb, intent, _) in decisions(&order.instruction, Source::Instruction) {
            // "Do not accept" also overrides a draft saying "go ahead". Permission
            // stays specific: accepting a quote need not authorize placing an order.
            if intent != Intent::Agree && approval(&verb) {
                stated.retain(|key, value| *value != Intent::Agree || !approval(key));
            }
            if intent != Intent::Agree && matches!(verb.as_str(), "promise" | "commit" | "offer") {
                stated.retain(|key, _| {
                    !matches!(
                        key.split_once(':'),
                        Some(("promise" | "offer" | "could", _))
                    )
                });
            }
            stated.insert(verb, intent);
        }
        for (verb, intent, text) in decisions(message, Source::Suggestion) {
            if intent == Intent::Unclear || stated.get(&verb) != Some(&intent) {
                add(Kind::Commitment, text);
            }
        }
    }
    let known: HashSet<String> = links(&given).map(str::to_lowercase).collect();
    for text in links(message) {
        if !known.contains(&text.to_lowercase()) {
            add(Kind::Link, text);
        }
    }
    for part in message.split('[').skip(1) {
        let inside = part.split_once(']').map_or("", |(inside, _)| inside);
        let text = format!("[{inside}]");
        if !inside.trim().is_empty() && !inside.contains('\n') && !own.contains(&text) {
            add(Kind::Placeholder, &text);
        }
    }
    found
}

/// Numbers that the message may use.
#[derive(Default)]
struct Known {
    numbers: HashSet<String>,
    amounts: HashSet<(String, &'static str)>,
}

impl Known {
    /// `mail` is oldest first. Only the newest prices in it count, because a later message can
    /// correct an earlier one.
    fn new(instruction: &str, draft: &str, mail: &[&str]) -> Self {
        let mut known = Self::default();
        let mut newer_price = false;
        let mut retired = HashSet::new();
        // Read each source once, newest first. A single correction may name both
        // prices. An earlier draft repeating the withdrawn price cannot revive it.
        for &text in mail.iter().rev() {
            let values = numbers(text);
            let replaced = newer_price;
            if !newer_price && values.iter().any(|n| n.currency != Currency::None) {
                newer_price = true;
                if values
                    .iter()
                    .filter(|n| n.currency == Currency::Code("usd"))
                    .nth(1)
                    .is_some()
                    && let Some(cents) = spoke_ai::superseded_usd_cents(text)
                {
                    let decimal = format!("{}.{:02}", cents / 100, cents % 100);
                    let value = decimal
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .to_owned();
                    retired.insert((value, "usd"));
                }
            }
            if replaced {
                for number in &values {
                    if let Currency::Code(code) = number.currency {
                        let amount = (number.values[0].clone(), code);
                        // Repeating a current option in older mail does not withdraw it.
                        if !known.amounts.contains(&amount) {
                            retired.insert(amount);
                        }
                    }
                }
            }
            known.record(values, replaced, &retired);
        }
        known.record(numbers(draft), false, &retired);
        // A user can explicitly ask the sender to honor a previous quote.
        known.record(numbers(instruction), false, &HashSet::new());
        known
    }

    fn record(
        &mut self,
        values: Vec<Number<'_>>,
        replaced: bool,
        retired: &HashSet<(String, &'static str)>,
    ) {
        for number in values {
            match number.currency {
                Currency::None => {}
                Currency::Code(code) if retired.contains(&(number.values[0].clone(), code)) => {
                    continue;
                }
                Currency::Code(code) if !replaced => {
                    self.amounts.insert((number.values[0].clone(), code));
                }
                _ => continue,
            }
            self.numbers.extend(number.values);
        }
    }

    fn covers(&self, number: &Number<'_>) -> bool {
        match number.currency {
            Currency::Code(code) => self.amounts.contains(&(number.values[0].clone(), code)),
            Currency::Ambiguous => false,
            Currency::None => number
                .values
                .iter()
                .all(|v| v == "0" || self.numbers.contains(v)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Currency {
    None,
    Code(&'static str),
    Ambiguous,
}

struct Number<'a> {
    /// Without grouping, leading zeros or a script of its own, so that 1,250.00 and 1.250 € are
    /// the same. A date has one value for each part.
    values: Vec<String>,
    currency: Currency,
    /// As written, with what belongs to it.
    text: &'a str,
}

fn numbers(text: &str) -> Vec<Number<'_>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(|c| digit(c).is_some()).map(|i| at + i) {
        let (length, mut values) = number_at(&text[start..]);
        at = start + length;
        // What belongs to a number is close to it. Looking further would take forever in odd text.
        let before = &text[..start];
        let near = before.char_indices().nth_back(60).map_or(0, |(i, _)| i);
        let before = &before[near..];
        let after = &text[at..];
        let near = after.char_indices().nth(60).map_or(after.len(), |(i, _)| i);
        let after = &after[..near];
        let opens = before.trim_end_matches(' ').ends_with('\n') || before.trim().is_empty();
        if opens && after.starts_with(['.', ')']) && length < 3 {
            // The number of a list item.
            continue;
        }
        // 5k and 5% are not 5.
        let unit = match after.split(|c: char| !c.is_alphanumeric()).next() {
            Some("k" | "K") => "k",
            Some("m" | "M") => "m",
            _ if after.trim_start_matches(SPACES).starts_with(['%', '％']) => "%",
            _ => "",
        };
        if let Some(last) = values.last_mut() {
            last.push_str(unit);
        }
        let glued = if unit == "%" { 0 } else { unit.len() };
        // A date next to a price ("2027-03-05 USD 650") cannot supply its value.
        let separator = ['-', '/', ':'];
        let follows_digit = before
            .strip_suffix(separator)
            .is_some_and(|s| s.ends_with(|c| digit(c).is_some()));
        let precedes_digit = after
            .strip_prefix(separator)
            .is_some_and(|s| s.starts_with(|c| digit(c).is_some()));
        let prefix = if follows_digit { "" } else { before };
        let (mut currency, from, to, negative) = priced(prefix, &after[glued..]);
        if negative {
            values[0].insert(0, '-');
        }
        let text = if currency != Currency::None || from != 0 {
            if currency != Currency::None && (values.len() != 1 || follows_digit || precedes_digit)
            {
                // A range, a date or malformed grouping is not a set of prices.
                currency = Currency::Ambiguous;
            }
            &text[start - from..at + glued + to]
        } else {
            // With the rest of a date, a time or a name such as Q3.
            let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '-' | '%');
            let from = before.len() - before.trim_end_matches(part).len();
            let to = after.len() - after.trim_start_matches(part).len();
            text[start - from..at + to].trim_matches(['-', '/', ':'])
        };
        found.push(Number {
            values,
            currency,
            text,
        });
    }
    found
}

const SPACES: [char; 4] = [' ', '\u{a0}', '\u{202f}', '\u{2009}'];

/// A digit in the scripts that people write numbers in, as ASCII.
fn digit(c: char) -> Option<char> {
    [0x30, 0x660, 0x6f0, 0x966, 0xff10]
        .iter()
        .filter_map(|zero| (c as u32).checked_sub(*zero))
        .find(|value| *value < 10)
        .and_then(|value| char::from_digit(value, 10))
}

/// The length of the number that a text starts with, and its value. A date or version gives the
/// value of each part.
fn number_at(text: &str) -> (usize, Vec<String>) {
    let mut parts = vec![String::new()];
    let mut marks = Vec::new();
    let mut length = 0;
    for (at, c) in text.char_indices() {
        if let Some(d) = digit(c) {
            parts[marks.len()].push(d);
            length = at + c.len_utf8();
            continue;
        }
        let after = &text[at + c.len_utf8()..];
        let digits = after.chars().take_while(|c| digit(*c).is_some()).count();
        let joins = match c {
            '.' | ',' | '٫' | '٬' => digits > 0,
            // These only separate thousands.
            '\'' | '’' => digits == 3,
            c if SPACES.contains(&c) => digits == 3 && parts[marks.len()].len() <= 3,
            _ => false,
        };
        if !joins {
            break;
        }
        marks.push(c);
        parts.push(String::new());
    }
    let bare = |part: &str| match part.trim_start_matches('0') {
        "" => "0".to_owned(),
        part => part.to_owned(),
    };
    let thousands = |parts: &[String], marks: &[char]| {
        marks.iter().all(|m| *m == marks[0] && *m != '٫')
            && (marks.is_empty()
                || (1..=3).contains(&parts[0].len())
                    && parts[0] != "0"
                    && parts[1..].iter().all(|p| p.len() == 3))
    };
    let last = marks.len();
    let values = if thousands(&parts, &marks) {
        vec![bare(&parts.concat())]
    } else if matches!(marks[last - 1], '.' | ',' | '٫')
        && !marks[..last - 1].contains(&marks[last - 1])
        && thousands(&parts[..last], &marks[..last - 1])
    {
        let whole = bare(&parts[..last].concat());
        match parts[last].trim_end_matches('0') {
            "" => vec![whole],
            decimals => vec![format!("{whole}.{decimals}")],
        }
    } else {
        parts.iter().map(|part| bare(part)).collect()
    };
    (length, values)
}

/// The currency and sign, including the spans to highlight on either side of the digits.
fn priced(before: &str, after: &str) -> (Currency, usize, usize, bool) {
    fn named(word: &str) -> Option<&'static str> {
        Some(match word.to_ascii_lowercase().as_str() {
            "$" => "$",
            "usd" | "us$" | "usd$" | "dollar" | "dollars" => "usd",
            "cad" | "ca$" | "cad$" | "c$" => "cad",
            "aud" | "au$" | "aud$" | "a$" => "aud",
            "nzd" | "nz$" | "nzd$" => "nzd",
            "hkd" | "hk$" | "hkd$" => "hkd",
            "sgd" | "s$" | "sgd$" => "sgd",
            "€" | "eur" | "euro" | "euros" => "eur",
            "£" | "gbp" | "pound" | "pounds" => "gbp",
            "¥" | "￥" | "円" | "jpy" | "yen" => "jpy",
            "元" | "cny" | "rmb" | "yuan" => "cny",
            "₹" | "inr" | "rs" | "rupee" | "rupees" => "inr",
            "₩" | "원" | "krw" => "krw",
            "chf" | "franken" | "francs" => "chf",
            "sek" | "kronor" => "sek",
            "nok" => "nok",
            "dkk" => "dkk",
            "kr" | "kroner" => "kr",
            "₺" | "tl" | "lira" => "try",
            "r$" | "brl" | "reais" => "brl",
            _ => return None,
        })
    }
    let dollar = |code: &str| matches!(code, "usd" | "cad" | "aud" | "nzd" | "hkd" | "sgd");
    let symbol = |c: char| "$€£¥￥₹₩₺".contains(c);
    let word = |c: char| c.is_alphabetic() || symbol(c);
    let sign = |s: &str| {
        let s = s.trim_end_matches(SPACES);
        let (at, c) = s.char_indices().next_back()?;
        matches!(c, '-' | '−' | '－' | '+' | '＋').then_some((at, !matches!(c, '+' | '＋')))
    };
    // Both -$5 and $-5 occur. Preserve the sign for plain numbers too.
    let inner = sign(before);
    let near = before[..inner.map_or(before.len(), |(i, _)| i)].trim_end_matches(SPACES);
    let mut start = near.trim_end_matches(word).len();
    let mut left = named(&near[start..]);
    if left.is_none()
        && let Some((i, _)) = near.char_indices().next_back()
    {
        // Currency symbols can touch the preceding word.
        start = i;
        left = named(&near[i..]);
    }
    // A dollar sign may be qualified ("CAD $100"). Conflicting units cannot confirm a price.
    let mut conflict = false;
    if near[start..].starts_with(symbol) {
        let prefix = near[..start].trim_end_matches(SPACES);
        let i = prefix.trim_end_matches(word).len();
        if let Some(code) = named(&prefix[i..]) {
            conflict = left != Some(code) && !(left == Some("$") && dollar(code));
            left = Some(code);
            start = i;
        }
    }
    let outer = left.and_then(|_| sign(&near[..start]));
    let from = match (left, outer.or(inner)) {
        (Some(_), _) => before.len() - outer.map_or(start, |(i, _)| i),
        (None, Some((i, _))) => before.len() - i,
        _ => 0,
    };
    let negative = outer.or(inner).is_some_and(|(_, negative)| negative);

    let near = after.trim_start_matches(SPACES);
    let mut end = near.len() - near.trim_start_matches(word).len();
    let mut right = named(&near[..end]);
    if right.is_none()
        && let Some(c) = near.chars().next()
    {
        end = c.len_utf8();
        right = named(&near[..end]);
    }
    // A marker introducing the next price is not a suffix of this number.
    let next = near[end..].trim_start_matches(SPACES);
    let next = next
        .strip_prefix(['-', '−', '－', '+', '＋'])
        .unwrap_or(next);
    if next
        .trim_start_matches(SPACES)
        .starts_with(|c| digit(c).is_some())
    {
        right = None;
    }
    let to = right.map_or(0, |_| after.len() - near.len() + end);
    let currency = match (left, right) {
        (None, None) => Currency::None,
        _ if conflict || inner.is_some() && outer.is_some() => Currency::Ambiguous,
        (Some("$"), Some(code)) if dollar(code) => Currency::Code(code),
        (Some(a), Some(b)) if a != b => Currency::Ambiguous,
        (Some("$"), _) | (_, Some("$")) => Currency::Code("usd"),
        (Some(code), _) | (_, Some(code)) => Currency::Code(code),
    };
    (currency, from, to, negative)
}

/// Each word with its place in the text.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split_inclusive(|c: char| !c.is_alphanumeric())
        .map(move |part| {
            at += part.len();
            (at - part.len(), part)
        })
        .map(|(at, part)| (at, part.trim_end_matches(|c: char| !c.is_alphanumeric())))
        .filter(|(_, word)| !word.is_empty())
}

/// Whether a word, or only its start, is in a list divided by |. Chinese, Japanese and Korean put
/// no spaces between words, so there a name can be anywhere. Gives the part to show.
fn listed<'a>(word: &'a str, lower: &str, names: &str, whole: bool) -> Option<&'a str> {
    names.split('|').find_map(|name| {
        if name >= "\u{2e80}" {
            word.find(name).map(|at| &word[at..at + name.len()])
        } else {
            (lower == name || !whole && lower.starts_with(name)).then_some(word)
        }
    })
}

const WEEKDAYS: [&str; 7] = [
    "monday|montag|lundi|lunes|lunedì|maandag|måndag|mandag|月曜|周一|星期一|월요일",
    "tuesday|dienstag|mardi|martes|martedì|dinsdag|tisdag|tirsdag|火曜|周二|星期二|화요일",
    "wednesday|mittwoch|mercredi|miércoles|mercoledì|woensdag|onsdag|水曜|周三|星期三|수요일",
    "thursday|donnerstag|jeudi|jueves|giovedì|donderdag|torsdag|木曜|周四|星期四|목요일",
    "friday|freitag|vendredi|viernes|venerdì|vrijdag|fredag|金曜|周五|星期五|금요일",
    "saturday|samstag|samedi|sábado|sabato|zaterdag|lördag|lørdag|土曜|周六|星期六|토요일",
    "sunday|sonntag|dimanche|domingo|domenica|zondag|söndag|søndag|日曜|周日|星期日|일요일",
];

/// Weekdays and months by position. May is missing, because it is also a common word.
fn calendar(text: &str) -> impl Iterator<Item = (usize, &str)> {
    const MONTHS: [&str; 11] = [
        "januar|janvier|enero|gennaio|janeiro",
        "februar|février|febrero|febbraio|fevereiro",
        "march|märz|mars|marzo|março|maart",
        "april|avril|abril",
        "june|juni|juin|giugno|junho",
        "july|juli|juillet|luglio|julho",
        "august|août|agosto|augustus",
        "september|septembre|septiembre|settembre|setembro",
        "october|oktober|octobre|octubre|ottobre|outubro",
        "november|novembre|noviembre|novembro",
        "december|dezember|décembre|diciembre|dicembre|dezembro",
    ];
    words(text).flat_map(|(_, word)| {
        let lower = word.to_lowercase();
        let found = WEEKDAYS
            .iter()
            .chain(MONTHS.iter())
            .enumerate()
            .filter_map(move |(at, names)| Some((at, listed(word, &lower, names, false)?)));
        found.collect::<Vec<_>>()
    })
}

fn files_mentioned(text: &str) -> impl Iterator<Item = &str> {
    const STEMS: &str = "attach|enclos|anhang|anhäng|angehängt|anbei|beigefügt|beiliegend|jointe|\
        adjunt|allegato|allegata|allegati|anexo|anexad|bijlage|bijgevoegd|bifoga|vedhæft|vedlagt|\
        vedlegg|附件|附上|添付|첨부";
    words(text).filter_map(|(_, word)| listed(word, &word.to_lowercase(), STEMS, false))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Instruction,
    Draft,
    Suggestion,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent {
    Agree,
    Negate,
    Unclear,
}

fn approval(verb: &str) -> bool {
    verb.starts_with("assent:")
        || matches!(
            verb,
            "accept"
                | "agree"
                | "approve"
                | "confirm"
                | "go ahead"
                | "proceed"
                | "order"
                | "buy"
                | "pay"
                | "sign"
                | "commit"
        )
}

/// Common replies can agree to a price or a date without using a verb of agreement.
/// Return the number of words to highlight, including the first one.
fn assent(words: &[(usize, &str, String)]) -> Option<usize> {
    let at = |i: usize| words.get(i).map_or("", |(_, _, w)| w.as_str());
    match (at(0), at(1), at(2), at(3)) {
        ("works", "for", "me" | "us", _) => Some(3),
        ("sounds" | "looks", "good", "to", "me" | "us") => Some(4),
        ("is" | "are", "fine" | "acceptable", _, _) => Some(2),
        ("have", "my" | "our", "approval", _) => Some(3),
        ("let", "s" | "us", "proceed", _) => Some(3),
        ("let", "s" | "us", "do", "it") => Some(4),
        _ => None,
    }
}

/// The action a writer might offer or promise to perform and the length to highlight.
fn action<'a>(words: &'a [(usize, &str, String)]) -> Option<(&'a str, usize)> {
    let at = |i: usize| words.get(i).map_or("", |(_, _, w)| w.as_str());
    let item = match (at(0), at(1), at(2)) {
        ("pick", "up", _) => ("pick up", 2),
        ("pick", "it" | "them", "up") => ("pick up", 3),
        ("drop", "off", _) => ("drop off", 2),
        ("drop", "it" | "them", "off") => ("drop off", 3),
        ("follow", "up", _) => ("follow up", 2),
        ("take", "care", "of") => ("take care of", 3),
        (
            "arrange" | "assist" | "book" | "bring" | "collect" | "deliver" | "forward" | "handle"
            | "help" | "mail" | "organize" | "prepare" | "provide" | "reserve" | "schedule"
            | "send" | "ship" | "submit" | "transfer",
            _,
            _,
        ) => (at(0), 1),
        _ => return None,
    };
    Some(item)
}

/// "Can you collect it?" gives no permission to say "I can collect it." A statement of
/// ability is also different from a promise to do it. Leave descriptions such as
/// "We deliver mail" alone.
fn undertaking(modifiers: &[(usize, &str, String)]) -> Option<&'static str> {
    for (_, _, word) in modifiers.iter().rev() {
        match word.as_str() {
            "will" | "ll" | "shall" | "going" | "won" => return Some("promise"),
            "could" => return Some("could"),
            "can" | "cannot" | "able" | "happy" | "glad" | "pleased" | "ready" => {
                return Some("offer");
            }
            _ => {}
        }
    }
    None
}

/// The decision, its direction and the words to show. In instructions the user can
/// give a command ("Accept the quote") without a subject.
fn decisions(text: &str, source: Source) -> Vec<(String, Intent, &str)> {
    const VERBS: &str = "accept|accepted|agree|agreed|approve|approved|confirm|confirmed|promise|\
        guarantee|commit|offer|decline|refuse|reject|cancel|order|buy|pay|sign|proceed";
    // What can stand between "I" or "we" and the verb.
    const BETWEEN: &str = "will|would|can|could|cannot|am|are|m|re|ll|ve|d|t|don|won|do|not|have|shall|\
        like|love|want|going|to|be|able|happy|glad|pleased|ready|hereby|gladly|happily|also|now|\
        fully|formally|definitely|never|ever|yet";
    // In these languages the verb alone says who decides.
    const OTHERS: &str = "akzeptiere|bestätige|genehmige|verspreche|garantiere|\
        einverstanden|accepte|acceptons|confirme|confirmons|approuve|approuvons|promets|garantis|\
        acepto|aceptamos|confirmo|confirmamos|apruebo|aprobamos|prometo|garantizo|accetto|\
        accettiamo|confermo|confermiamo|approvo|approviamo|prometto|garantisco|aceito|aceitamos|\
        aprovo|aprovamos|garanto|accepteer|bevestig|beloof|garandeer|akkoord|accepterar|bekräftar|\
        godkänner|lovar|accepterer|bekræfter|godkender|aksepterer|bekrefter|godtar|我同意|我们同意|\
        我接受|我们接受|同意します|承諾します|承知しました|お約束します|동의합니다|수락합니다";
    let any = |list: &str, word: &str| list.split('|').any(|name| name == word);
    let mut found = Vec::new();
    for sentence in text.split_inclusive(['.', '!', '?', '\n', '。', '！', '？']) {
        let sentence = if sentence.ends_with(['?', '？']) {
            // Keep the declaration in "I accept, when can we start?" but do not
            // mistake a question about approval for permission.
            let Some((prefix, _)) = sentence.split_once([',', ';', '，']) else {
                continue;
            };
            if !words(prefix)
                .next()
                .is_some_and(|(_, w)| w.eq_ignore_ascii_case("i") || w.eq_ignore_ascii_case("we"))
            {
                continue;
            }
            prefix
        } else {
            sentence
        };
        let words: Vec<_> = words(sentence)
            .map(|(at, word)| (at, word, word.to_lowercase()))
            .collect();
        // A qualifying instruction should invalidate previous approval in the draft.
        let qualified = source != Source::Suggestion
            && words
                .iter()
                .any(|(_, _, w)| any("if|whether|unless|might|avoid|without", w));
        let negates = |w: &str| matches!(w, "not" | "never" | "cannot" | "t");
        let first_negative = words.iter().position(|(_, _, w)| negates(w));
        for (i, (start, word, lower)) in words.iter().enumerate() {
            if let Some(count) = assent(&words[i..]) {
                let (at, last, _) = &words[i + count - 1];
                let intent = if qualified || first_negative.is_some_and(|n| n < i) {
                    Intent::Unclear
                } else {
                    Intent::Agree
                };
                let phrase = &sentence[*start..at + last.len()];
                found.push((format!("assent:{}", phrase.to_lowercase()), intent, phrase));
                continue;
            }
            // A new instruction such as "Don't pick up the order" supersedes both
            // "I can pick up" and "I will pick up" in the draft.
            if source == Source::Instruction
                && i > 0
                && negates(&words[i - 1].2)
                && let Some((name, count)) = action(&words[i..])
            {
                let (at, last, _) = &words[i + count - 1];
                let phrase = &sentence[*start..at + last.len()];
                for kind in ["offer", "promise", "could"] {
                    found.push((format!("{kind}:{name}"), Intent::Unclear, phrase));
                }
            }
            let mut rest = i + 1..words.len();
            let verb = match lower.as_str() {
                "i" | "we" => rest.find(|&j| !any(BETWEEN, &words[j].2)),
                "go" => rest.next().filter(|&j| words[j].2 == "ahead"),
                "please" => rest.next().filter(|&j| words[j].2 == "proceed"),
                // Restrict bare imperatives to avoid treating "the order" or
                // "ask Maya to approve" as an instruction to place an order.
                _ if source == Source::Instruction
                    && any(VERBS, lower)
                    && (i == 0 || any("please|then|and|not|never|t|ever", &words[i - 1].2)) =>
                {
                    Some(i)
                }
                _ => None,
            };
            if let Some(j) = verb {
                let verb = &words[j].2;
                let mut end = j;
                let key = if matches!(lower.as_str(), "i" | "we") && !any(VERBS, verb) {
                    let Some(kind) = undertaking(&words[i + 1..j]) else {
                        continue;
                    };
                    let Some((name, count)) = action(&words[j..]) else {
                        continue;
                    };
                    end = j + count - 1;
                    format!("{kind}:{name}")
                } else {
                    match verb.as_str() {
                        "agreed" => "agree",
                        "approved" => "approve",
                        "ahead" => "go ahead",
                        _ => verb.strip_suffix("ed").unwrap_or(verb),
                    }
                    .to_owned()
                };
                // "Don't" and "can't" end in a separate "t" after tokenization.
                let before = if verb == "ahead" { i } else { j };
                let negative = words[..before]
                    .iter()
                    .rev()
                    .take_while(|(_, _, w)| any(BETWEEN, w))
                    .any(|(_, _, w)| negates(w));
                // "Ask when I can collect" is an inquiry. "I'll collect when ready"
                // is a promise. The position of the question word matters.
                let inquiry = source != Source::Suggestion
                    && i > 0
                    && matches!(lower.as_str(), "i" | "we")
                    && matches!(words[i - 1].2.as_str(), "when" | "where" | "how");
                let possible = source != Source::Suggestion
                    && any(VERBS, verb)
                    && words[i..j].iter().any(|(_, _, w)| w == "could");
                let intent = if qualified || inquiry || possible {
                    Intent::Unclear
                } else if negative {
                    Intent::Negate
                } else if source != Source::Suggestion && first_negative.is_some_and(|n| n < i) {
                    // "Don't say I accept" mentions a decision without making it.
                    Intent::Unclear
                } else {
                    Intent::Agree
                };
                let (at, last, _) = &words[end];
                found.push((key, intent, &sentence[*start..at + last.len()]));
            } else if let Some(text) = listed(word, lower, OTHERS, true) {
                found.push((
                    text.to_lowercase(),
                    if qualified {
                        Intent::Unclear
                    } else {
                        Intent::Agree
                    },
                    text,
                ));
            }
        }
    }
    found
}

/// Links, addresses, and names of sites or files.
fn links(text: &str) -> impl Iterator<Item = &str> {
    let dotted = |name: &str| {
        let parts: Vec<&str> = name.split('.').collect();
        let ending = parts
            .last()
            .is_some_and(|p| p.bytes().all(|b| b.is_ascii_lowercase()));
        let whole = |p: &&str| {
            p.len() > 1
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        parts.len() > 1 && ending && parts.iter().all(whole)
    };
    text.split(|c: char| !c.is_ascii_graphic())
        .map(|run| run.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .filter(move |run| {
            let host = run.split(['/', '?', '#', ':']).next();
            run.contains("://") || run.contains('@') || host.is_some_and(dotted)
        })
}

#[cfg(test)]
#[path = "commitment_tests.rs"]
mod commitment_tests;
