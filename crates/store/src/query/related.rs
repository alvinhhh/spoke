//! Sparse English word neighborhoods from minishlab/potion-base-8M. The
//! nearest neighbors of a single word are independent of the mailbox, so
//! scripts/search_neighbors.py computes them once instead of shipping the
//! dense weights and scanning them at every keystroke.
use std::sync::OnceLock;

fn model(word: &str) -> impl Iterator<Item = &'static str> {
    static INDEX: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    let entries = INDEX.get_or_init(|| {
        include_str!("neighbors.tsv")
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .collect()
    });
    entries
        .binary_search_by_key(&word, |(term, _)| *term)
        .ok()
        .into_iter()
        .flat_map(|i| entries[i].1.split('\t'))
}

#[derive(Clone)]
pub(super) struct Expansion {
    pub terms: Vec<&'static str>,
    pub travel: bool,
}

impl Expansion {
    pub fn choices(&self) -> String {
        self.terms
            .iter()
            .map(|&word| {
                // "Train new staff to handle support tickets" contains both
                // words, but neither is evidence of a rail reservation.
                if self.travel && matches!(word, "ticket" | "tickets") {
                    format!(r#"("{word}" NOT "support {word}")"#)
                } else {
                    format!(r#""{word}""#)
                }
            })
            .collect::<Vec<_>>()
            .join(" OR ")
    }
}

const TRANSPORT: &[&[&str]] = &[
    &[
        "rail",
        "train",
        "trains",
        "railway",
        "railways",
        "railroad",
        "railroads",
    ],
    &["bus", "buses"],
    &["ferry", "ferries"],
    &[
        "flight",
        "flights",
        "airline",
        "airlines",
        "airfare",
        "boarding pass",
    ],
];
const BOOKINGS: &[&str] = &[
    "booking",
    "bookings",
    "reservation",
    "reservations",
    "booked",
    "ticket",
    "tickets",
    "itinerary",
];

// Common phrases in transactional mail. They are absent from the model's
// single-word vocabulary. Keep phrases together so "confirmation" alone
// cannot turn a password reset into a receipt.
fn mail_terms(word: &str, with: impl Fn(&[&str]) -> bool) -> &'static [&'static str] {
    const MEALS: &[&str] = &[
        "dinner",
        "dinners",
        "supper",
        "lunch",
        "brunch",
        "breakfast",
    ];
    const VISITORS: &[&str] = &["visitor", "visitors", "guest", "guests"];
    match word {
        "receipt" | "receipts" => &[
            "invoice",
            "invoices",
            "receipt",
            "order confirmation",
            "booking confirmation",
            "payment received",
            "proof of purchase",
            "payment confirmation",
        ],
        "invoice" | "invoices" | "bill" | "bills" => &[
            "invoice",
            "invoices",
            "receipt",
            "receipts",
            "billing statement",
            "amount due",
        ],
        "estimate" | "estimates" => &["quote", "quotes", "quotation", "pricing proposal"],
        "quote" | "quotes" => &["estimate", "estimates", "quotation", "pricing proposal"],
        "price" | "prices" | "pricing" => &[
            "quote",
            "quotes",
            "estimate",
            "estimates",
            "quotation",
            "price list",
        ],
        "revised" | "updated" | "corrected" | "amended"
            if with(&[
                "price",
                "prices",
                "pricing",
                "quote",
                "quotes",
                "estimate",
                "estimates",
                "invoice",
                "invoices",
                "cost",
                "costs",
            ]) =>
        {
            &[
                "revised",
                "updated",
                "corrected",
                "amended",
                "revision",
                "correction",
            ]
        }
        "refund" | "refunds" => &["refunded", "reimbursement", "money back", "credited back"],
        "flight" | "flights" => &[
            "airfare",
            "boarding pass",
            "itinerary",
            "airline",
            "airlines",
        ],
        "hotel" | "hotels" => &["hotel", "lodging", "accommodation", "your stay"],
        "vacation" | "vacations" => &["holiday", "trip", "travel", "time off"],
        "reservation" | "reservations" => &["booking", "booked"],
        "booking" | "bookings" => &["reservation", "reservations"],
        "book" | "books" | "loan" | "loans" if with(&["library", "libraries"]) => &[
            "your hold",
            "ready for pickup",
            "ready to collect",
            "checked out",
            "due back",
            "overdue",
        ],
        "due" if with(&["library", "libraries"]) => &["overdue", "return by"],
        "business" | "company" if with(&["registration", "registrations"]) => {
            &["business", "company", "corporation", "llc", "registry"]
        }
        "registration" | "registrations" if with(&["business", "company"]) => &[
            "annual filing",
            "annual report",
            "articles of incorporation",
            "statement of information",
        ],
        "registration" | "registrations" if with(&["renew", "renewal"]) => {
            &["annual filing", "registration renewal"]
        }
        "parcel" | "parcels" | "package" | "packages" | "shipment" | "shipments"
            if with(&["pickup", "collection"]) =>
        {
            &["parcel", "package", "shipment"]
        }
        "delivery" | "deliveries" | "shipping" | "shipment" | "package" | "packages" | "parcel" => {
            &[
                "shipped",
                "tracking number",
                "out for delivery",
                "on its way",
                "delivered",
                "shipment",
                "parcel",
            ]
        }
        "pickup" | "collection"
            if with(&[
                "order",
                "orders",
                "parcel",
                "parcels",
                "package",
                "packages",
                "shipment",
                "shipments",
                "repair",
                "repairs",
            ]) =>
        {
            &[
                "ready to pick up",
                "pick up your order",
                "ready for pickup",
                "ready to collect",
                "ready for collection",
                "available for pickup",
                "available for collection",
            ]
        }
        // A repair notice often describes the work without calling it a
        // repair. A replacement part on its own is also common in ads.
        "repair" | "repairs" if with(&["pickup", "collection"]) => &[
            "fixed",
            "serviced",
            "replaced the",
            "has been replaced",
            "service complete",
        ],
        "rescheduled" | "reschedule" if with(&["meeting", "call", "appointment", "interview"]) => {
            &[
                "postponed",
                "new time",
                "time change",
                "meeting has been moved",
                "appointment has been moved",
                "we ve moved the",
                "now scheduled",
                "moved the meeting",
            ]
        }
        "rescheduled" | "reschedule" => &["postponed", "new time", "time change"],
        "deadline" | "deadlines" => &["due date", "due by", "submit by", "last day"],
        "interview" | "interviews" => &["phone screen", "screening call", "hiring manager"],
        "salary" | "paycheck" => &["compensation", "payroll", "pay stub", "direct deposit"],
        "meeting" | "meetings" => &["conference call", "calendar invite", "video call"],
        "appointment" | "appointments"
            if with(&[
                "repair",
                "repairs",
                "technician",
                "installation",
                "dentist",
                "doctor",
            ]) =>
        {
            &["scheduled visit", "checkup", "booked for", "scheduled for"]
        }
        "appointment" | "appointments" => &["scheduled visit", "checkup"],
        "swap" | "swaps" => &["exchange", "exchanges", "exchanging", "exchanged"],
        "dinner" | "dinners" => &["supper"],
        "supper" => &["dinner"],
        "weekend" | "weekends" if with(MEALS) => &["saturday", "sunday"],
        "invite" | "invites" | "invitation" | "invitations" if with(MEALS) => &[
            "rsvp",
            "invited",
            "join us",
            "can you bring",
            "i m bringing",
            "i ll bring",
            "please bring",
            "invitation",
        ],
        "visitor" | "visitors" if with(&["directions", "instructions", "access"]) => {
            &["guest pass", "guest badge", "guest access", "visitor pass"]
        }
        "directions" | "instructions" if with(VISITORS) => {
            &["check in", "report to", "reception desk", "sign in at"]
        }
        "pressroom" if with(VISITORS) => &["press room", "print room"],
        // A question about a venue needs both a location and directions.
        // Matching the place alone would also return notices about fees.
        "which" | "what" if with(&["entrance", "door", "exit", "gate", "platform"]) => &[
            "use the",
            "enter through",
            "enter via",
            "go through",
            "depart from",
            "leaves from",
            "board at",
            "opens at",
        ],
        "preview" | "previews" if with(&["link", "links"]) => &["for review", "proof", "mockup"],
        // Most commercial mail includes a footer URL. Only pair a URL
        // with an explicit request for a preview.
        "link" | "links" if with(&["preview", "previews"]) => &["https", "http"],
        "car" | "cars" => &["automobile", "automobiles", "vehicle", "vehicles"],
        "job" | "jobs" => &["employment", "hiring", "open position"],
        "resume" => &["curriculum vitae", "cv"],
        "slides" => &["slide deck", "presentation"],
        _ => &[],
    }
}

pub(super) fn neighbors<'a>(
    term: &str,
    context: impl Iterator<Item = &'a str> + Clone,
) -> Option<Expansion> {
    if !term.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let word = term.to_ascii_lowercase();
    let with = |hints: &[&str]| {
        context
            .clone()
            .any(|term| hints.iter().any(|hint| term.eq_ignore_ascii_case(hint)))
    };
    // A support ticket mentioning "business days" is not a bus booking.
    // Keep full transport words in the related pass. The earlier literal
    // pass still matches prefixes, including partially typed words.
    let travel = if BOOKINGS.contains(&word.as_str()) && TRANSPORT.iter().any(|mode| with(mode)) {
        Some(BOOKINGS)
    } else {
        TRANSPORT
            .iter()
            .copied()
            .find(|mode| mode.contains(&word.as_str()) && with(BOOKINGS))
    };
    if let Some(group) = travel {
        return Some(Expansion {
            terms: group
                .iter()
                .copied()
                .filter(|other| *other != word)
                .collect(),
            travel: true,
        });
    }
    // A registered-company footer says nothing about an annual filing.
    // Only expand this phrase to the specific documents listed above.
    let filing = matches!(word.as_str(), "registration" | "registrations")
        && with(&["business", "company", "renew", "renewal"]);
    let model_terms = model(&word).filter(|_| !filing);
    let mut words = Vec::new();
    for other in mail_terms(&word, with).iter().copied().chain(model_terms) {
        if !other.starts_with(&word) && !words.contains(&other) {
            words.push(other);
            if words.len() == 8 {
                break;
            }
        }
    }
    (!words.is_empty()).then_some(Expansion {
        terms: words,
        travel: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_is_sorted_and_only_contains_words() {
        let mut previous = "";
        for line in include_str!("neighbors.tsv").lines() {
            let (term, words) = line.split_once('\t').unwrap();
            assert!(term > previous);
            assert!(
                line.split('\t')
                    .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
            );
            assert!(words.split('\t').count() <= 5);
            previous = term;
        }
        let neighbors = |word: &str| {
            neighbors(word, std::iter::empty())
                .map(|group| group.terms)
                .unwrap_or_default()
        };
        assert!(neighbors("DENTIST").contains(&"dental"));
        assert!(neighbors("postponed").contains(&"delayed"));
        assert!(neighbors("abroad").contains(&"overseas"));
        assert!(neighbors("monday").is_empty());
        assert!(neighbors("F123").is_empty());
    }
}
