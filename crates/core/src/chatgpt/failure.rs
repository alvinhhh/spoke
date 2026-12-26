//! Failures the interface can act on.
use crate::Error;
use serde::Serialize;
use serde_json::{Value, json};
use spoke_plan::ErrorKind;

const CHECK_CLOCK: &str = "Sign-in failed because this device's date or time looks wrong. Correct \
    it, then sign in again.";

/// Why an action stopped.
pub(super) enum Problem {
    /// Returned as `ok:false`, like any other command.
    Host(Error),
    /// Returned inside the state, with a next step.
    Chat(Failure),
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        Self::Host(error)
    }
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        Self::Chat(failure)
    }
}

#[derive(Clone)]
pub(super) enum Failure {
    /// The credential store is locked, or the user refused its prompt.
    Locked,
    /// The stored record is damaged, or belongs to something else.
    Unreadable,
    /// A worker panicked.
    Internal,
    /// Refused here, before asking `spoke_plan`.
    Refused(ErrorKind),
    Plan(spoke_plan::Error),
}

impl Failure {
    pub fn kind(&self) -> Option<ErrorKind> {
        match self {
            Self::Refused(kind) => Some(*kind),
            Self::Plan(error) => Some(error.kind()),
            _ => None,
        }
    }

    /// Fixed text and codes only. Nothing a server wrote gets this far.
    pub fn view(&self) -> Value {
        let own = |kind: &str, recovery: &str, message: &str| {
            (kind.to_owned(), recovery.to_owned(), message.to_owned())
        };
        let (kind, recovery, message) = match (self, self.kind()) {
            (Self::Plan(error), Some(ErrorKind::Protocol))
                if error.reason() == Some("served_model") =>
            {
                own(
                    "modelNotVerified",
                    "chooseModel",
                    "The response didn’t match the checked model. Check the model again.",
                )
            }
            (_, Some(kind)) => (camel(kind), camel(kind.recovery()), kind.to_string()),
            (Self::Locked, _) => own(
                "credentialStoreLocked",
                "unlock",
                "The device credential store is locked.",
            ),
            (Self::Unreadable, _) => own(
                "credentialUnreadable",
                "forget",
                "The saved ChatGPT sign-in can't be read. Remove it, then sign in again.",
            ),
            _ => own("internal", "report", "Something went wrong in Spoke."),
        };
        let (http, reason) = match self {
            Self::Plan(error) => (error.http(), error.reason()),
            _ => (None, None),
        };
        let wrong_clock =
            self.kind() == Some(ErrorKind::IdentityRejected) && reason == Some("time");
        json!({
            "kind": kind,
            "recovery": recovery,
            "message": if wrong_clock { CHECK_CLOCK } else { &message },
            "retryAfterSeconds": http.and_then(|http| http.retry_after_secs),
            "reason": reason,
            "code": http.and_then(|http| http.code.as_deref()),
            "requestId": http.and_then(|http| http.request_id.as_deref()),
        })
    }
}

/// `spoke_plan` names values in snake_case. This interface uses camelCase.
pub(super) fn camel(name: impl Serialize) -> String {
    let name = serde_json::to_value(name).unwrap_or_default();
    let mut words = name.as_str().unwrap_or_default().split('_');
    let mut text = words.next().unwrap_or_default().to_owned();
    for word in words {
        let mut letters = word.chars();
        text.extend(letters.next().map(|first| first.to_ascii_uppercase()));
        text.push_str(letters.as_str());
    }
    text
}
