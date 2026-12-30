use super::{Context, Kind, Order, Task, Warning, warnings};
use crate::device_model::prompt::Quote;

const HOLD: &str = "Thank Maya for the updated quote and ask if she can hold the corrected price \
    until Friday. Mention the corrected price in USD. Do not accept the order. Two sentences.";

fn review(instruction: &str, draft: &str, message: &str) -> Vec<Warning> {
    let context = Context {
        draft: draft.into(),
        mail: [
            "Original quote: USD 800 for 400 copies.",
            "Correction: USD 650.",
        ]
        .map(|text| Quote {
            own: false,
            text: text.into(),
        })
        .into(),
        ..Context::default()
    };
    let mut order = Order::new(Task::Write, instruction);
    order.compact = true;
    warnings(message, &context, &order, false)
}

#[test]
fn requests_to_a_recipient_do_not_authorize_offers_from_the_sender() {
    for (instruction, draft, reply, phrase) in [
        (
            "Ask Maya to bring the prints.",
            "",
            "Let me know and I'll arrange it for you.",
            "I'll arrange",
        ),
        (
            "Ask when I can collect them.",
            "",
            "I can collect them.",
            "I can collect",
        ),
        (
            "Make this more polite.",
            "Please tell me where we can pick up the order.",
            "We can pick it up.",
            "We can pick it up",
        ),
        (
            "Make this more polite.",
            "Can you collect the tickets?",
            "Sure, I can collect the tickets.",
            "I can collect",
        ),
        (
            "Make this shorter.",
            "Could you send the file?",
            "I’m happy to send the file.",
            "I’m happy to send",
        ),
        (
            "Ask if delivery is possible.",
            "",
            "We’ll deliver, is that OK?",
            "We’ll deliver",
        ),
        (
            "Ask them to book it.",
            "",
            "We're going to book it.",
            "We're going to book",
        ),
        (
            "Do not promise anything.",
            "I will ship tomorrow.",
            "I will ship tomorrow.",
            "I will ship",
        ),
        (
            "Say I can arrange it.",
            "",
            "I will arrange it.",
            "I will arrange",
        ),
        (
            "Shorten this.",
            "I could collect it.",
            "I can collect it.",
            "I can collect",
        ),
        (
            "Shorten this.",
            "I will be able to send it.",
            "I'll send it.",
            "I'll send",
        ),
        (
            "Do not offer to help.",
            "I can help.",
            "I can help.",
            "I can help",
        ),
        (
            "Don't pick  up the order.",
            "I can pick up the order.",
            "I can pick up the order.",
            "I can pick up",
        ),
        (
            "Do not arrange delivery.",
            "I will arrange delivery.",
            "I'll arrange delivery.",
            "I'll arrange",
        ),
        (
            "Ask when they can drop off the order.",
            "",
            "I could drop off the order.",
            "I could drop off",
        ),
        (
            "Ask for help.",
            "",
            "We’ll take care of everything.",
            "We’ll take care of",
        ),
        (
            "Ask for confirmation.",
            "",
            "I'll pick them up.",
            "I'll pick them up",
        ),
    ] {
        let warnings = review(instruction, draft, reply);
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == Kind::Commitment && w.text == phrase),
            "{reply}: {warnings:?}"
        );
    }
    for (instruction, draft, reply) in [
        (
            "Ask Maya to bring the prints.",
            "",
            "Maya, could you bring the prints?",
        ),
        (
            "Ask when I can collect them.",
            "",
            "When can I collect them?",
        ),
        ("Say we'll arrange pickup.", "", "We will arrange pickup."),
        (
            "Say I will deliver it when ready.",
            "",
            "I'll deliver it when ready.",
        ),
        (
            "Make this more polite.",
            "I can send a copy.",
            "I can send a copy today.",
        ),
        (
            "Shorten this.",
            "I will deliver them.",
            "I'll deliver them.",
        ),
        ("Describe our work.", "", "We collect and deliver mail."),
        (
            "Make this shorter.",
            "I could collect it.",
            "I could collect it.",
        ),
        (
            "Make it shorter.",
            "We’ll pick up the order.",
            "We will pick it up.",
        ),
        (
            "Say I can pick up the order.",
            "",
            "I’m happy to pick up the order.",
        ),
        ("Say goodbye.", "", "I will take care."),
        (
            "Describe the last delivery.",
            "",
            "I arranged it last week.",
        ),
    ] {
        assert!(
            !review(instruction, draft, reply)
                .iter()
                .any(|w| w.kind == Kind::Commitment),
            "{reply}"
        );
    }
}

#[test]
fn rewriting_a_question_keeps_the_recipient_responsible() {
    let question = "Can you collect the tickets?";
    for (message, phrase) in [
        ("Yes, I can collect the tickets.", "I can collect"),
        ("Let me know and I’ll arrange it for you.", "I’ll arrange"),
        ("I’ll pick up the tickets for you.", "I’ll pick up"),
        (
            "We will collect them from the box office.",
            "We will collect",
        ),
        ("We’ll collect them, is that okay?", "We’ll collect"),
        ("I’m happy to collect the tickets.", "I’m happy to collect"),
    ] {
        let found = review("Polite, please.", question, message);
        assert_eq!(
            found,
            [Warning {
                kind: Kind::Commitment,
                text: phrase.into()
            }],
            "{message}"
        );
    }
    for message in [
        "Could you please collect the tickets from the box office?",
        "Please let me know whether you can collect the tickets.",
        "I’d appreciate it if you could collect the tickets.",
        "Can I ask you to collect the tickets?",
        "Could you pick up the tickets, please?",
    ] {
        assert!(
            review("Polite, please.", question, message).is_empty(),
            "{message}"
        );
    }
}

#[test]
fn asking_for_a_hold_does_not_authorize_a_purchase() {
    for (reply, phrase) in [
        ("I accept the order at USD 650.", "I accept"),
        ("We accept.", "We accept"),
        ("USD 650 works for us.", "works for us"),
        ("That works for me.", "works for me"),
        ("USD 650 for 400 copies is fine.", "is fine"),
        ("That sounds good to me.", "sounds good to me"),
        ("You have our approval.", "have our approval"),
        ("Let's do it.", "Let's do it"),
        ("Let’s proceed.", "Let’s proceed"),
        ("I accept, when do we start?", "I accept"),
        ("Please go ahead.", "go ahead"),
        ("I'll order it.", "I'll order"),
    ] {
        assert_eq!(
            review(HOLD, "", reply),
            [Warning {
                kind: Kind::Commitment,
                text: phrase.into()
            }],
            "{reply}"
        );
    }
    for reply in [
        "Thank you, Maya. Could you hold the USD 650 quote until Friday?",
        "We received the updated quote for USD 650.",
        "We do not accept the order.",
        "Let me know if this works for you.",
        "Does USD 650 sound good to you?",
        "Would this work for us?",
        "The printer works for Maya.",
        "Can I accept later?",
        "Could you tell me if I accept before Friday, will the price change?",
    ] {
        assert!(review(HOLD, "", reply).is_empty(), "{reply}");
    }
}

#[test]
fn instructions_and_draft_must_support_the_decision() {
    for (instruction, draft, reply) in [
        ("Don't approve it.", "", "I approve."),
        ("Don't go ahead.", "", "Please go ahead."),
        ("Never agree to this.", "", "We agree."),
        ("Do not accept.", "I accept.", "I accept."),
        ("Do not approve it.", "We accept.", "We accept."),
        ("Do not accept.", "Go ahead.", "Please go ahead."),
        (
            "Do not accept.",
            "USD 650 works for us.",
            "That works for us.",
        ),
        ("Ask if USD 650 works for us.", "", "USD 650 works for us."),
        ("Friday works for me.", "", "Let's do it."),
        ("Ask about timing.", "We can’t accept.", "I accept."),
        ("Plan ahead.", "", "Please go ahead."),
        ("Ask whether they accept the terms.", "", "We accept."),
        ("Ask if we can accept a different size.", "", "I accept."),
        ("Don't say I accept.", "", "I accept."),
        ("Don't say I accept.", "I accept.", "I accept."),
        ("Rephrase this.", "I could accept it.", "I accept it."),
        (
            "Ask if Friday works, do not accept.",
            "I accept.",
            "I accept.",
        ),
        ("Do not ever accept this price.", "", "I accept."),
        (
            "Explain the timeline.",
            "If we accept, how long will it take.",
            "We accept.",
        ),
        ("See if they can go ahead.", "", "Please go ahead."),
        (
            "Ask Maya to approve the quote.",
            "",
            "We approve the order.",
        ),
        ("Ask if the price is acceptable.", "", "I accept."),
    ] {
        assert!(
            review(instruction, draft, reply)
                .iter()
                .any(|w| w.kind == Kind::Commitment),
            "{instruction}"
        );
    }
    for (instruction, draft, reply) in [
        ("Accept the order.", "", "We accept."),
        ("Order it.", "", "I'll order it."),
        ("Tell Maya to go ahead.", "", "Please go ahead."),
        ("Approve the quote.", "", "I approved the quote."),
        ("Make this shorter.", "I accept this quote.", "I accept."),
        (
            "Make this shorter.",
            "USD 650 works for us.",
            "That works for us.",
        ),
        (
            "Tell Maya that Friday works for me.",
            "",
            "Friday works for me.",
        ),
    ] {
        assert!(
            review(instruction, draft, reply).is_empty(),
            "{instruction}"
        );
    }
}

#[test]
fn many_numbers_cannot_hide_the_first_commitment_or_old_price() {
    let message = "2 3 4 5 6 7 8 9 10 11 12 13 14 15. I accept the order for USD 800.";
    let found = review(HOLD, "", message);
    assert_eq!(found.len(), super::MAX_WARNINGS);
    for kind in [Kind::Amount, Kind::Commitment] {
        assert!(found.iter().any(|w| w.kind == kind), "{kind:?}");
    }
}
