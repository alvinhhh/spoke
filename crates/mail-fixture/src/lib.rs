//! Deterministic synthetic mailbox for benchmarks and cross-platform tests.
//!
//! This library uses only `spoke-model` and `std`. Output is a pure function of the arguments: no clock, no
//! floating point, no randomized hashing and no platform-dependent behavior.
//! The same call returns the same bytes on every target.
//!
//! Layout. Every account owns an endless sequence of messages numbered from
//! zero. Index 0 is the oldest message of the newest conversation and higher
//! indices are older mail. Messages `0..ACCOUNT_MESSAGES` are one block that
//! ends on a conversation boundary, so two accounts give exactly
//! `FIXTURE_MESSAGES`. Later blocks repeat the conversation sizes with new
//! content dated before the first block. They model backfill pages and never
//! contain the canonical conversations or the planted search terms.
//!
//! A Microsoft Graph account gets a work-shaped mailbox and a Gmail account
//! a personal-shaped one. Identifiers embed the account ID and the index.
use spoke_model::{Account, Attachment, Message, Page, Provider};
use std::sync::LazyLock;

/// Messages per account in the benchmark fixture.
pub const ACCOUNT_MESSAGES: usize = 25_000;
/// Messages in the two-account benchmark fixture.
pub const FIXTURE_MESSAGES: usize = 2 * ACCOUNT_MESSAGES;
/// 2026-12-24T00:00:00Z. The benchmark's anchor. No message is newer.
pub const ANCHOR: i64 = 1_798_070_400;
/// Seconds covered by the newest message of each conversation in one block.
pub const SPAN_SECONDS: i64 = 1_095 * 86_400;
/// Planted in `RARE_PER_ACCOUNT` messages of each account's first block.
pub const RARE_TERM: &str = "zephyrline";
pub const RARE_STRIDE: usize = 3_571;
pub const RARE_PHASE: usize = 17;
pub const RARE_PER_ACCOUNT: usize = 7;
/// Planted in exactly one message: work-shaped accounts, `UNIQUE_INDEX`.
pub const UNIQUE_TERM: &str = "obsidianlark";
pub const UNIQUE_INDEX: usize = 19_683;
/// Sizes of the five newest conversations of every account, newest first.
pub const CANONICAL_LENGTHS: [usize; 5] = [4, 1, 12, 40, 120];
pub const CANONICAL_NAMES: [&str; 5] = ["typical", "single", "medium", "long", "longest"];

const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

const fn mix(z: u64) -> u64 {
    let mut z = z.wrapping_add(GOLDEN);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// SplitMix64. Integer arithmetic only.
struct Rng(u64);
impl Rng {
    fn new(a: u64, b: u64) -> Self {
        Self(mix(a ^ mix(b)))
    }
    fn next(&mut self) -> u64 {
        let out = mix(self.0);
        self.0 = self.0.wrapping_add(GOLDEN);
        out
    }
    fn below(&mut self, n: u64) -> u64 {
        ((self.next() as u128 * n as u128) >> 64) as u64
    }
    fn range(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high - low + 1)
    }
    fn chance(&mut self, per_mille: u64) -> bool {
        self.below(1000) < per_mille
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
    /// Index below `n`, quadratically biased toward zero.
    fn skew(&mut self, n: usize) -> usize {
        let u = self.next() >> 32;
        let v = (u * u) >> 32;
        ((v * n as u64) >> 32) as usize
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Work,
    Personal,
}
fn profile(a: &Account) -> Profile {
    if a.provider == Provider::Graph {
        Profile::Work
    } else {
        Profile::Personal
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Conversation,
    Notification,
    Newsletter,
    Receipt,
}

/// The two benchmark accounts. They equal `fixtures/accounts.json`, so the
/// engine's `sample` operation accepts a store that already holds them.
pub fn accounts() -> [Account; 2] {
    [
        Account {
            id: "work".into(),
            provider: Provider::Graph,
            email: "alex@northwind.example".into(),
            name: "Alex Chen".into(),
            aliases: vec!["studio@northwind.example".into()],
            signature: "Best,\nAlex Chen\nNorthwind Studio".into(),
            sample: true,
        },
        Account {
            id: "personal".into(),
            provider: Provider::Gmail,
            email: "alex@harbor.example".into(),
            name: "Alex".into(),
            aliases: vec![],
            signature: "Cheers,\nAlex".into(),
            sample: true,
        },
    ]
}

// ---------------------------------------------------------------- layout

struct Layout {
    starts: Vec<u32>,
}
static WORK_LAYOUT: LazyLock<Layout> = LazyLock::new(|| Layout::build(Profile::Work));
static PERSONAL_LAYOUT: LazyLock<Layout> = LazyLock::new(|| Layout::build(Profile::Personal));

fn draw_length(p: Profile, rng: &mut Rng) -> usize {
    // (cumulative per ten thousand, shortest, longest)
    const WORK: [(u64, u64, u64); 10] = [
        (5200, 1, 1),
        (6900, 2, 2),
        (7900, 3, 3),
        (8500, 4, 4),
        (8900, 5, 5),
        (9400, 6, 8),
        (9750, 9, 15),
        (9930, 16, 30),
        (9990, 31, 60),
        (10000, 61, 120),
    ];
    const PERSONAL: [(u64, u64, u64); 9] = [
        (7200, 1, 1),
        (8500, 2, 2),
        (9100, 3, 3),
        (9400, 4, 4),
        (9600, 5, 5),
        (9830, 6, 8),
        (9950, 9, 15),
        (9990, 16, 30),
        (10000, 31, 60),
    ];
    let table: &[(u64, u64, u64)] = if p == Profile::Work { &WORK } else { &PERSONAL };
    let u = rng.below(10_000);
    for (limit, low, high) in table {
        if u < *limit {
            return rng.range(*low, *high) as usize;
        }
    }
    1
}

impl Layout {
    fn build(p: Profile) -> Self {
        let mut rng = Rng::new(0x6c61_796f_7574, p as u64);
        let mut starts = vec![0u32];
        let mut total = 0usize;
        for len in CANONICAL_LENGTHS {
            total += len;
            starts.push(total as u32);
        }
        while total < ACCOUNT_MESSAGES {
            total += draw_length(p, &mut rng).min(ACCOUNT_MESSAGES - total);
            starts.push(total as u32);
        }
        Self { starts }
    }
    fn of(p: Profile) -> &'static Layout {
        if p == Profile::Work {
            &WORK_LAYOUT
        } else {
            &PERSONAL_LAYOUT
        }
    }
    fn threads(&self) -> usize {
        self.starts.len() - 1
    }
    /// Conversation ordinal inside the block, its first offset and its size.
    fn locate(&self, offset: usize) -> (usize, usize, usize) {
        let t = self.starts.partition_point(|s| *s as usize <= offset) - 1;
        let first = self.starts[t] as usize;
        (t, first, self.starts[t + 1] as usize - first)
    }
}

/// Conversations in one `ACCOUNT_MESSAGES` block of this account.
pub fn thread_count(account: &Account) -> usize {
    Layout::of(profile(account)).threads()
}

/// Where a conversation sits: ordinal 0 is the newest of the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSpan {
    pub ordinal: usize,
    pub thread_id: String,
    /// Index of the oldest message. The rest follow contiguously.
    pub first: usize,
    pub len: usize,
}

pub fn thread_id(account: &Account, ordinal: usize) -> String {
    format!("{}-t{ordinal:06}", account.id)
}
pub fn message_id(account: &Account, index: usize) -> String {
    format!("{}-m{index:06}", account.id)
}
pub fn thread_span(account: &Account, ordinal: usize) -> ThreadSpan {
    let layout = Layout::of(profile(account));
    let (block, t) = (ordinal / layout.threads(), ordinal % layout.threads());
    let first = layout.starts[t] as usize;
    ThreadSpan {
        ordinal,
        thread_id: thread_id(account, ordinal),
        first: block * ACCOUNT_MESSAGES + first,
        len: layout.starts[t + 1] as usize - first,
    }
}
/// The conversation that owns message `index`.
pub fn thread_of(account: &Account, index: usize) -> ThreadSpan {
    let layout = Layout::of(profile(account));
    let (t, _, _) = layout.locate(index % ACCOUNT_MESSAGES);
    thread_span(account, (index / ACCOUNT_MESSAGES) * layout.threads() + t)
}

/// The five newest conversations of an account: name, span and subject.
pub fn canonical(account: &Account) -> Vec<(&'static str, ThreadSpan, &'static str)> {
    let subjects = canonical_subjects(profile(account));
    (0..CANONICAL_LENGTHS.len())
        .map(|i| (CANONICAL_NAMES[i], thread_span(account, i), subjects[i]))
        .collect()
}
fn canonical_subjects(p: Profile) -> &'static [&'static str; 5] {
    const WORK: [&str; 5] = [
        "Harborview launch checklist",
        "Parking validation for Thursday",
        "Lanternfish contract redlines",
        "Copperfield migration cutover plan",
        "Ironbridge incident review and follow-ups",
    ];
    const PERSONAL: [&str; 5] = [
        "Maplewood cabin weekend",
        "Dinner on Friday",
        "Foxglove garden club plant sale",
        "Driftwood reunion planning",
        "Windmere house hunt \u{2014} listings and notes",
    ];
    if p == Profile::Work { &WORK } else { &PERSONAL }
}

// ------------------------------------------------------------ vocabulary

const COMMON_WORDS: &str = "the to and a of for in is on that we this with be will you i it have our \
are can at as please if not from by your or an was but they all has would about so more need been \
there what when up out do time new get one their any which also just let know could should next \
into week work some may day like these me them make over still now here see how two good only back \
after first want most take us than other well before going today call then no both plan had does \
last between send sure through each done question report set while date same many during help \
check much few start once end data point per every got looking working own later down long since \
note below above great really think follow able even meeting update email details change list \
number already again another around available because being best better big bit business come \
company confirm current customer days did different doing early either enough feedback find \
following forward give given go group hand hope however idea important include information issue \
keep kind least left less line little look made main might month morning move must name needed \
never off office often old open others part past people place possible present probably process \
provide put quick quite rather ready right running say second seems sent several share short side \
small something soon sorry sounds started state step taking talk tell thing things those though \
thought three together tomorrow too top try turn under until use used very via view wait way went \
were whether who why within without wondering yes yet year years account action added adding \
address agree ahead almost along although always amount answer anyone anything approach area ask \
asked attached attention away based become begin behind believe beyond block bring brought build \
called came cannot care case cause certain chance clear close closed code coming comment common \
complete concern consider contact content continue copy correct cost couple course cover create \
decision deliver direct discuss document draft drive drop due edit effort else ensure entire \
especially estimate evening event ever everyone everything exactly example expect experience extra \
fact fairly far feel felt file final finally finish fit five fix focus form found four free full \
further future general getting goal gone half handle happen happy hard having head hear heard high \
hold home hour hours huge impact improve initial input instead interest internal item items join \
key large late latest lead learn leave level life light likely limit link live local longer lot \
low major making manage mark matter maybe mean means mention message middle mind minor minute \
minutes miss moving myself near nearly needs night nothing notice numbers offer okay online option \
options original outside overall page pass pay perfect perhaps person phone pick piece plans play \
plus points position post pretty previous price prior priority problem product progress public \
pull push quality rate reach read real reason recent record regarding related remember remove \
reply request required rest result results return room round run safe said sales save saw schedule \
scope search seen sense series service setup shared ship show sign similar simple single site size \
slightly slow smaller solution someone source space speak specific spend staff stage standard \
status stay stop story strong stuff subject submit such suggest summary support system table taken \
target task tasks test testing thank therefore third ticket times timeline title total touch track \
type understand unless updated updates upload user users usually value version visit wanted \
weekend weeks welcome whole wide window wish word works worth write written wrong yesterday zero \
monday tuesday wednesday thursday friday";

struct Vocabulary {
    words: Vec<&'static str>,
    cumulative: Vec<u64>,
}
static VOCABULARY: LazyLock<Vocabulary> = LazyLock::new(|| {
    let mut words: Vec<&'static str> = vec![];
    for word in COMMON_WORDS.split_ascii_whitespace() {
        if !words.contains(&word) {
            words.push(word);
        }
    }
    let mut total = 0u64;
    let cumulative = (0..words.len() as u64)
        .map(|rank| {
            total += 1_000_000 / (rank + 3);
            total
        })
        .collect();
    Vocabulary { words, cumulative }
});
impl Vocabulary {
    fn sample(&self, rng: &mut Rng) -> &'static str {
        let x = rng.below(*self.cumulative.last().unwrap());
        self.words[self.cumulative.partition_point(|c| *c <= x)]
    }
}

const SYLLABLES: [&str; 40] = [
    "ka", "lo", "mi", "ren", "tu", "sa", "vel", "dor", "an", "eth", "ix", "or", "um", "pra", "qui",
    "zen", "bel", "cor", "dra", "fen", "gal", "hin", "jor", "kel", "lum", "mar", "nox", "pel",
    "ras", "sol", "tor", "ul", "vin", "wes", "xan", "yor", "zul", "bri", "cla", "sto",
];
fn coined(code: u64, out: &mut String) {
    let code = code % 64_000;
    out.push_str(SYLLABLES[(code % 40) as usize]);
    out.push_str(SYLLABLES[(code / 40 % 40) as usize]);
    out.push_str(SYLLABLES[(code / 1600) as usize]);
}

type Topic = (&'static str, &'static str, &'static str);
const WORK_TOPICS: [Topic; 40] = [
    ("budget", "review", "Finance"),
    ("contract", "renewal", "Clients"),
    ("launch", "checklist", ""),
    ("roadmap", "planning", ""),
    ("hiring", "loop", ""),
    ("quarterly", "forecast", "Finance"),
    ("security", "audit", ""),
    ("design", "critique", ""),
    ("pricing", "proposal", "Clients"),
    ("vendor", "onboarding", ""),
    ("expense", "policy", "Finance"),
    ("offsite", "agenda", "Travel"),
    ("conference", "travel", "Travel"),
    ("invoice", "dispute", "Finance"),
    ("customer", "escalation", "Clients"),
    ("release", "notes", ""),
    ("incident", "postmortem", ""),
    ("performance", "cycle", ""),
    ("training", "session", ""),
    ("board", "deck", ""),
    ("legal", "redlines", "Clients"),
    ("partner", "introduction", "Clients"),
    ("migration", "runbook", ""),
    ("survey", "results", ""),
    ("press", "briefing", ""),
    ("workshop", "signup", ""),
    ("equipment", "request", ""),
    ("payroll", "change", "Finance"),
    ("benefits", "enrollment", ""),
    ("renewal", "quote", "Clients"),
    ("analytics", "dashboard", ""),
    ("capacity", "planning", ""),
    ("support", "rotation", ""),
    ("accessibility", "audit", ""),
    ("localization", "rollout", ""),
    ("procurement", "approval", "Finance"),
    ("retention", "experiment", ""),
    ("billing", "migration", "Finance"),
    ("compliance", "training", ""),
    ("office", "move", ""),
];
const PERSONAL_TOPICS: [Topic; 24] = [
    ("dinner", "plans", "Family"),
    ("weekend", "trip", "Travel"),
    ("school", "pickup", "Family"),
    ("birthday", "party", "Family"),
    ("flight", "itinerary", "Travel"),
    ("apartment", "lease", ""),
    ("dentist", "appointment", ""),
    ("book", "club", ""),
    ("soccer", "practice", "Family"),
    ("holiday", "photos", "Family"),
    ("recipe", "swap", ""),
    ("car", "service", ""),
    ("tax", "documents", "Finance"),
    ("insurance", "renewal", "Finance"),
    ("camping", "gear", "Travel"),
    ("garage", "sale", ""),
    ("volunteer", "shift", ""),
    ("wedding", "rsvp", "Family"),
    ("vet", "checkup", ""),
    ("piano", "lessons", "Family"),
    ("neighborhood", "cleanup", ""),
    ("reunion", "planning", "Family"),
    ("moving", "boxes", ""),
    ("gym", "schedule", ""),
];

const FIRST_NAMES: [&str; 64] = [
    "Priya",
    "Dana",
    "Marcus",
    "Elena",
    "Tomas",
    "Aiko",
    "Noor",
    "Felix",
    "Grace",
    "Hugo",
    "Ines",
    "Jonas",
    "Kira",
    "Liam",
    "Maya",
    "Nils",
    "Olga",
    "Pavel",
    "Quinn",
    "Rosa",
    "Sven",
    "Tara",
    "Uma",
    "Victor",
    "Wendy",
    "Xavier",
    "Yara",
    "Zane",
    "Amara",
    "Bruno",
    "Chlo\u{e9}",
    "Diego",
    "Esther",
    "Farid",
    "Gwen",
    "Hana",
    "Ivan",
    "Jade",
    "Kofi",
    "Lena",
    "Mateo",
    "Nadia",
    "Omar",
    "Petra",
    "Rafael",
    "Sofia",
    "Theo",
    "Ulla",
    "Vera",
    "Wes",
    "Ximena",
    "Yusuf",
    "Zo\u{eb}",
    "Anders",
    "Beatriz",
    "Cedric",
    "Daphne",
    "Emil",
    "Fatima",
    "Goran",
    "Heidi",
    "Idris",
    "Jos\u{e9}",
    "Katya",
];
const LAST_NAMES: [&str; 64] = [
    "Raman",
    "Whitfield",
    "Okafor",
    "Lindqvist",
    "Moreau",
    "Tanaka",
    "Haddad",
    "Brandt",
    "Castillo",
    "Novak",
    "Petrov",
    "Schwartz",
    "Nakamura",
    "O'Brien",
    "Fernandez",
    "Kowalski",
    "Jensen",
    "Dubois",
    "Rossi",
    "Yilmaz",
    "Andersson",
    "Mbeki",
    "Silva",
    "Kaplan",
    "Larsen",
    "M\u{fc}ller",
    "Ortega",
    "Popescu",
    "Quist",
    "Rahman",
    "Sato",
    "Thackeray",
    "Ueda",
    "Vasquez",
    "Walker",
    "Xu",
    "Young",
    "Zielinski",
    "Abara",
    "Becker",
    "Costa",
    "Demir",
    "Eklund",
    "Fischer",
    "Garc\u{ed}a",
    "Hoffman",
    "Ito",
    "Janssen",
    "Keller",
    "Lopez",
    "Martin",
    "Nguyen",
    "Olsen",
    "Park",
    "Quintero",
    "Reyes",
    "Suzuki",
    "Torres",
    "Usman",
    "Volkov",
    "Weber",
    "Xiong",
    "Yamada",
    "Zhou",
];
const WORK_DOMAINS: [&str; 24] = [
    "contoso.example",
    "fabrikam.example",
    "alderbrook.example",
    "bramblewick.example",
    "cinderfield.example",
    "dunmore.example",
    "elmhurst.example",
    "fairmont.example",
    "greyfriars.example",
    "hollowell.example",
    "inglewood.example",
    "juniperlabs.example",
    "kingsbridge.example",
    "larkspur.example",
    "meridian.example",
    "norcross.example",
    "oakhaven.example",
    "pinecrest.example",
    "quarrystone.example",
    "redfern.example",
    "stonebridge.example",
    "thornbury.example",
    "upland.example",
    "vantage.example",
];
const PERSONAL_DOMAINS: [&str; 6] = [
    "postbox.example",
    "mailhaven.example",
    "inboxly.example",
    "letterbird.example",
    "skymail.example",
    "harbor.example",
];

type Sender = (&'static str, &'static str);
const WORK_NOTIFIERS: [Sender; 8] = [
    ("Tracker", "notifications@tracker.example"),
    ("CI", "builds@ci.example"),
    ("Calendar", "calendar@scheduler.example"),
    ("Docs", "comments@docs.example"),
    ("Helpdesk", "support@helpdesk.example"),
    ("Deploybot", "deploy@ops.example"),
    ("HR Portal", "no-reply@hrportal.example"),
    ("Expenses", "no-reply@expenses.example"),
];
const WORK_PUBLISHERS: [Sender; 4] = [
    ("Industry Weekly", "news@industryweekly.example"),
    ("Product Digest", "digest@productdigest.example"),
    ("Engineering Blog", "blog@engblog.example"),
    ("Analyst Brief", "brief@analystbrief.example"),
];
const WORK_VENDORS: [Sender; 3] = [
    ("Cloudhost Billing", "billing@cloudhost.example"),
    ("Seatly", "receipts@seatly.example"),
    ("Travel Desk", "bookings@traveldesk.example"),
];
const PERSONAL_NOTIFIERS: [Sender; 6] = [
    ("Harbor Bank Alerts", "alerts@harborbank.example"),
    ("Parcel Tracker", "tracking@parcels.example"),
    ("Friendfeed", "notify@friendfeed.example"),
    ("School Portal", "no-reply@schoolportal.example"),
    ("Account Security", "security@accounts.example"),
    ("Clinic", "reminders@clinic.example"),
];
const PERSONAL_PUBLISHERS: [Sender; 12] = [
    ("The Weekly Digest", "news@weeklydigest.example"),
    ("Deal Finder", "deals@dealfinder.example"),
    ("Recipe Box", "hello@recipebox.example"),
    ("Trailhead", "news@trailhead.example"),
    ("City Events", "events@cityevents.example"),
    ("Bookish", "picks@bookish.example"),
    ("Style Notes", "mail@stylenotes.example"),
    ("Gadget Wire", "wire@gadgetwire.example"),
    ("Garden Journal", "letters@gardenjournal.example"),
    ("Movie Night", "tonight@movienight.example"),
    ("Fit Daily", "coach@fitdaily.example"),
    ("Travel Deals", "offers@traveldeals.example"),
];
const PERSONAL_VENDORS: [Sender; 6] = [
    ("Marketplace", "orders@marketplace.example"),
    ("Grocer", "receipts@grocer.example"),
    ("Rideshare", "receipts@rideshare.example"),
    ("Streamly", "billing@streamly.example"),
    ("Utility Co", "billing@utilityco.example"),
    ("Airline", "tickets@airline.example"),
];
const PROJECTS: [&str; 8] = [
    "atlas", "beacon", "cascade", "delta", "ember", "falcon", "granite", "horizon",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Civil date of a Unix time in UTC: year, month 1 to 12, day 1 to 31.
pub fn civil(at: i64) -> (i64, u32, u32) {
    let z = at.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}
/// `YYYY-MM-DD`, the form the search date filters accept.
pub fn iso_date(at: i64) -> String {
    let (y, m, d) = civil(at);
    format!("{y:04}-{m:02}-{d:02}")
}
fn short_date(at: i64) -> String {
    let (y, m, d) = civil(at);
    format!("{} {d}, {y}", MONTHS[m as usize - 1])
}

fn capitalize(word: &str, out: &mut String) {
    let mut chars = word.chars();
    if let Some(first) = chars.next() {
        out.extend(first.to_uppercase());
        out.push_str(chars.as_str());
    }
}
/// Lowercase ASCII form of a name for an address local part.
fn ascii(name: &str) -> String {
    name.chars()
        .filter_map(|c| match c {
            '\u{e9}' | '\u{eb}' => Some('e'),
            '\u{fc}' => Some('u'),
            '\u{ed}' => Some('i'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Standard padded base64.
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------- people

struct Person {
    first: &'static str,
    name: String,
    email: String,
}
fn domain_of(email: &str) -> &str {
    email.rsplit_once('@').map_or("fixture.example", |x| x.1)
}
fn person(a: &Account, p: Profile, index: usize) -> Person {
    let h = mix(0x7065_6f70_6c65 ^ (index as u64) << 8 ^ p as u64);
    let first = FIRST_NAMES[(h % 64) as usize];
    let last = LAST_NAMES[(h >> 8) as usize % 64];
    let domain = match p {
        // The first sixty work contacts are colleagues on the account's own domain.
        Profile::Work if index < 60 => domain_of(&a.email),
        Profile::Work => WORK_DOMAINS[(h >> 16) as usize % WORK_DOMAINS.len()],
        Profile::Personal => PERSONAL_DOMAINS[(h >> 16) as usize % PERSONAL_DOMAINS.len()],
    };
    Person {
        first,
        name: format!("{first} {last}"),
        email: format!("{}.{}@{domain}", ascii(first), ascii(last)),
    }
}

// --------------------------------------------------------------- threads

struct Thread<'a> {
    account: &'a Account,
    profile: Profile,
    seed: u64,
    span: ThreadSpan,
    canonical: Option<usize>,
    kind: Kind,
    topic: Topic,
    people: Vec<Person>,
    automated: Sender,
    folder: &'static str,
    unread_tail: usize,
    starred: Option<usize>,
    labels: Vec<String>,
    subject: String,
    /// Sent time of every message, oldest first.
    times: Vec<i64>,
    /// Author of every message: 0 is the account owner, k is `people[k - 1]`.
    authors: Vec<u8>,
    jargon: [u64; 6],
}

impl<'a> Thread<'a> {
    fn new(account: &'a Account, ordinal: usize, anchor: i64) -> Self {
        let p = profile(account);
        let layout = Layout::of(p);
        let span = thread_span(account, ordinal);
        let seed = mix(fnv(account.id.as_bytes()) ^ mix(ordinal as u64 ^ 0x7468_7265_6164));
        let mut rng = Rng::new(seed, 1);
        let canonical = (ordinal < CANONICAL_LENGTHS.len()).then_some(ordinal);
        let recent =
            ordinal % layout.threads() < layout.threads() / 25 && ordinal < layout.threads();
        let len = span.len;

        let roll = rng.below(1000);
        let mut kind = match p {
            Profile::Work if roll < 560 => Kind::Conversation,
            Profile::Work if roll < 850 => Kind::Notification,
            Profile::Work if roll < 950 => Kind::Newsletter,
            Profile::Work => Kind::Receipt,
            Profile::Personal if roll < 240 => Kind::Conversation,
            Profile::Personal if roll < 420 => Kind::Notification,
            Profile::Personal if roll < 800 => Kind::Newsletter,
            Profile::Personal => Kind::Receipt,
        };
        let long_roll = rng.chance(if p == Profile::Work { 800 } else { 600 });
        if len >= 3 && matches!(kind, Kind::Newsletter | Kind::Receipt) {
            kind = if long_roll {
                Kind::Conversation
            } else {
                Kind::Notification
            };
        }
        if canonical.is_some() {
            kind = Kind::Conversation;
        }

        let topics: &[Topic] = if p == Profile::Work {
            &WORK_TOPICS
        } else {
            &PERSONAL_TOPICS
        };
        let topic = topics[rng.skew(topics.len())];
        let pool = if p == Profile::Work { 600 } else { 220 };
        let wanted = (1 + rng.below(4) as usize).min(len.max(1));
        let mut picked: Vec<usize> = vec![];
        for _ in 0..wanted * 3 {
            let candidate = rng.skew(pool);
            if !picked.contains(&candidate) {
                picked.push(candidate);
            }
            if picked.len() == wanted {
                break;
            }
        }
        let people: Vec<Person> = picked.iter().map(|i| person(account, p, *i)).collect();
        let automated = match (p, kind) {
            (Profile::Work, Kind::Newsletter) => *rng.pick(&WORK_PUBLISHERS),
            (Profile::Work, Kind::Receipt) => *rng.pick(&WORK_VENDORS),
            (Profile::Work, _) => *rng.pick(&WORK_NOTIFIERS),
            (Profile::Personal, Kind::Newsletter) => *rng.pick(&PERSONAL_PUBLISHERS),
            (Profile::Personal, Kind::Receipt) => *rng.pick(&PERSONAL_VENDORS),
            (Profile::Personal, _) => *rng.pick(&PERSONAL_NOTIFIERS),
        };

        let (spam, trash, inbox) = (
            rng.chance(15),
            rng.chance(30),
            rng.chance(if recent { 720 } else { 110 }),
        );
        let folder = if canonical.is_some() {
            "inbox"
        } else if spam && kind != Kind::Conversation {
            "spam"
        } else if trash {
            "trash"
        } else if inbox {
            "inbox"
        } else {
            "archive"
        };

        let unread_roll = rng.below(1000);
        let tail_roll = 1 + rng.below(3) as usize;
        let unread_tail = match canonical {
            Some(0) | Some(1) => 1,
            Some(4) => 2,
            Some(_) => 0,
            None if folder == "trash" => 0,
            None if kind == Kind::Conversation => {
                if unread_roll < if recent { 280 } else { 12 } {
                    tail_roll.min(len)
                } else {
                    0
                }
            }
            None => {
                if unread_roll < if recent { 450 } else { 90 } {
                    len
                } else {
                    0
                }
            }
        };
        let star_roll = rng.below(1000);
        let star_last = rng.chance(500);
        let starred = (canonical.is_none()
            && star_roll < if kind == Kind::Conversation { 22 } else { 6 })
        .then_some(if star_last { len - 1 } else { 0 });

        let mut labels = vec![];
        let (important, topical) = (rng.chance(80), rng.chance(250));
        match kind {
            Kind::Newsletter => labels.push(
                if p == Profile::Personal {
                    "CATEGORY_PROMOTIONS"
                } else {
                    "Newsletters"
                }
                .into(),
            ),
            Kind::Receipt => labels.push(
                if p == Profile::Personal {
                    "Receipts"
                } else {
                    "Finance"
                }
                .into(),
            ),
            Kind::Conversation => {
                if important && canonical.is_none() {
                    labels.push("Important".into());
                }
                if topical && !topic.2.is_empty() {
                    labels.push(topic.2.into());
                }
            }
            Kind::Notification => {}
        }

        // Newest message of conversation `ordinal` is strictly newer than
        // that of `ordinal + 1`: each owns one step of the block's span.
        let step = SPAN_SECONDS / layout.threads() as i64;
        let end = anchor - ordinal as i64 * step - rng.below(step as u64) as i64;
        let mut times = vec![end; len];
        for position in (0..len.saturating_sub(1)).rev() {
            let roll = rng.below(1000);
            let gap = if roll < 500 {
                rng.range(60, 3_600)
            } else if roll < 800 {
                rng.range(3_600, 28_800)
            } else if roll < 950 {
                rng.range(28_800, 172_800)
            } else {
                rng.range(172_800, 777_600)
            };
            times[position] = times[position + 1] - gap as i64;
        }

        let mut authors = vec![1u8; len];
        if kind == Kind::Conversation {
            let mine = if p == Profile::Work {
                (280, 300)
            } else {
                (150, 200)
            };
            for (position, author) in authors.iter_mut().enumerate() {
                let own = if position == 0 {
                    rng.chance(mine.0)
                } else {
                    rng.chance(mine.1 + if position % 2 == 1 { 250 } else { 0 })
                };
                let other = 1 + rng.below(people.len() as u64) as u8;
                *author = if own { 0 } else { other };
            }
            if canonical.is_some() {
                // A canonical conversation opens and ends with received mail.
                authors[0] = 1;
                if authors[len - 1] == 0 {
                    authors[len - 1] = 1;
                }
            }
        }
        let mut jargon = [0u64; 6];
        for word in &mut jargon {
            *word = rng.below(64_000);
        }

        let mut thread = Self {
            account,
            profile: p,
            seed,
            span,
            canonical,
            kind,
            topic,
            people,
            automated,
            folder,
            unread_tail,
            starred,
            labels,
            subject: String::new(),
            times,
            authors,
            jargon,
        };
        thread.subject = thread.title(&mut rng);
        thread
    }

    fn title(&self, rng: &mut Rng) -> String {
        let (one, two, _) = self.topic;
        let mut upper = String::new();
        capitalize(one, &mut upper);
        let number = rng.range(1_000, 99_999);
        let style = rng.below(8);
        let dated = rng.chance(120);
        let end = *self.times.last().unwrap();
        match self.kind {
            _ if self.canonical.is_some() => {
                canonical_subjects(self.profile)[self.span.ordinal].into()
            }
            Kind::Conversation => {
                let mut s = match style {
                    0 => format!("{upper} {two}"),
                    1 => format!("{upper} {two} \u{2014} next steps"),
                    2 => format!("Question about the {one} {two}"),
                    3 => format!("{upper} {two} for {}", self.people[0].first),
                    4 => format!("Notes from the {one} {two}"),
                    5 => format!("Updated {one} {two}"),
                    6 => format!("{upper} {two} follow-up"),
                    _ => format!("Quick sync on {one} {two}"),
                };
                if dated {
                    s.push_str(&format!(" ({})", short_date(end)));
                }
                s
            }
            Kind::Notification if self.profile == Profile::Work => {
                let project = PROJECTS[(number % 8) as usize];
                match style {
                    0 => format!("[{project}] Build failed #{number}"),
                    1 => format!("[{project}] Deploy finished #{number}"),
                    2 => format!("[{project}] Review requested #{number}"),
                    3 => format!("[{project}] Comment added to #{number}"),
                    4 => format!("Ticket SUP-{number} updated"),
                    5 => format!("Reminder: {one} {two} at {}:30", 8 + number % 9),
                    6 => format!("Invitation: {upper} {two}"),
                    _ => format!("[{project}] Status changed #{number}"),
                }
            }
            Kind::Notification => match style {
                0 => "Your package is out for delivery".into(),
                1 => "New sign-in to your account".into(),
                2 => format!("Payment due {}", short_date(end + 7 * 86_400)),
                3 => format!("{} mentioned you", self.people[0].first),
                4 => format!("Appointment reminder for {}", short_date(end + 2 * 86_400)),
                5 => format!("Delivery update for order {number}"),
                6 => "Your statement is ready".into(),
                _ => format!("Reminder: {one} {two}"),
            },
            Kind::Newsletter => {
                let vocabulary = &*VOCABULARY;
                let mut headline = String::new();
                capitalize(vocabulary.sample(rng), &mut headline);
                let (second, third) = (vocabulary.sample(rng), vocabulary.sample(rng));
                match style % 3 {
                    0 => format!("{}: {headline} {second} {third}", self.automated.0),
                    1 => format!("This week: {one} {two} and more"),
                    _ => format!("{} {second} ideas for your {third}", 3 + number % 9),
                }
            }
            Kind::Receipt => match style % 4 {
                0 => format!("Your receipt from {} #{number}", self.automated.0),
                1 => format!("Invoice INV-{number} from {}", self.automated.0),
                2 => format!("Order {number} confirmed"),
                _ => format!(
                    "Payment received: USD {}.{:02}",
                    number % 900 + 9,
                    number % 100
                ),
            },
        }
    }

    /// Display name and address of the author at `position`.
    fn author(&self, position: usize) -> (&str, &str) {
        match (self.kind, self.authors[position]) {
            (Kind::Conversation, 0) => (&self.account.name, &self.account.email),
            (Kind::Conversation, k) => {
                let who = &self.people[k as usize - 1];
                (&who.name, &who.email)
            }
            _ => self.automated,
        }
    }
    fn internet_id(&self, position: usize) -> String {
        format!(
            "{}@{}",
            message_id(self.account, self.span.first + position),
            domain_of(self.author(position).1)
        )
    }

    /// The part of a message its author wrote, without greeting or quote.
    fn prose(&self, position: usize, limit: usize) -> String {
        let index = self.span.first + position;
        let mut rng = Rng::new(self.seed ^ 0x70_726f_7365, index as u64);
        let roll = rng.below(1000);
        let bounds: [(u64, u64, u64); 6] = match self.kind {
            Kind::Newsletter => [
                (100, 80, 200),
                (450, 200, 500),
                (800, 500, 1100),
                (960, 1100, 2000),
                (995, 2000, 3500),
                (1000, 3500, 6000),
            ],
            Kind::Notification | Kind::Receipt => [
                (450, 10, 30),
                (850, 30, 80),
                (970, 80, 160),
                (995, 160, 320),
                (999, 320, 600),
                (1000, 600, 900),
            ],
            Kind::Conversation => [
                (250, 12, 40),
                (600, 40, 120),
                (850, 120, 300),
                (960, 300, 700),
                (995, 700, 1800),
                (1000, 1800, 6000),
            ],
        };
        let (_, low, high) = bounds
            .iter()
            .find(|b| roll < b.0)
            .copied()
            .unwrap_or(bounds[0]);
        let words = (rng.range(low, high) as usize).min(limit);
        let vocabulary = &*VOCABULARY;
        let mut out = String::with_capacity(words * 7);
        let (mut written, mut sentences) = (0, 0);
        while written < words {
            if sentences > 0 {
                let paragraph = rng.chance(280);
                out.push_str(if paragraph { "\n\n" } else { " " });
                if paragraph && self.kind == Kind::Conversation && rng.chance(350) {
                    out.push_str("About the ");
                    out.push_str(self.topic.0);
                    out.push(' ');
                    out.push_str(self.topic.1);
                    out.push_str(": ");
                }
            }
            let length = (rng.range(5, 18) as usize).min(words - written);
            for word in 0..length {
                if word > 0 {
                    out.push(' ');
                }
                let roll = rng.below(1000);
                if roll < 850 {
                    let token = vocabulary.sample(&mut rng);
                    if word == 0 {
                        capitalize(token, &mut out);
                    } else {
                        out.push_str(token);
                    }
                } else if roll < 900 {
                    let own = *rng.pick(&self.jargon);
                    coined(own, &mut out);
                } else if roll < 950 {
                    let any = rng.below(64_000);
                    coined(any, &mut out);
                } else {
                    out.push_str(&rng.range(1_000, 999_999).to_string());
                }
            }
            written += length;
            sentences += 1;
            let roll = rng.below(1000);
            out.push(if roll < 890 {
                '.'
            } else if roll < 970 {
                '?'
            } else {
                '!'
            });
        }
        out
    }

    fn body(&self, position: usize, at: i64) -> String {
        let index = self.span.first + position;
        let mut rng = Rng::new(self.seed ^ 0x626f_6479, index as u64);
        let number = rng.range(10_000, 999_999);
        let quote = rng.chance(550);
        let host = domain_of(self.automated.1);
        let mut out = String::new();
        match self.kind {
            Kind::Conversation => {
                let mine = self.authors[position] == 0;
                let to = if mine {
                    self.people[0].first
                } else {
                    self.account.name.split(' ').next().unwrap_or("there")
                };
                out.push_str(if number.is_multiple_of(3) {
                    "Hello "
                } else {
                    "Hi "
                });
                out.push_str(to);
                out.push_str(",\n\n");
                if position == 0 || number % 5 < 3 {
                    out.push_str("Regarding the ");
                    out.push_str(self.topic.0);
                    out.push(' ');
                    out.push_str(self.topic.1);
                    out.push_str(". ");
                }
                out.push_str(&self.prose(position, usize::MAX));
                out.push_str(if number.is_multiple_of(2) {
                    "\n\nThanks,\n"
                } else {
                    "\n\nBest,\n"
                });
                if mine {
                    out.push_str(&self.account.signature);
                } else {
                    out.push_str(self.people[self.authors[position] as usize - 1].first);
                }
                if position > 0 && quote {
                    let earlier = self.author(position - 1).0;
                    out.push_str(&format!(
                        "\n\nOn {}, {earlier} wrote:\n",
                        short_date(self.times[position - 1])
                    ));
                    for line in self.prose(position - 1, 60).lines() {
                        out.push_str("> ");
                        out.push_str(line);
                        out.push('\n');
                    }
                }
            }
            Kind::Notification => {
                out.push_str(&self.subject);
                out.push_str("\n\n");
                out.push_str(&self.prose(position, usize::MAX));
                out.push_str(&format!("\n\nView: https://{host}/item/{number}\n"));
                if number.is_multiple_of(2) {
                    out.push_str(
                        "You are receiving this because you are subscribed to this thread.\n",
                    );
                }
            }
            Kind::Newsletter => {
                out.push_str(self.automated.0);
                out.push_str(&format!(" \u{2014} issue {}\n\n", number % 400 + 1));
                out.push_str(&self.prose(position, usize::MAX));
                out.push_str(&format!(
                    "\n\nRead more: https://{host}/a/{number}\n\nYou received this email because you subscribed to {}.\nUnsubscribe: https://{host}/unsubscribe?u={number}\n",
                    self.automated.0
                ));
            }
            Kind::Receipt => {
                out.push_str(&format!(
                    "Thank you for your order.\n\nOrder {number}\nDate: {}\n\n",
                    short_date(at)
                ));
                let mut total = 0;
                for _ in 0..rng.range(1, 6) {
                    let cents = rng.range(299, 48_999);
                    total += cents;
                    out.push_str("- ");
                    coined(rng.below(64_000), &mut out);
                    out.push_str(&format!(
                        " x{}  USD {}.{:02}\n",
                        rng.range(1, 4),
                        cents / 100,
                        cents % 100
                    ));
                }
                out.push_str(&format!(
                    "\nTotal: USD {}.{:02}\nInvoice INV-{number} is on file.\n\n",
                    total / 100,
                    total % 100
                ));
                out.push_str(&self.prose(position, usize::MAX));
                out.push_str("\n\nQuestions about this charge? Reply to this email.\n");
            }
        }
        if index < ACCOUNT_MESSAGES {
            if index % RARE_STRIDE == RARE_PHASE {
                out.push_str(&format!("\n\nReference: {RARE_TERM} {number}.\n"));
            }
            if self.profile == Profile::Work && index == UNIQUE_INDEX {
                out.push_str(&format!("\n\nArchive key: {UNIQUE_TERM} {number}.\n"));
            }
        }
        out
    }

    fn attachments(&self, position: usize) -> Vec<Attachment> {
        let index = self.span.first + position;
        let mut rng = Rng::new(self.seed ^ 0x66_696c_6573, index as u64);
        let odds = match (self.kind, self.profile) {
            (Kind::Conversation, Profile::Work) => 90,
            (Kind::Conversation, Profile::Personal) => 40,
            (Kind::Receipt, _) => 350,
            (Kind::Notification, _) => 10,
            (Kind::Newsletter, _) => 0,
        };
        if !rng.chance(odds) {
            return vec![];
        }
        let count = if rng.chance(800) { 1 } else { rng.range(2, 3) };
        (0..count)
            .map(|_| {
                let number = rng.range(1_000, 99_999);
                let (name, mime) = match (self.kind, rng.below(6)) {
                    (Kind::Receipt, _) => (format!("invoice-{number}.pdf"), "application/pdf"),
                    (_, 0) => (
                        format!("{}-{}-v{}.xlsx", self.topic.0, self.topic.1, number % 9 + 1),
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                    ),
                    (_, 1) => (
                        format!("{}-{}-draft.docx", self.topic.0, self.topic.1),
                        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                    ),
                    (_, 2) => (format!("IMG_{:04}.jpg", number % 10_000), "image/jpeg"),
                    (_, 3) => (format!("scan-{number}.pdf"), "application/pdf"),
                    (_, 4) => ("itinerary.pdf".into(), "application/pdf"),
                    _ => ("notes.txt".into(), "text/plain"),
                };
                // Placeholder bytes. Realistic sizes would only inflate the file table.
                let bytes: Vec<u8> = (0..rng.range(48, 768)).map(|_| rng.next() as u8).collect();
                Attachment {
                    name,
                    mime: mime.into(),
                    data: base64(&bytes),
                }
            })
            .collect()
    }

    fn message(&self, position: usize) -> Message {
        let index = self.span.first + position;
        let mut rng = Rng::new(self.seed ^ 0x6d_7367, index as u64);
        let (alias, bare, reply_to) = (rng.chance(60), rng.chance(70), rng.chance(300));
        let at = self.times[position];
        let mine = self.kind == Kind::Conversation && self.authors[position] == 0;
        let (name, from) = self.author(position);
        let (mut to, mut cc) = (vec![], vec![]);
        if self.kind != Kind::Conversation {
            to.push(self.account.email.clone());
        } else if mine {
            for (k, who) in self.people.iter().enumerate() {
                if k == 0 || rng.chance(600) {
                    to.push(who.email.clone())
                } else {
                    cc.push(who.email.clone())
                }
            }
        } else {
            to.push(match self.account.aliases.first() {
                Some(other) if alias => other.clone(),
                _ => self.account.email.clone(),
            });
            for (k, who) in self.people.iter().enumerate() {
                if k + 1 != self.authors[position] as usize && rng.chance(500) {
                    cc.push(who.email.clone());
                }
            }
        }
        let reply = self.kind == Kind::Conversation && position > 0;
        Message {
            account_id: self.account.id.clone(),
            id: message_id(self.account, index),
            thread_id: self.span.thread_id.clone(),
            internet_id: self.internet_id(position),
            in_reply_to: if position > 0 {
                self.internet_id(position - 1)
            } else {
                String::new()
            },
            references: (position.saturating_sub(12)..position)
                .map(|k| self.internet_id(k))
                .collect(),
            from: from.into(),
            sender_name: if bare && !mine && self.kind == Kind::Conversation {
                String::new()
            } else {
                name.into()
            },
            to,
            cc,
            bcc: vec![],
            reply_to: if self.kind == Kind::Newsletter && reply_to {
                format!("reply@{}", domain_of(from))
            } else {
                String::new()
            },
            subject: if reply {
                format!("Re: {}", self.subject)
            } else {
                self.subject.clone()
            },
            body: self.body(position, at),
            body_runs: Vec::new(),
            body_images: Vec::new(),
            embedded_images: Default::default(),
            reader_html: None,
            html_targets: vec![],
            html_version: None,
            html_deferred: false,
            images_scanned: false,
            receipt_requested: false,
            auto_submitted: false,
            sent_with: None,
            remote_images: 0,
            suspected_trackers: 0,
            at,
            unread: !mine && position + self.unread_tail >= self.span.len,
            starred: self.starred == Some(position),
            folder: if mine { "sent" } else { self.folder }.into(),
            labels: self.labels.clone(),
            attachments: self.attachments(position),
            revision: "1".into(),
        }
    }
}

/// Messages `start..start + len` of `account`, dated at or before `anchor`.
///
/// Pure and deterministic. Any split of a range into pages yields the same
/// messages. `next` is the following index as an opaque continuation.
pub fn fixture_page(account: &Account, start: usize, len: usize, anchor: i64) -> Page {
    let mut messages = Vec::with_capacity(len);
    let mut thread: Option<Thread> = None;
    for index in start..start + len {
        let span = thread_of(account, index);
        if thread
            .as_ref()
            .is_none_or(|t| t.span.ordinal != span.ordinal)
        {
            thread = Some(Thread::new(account, span.ordinal, anchor));
        }
        let current = thread.as_ref().unwrap();
        messages.push(current.message(index - current.span.first));
    }
    Page {
        messages,
        next: Some((start + len).to_string()),
        ..Default::default()
    }
}

/// One named search of the benchmark workload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub name: &'static str,
    pub text: String,
    /// `None` searches every account.
    pub account: Option<&'static str>,
}
/// The benchmark searches. Only the date filter depends on `anchor`.
pub fn queries(anchor: i64) -> Vec<Query> {
    let all = |name, text: &str| Query {
        name,
        text: text.into(),
        account: None,
    };
    vec![
        all("search.rare", RARE_TERM),
        all("search.unique", UNIQUE_TERM),
        all("search.common", "update"),
        all("search.prefix", "upd"),
        all("search.topic", "budget"),
        all("search.two", "quarterly forecast"),
        all("search.phrase", "\"contract renewal\""),
        all("search.from", "from:priya"),
        all("search.to", "to:studio@northwind.example"),
        all("search.subject", "subject:renewal"),
        all("search.attachment", "has:attachment budget"),
        all("search.filename", "file:itinerary"),
        Query {
            name: "search.date",
            text: format!(
                "update after:{} before:{}",
                iso_date(anchor - 120 * 86_400),
                iso_date(anchor - 90 * 86_400)
            ),
            account: None,
        },
        all("search.unread", "is:unread update"),
        all("search.filter", "has:attachment"),
        Query {
            name: "search.account",
            text: "update".into(),
            account: Some("work"),
        },
        all("search.miss", "qqxyzzynomatch"),
    ]
}

/// Order-sensitive 64-bit FNV-1a digest over every field of every message.
pub struct Digest(u64);
impl Default for Digest {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}
impl Digest {
    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = (self.0 ^ 0xff).wrapping_mul(0x0000_0100_0000_01b3);
    }
    fn list(&mut self, items: &[String]) {
        self.bytes(&(items.len() as u64).to_le_bytes());
        for item in items {
            self.bytes(item.as_bytes());
        }
    }
    pub fn message(&mut self, m: &Message) {
        for text in [
            &m.account_id,
            &m.id,
            &m.thread_id,
            &m.internet_id,
            &m.in_reply_to,
            &m.from,
            &m.sender_name,
            &m.reply_to,
            &m.subject,
            &m.body,
            &m.folder,
            &m.revision,
        ] {
            self.bytes(text.as_bytes());
        }
        for list in [&m.references, &m.to, &m.cc, &m.bcc, &m.labels] {
            self.list(list);
        }
        self.bytes(&m.at.to_le_bytes());
        self.bytes(&[m.unread as u8, m.starred as u8, m.attachments.len() as u8]);
        for a in &m.attachments {
            self.bytes(a.name.as_bytes());
            self.bytes(a.mime.as_bytes());
            self.bytes(a.data.as_bytes());
        }
    }
    pub fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn whole(a: &Account, page: usize) -> Vec<Message> {
        let mut all = vec![];
        let mut start = 0;
        while start < ACCOUNT_MESSAGES {
            let len = page.min(ACCOUNT_MESSAGES - start);
            all.extend(fixture_page(a, start, len, ANCHOR).messages);
            start += len;
        }
        all
    }

    #[test]
    fn exact_size_unique_ids_and_whole_conversations() {
        let mut total = 0;
        for a in accounts() {
            let all = whole(&a, 500);
            assert_eq!(all.len(), ACCOUNT_MESSAGES);
            let ids: BTreeSet<&str> = all.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids.len(), ACCOUNT_MESSAGES);
            let mut sizes = BTreeMap::<&str, usize>::new();
            for m in &all {
                assert_eq!(m.account_id, a.id);
                assert!(m.at <= ANCHOR);
                *sizes.entry(&m.thread_id).or_default() += 1;
            }
            assert_eq!(sizes.len(), thread_count(&a));
            for ordinal in 0..thread_count(&a) {
                let span = thread_span(&a, ordinal);
                assert_eq!(sizes[span.thread_id.as_str()], span.len);
                assert_eq!(all[span.first].thread_id, span.thread_id);
            }
            // The block ends on a conversation boundary.
            assert_eq!(thread_of(&a, ACCOUNT_MESSAGES).first, ACCOUNT_MESSAGES);
            total += all.len();
        }
        assert_eq!(total, FIXTURE_MESSAGES);
    }

    #[test]
    fn page_size_does_not_change_messages() {
        for a in accounts() {
            let (mut small, mut large, mut odd) =
                (Digest::default(), Digest::default(), Digest::default());
            for m in fixture_page(&a, 0, 3_000, ANCHOR).messages {
                large.message(&m);
            }
            for start in (0..3_000).step_by(12) {
                for m in fixture_page(&a, start, 12, ANCHOR).messages {
                    small.message(&m);
                }
            }
            for start in (0..3_000).step_by(7) {
                for m in fixture_page(&a, start, 7.min(3_000 - start), ANCHOR).messages {
                    odd.message(&m);
                }
            }
            assert_eq!(small.finish(), large.finish());
            assert_eq!(odd.finish(), large.finish());
        }
    }

    #[test]
    fn conversations_are_ordered_and_canonical() {
        for a in accounts() {
            let all = whole(&a, 1_000);
            let mut newest = i64::MAX;
            for ordinal in 0..thread_count(&a) {
                let span = thread_span(&a, ordinal);
                let part = &all[span.first..span.first + span.len];
                assert!(part.windows(2).all(|w| w[0].at < w[1].at));
                let end = part.last().unwrap().at;
                assert!(
                    end < newest,
                    "conversation {ordinal} is not older than its predecessor"
                );
                newest = end;
            }
            for (i, (_, span, subject)) in canonical(&a).iter().enumerate() {
                assert_eq!(span.len, CANONICAL_LENGTHS[i]);
                let part = &all[span.first..span.first + span.len];
                assert_eq!(part[0].subject, *subject);
                assert!(part.iter().any(|m| m.folder == "inbox"));
                assert_eq!(part.last().unwrap().folder, "inbox");
            }
            // Backfill blocks are older than the whole first block.
            let older = fixture_page(&a, ACCOUNT_MESSAGES, 400, ANCHOR).messages;
            let last = thread_span(&a, thread_count(&a) - 1);
            assert!(
                older
                    .iter()
                    .all(|m| m.at < all[last.first + last.len - 1].at)
            );
            assert!(
                older
                    .iter()
                    .all(|m| !m.body.contains(RARE_TERM) && !m.body.contains(UNIQUE_TERM))
            );
        }
    }

    #[test]
    fn planted_terms_have_known_counts() {
        let mut unique = 0;
        for a in accounts() {
            let all = whole(&a, 1_000);
            assert_eq!(
                all.iter().filter(|m| m.body.contains(RARE_TERM)).count(),
                RARE_PER_ACCOUNT
            );
            unique += all.iter().filter(|m| m.body.contains(UNIQUE_TERM)).count();
        }
        assert_eq!(unique, 1);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(iso_date(ANCHOR), "2026-12-24");
        assert_eq!(iso_date(951_782_400), "2000-02-29");
    }
}
