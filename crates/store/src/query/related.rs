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

// Common phrases in transactional mail. They are absent from the model's
// single-word vocabulary. Keep phrases together so "confirmation" alone
// cannot turn a password reset into a receipt.
fn mail_terms(word: &str) -> &'static [&'static str] {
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
        "rescheduled" | "reschedule" => &["postponed", "new time", "time change"],
        "deadline" | "deadlines" => &["due date", "due by", "submit by", "last day"],
        "interview" | "interviews" => &["phone screen", "screening call", "hiring manager"],
        "salary" | "paycheck" => &["compensation", "payroll", "pay stub", "direct deposit"],
        "meeting" | "meetings" => &["conference call", "calendar invite", "video call"],
        "appointment" | "appointments" => &["scheduled visit", "checkup"],
        "car" | "cars" => &["automobile", "automobiles", "vehicle", "vehicles"],
        "job" | "jobs" => &["employment", "hiring", "open position"],
        "resume" => &["curriculum vitae", "cv"],
        "slides" => &["slide deck", "presentation"],
        _ => &[],
    }
}

pub(super) fn neighbors(term: &str) -> Vec<&'static str> {
    if !term.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let word = term.to_ascii_lowercase();
    let mut words = Vec::new();
    for other in mail_terms(&word).iter().copied().chain(model(&word)) {
        if !other.starts_with(&word) && !words.contains(&other) {
            words.push(other);
            if words.len() == 8 {
                break;
            }
        }
    }
    words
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
        assert!(neighbors("DENTIST").contains(&"dental"));
        assert!(neighbors("postponed").contains(&"delayed"));
        assert!(neighbors("abroad").contains(&"overseas"));
        assert!(neighbors("monday").is_empty());
        assert!(neighbors("F123").is_empty());
    }
}
