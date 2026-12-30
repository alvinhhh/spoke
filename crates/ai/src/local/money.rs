//! Reads prices. An amount counts only when its sentence states it plainly as
//! the sender's price and nothing else in the message leaves it open. A missed
//! price costs one extra question. A wrong one ends up in somebody's mail.
use super::text::{plain, quoted, signoff, written};
use crate::{Account, Message, mailbox, own_address};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

type Words = LazyLock<HashSet<&'static str>>;

fn set(words: &'static str) -> HashSet<&'static str> {
    words.split(' ').collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Price {
    /// As written, for example "USD 7,300.50".
    pub amount: String,
    /// The sender presents it as a replacement for an earlier price.
    pub corrected: bool,
    cents: u64,
}

impl Price {
    /// Cite a price when a revision keeps that exact amount, not when the
    /// digits happen to be a prefix of a different price.
    pub(crate) fn matches_draft(&self, text: &str) -> bool {
        let normalized = plain(text);
        let lexed = tokens(&normalized);
        matches!(money(&lexed).as_slice(), [m] if m.value == Some(self.cents))
            && !text.contains(['-', '−', '–'])
    }
}

/// What the new text of one message says about prices.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    pub price: Option<Price>,
    /// Earlier USD amount explicitly withdrawn by this correction.
    superseded: Option<u64>,
    /// Amounts in cents. None is another currency or an unreadable number.
    money: Vec<Option<u64>>,
    /// It names a price, with or without an amount.
    talk: bool,
    /// Its wording leaves a price open.
    doubt: bool,
    /// It has a number that could be a price without its currency.
    stray: bool,
}

impl Reading {
    pub fn priced(&self) -> bool {
        !self.money.is_empty()
    }

    /// Whether this message leaves somebody else's price in doubt.
    fn contests(&self, price: &Price) -> bool {
        self.stray || self.talk && self.doubt || self.money.iter().any(|v| *v != Some(price.cents))
    }
}

/// Words for a price. "Correction" is one, as in "Correction: USD 650".
static NOUNS: Words = LazyLock::new(|| {
    set("quote quotation price pricing estimate total cost offer amount correction")
});
static ALSO_NOUNS: Words = LazyLock::new(|| {
    set("quotes quoted prices priced estimates costs offers rate rates charge charges bid figure")
});
static ADJECTIVES: Words = LazyLock::new(|| {
    set("new updated corrected revised correct final full current latest first best fixed overall")
});
static CORRECTED: Words =
    LazyLock::new(|| set("new updated corrected revised correct correction now"));
static DETERMINERS: Words = LazyLock::new(|| set("the our my a an this"));
const LINKS: &str = "is now|now is|is|:|-|=|comes to|comes out to|will be";

/// Words that take a price back, limit it, or make it depend on something.
static DOUBT: Words = LazyLock::new(|| {
    set(concat!(
        // Negation, contrast and conditions
        "not no never none nor neither nothing cannot without unable but however although though ",
        "unless except if assuming provided depends depending otherwise subject pending until till ",
        "valid ",
        // Guesses
        "approximately approx roughly rough ballpark circa ca est might may maybe perhaps probably ",
        "possibly tentative tentatively provisional preliminary indicative placeholder draft tbd tbc ",
        "tba example hypothetical hypothetically suppose ",
        // Ranges and choices
        "or either between range ranges ranging minimum maximum min max least option options ",
        "alternative alternatively tier tiers versus vs ",
        // Parts and extras
        "per each apiece hourly daily weekly monthly yearly annual annually deposit deposits retainer ",
        "installment installments instalment instalments upfront discount discounts discounted rebate ",
        "tax taxes vat gst duty duties surcharge fee fees extra extras additional plus excluding ",
        "excludes excl exclusive only ",
        // Changes
        "actually instead unfortunately sadly regret withdraw withdrew withdrawn withdrawing cancel ",
        "cancels canceled cancelled cancelling disregard ignore retract retracted revoke revoked ",
        "rescind rescinded void expire expires expired expiring lapsed replace replaced replaces ",
        "superseded supersedes change changed changes changing increase increased increases ",
        "increasing raise raised raising rise risen rose higher lower lowered reduce reduced drop ",
        "dropped up down off gone revisit reconsider recalculate requote ",
        // Old, internal or settled amounts
        "previous previously former formerly old older outdated original originally last used budget ",
        "budgets ceiling cap capped limit limits target internal internally confidential competitor ",
        "competitors invoice invoices invoiced paid refund refunded credit credited balance owed ",
        "overdue outstanding",
    ))
});
/// Next to a word for a price, these announce that another one may follow.
static LATER: Words = LazyLock::new(|| {
    set(
        "another different better will soon shortly later tomorrow next send sending \
    check checking review reviewing",
    )
});
/// These explain a corrected price that follows, and question one that came before.
static FAULT: Words = LazyLock::new(|| {
    set(
        "sorry apologies apologize apologise mistake mistakes mistaken error errors \
    wrong typo incorrect incorrectly",
    )
});
/// Polite phrases that would otherwise look like negation or a condition.
const IDIOMS: &str = "don't hesitate|do not hesitate|let me know if|let us know if|if you have any|\
    if you need any|if you're happy|if you are happy|if that works|if this works|\
    if you'd like to go ahead|if you would like to go ahead|if you want to go ahead|no problem|\
    no worries|no rush|sorry for the delay|apologies for the delay|whether or not|following up|\
    follow up|set up|pick up";
/// Costs that are usually one part of a price.
static PARTS: Words = LazyLock::new(|| {
    set(
        "shipping delivery postage freight setup sample samples proof proofs labor \
    labour materials",
    )
});
static COUNTED: Words = LazyLock::new(|| {
    set(
        "copies copy units unit pieces pcs items sets pages sheets boxes prints books \
    booklets posters cards people guests seats minutes hours hour day days business working week \
    weeks month months years am pm st nd rd th",
    )
});
static MONTHS: Words = LazyLock::new(|| {
    set(
        "january february march april may june july august september october november \
    december jan feb mar apr jun jul aug sep sept oct nov dec",
    )
});
/// Words that never name what is being counted, as in "it is 720 with covers".
static JOINERS: Words = LazyLock::new(|| {
    set(
        "and or if with in on at to is total now instead altogether overall flat net \
    more less",
    )
});
/// A bare "$" is unknown as well, but it may stand next to "USD".
static FOREIGN: Words = LazyLock::new(|| {
    set(
        "eur euro euros gbp pound pounds sterling cad aud nzd sgd hkd twd jpy yen cny \
    rmb yuan krw thb inr rs rupee rupees chf franc francs sek nok dkk pln czk huf ils aed mxn \
    peso pesos brl zar dollar dollars bucks btc bitcoin eth usdt usdc",
    )
});

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    /// Follows the previous token without a space.
    glued: bool,
}

impl Token<'_> {
    fn number(&self) -> bool {
        self.text.starts_with(|c: char| c.is_ascii_digit())
    }
    fn word(&self) -> bool {
        self.text.starts_with(char::is_alphabetic)
    }
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.trim_start().chars().next() {
        let glued = !out.is_empty() && !rest.starts_with(char::is_whitespace);
        rest = rest.trim_start();
        let run = |keep: fn(char) -> bool| rest.find(|c| !keep(c)).unwrap_or(rest.len());
        let marks = ['.', ',', ':', '/', '-'];
        let len = if first.is_ascii_digit() {
            let end = run(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ':' | '/' | '-'));
            rest[..end].trim_end_matches(marks).len()
        } else if first.is_alphabetic() {
            run(|c| c.is_alphabetic() || c == '\'')
        } else if rest.starts_with("->") {
            2
        } else {
            first.len_utf8()
        };
        out.push(Token {
            text: &rest[..len],
            glued,
        });
        rest = &rest[len..];
    }
    out
}

fn has(words: &[Token], set: &HashSet<&str>) -> bool {
    words.iter().any(|t| set.contains(t.text))
}

fn doubtful(words: &[Token]) -> bool {
    has(words, &DOUBT) || words.iter().any(|t| t.text.ends_with("n't"))
}

fn foreign(text: &str) -> bool {
    let symbol = |c| matches!(c, '¢'..='¥' | '฿' | '\u{20a0}'..='\u{20cf}' | '\u{fdfc}');
    text.starts_with(symbol) || FOREIGN.contains(text)
}

/// Takes the longest of the phrases, separated by "|", that comes first.
fn eat(words: &mut &[Token], phrases: &str) -> bool {
    let next = |p: &str| {
        p.split(' ').count() <= words.len() && p.split(' ').zip(*words).all(|(a, b)| a == b.text)
    };
    let lengths = phrases.split('|').filter(|p| next(p));
    let Some(count) = lengths.map(|p| p.split(' ').count()).max() else {
        return false;
    };
    *words = &words[count..];
    true
}

/// Takes one word from a set.
fn take(words: &mut &[Token], set: &HashSet<&str>) -> bool {
    let found = words.first().is_some_and(|t| set.contains(t.text));
    if found {
        *words = &words[1..];
    }
    found
}

/// Dollars with optional cents. Odd grouping is refused instead of guessed at.
fn cents(raw: &str) -> Option<u64> {
    let (dollars, cents) = raw.split_once('.').unwrap_or((raw, "00"));
    let mut groups = dollars.split(',');
    let first = groups.next()?;
    let grouped = !dollars.contains(',') || first.len() <= 3 && groups.all(|g| g.len() == 3);
    if raw.len() > 18 || dollars.starts_with('0') || !grouped || cents.len() != 2 {
        return None;
    }
    (dollars.replace(',', "") + cents).parse().ok()
}

/// A number next to a currency.
struct Money<'a> {
    start: usize,
    end: usize,
    number: &'a str,
    /// In cents, when it is an explicit and complete USD amount.
    value: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Compose,
    Review,
}

fn money<'a>(words: &[Token<'a>]) -> Vec<Money<'a>> {
    amounts_for(words, Purpose::Compose)
}

fn amounts_for<'a>(words: &[Token<'a>], purpose: Purpose) -> Vec<Money<'a>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let start = at;
        let (mut usd, mut other) = (false, false);
        let mut marks = |at: &mut usize| {
            while let Some(t) = words.get(*at) {
                let next = words.get(*at + 1);
                if t.text == "usd" {
                    usd = true;
                } else if t.text == "us" && next.is_some_and(|n| n.glued && n.text == "$") {
                    usd = true;
                    *at += 1;
                } else if foreign(t.text) {
                    other = true;
                } else if t.text == "$" {
                    // Review uses the same convention as the editor. Never invent
                    // an explicit currency when writing an offer into a reply.
                    usd |= purpose == Purpose::Review;
                } else {
                    break;
                }
                *at += 1;
            }
        };
        marks(&mut at);
        let Some(number) = words.get(at).filter(|t| t.number()) else {
            at = at.max(start + 1);
            continue;
        };
        at += 1;
        let cut = words.get(at).is_some_and(|t| t.glued && t.word());
        marks(&mut at);
        let marked = at - start > 1;
        if marked {
            // "650k" is not 650, while "650USD" is.
            let whole = !cut || words[at - 1].text != number.text;
            let value = (usd && !other && whole).then(|| cents(number.text));
            out.push(Money {
                start,
                end: at,
                number: number.text,
                value: value.flatten(),
            });
        }
    }
    out
}

/// Whether the words before an amount present it as the sender's own price.
fn introduces(mut left: &[Token]) -> bool {
    let words = &mut left;
    let first = words.first().map_or("", |t| t.text);
    if matches!(first, "hi" | "hello" | "hey" | "dear")
        && let Some(comma) = words.iter().take(5).position(|t| t.text == ",")
    {
        *words = &words[comma + 1..];
    }
    eat(
        words,
        "so|yes ,|ok ,|okay ,|sorry ,|as promised ,|as requested ,|as discussed ,",
    );
    eat(
        words,
        "here is|here's|please find|i can confirm|we can confirm",
    );
    eat(words, "correction :|correction -|quick correction :");
    if words.is_empty() {
        return true;
    }
    if eat(
        words,
        "it is|it's|it is now|it's now|that is|that's|it comes to|that comes to|we can do it for|\
         we can do this for|i can do it for|i can do this for|we can offer|i can offer",
    ) {
        return words.is_empty();
    }
    take(words, &DETERMINERS);
    while take(words, &ADJECTIVES) {}
    if !take(words, &NOUNS) {
        return false;
    }
    take(words, &NOUNS);
    let mut direct = *words;
    eat(&mut direct, LINKS);
    if direct.is_empty() || direct.len() == 1 && matches!(direct[0].text, "of" | "at") {
        return true;
    }
    if !eat(words, "for|of|on") {
        return false;
    }
    // "for 400 copies of Field Notes is"
    LINKS.split('|').any(|link| {
        let count = link.split(' ').count();
        let Some((scope, mut end)) = words.split_at_checked(words.len().saturating_sub(count))
        else {
            return false;
        };
        let named = [&NOUNS, &ALSO_NOUNS, &PARTS]
            .iter()
            .any(|set| has(scope, set));
        eat(&mut end, link) && (1..=12).contains(&scope.len()) && !named && !doubtful(scope)
    })
}

/// "The quote has changed from", so that a range never passes for a change.
fn changes(mut left: &[Token]) -> bool {
    const VERBS: &str = "changed|corrected|revised|updated|reduced|lowered|dropped|decreased|\
        increased|raised|moved|came down|went down|went up|gone down|gone up|down|up";
    let words = &mut left;
    eat(words, "i have|i've|we have|we've|i|we");
    let verb = eat(words, VERBS);
    if !eat(words, "it|that") {
        take(words, &DETERMINERS);
        while take(words, &ADJECTIVES) {}
        take(words, &NOUNS);
    }
    eat(words, "has now|has been|has|is now|is|was");
    (verb || eat(words, VERBS)) && eat(words, "from") && words.is_empty()
}

/// The old amount can follow a label ("our previous quote of USD 800")
/// or precede its noun ("the USD 800 quote").
fn old_label(mut left: &[Token]) -> bool {
    take(&mut left, &DETERMINERS);
    eat(&mut left, "previous|old|original|earlier|initial|prior");
    if take(&mut left, &NOUNS) {
        eat(&mut left, "of|was|:");
    }
    left.is_empty()
}

/// Read the verb in its entirety. "Replaced by" and "replaces" point in
/// opposite directions, and a plain "to" might just describe a range.
fn replaced_by(left: &[Token], mut link: &[Token]) -> bool {
    if !introduces(left) && !old_label(left) {
        return false;
    }
    take(&mut link, &NOUNS);
    if !eat(&mut link, "->|is now|, now|, but is now") {
        eat(&mut link, "has been|was|is");
        if !eat(
            &mut link,
            "replaced by|replaced with|superseded by|corrected to|revised to|updated to",
        ) {
            return false;
        }
    }
    link.is_empty()
}

/// A separate withdrawal needs an explicit correction elsewhere in the
/// same message. Never drop a condition or a question along with the amount.
fn withdrawn(words: &[Token], amount: &Money) -> bool {
    let mut left = &words[..amount.start];
    let mut right = &words[amount.end..];
    let discard = eat(
        &mut left,
        "please disregard|disregard|please ignore|ignore|this replaces|this supersedes",
    );
    take(&mut right, &NOUNS);
    let mistake = eat(
        &mut right,
        "was a typo|was incorrect|was wrong|was a mistake",
    );
    let past = left.last().is_some_and(|t| t.text == "was");
    (discard || mistake || past)
        && old_label(left)
        && right.iter().all(|t| matches!(t.text, "." | "!" | ";"))
}

/// Whether the words after an amount leave it as it is.
fn settled(mut right: &[Token]) -> bool {
    let words = &mut right;
    while eat(words, ")|,|(") {}
    if words
        .iter()
        .all(|t| matches!(t.text, "." | "!" | ";" | ")"))
    {
        return true;
    }
    if eat(words, "for now") {
        return false;
    }
    if eat(words, "for") {
        take(words, &DETERMINERS);
        return !words.first().is_some_and(|t| PARTS.contains(t.text)) && !doubtful(words);
    }
    let safe = "in total|in all|total|all in|all - in|altogether|now|with|including|includes|\
        inclusive|which includes|and includes|and that includes|delivered|delivery included|\
        shipping included";
    eat(words, safe) && !doubtful(words)
}

/// The price that a sentence states, if its wording allows no other reading.
fn statement(words: &[Token], amounts: &[Money]) -> Option<Price> {
    const REPLACED: &str = ", not|not|( not|instead of|, instead of|rather than|replaces|supersedes|\
        replacing|, replacing|( was|, was|was|( previously|, previously|( formerly|, formerly|\
        down from|, down from|( down from|up from|, up from|( up from";
    let (first, last) = (amounts.first()?, amounts.last()?);
    let before = &words[..first.start];
    if words.iter().any(|t| t.text == "?") {
        return None;
    }
    let mut after = &words[last.end..];
    let (current, corrected) = match amounts {
        [only] if introduces(before) => (only, has(before, &CORRECTED)),
        [a, b] if a.value.is_some() && b.value.is_some() => {
            let mut between = &words[a.end..b.start];
            if replaced_by(before, between)
                || matches!(between, [t] if t.text == "to") && changes(before)
            {
                (b, true)
            } else if eat(&mut between, REPLACED) && old_label(between) && introduces(before) {
                take(&mut after, &NOUNS);
                (a, true)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if !settled(after) {
        return None;
    }
    Some(Price {
        amount: format!("USD {}", current.number),
        corrected,
        cents: current.value?,
    })
}

/// Counts, dates, times and references cannot be mistaken for a price.
fn explained(words: &[Token], at: usize, stated: bool) -> bool {
    let raw = words[at].text;
    let last = at.checked_sub(1).map_or("", |i| words[i].text);
    let next = words.get(at + 1).map_or("", |t| t.text);
    let parts: Vec<_> = raw.split([':', '/', '-']).collect();
    let dated = parts.len() == 3 || parts.len() == 2 && !raw.contains('-');
    let year = raw.len() == 4 && matches!(raw.parse(), Ok(2020..=2039));
    let counted = next.starts_with(char::is_alphabetic) && !JOINERS.contains(next);
    COUNTED.contains(next)
        || next == "-" && words.get(at + 2).is_some_and(|t| t.glued && t.word())
        || MONTHS.contains(next)
        || MONTHS.contains(last)
        || last == "#"
        || year
        || dated && parts.iter().all(|p| matches!(p.len(), 1 | 2 | 4))
        || stated && counted && matches!(last, "for" | "of" | "all")
}

/// Joins lines that a client wrapped, so that an amount keeps its context.
fn paragraphs(lines: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = "";
    for line in lines {
        let line = line.trim_start_matches(['-', '*', '•', '·', '–', ' ']);
        let text = plain(line);
        let open = !last.is_empty() && !last.ends_with(['.', '!', '?', ';']);
        let follows = line.starts_with(|c: char| c.is_lowercase() || c.is_ascii_digit())
            || text.starts_with("usd")
            || text.starts_with("us$")
            || text.starts_with(|c: char| c == '$' || foreign(c.encode_utf8(&mut [0; 4])));
        match out.last_mut() {
            Some(paragraph) if open && (follows || last.chars().count() >= 50) => {
                paragraph.push(' ');
                paragraph.push_str(&text);
            }
            _ => out.push(text),
        }
        last = line;
    }
    for text in &mut out {
        for idiom in IDIOMS.split('|') {
            if text.contains(idiom) {
                *text = text.replace(idiom, " ");
            }
        }
    }
    out
}

fn sentences<'t, 'a>(words: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (at, t) in words.iter().enumerate() {
        let next = words.get(at + 1);
        let stop = matches!(t.text, "." | "!" | "?" | ";") && !next.is_some_and(|n| n.glued);
        if stop || next.is_none() {
            out.push(&words[start..=at]);
            start = at + 1;
        }
    }
    out
}

fn message(lines: &[&str]) -> Reading {
    read_prices(lines, Purpose::Compose)
}

fn read_prices(lines: &[&str], purpose: Purpose) -> Reading {
    let mut out = Reading::default();
    let mut stated = None;
    let mut retired = None;
    let mut multiple_withdrawals = false;
    let (mut corrected, mut fault) = (false, false);
    let signed = lines.iter().position(|s| signoff(s)).unwrap_or(lines.len());
    let (body, footer) = lines.split_at(signed);
    let body = paragraphs(body).into_iter().map(|p| (p, true));
    let footer = paragraphs(footer).into_iter().map(|p| (p, false));
    for (paragraph, in_body) in body.chain(footer) {
        for words in sentences(&tokens(&paragraph)) {
            let amounts = amounts_for(words, purpose);
            let found = in_body.then(|| statement(words, &amounts)).flatten();
            let named = has(words, &NOUNS) || has(words, &ALSO_NOUNS);
            out.talk |= named || !amounts.is_empty();
            out.doubt |= words.iter().any(|t| foreign(t.text));
            // Phone numbers and street addresses follow a sign-off.
            let mut known = vec![!in_body; words.len()];
            for m in &amounts {
                known[m.start..m.end].fill(true);
            }
            out.stray |= words
                .iter()
                .zip(&known)
                .enumerate()
                .any(|(at, (t, known))| {
                    t.number() && !known && !explained(words, at, found.is_some())
                });
            corrected |= words
                .iter()
                .any(|t| matches!(t.text, "correction" | "corrected" | "revised" | "revision"));
            if in_body
                && let [old] = amounts.as_slice()
                && let Some(value) = old.value
                && withdrawn(words, old)
            {
                multiple_withdrawals |= retired.replace(value).is_some();
            } else if let Some(mut price) = found {
                if let [a, b] = amounts.as_slice()
                    && let (Some(first), Some(last)) = (a.value, b.value)
                {
                    let old = if first == price.cents { last } else { first };
                    multiple_withdrawals |= retired.replace(old).is_some();
                }
                price.corrected |= corrected;
                fault &= !price.corrected;
                out.money.push(Some(price.cents));
                stated = Some(price);
            } else {
                out.money.extend(amounts.iter().map(|m| m.value));
                out.doubt |= doubtful(words) || named && amounts.is_empty() && has(words, &LATER);
                fault |= has(words, &FAULT);
            }
        }
    }
    if let Some(old) = retired
        && !stated
            .as_ref()
            .is_some_and(|p| p.corrected && p.cents != old)
    {
        out.money.push(Some(old));
        out.doubt = true;
    }
    out.doubt |= fault || multiple_withdrawals;
    let same = |p: &Price| out.money.iter().all(|v| *v == Some(p.cents));
    out.price = stated.filter(|p| !out.doubt && !out.stray && same(p));
    // An expiry date can rule out offering a price without undoing an
    // explicit correction. A separate charge for the old amount still counts.
    out.superseded = match purpose {
        Purpose::Review => {
            retired.filter(|old| !multiple_withdrawals && !out.money.contains(&Some(*old)))
        }
        Purpose::Compose => out.price.as_ref().and(retired),
    };
    out
}

/// For review only. An explicit withdrawal can warrant a warning even when
/// the replacement is unsuitable for composing. Bare dollar signs match USD.
pub fn superseded_usd_cents(authored: &str) -> Option<u64> {
    read_prices(&authored.lines().collect::<Vec<_>>(), Purpose::Review).superseded
}

/// A correction can explicitly retire a price even in a partial thread.
/// Other amounts below a boundary can cast doubt, never establish a price.
pub(crate) fn read(account: &Account, thread: &[&Message]) -> Vec<Reading> {
    // An amount needs a number somewhere in the conversation. Test the
    // entire thread: a later reply with no digits can still retract a price.
    // Non-ASCII text needs the full normalizer for full-width digits.
    if thread
        .iter()
        .all(|m| m.body.is_ascii() && !m.body.bytes().any(|b| b.is_ascii_digit()))
    {
        return thread.iter().map(|_| Reading::default()).collect();
    }
    let mut seen = HashSet::new();
    let mut previous = HashMap::new();
    let mut out = Vec::with_capacity(thread.len());
    for m in thread {
        let sender = mailbox(&m.from);
        let own = sender.is_some_and(|a| own_address(account, a));
        let authored = super::before_quote(m);
        let new = written(authored, &account.signature, own);
        let mut reading = message(&new.lines);
        // "Correction: USD 650" can refer back to this sender's own
        // previous offer. A correction naming the old amount is more specific.
        let sender = sender.map(str::to_ascii_lowercase);
        let prior = sender.as_ref().and_then(|s| previous.remove(s));
        let retired = reading
            .price
            .as_ref()
            .filter(|p| p.corrected)
            .and(reading.superseded.or(prior));
        // Formatting may be the only indication that the offer is quoted.
        // The older text can contest a price, but cannot supply one.
        let history = m.body[authored.len()..].lines().map(str::trim);
        for (line, html) in new
            .rest
            .into_iter()
            .map(|line| (line, false))
            .chain(history.map(|line| (line, true)))
        {
            let text = plain(line);
            let words = tokens(&text);
            let amounts = money(&words);
            if amounts.is_empty() {
                continue;
            }
            if (html || line.starts_with('>'))
                && let [amount] = amounts.as_slice()
                && let Some(value) = amount.value
            {
                if retired == Some(value) {
                    continue;
                }
                // A reply quoting a known price can still contradict
                // another offer. Never promote the quotation to a price.
                if reading.price.is_none()
                    && seen.contains(&value)
                    && !doubtful(&words)
                    && !has(&words, &FAULT)
                {
                    reading.money.push(Some(value));
                    continue;
                }
            }
            // A pipe can start a table row, and '<' can be a price limit.
            if !html
                && !quoted(line)
                && amounts
                    .iter()
                    .all(|m| m.value.is_some_and(|v| seen.contains(&v)))
            {
                continue;
            }
            reading.price = None;
            reading.money.push(None);
            reading.talk = true;
            break;
        }
        if let Some(price) = &reading.price {
            seen.insert(price.cents);
            if let Some(sender) = sender {
                previous.insert(sender, price.cents);
            }
        }
        out.push(reading);
    }
    out
}

pub(crate) fn priced(line: &str) -> bool {
    !money(&tokens(&plain(line))).is_empty()
}

/// Mail that the person or the provider threw away is not a source of facts.
pub(crate) fn discarded(m: &Message) -> bool {
    ["spam", "junk", "trash"]
        .iter()
        .any(|f| m.folder.eq_ignore_ascii_case(f))
}

/// Finds the price that `sender` stands by, and where they wrote it. Only their
/// latest message counts, and anyone who writes after it can put it in doubt.
pub(crate) fn standing<'r, 'm>(
    account: &Account,
    thread: &[&'m Message],
    readings: &'r [Reading],
    sender: &str,
) -> Option<(&'r Price, &'m Message)> {
    let is = |address: &str| mailbox(address).is_some_and(|a| a.eq_ignore_ascii_case(sender));
    let at = thread.iter().rposition(|m| is(&m.from))?;
    let source = thread[at];
    let price = readings[at].price.as_ref()?;
    let direct = source.reply_to.trim().is_empty() || is(&source.reply_to);
    let contested = thread.iter().zip(readings).enumerate().any(|(i, (m, r))| {
        let again = is(&m.from) && r.talk;
        // Even a different participant may have withdrawn the offer in a
        // message whose body has not been loaded yet.
        m.at >= source.at && (crate::body_unavailable(m) || i != at && (again || r.contests(price)))
    });
    let theirs = !discarded(source) && !own_address(account, sender);
    (direct && theirs && !contested).then_some((price, source))
}

/// The same for a thread in which exactly one other person mentions amounts.
pub(crate) fn sole<'r, 'm>(
    account: &Account,
    thread: &[&'m Message],
    readings: &'r [Reading],
) -> Option<(&'r Price, &'m Message)> {
    let mut senders = thread
        .iter()
        .zip(readings)
        .filter(|(_, r)| r.priced())
        .map(|(m, _)| mailbox(&m.from))
        .filter(|a| !a.is_some_and(|a| own_address(account, a)));
    let vendor = senders.next()??;
    let same = senders.all(|a| a.is_some_and(|a| a.eq_ignore_ascii_case(vendor)));
    same.then(|| standing(account, thread, readings, vendor))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Draft, Route, Settings, Task, analyze, suggest};
    use spoke_model::Provider;

    #[test]
    fn ambiguous_history_never_supplies_a_quote_or_hold_amount() {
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
        let check = |messages: &[Message]| {
            let report = analyze(&settings, &account, messages).unwrap();
            assert!(report.quote.is_none(), "{}", messages[0].body);
            let hold = Task::Compose("Ask them to hold the quote through Friday".into());
            let reply = suggest(&settings, &account, messages, &draft, hold, None, 1).unwrap();
            assert_eq!(
                reply.body,
                "Could you please hold the quote through Friday?"
            );
            assert!(reply.sources.is_empty());
        };
        let correction = "Correction: the quote is USD 650, not USD 800.";
        for quoted in [correction, "Please disregard the USD 800 quote."] {
            let own = Message {
                id: "sent".into(),
                from: account.email.clone(),
                folder: "sent".into(),
                body: format!("Thanks, reviewing.\n\nOn Tuesday, Alex wrote:\n> {quoted}"),
                at: 2,
                ..old.clone()
            };
            check(&[own, old.clone()]);
        }
        let implicit = Message {
            id: "implicit".into(),
            at: 2,
            body: "Correction: USD 650.\n> Quote: USD 800.".into(),
            ..old.clone()
        };
        let other = Message {
            from: account.email.clone(),
            ..old.clone()
        };
        check(&[implicit.clone(), other]);
        let confirmed = analyze(&settings, &account, &[implicit, old.clone()]).unwrap();
        assert_eq!(confirmed.quote.unwrap().amount, "USD 650");
        for extra in [
            "| Printing | USD 650 |\n| Delivery | USD 140 |\n| Total | USD 790 |",
            "| Total | USD 800 |",
            "< USD 800",
            "> Quote: EUR 800.",
            "> Quote: USD 800 or USD 790.",
            "> Quote: USD 790.",
        ] {
            let revised = Message {
                id: "revised".into(),
                at: 2,
                body: format!("{correction}\n\n{extra}"),
                ..old.clone()
            };
            check(std::slice::from_ref(&revised));
            check(&[revised, old.clone()]);
        }
    }

    #[test]
    fn replacement_direction_and_explicit_withdrawals() {
        for body in [
            "USD 800 replaced by USD 650.",
            "Our previous quote of USD 800 has been replaced with USD 650.",
            "The old USD 800 quote was superseded by USD 650.",
            "The USD 800 quote has been revised to USD 650.",
            "USD 650 replaces the old USD 800 quote.",
            "Correction: the price is USD 650 instead of the original USD 800.",
            "The quote was USD 800, now USD 650.",
            "Please disregard the USD 800 quote. The corrected price is USD 650.",
            "USD 800 was a typo. The correct total is USD 650.",
            "Our quote was USD 800. It is now USD 650.",
            "Updated quote: USD 650. This replaces our previous quote of USD 800.",
        ] {
            let price = message(&[body]).price.unwrap_or_else(|| panic!("{body}"));
            assert_eq!(price.amount, "USD 650", "{body}");
            assert!(price.corrected, "{body}");
        }
    }

    #[test]
    fn reviewing_a_withdrawal_does_not_authorize_stating_a_new_price() {
        for body in [
            "Updated quote: $650 (was $800).",
            "Updated quote: USD 650 (was USD 800). Valid until Friday.",
            "Changed from USD 800 to USD 650. Deposit required.",
        ] {
            assert_eq!(superseded_usd_cents(body), Some(80_000), "{body}");
            let read = message(&[body]);
            assert!(read.price.is_none() && read.superseded.is_none(), "{body}");
        }
        for body in [
            "Changed from CAD $800 to CAD $650.",
            "Changed from $800 to $650 AUD.",
            "Changed from $800 to $800.",
            "Changed from $800 to $650. Setup is $800.",
            "Changed from $800 to $650. Changed from $300 to $200.",
            "Has the quote changed from $800 to $650?",
            "Changed from $800 to $650 if approved.",
        ] {
            assert_eq!(superseded_usd_cents(body), None, "{body}");
        }
    }

    #[test]
    fn uncertain_replacements_do_not_supply_a_price() {
        for body in [
            "Has USD 800 been replaced by USD 650?",
            "USD 800 may be replaced by USD 650.",
            "USD 800 replaced by USD 650 if approved.",
            "USD 800 replaced by EUR 650.",
            "Please disregard USD 800. Correction: USD 800.",
            "Please disregard USD 800. Correction: USD 650 or USD 700.",
            "Please disregard USD 800 if approved. Correction: USD 650.",
            "USD 800 to USD 650.",
        ] {
            assert_eq!(message(&[body]).price, None, "{body}");
        }
        assert_eq!(message(&["Thanks,", "Alex", "Quote: USD 800."]).price, None);
    }
}
