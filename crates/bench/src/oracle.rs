//! Expected results, computed from the generator alone. Nothing here reads a
//! store, so agreement shows that the runner measured the intended work.
use crate::stats::{Summary, summarize};
use serde::{Deserialize, Serialize};
use spoke_bench::fixture::{self, Digest, Query};
use spoke_model::{Account, Message};
use std::collections::{BTreeMap, BTreeSet};

/// Rows in one page of a list, as the Apple app asks for them.
pub const PAGE: usize = 60;
/// Rows skipped by the deep page: ten pages down.
pub const DEEP_OFFSET: usize = 600;
/// Conversations each action and the recent openings choose from.
const POOL: usize = 200;
/// Conversations of any age that the random openings choose from.
const RANDOM_POOL: usize = 2_000;

/// SplitMix64 for schedules and pauses. Independent of the fixture's stream.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next()) * n as u128) >> 64) as usize
    }
    /// Uniform between both bounds, which are included.
    pub fn range(&mut self, (low, high): (u64, u64)) -> u64 {
        low + self.below((high - low + 1) as usize) as u64
    }
    /// Exponential. Requests with such pauses between them do not fall into
    /// step with anything else, so they meet a sync page at a random moment.
    pub fn exponential(&mut self, mean: f64) -> f64 {
        let uniform = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        -(1.0 - uniform).ln() * mean
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// A row of a list, as far as it is checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub account: String,
    pub thread: String,
    pub at: i64,
    pub count: u32,
}

/// A conversation to open and what it must contain.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Opening {
    pub name: String,
    pub entry: Entry,
    pub first_id: String,
    pub last_id: String,
    pub body_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Search {
    pub name: String,
    pub text: String,
    pub account: Option<String>,
    /// Matching messages and the conversations they belong to.
    pub messages: usize,
    pub threads: usize,
    pub page: Vec<Entry>,
    pub more: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountStats {
    pub messages: usize,
    pub threads: usize,
    pub inbox_threads: usize,
    pub unread_messages: usize,
    pub messages_with_files: usize,
    /// Conversations of 1, 2, 3, 4-5, 6-10, 11-30, 31-60 and 61 or more messages.
    pub sizes: [usize; 8],
    pub longest: usize,
    pub body_bytes: Summary,
    /// FNV-1a over every field of every message in index order.
    pub digest: String,
    /// The same over every conversation in list order.
    pub fingerprint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Expect {
    pub anchor: i64,
    /// Messages per account. `ACCOUNT_MESSAGES` in a benchmark.
    pub per_account: usize,
    pub accounts: Vec<Account>,
    pub stats: BTreeMap<String, AccountStats>,
    pub inbox_threads: usize,
    /// The first page and one more row, which moves up after an archive.
    pub inbox: Vec<Entry>,
    pub deep: Vec<Entry>,
    pub deep_more: bool,
    pub searches: Vec<Search>,
    /// The canonical conversations, account by account.
    pub canonical: Vec<Opening>,
    pub recent: Vec<Opening>,
    pub random: Vec<Opening>,
    pub archive: Vec<Entry>,
    pub star: Vec<Entry>,
    pub read: Vec<Entry>,
}

fn fnv(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes.iter().chain(&[0xff]) {
        *hash = (*hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

/// State of a conversation that every list row carries.
pub struct State<'a> {
    pub thread: &'a str,
    pub at: i64,
    pub count: u32,
    pub unread: bool,
    pub starred: bool,
    pub files: bool,
    pub folder: &'a str,
}
/// Digest of conversations in list order, and their number.
pub fn fingerprint<'a>(rows: impl Iterator<Item = State<'a>>) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut rows_seen = 0;
    for row in rows {
        fnv(&mut hash, row.thread.as_bytes());
        fnv(&mut hash, &row.at.to_le_bytes());
        fnv(&mut hash, &row.count.to_le_bytes());
        fnv(
            &mut hash,
            &[row.unread, row.starred, row.files].map(u8::from),
        );
        fnv(&mut hash, row.folder.as_bytes());
        rows_seen += 1;
    }
    format!("{hash:016x}/{rows_seen}")
}

// ------------------------------------------------- reference search model

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Column {
    #[default]
    Any,
    Sender,
    Recipients,
    Subject,
    Filename,
}
#[derive(Default)]
struct Filter {
    /// Each term is a phrase whose last word matches as a prefix.
    terms: Vec<(Column, Vec<String>)>,
    after: Option<i64>,
    before: Option<i64>,
    files: bool,
    unread: bool,
}

fn fold(c: char) -> char {
    match c {
        'é' | 'ë' | 'è' | 'ê' => 'e',
        'ü' | 'ú' => 'u',
        'í' => 'i',
        'ö' | 'ó' => 'o',
        'á' | 'ä' => 'a',
        other => other,
    }
}
/// The store's tokenizer for the characters the fixture uses: runs of letters
/// and digits, in lower case and without Latin diacritics.
fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.chars()
                .flat_map(char::to_lowercase)
                .map(fold)
                .collect()
        })
        .collect()
}
/// Unix time of a `YYYY-MM-DD` date.
fn day(text: &str) -> i64 {
    let part: Vec<i64> = text
        .split('-')
        .map(|part| part.parse().expect("a date"))
        .collect();
    let (year, month, day) = (part[0] - i64::from(part[1] <= 2), part[1], part[2]);
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    (era * 146_097 + days - 719_468) * 86_400
}
fn parse(query: &str) -> Filter {
    let mut filter = Filter::default();
    let mut quoted = false;
    let parts = query
        .split(|c: char| {
            if c == '"' {
                quoted = !quoted;
            }
            c.is_whitespace() && !quoted
        })
        .filter(|part| !part.is_empty())
        .map(|part| part.replace('"', ""));
    for part in parts {
        let (prefix, word) = part.split_once(':').unwrap_or(("", &part));
        let column = match prefix {
            "" => Column::Any,
            "from" => Column::Sender,
            "to" => Column::Recipients,
            "subject" => Column::Subject,
            "file" => Column::Filename,
            _ => {
                match (prefix, word) {
                    ("after", date) => filter.after = Some(day(date)),
                    ("before", date) => filter.before = Some(day(date)),
                    ("has", "attachment") => filter.files = true,
                    ("is", "unread") => filter.unread = true,
                    _ => panic!("the reference model does not know {part:?}"),
                }
                continue;
            }
        };
        let phrase = tokenize(word);
        assert!(!phrase.is_empty(), "empty search term in {query:?}");
        filter.terms.push((column, phrase));
    }
    filter
}
fn contains(words: &[String], phrase: &[String]) -> bool {
    let (last, head) = phrase.split_last().expect("a phrase has words");
    words.windows(phrase.len()).any(|window| {
        window[..head.len()] == *head && window[head.len()].starts_with(last.as_str())
    })
}

// ------------------------------------------------------- expected results

struct Fact {
    account: usize,
    ordinal: usize,
    entry: Entry,
    /// Message shown for the conversation: greatest time, then identifier.
    newest: (i64, String),
    folder: String,
    inbox: bool,
    unread: bool,
    starred: bool,
    files: bool,
    first_id: String,
    body_bytes: u64,
    /// Bit `n` is set when search `n` matches one of the messages.
    matches: u32,
}
impl Fact {
    fn opening(&self, name: &str) -> Opening {
        Opening {
            name: name.into(),
            entry: self.entry.clone(),
            first_id: self.first_id.clone(),
            last_id: self.newest.1.clone(),
            body_bytes: self.body_bytes,
        }
    }
}

struct Oracle {
    anchor: i64,
    accounts: Vec<Account>,
    searches: Vec<(Query, Filter)>,
    /// Matching messages per search.
    hits: Vec<usize>,
    facts: BTreeMap<(usize, String), Fact>,
    digests: Vec<Digest>,
    stats: Vec<AccountStats>,
    bodies: Vec<Vec<u64>>,
}

impl Oracle {
    fn new(anchor: i64) -> Self {
        let accounts = fixture::accounts().to_vec();
        let searches: Vec<_> = fixture::queries(anchor)
            .into_iter()
            .map(|query| {
                let filter = parse(&query.text);
                (query, filter)
            })
            .collect();
        assert!(searches.len() <= 32, "one bit per search");
        Self {
            anchor,
            hits: vec![0; searches.len()],
            searches,
            facts: BTreeMap::new(),
            digests: accounts.iter().map(|_| Digest::default()).collect(),
            stats: vec![AccountStats::default(); accounts.len()],
            bodies: vec![vec![]; accounts.len()],
            accounts,
        }
    }

    /// Bits of the searches that match this message.
    fn search(&mut self, account: usize, m: &Message) -> u32 {
        let sender = if m.sender_name.trim().is_empty() {
            &m.from
        } else {
            &m.sender_name
        };
        let files: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
        let columns = [
            tokenize(&format!("{} {sender}", m.from)),
            tokenize(&format!("{} {}", m.to.join(" "), m.cc.join(" "))),
            tokenize(&m.subject),
            tokenize(&files.join(" ")),
            tokenize(&m.body),
        ];
        let mut matches = 0;
        for (bit, (query, filter)) in self.searches.iter().enumerate() {
            let matched = query
                .account
                .is_none_or(|id| id == self.accounts[account].id)
                && filter.after.is_none_or(|from| m.at >= from)
                && filter.before.is_none_or(|to| m.at < to)
                && (!filter.files || !m.attachments.is_empty())
                && (!filter.unread || m.unread)
                && filter.terms.iter().all(|(column, phrase)| match column {
                    Column::Any => columns.iter().any(|words| contains(words, phrase)),
                    Column::Sender => contains(&columns[0], phrase),
                    Column::Recipients => contains(&columns[1], phrase),
                    Column::Subject => contains(&columns[2], phrase),
                    Column::Filename => contains(&columns[3], phrase),
                });
            if matched {
                matches |= 1 << bit;
                self.hits[bit] += 1;
            }
        }
        matches
    }

    /// Takes every message once, each account in index order.
    fn feed(&mut self, account: usize, m: &Message) {
        let matches = self.search(account, m);
        self.digests[account].message(m);
        self.bodies[account].push(m.body.len() as u64);
        let stats = &mut self.stats[account];
        stats.messages += 1;
        stats.unread_messages += usize::from(m.unread);
        stats.messages_with_files += usize::from(!m.attachments.is_empty());

        let fact = self
            .facts
            .entry((account, m.thread_id.clone()))
            .or_insert_with(|| Fact {
                account,
                ordinal: ordinal(&m.thread_id),
                entry: Entry {
                    account: m.account_id.clone(),
                    thread: m.thread_id.clone(),
                    at: m.at,
                    count: 0,
                },
                newest: (i64::MIN, String::new()),
                folder: String::new(),
                inbox: false,
                unread: false,
                starred: false,
                files: false,
                first_id: m.id.clone(),
                body_bytes: 0,
                matches: 0,
            });
        fact.entry.count += 1;
        fact.inbox |= m.folder == "inbox";
        fact.unread |= m.unread;
        fact.starred |= m.starred;
        fact.files |= !m.attachments.is_empty();
        fact.body_bytes += m.body.len() as u64;
        fact.matches |= matches;
        if (m.at, &m.id) > (fact.newest.0, &fact.newest.1) {
            fact.newest = (m.at, m.id.clone());
            fact.entry.at = m.at;
            fact.folder.clone_from(&m.folder);
        }
    }

    fn finish(mut self) -> Expect {
        // The engine's order: newest first, then account, then conversation.
        let mut all: Vec<&Fact> = self.facts.values().collect();
        all.sort_by(|a, b| {
            let (a, b) = (&a.entry, &b.entry);
            (b.at, &a.account, &a.thread).cmp(&(a.at, &b.account, &b.thread))
        });
        let inbox: Vec<&Fact> = all.iter().copied().filter(|fact| fact.inbox).collect();
        let page = |facts: &[&Fact], offset: usize, limit: usize| -> Vec<Entry> {
            let rows = facts.iter().skip(offset).take(limit);
            rows.map(|fact| fact.entry.clone()).collect()
        };

        let mut stats = BTreeMap::new();
        for (index, account) in self.accounts.iter().enumerate() {
            let own: Vec<&Fact> = all
                .iter()
                .copied()
                .filter(|fact| fact.account == index)
                .collect();
            let summary = &mut self.stats[index];
            summary.threads = own.len();
            for fact in &own {
                summary.inbox_threads += usize::from(fact.inbox);
                let size = fact.entry.count as usize;
                summary.longest = summary.longest.max(size);
                let class = [1, 2, 3, 5, 10, 30, 60]
                    .iter()
                    .take_while(|limit| size > **limit)
                    .count();
                summary.sizes[class] += 1;
            }
            summary.body_bytes = summarize(&self.bodies[index]);
            summary.digest = format!("{:016x}", self.digests[index].finish());
            summary.fingerprint = fingerprint(own.iter().map(|fact| State {
                thread: &fact.entry.thread,
                at: fact.entry.at,
                count: fact.entry.count,
                unread: fact.unread,
                starred: fact.starred,
                files: fact.files,
                folder: &fact.folder,
            }));
            stats.insert(account.id.clone(), summary.clone());
        }

        let searches = self
            .searches
            .iter()
            .enumerate()
            .map(|(bit, (query, _))| {
                let found: Vec<&Fact> = all
                    .iter()
                    .copied()
                    .filter(|fact| fact.matches >> bit & 1 == 1)
                    .collect();
                Search {
                    name: query.name.into(),
                    text: query.text.clone(),
                    account: query.account.map(String::from),
                    messages: self.hits[bit],
                    threads: found.len(),
                    page: page(&found, 0, PAGE),
                    more: found.len() > PAGE,
                }
            })
            .collect();

        let mut canonical = vec![];
        for (index, account) in self.accounts.iter().enumerate() {
            for (name, span, _) in fixture::canonical(account) {
                let fact = &self.facts[&(index, span.thread_id)];
                canonical.push(fact.opening(&format!("thread.{name}")));
            }
        }
        let mut rng = Rng(0x7261_6e64_6f6d);
        let random = (0..RANDOM_POOL)
            .map(|_| rng.pick(&all).opening("thread.random"))
            .collect();

        // Separate pools, so that no undo meets a later change to the same
        // conversation. The canonical ones keep their state.
        let mut used = BTreeSet::new();
        let mut pool = |facts: &[&Fact], fits: fn(&Fact) -> bool| -> Vec<Entry> {
            let mut chosen = vec![];
            for fact in facts.iter().step_by(2) {
                if chosen.len() < POOL
                    && fact.ordinal >= fixture::CANONICAL_LENGTHS.len()
                    && fits(fact)
                    && used.insert((fact.account, fact.ordinal))
                {
                    chosen.push(fact.entry.clone());
                }
            }
            chosen
        };
        let archive = pool(&inbox, |_| true);
        let star = pool(&all, |fact| !fact.starred);
        let read = pool(&all[1..], |fact| !fact.unread);
        assert!(
            [&archive, &star, &read].iter().all(|pool| pool.len() >= 8),
            "this few messages leave too few conversations to act on"
        );

        Expect {
            anchor: self.anchor,
            per_account: self.stats[0].messages,
            stats,
            inbox_threads: inbox.len(),
            inbox: page(&inbox, 0, PAGE + 1),
            deep: page(&inbox, DEEP_OFFSET, PAGE),
            deep_more: inbox.len() > DEEP_OFFSET + PAGE,
            searches,
            canonical,
            recent: inbox
                .iter()
                .take(POOL)
                .map(|fact| fact.opening("thread.recent"))
                .collect(),
            random,
            archive,
            star,
            read,
            accounts: self.accounts,
        }
    }
}

/// Position of a conversation in its account. Zero is the newest.
pub fn ordinal(thread: &str) -> usize {
    thread
        .rsplit_once("-t")
        .and_then(|(_, number)| number.parse().ok())
        .expect("a fixture conversation")
}

/// Expected results for the first `per_account` messages of each account.
pub fn expect(per_account: usize) -> Expect {
    let mut oracle = Oracle::new(fixture::ANCHOR);
    for (index, account) in fixture::accounts().iter().enumerate() {
        for start in (0..per_account).step_by(1_000) {
            let len = 1_000.min(per_account - start);
            for m in &fixture::fixture_page(account, start, len, fixture::ANCHOR).messages {
                oracle.feed(index, m);
            }
        }
    }
    oracle.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_search_model() {
        assert_eq!(
            tokenize("Re: Zoë Müller's INV-204 — USD 6.50"),
            ["re", "zoe", "muller", "s", "inv", "204", "usd", "6", "50"]
        );
        assert_eq!(day("1970-01-01"), 0);
        assert_eq!(day("2026-12-24"), fixture::ANCHOR);
        let filter = parse("\"contract renewal\" from:priya after:2026-01-02 has:attachment upd");
        assert_eq!(filter.terms.len(), 3);
        assert!(filter.files && !filter.unread);
        assert_eq!(filter.after, Some(day("2026-01-02")));
        let words = tokenize("the contract renewals are updated");
        assert!(contains(&words, &filter.terms[0].1));
        assert!(contains(&words, &filter.terms[2].1));
        assert!(!contains(&words, &tokenize("renewal contract")));
        assert!(!contains(&tokenize("contract"), &filter.terms[0].1));
    }

    #[test]
    fn pauses_have_the_requested_mean_and_range() {
        let mut rng = Rng(1);
        let mean = (0..20_000).map(|_| rng.exponential(20.0)).sum::<f64>() / 20_000.0;
        assert!((19.0..21.0).contains(&mean), "{mean}");
        let pauses: BTreeSet<u64> = (0..2_000).map(|_| rng.range((5, 9))).collect();
        assert_eq!(pauses, BTreeSet::from([5, 6, 7, 8, 9]));
    }

    /// A changed digest means changed mail: older numbers no longer compare.
    #[test]
    fn a_prefix_has_known_contents() {
        let expect = expect(400);
        assert_eq!(expect.per_account, 400);
        assert_eq!(expect.stats["work"].digest, "8af08e1a2ece45d0");
        assert_eq!(expect.stats["personal"].digest, "d663f0da75ba4ac5");
        assert_eq!(expect.inbox_threads, 132);
        assert_eq!(expect.inbox.len(), PAGE + 1);
        assert!(expect.deep.is_empty() && !expect.deep_more);
        assert_eq!(expect.canonical.len(), 10);

        let targets: BTreeSet<_> = [&expect.archive, &expect.star, &expect.read]
            .into_iter()
            .flatten()
            .map(|entry| (&entry.account, &entry.thread))
            .collect();
        let sum = expect.archive.len() + expect.star.len() + expect.read.len();
        assert_eq!(targets.len(), sum, "the action pools overlap");
        assert!(
            targets
                .iter()
                .all(|(_, thread)| ordinal(thread) >= fixture::CANONICAL_LENGTHS.len())
        );
    }
}
