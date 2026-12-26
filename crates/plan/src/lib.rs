//! Direct ChatGPT plan support for Spoke.
//!
//! The user signs in with ChatGPT in the system browser and separately allows
//! this app to use their plan. This crate runs that flow, keeps the session
//! renewed, lists and checks models, and streams replies. See `README.md` for
//! the integration contract and what is not supported.
//!
//! ```no_run
//! # use spoke_plan::*;
//! # use std::sync::Arc;
//! # fn open_browser(_: &str) {}
//! # fn run(host_id: &str, store: Arc<dyn SecretStore>) -> Result<()> {
//! // On a worker thread. `cancel` may be used from any thread.
//! let cancel = CancelToken::new();
//! let client = PlanClient::new(HostId::parse(host_id)?, store)?;
//! let account = LocalAccount::sample("sample-inbox")?;
//!
//! let pending = client.begin_sign_in(SignIn::new(account.clone()), &cancel)?;
//! open_browser(pending.authorization_url().expose());
//! let connected = pending.finish(&cancel)?;
//!
//! let session = client.session(&account, &connected.connection.id)?;
//! let models = session.models(&cancel)?;
//! session.verify_model(&models[0].slug, &cancel)?;
//!
//! let preview = session.preview_sample(
//!     SampleThread::VenueBooking,
//!     SampleGoal::AskForDetails,
//!     &models[0].slug,
//! )?;
//! // Show `preview` in full. Continue only when the user approves it.
//! let approved = session.approve(&preview.id)?;
//! let draft = session.draft(approved, &cancel, &mut |event| drop(event))?;
//! # drop(draft); Ok(()) }
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod callback;
mod cancel;
mod client;
mod error;
mod host;
mod oidc;
#[cfg(feature = "callback-probe")]
pub mod probe;
mod sample;
mod secret;
mod session;
mod stream;
mod transport;
mod usage;

pub use cancel::{CancelToken, Subscription};
pub use client::{
    AuthorizationUrl, Clock, Connected, PendingSignIn, PlanClient, SignIn, SignedOut, SystemClock,
};
pub use error::{BodyShape, Error, ErrorKind, HttpDetail, Recovery, Result};
pub use host::{AccountKind, ConnectionId, HostId, LocalAccount};
pub use sample::{
    ApprovedSample, Draft, PendingReview, RealMailGate, SampleGoal, SamplePreview, SampleThread,
    real_mail_gate,
};
pub use secret::{SecretBytes, SecretStore, StoreError};
pub use session::{
    ConnectionInfo, ConnectionStatus, ListedModel, Model, Revocation, Session, VerifiedModel,
};
pub use stream::Event;
pub use transport::{Body, HttpTransport, Limits, Request, Response, Transport, TransportError};
pub use usage::{TokenUsage, UsageControls, UsageSnapshot, UsageStatus};

/// Fixed addresses and names from OpenAI's plan-usage documentation.
pub mod endpoints {
    /// OpenID Connect issuer. Other sign-in endpoints come from its discovery
    /// document and must be on this host.
    pub const ISSUER: &str = "https://auth.openai.com";
    /// Audience requested for access tokens.
    pub const RESOURCE: &str = "https://api.openai.com/v1";
    /// Model catalog.
    pub const MODELS: &str = "https://api.openai.com/v1/models";
    /// Streaming inference.
    pub const RESPONSES: &str = "https://api.openai.com/v1/responses";
    /// Where the user reviews usage, sets limits, and disconnects the app.
    pub const MANAGE_USAGE: &str = "https://chatgpt.com/settings/usage";
    /// Entry point for a first registration. Never stored or exchanged.
    pub const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
    /// Name suggested to the user at first registration.
    pub const AGENT_NAME: &str = "Spoke";
}

/// Lock without spreading a panic from another thread.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_can_cross_threads() {
        fn shared<T: Send + Sync>() {}
        fn movable<T: Send>() {}
        shared::<(PlanClient, Session, CancelToken, HttpTransport)>();
        movable::<(PendingSignIn, ApprovedSample, Error)>();
    }
}
