//! Errors that are safe to show and log. Text from Codex never reaches them.

/// Shorthand for results in this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Why a request produced no reply. New reasons may be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// This mailbox has not chosen local Codex.
    #[error("Local Codex is off for this mailbox.")]
    NotEnabled,
    /// Spoke does not offer local Codex. See [`availability`](crate::availability).
    #[error("Local Codex is not available.")]
    Unavailable,
    /// Phones, and desktop systems where Codex cannot be contained yet.
    #[error("Local Codex does not work on this device.")]
    UnsupportedPlatform,
    /// Not the absolute path of a native program.
    #[error("Choose the Codex program itself, not a script that starts it.")]
    InvalidProgram,
    /// The model or the text is empty or too long.
    #[error("There is nothing to send, or it is too long.")]
    InvalidRequest,
    /// An API key, or an account that does not pay through a ChatGPT plan.
    #[error("This sign-in is billed separately from a ChatGPT plan.")]
    SeparateBilling,
    /// The plan access is malformed, or belongs to another account or app.
    #[error("This ChatGPT access does not match the connected account.")]
    InvalidGrant,
    /// The plan access is too old.
    #[error("ChatGPT access has expired.")]
    Expired,
    /// Codex could not be started.
    #[error("Codex could not be started.")]
    Launch,
    /// Codex stopped before it finished.
    #[error("Codex stopped before it finished.")]
    Exited,
    /// Codex took too long.
    #[error("Codex took too long.")]
    TimedOut,
    /// The caller cancelled.
    #[error("The request was cancelled.")]
    Cancelled,
    /// Codex is signed in by itself, or ignored the access it was given.
    #[error("Codex is not using the ChatGPT account connected in Spoke.")]
    OtherAccount,
    /// Settings on this computer apply to Codex however it is started.
    #[error("This computer has Codex settings that Spoke cannot leave out.")]
    ManagedSettings,
    /// Codex did not confirm the isolation Spoke asked for.
    #[error("Codex did not confirm that your mail stays separate.")]
    NotIsolated,
    /// Codex did something other than write text.
    #[error("Codex tried to do more than write text, so it was stopped.")]
    Disallowed,
    /// Codex chose a model or service tier the user did not approve.
    #[error("Codex switched to a different model.")]
    ModelChanged,
    /// ChatGPT refused the access.
    #[error("Sign in to ChatGPT again.")]
    SignInRequired,
    /// ChatGPT does not allow plan use for this account, workspace or region.
    #[error("ChatGPT plan use is not available for this account.")]
    NotEligible,
    /// The plan's limit, or the limit set for this app, is used up.
    #[error("ChatGPT usage limit reached.")]
    UsageLimit,
    /// Too many requests, or the service is busy.
    #[error("ChatGPT is busy. Try again shortly.")]
    Busy,
    /// The account cannot use this model.
    #[error("This model is not available to this account.")]
    ModelUnavailable,
    /// Any other failure while writing the reply.
    #[error("Codex could not finish the reply.")]
    Failed,
    /// Codex sent something that is not part of the expected exchange.
    #[error("Codex sent an unexpected response.")]
    Protocol,
    /// A message or the reply passed its size limit.
    #[error("The response was too long.")]
    TooLarge,
}
