//! Optional pairing between a phone and the user's own desktop.
//!
//! Nothing happens until a host opens a [`Desktop`] or a [`Phone`]. The crate
//! only listens on explicit request. It reads no mailbox and starts no model. A paired phone can
//! ask for one thing: a plain-text draft for one thread its user approved.
//! There is no message for credentials, commands, mailbox access or sending.
//! `docs/pairing.md` covers the protocol, its limits and what a host must do.
//!
//! On the desktop, call from worker threads. The host owns the listener. It
//! starts it only after `open` succeeded, because `open` first finishes every
//! removal that the last run could not save.
//!
//! ```no_run
//! use spoke_pair::{Desktop, Incoming, Journal, Result, SecretStore};
//! # use std::{net::{SocketAddr, TcpStream}, sync::{Arc, atomic::AtomicBool}, time::Duration};
//! # fn show(_: spoke_pair::Qr) {}
//! # fn typed_code(_: &str) -> String { String::new() }
//! # fn confirmed(_: &spoke_pair::Brief) -> bool { false }
//! # fn local_model(_: &spoke_pair::Brief, _: &AtomicBool) -> Option<String> { None }
//! # fn run(store: Arc<dyn SecretStore>, journal: Arc<dyn Journal>,
//! #        address: SocketAddr, socket: TcpStream) -> Result<()> {
//! let cancel = Arc::new(AtomicBool::new(false));
//! let desktop = Desktop::open(store, journal, "Studio Mac")?;
//! show(desktop.invite(address, Duration::from_secs(120))?.qr()?);
//!
//! match desktop.accept(socket, &cancel)? {
//!     // The user types the code their phone shows. That is the approval.
//!     Incoming::Phone(mut phone) => {
//!         let code = typed_code(phone.name());
//!         phone.approve(&code, &cancel)?;
//!     }
//!     // Each draft is approved on its own. Text goes in and text comes out.
//!     Incoming::Draft(draft) if confirmed(draft.brief()) => {
//!         draft.approve(&cancel, |brief, stop| local_model(brief, stop))?;
//!     }
//!     Incoming::Draft(draft) => draft.decline(),
//!     Incoming::Status(_) => {}
//! }
//! # Ok(()) }
//! ```
//!
//! On the phone:
//!
//! ```no_run
//! use spoke_pair::{
//!     DraftRequest, Excerpt, Invitation, Journal, Phone, Result, Scope, SecretStore, Target,
//! };
//! # use std::sync::{Arc, atomic::AtomicBool};
//! # fn confirmed(_: &str, _: &str, _: Option<&spoke_pair::Device>) -> bool { false }
//! # fn run(store: Arc<dyn SecretStore>, journal: Arc<dyn Journal>,
//! #        scanned: &str, now: i64, current: &Target) -> Result<()> {
//! let cancel = Arc::new(AtomicBool::new(false));
//! let phone = Phone::open(store, journal, "Pixel")?;
//!
//! let pending = phone.pair(Invitation::parse(scanned)?, &cancel)?;
//! // A phone remembers one desktop, so the prompt names the one it would lose.
//! let old = pending.replaces();
//! if !confirmed(pending.name(), pending.code(), old.as_ref()) {
//!     pending.decline();
//!     return Ok(());
//! }
//! let desktop = pending.approve(old.as_ref(), &cancel)?;
//!
//! let scope = Scope { target: current.clone(), expires_at: now + 300 };
//! let excerpt = Excerpt { mine: false, text: "Can you do Tuesday?".into() };
//! let request = DraftRequest::new(scope, "Say yes", vec![excerpt])?;
//! // Show `request.brief()` and the desktop's name. Continue only if the user
//! // agrees.
//! let waiting = phone.send(request.approve(&desktop), &cancel)?;
//! let proposal = waiting.wait(&cancel)?;
//! // Fails if the thread changed, the approval ran out or the pairing ended.
//! let text = proposal.text(current)?;
//! # let _ = text; Ok(()) }
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod channel;
mod desktop;
mod draft;
mod invite;
pub mod listener;
mod net;
mod phone;
mod store;
mod time;
mod tls;
mod trust;
mod wire;

pub use desktop::{Desktop, Incoming, PendingDraft, PendingPhone};
pub use draft::{
    ApprovedRequest, Brief, DraftRequest, Excerpt, MAX_APPROVAL, MAX_EXCERPTS, MAX_INSTRUCTION,
    MAX_TEXT, Proposal, Scope, Target,
};
pub use invite::{Invitation, MAX_INVITATION, Qr};
pub use phone::{PendingDesktop, Phone, Status, Waiting};
pub use store::{Journal, MAX_RECORD, SecretBytes, SecretStore, StoreError};
pub use time::{Clock, SystemClock};
pub use trust::{Device, MAX_DEVICES};

/// Why an operation stopped. Messages carry no names, addresses or mail text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The host passed a value this crate does not accept, or the user typed
    /// something that is not a code.
    #[error("invalid value")]
    Invalid,
    /// Text, a frame or a record is over its limit.
    #[error("too large")]
    TooLarge,
    /// Only loopback and private network addresses are used.
    #[error("not a local address")]
    Address,
    /// The code was used, replaced, cancelled or has expired. Make a new one.
    #[error("invitation no longer valid")]
    Invitation,
    /// The typed code differs from the one on the phone. Another try is left.
    #[error("code does not match")]
    Code,
    /// Someone declined, or the wrong code was typed too often.
    #[error("declined")]
    Declined,
    /// The approval ran out.
    #[error("expired")]
    Expired,
    /// The host cancelled or turned pairing off, or a newer request replaced
    /// this one.
    #[error("cancelled")]
    Cancelled,
    /// The other device cannot be reached or stopped answering.
    #[error("offline")]
    Offline,
    /// Never paired, or removed on either side. Approvals and drafts from
    /// before the removal do not count any more.
    #[error("not paired")]
    NotPaired,
    /// Something other than the expected desktop answered. While pairing, the
    /// code may also be from before the desktop app was restarted.
    #[error("wrong device")]
    WrongDevice,
    /// This request was already received once.
    #[error("already used")]
    Replayed,
    /// The draft is for another account or thread.
    #[error("wrong account or thread")]
    Scope,
    /// What the user approved has changed since: the thread, the open draft, or
    /// the desktop that a new one would replace.
    #[error("changed since approval")]
    Stale,
    /// The desktop could not write a draft, or could not save a pairing.
    #[error("the desktop could not do it")]
    Failed,
    /// Too many connections or devices.
    #[error("too many")]
    Busy,
    /// The other device sent something this version does not accept.
    #[error("unexpected message")]
    Protocol,
    /// The other device seems to run an incompatible version. It did not prove
    /// which device it is, so it could be any other.
    #[error("incompatible version")]
    Unsupported,
    /// The device or its secret store is locked. Trying later may work.
    #[error("secret store locked")]
    Locked,
    /// The secret store or the journal failed, or holds something that cannot be
    /// read.
    #[error("secret store failed")]
    Storage,
    /// Randomness, a thread or TLS setup failed on this device.
    #[error("internal error")]
    Internal,
}

/// Result of a pairing operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Stable name for native clients.
    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::TooLarge => "tooLarge",
            Self::Address => "address",
            Self::Invitation => "invitation",
            Self::Code => "code",
            Self::Declined => "declined",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Offline => "offline",
            Self::NotPaired => "notPaired",
            Self::WrongDevice => "wrongDevice",
            Self::Replayed => "replayed",
            Self::Scope => "scope",
            Self::Stale => "stale",
            Self::Failed => "failed",
            Self::Busy => "busy",
            Self::Protocol => "protocol",
            Self::Unsupported => "unsupported",
            Self::Locked => "locked",
            Self::Storage => "storage",
            Self::Internal => "internal",
        }
    }
}

/// Lock without spreading a panic from another thread.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `Debug` that shows the type and nothing it holds.
macro_rules! opaque {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), " { .. }"))
            }
        }
    )+};
}
use opaque;

#[cfg(test)]
extern crate self as spoke_pair;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
mod tests;
