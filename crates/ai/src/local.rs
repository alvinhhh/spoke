//! Rules and templates for the on-device route. They read plain text from one
//! mailbox and never call a model. A rule that is unsure stays silent, so the
//! draft asks a question instead of repeating a doubtful fact.
mod body;
mod instruction;
mod money;
mod reply;
mod text;

pub(crate) use body::{place, split};
pub(crate) use instruction::{Command, command};
pub use money::superseded_usd_cents;
pub(crate) use money::{discarded, priced, read, sole, standing};
pub(crate) use reply::{Topic, answer, compose, decision_day, expand, formal, shorten};
pub(crate) use text::{before_quote, display, plain, written};
