//! Where this device keeps Spoke's ChatGPT sign-in.
//!
//! macOS uses the Keychain and Windows uses DPAPI. Both limit a record to the signed-in OS user.
//! Other systems get no store at all: there is no plain-file fallback, so ChatGPT stays
//! unavailable there.
#![warn(missing_docs)]
// The unsafe calls into each system live here and nowhere else in the ChatGPT route.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(windows)]
mod dpapi;
#[cfg(target_os = "macos")]
mod keychain;

use spoke_plan::SecretStore;
use std::sync::Arc;

/// This device's credential store, or `None` where Spoke has no protected one to use.
///
/// Reads no credentials, so it never prompts.
pub fn open() -> Option<Arc<dyn SecretStore>> {
    #[cfg(target_os = "macos")]
    return Some(Arc::new(keychain::Keychain::system()));
    #[cfg(windows)]
    return Some(Arc::new(dpapi::Files::system()?));
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}
