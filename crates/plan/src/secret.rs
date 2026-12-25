//! Secret values and the boundary to the native credential store.

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Token text. Cleared on drop and never printed.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Secret(Zeroizing<String>);

impl Secret {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Whether both hold the same text. Used on values already in memory, so
    /// timing is not a concern here.
    pub(crate) fn same(&self, other: &Secret) -> bool {
        self.0 == other.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// An opaque credential record. Cleared on drop and never printed.
#[derive(Clone)]
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// Wrap bytes read from the native store.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// The raw bytes, for writing to the native store only.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Why the native store could not complete a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The device or keychain is locked. Trying later may work.
    #[error("credential store locked")]
    Locked,
    /// Anything else.
    #[error("credential store failed")]
    Failed,
}

/// Protected storage supplied by the native app.
///
/// Store the bytes unchanged in platform-protected, device-only storage, and
/// exclude them from backup and sync. A record holds an access token, a
/// refresh token, and an ID token, so expect several kilobytes. That is more
/// than one Windows Credential Manager entry can hold (2,560 bytes).
///
/// Calls come from worker threads and may arrive from more than one at once.
/// `save` must replace the whole value atomically and return only when it is
/// durable: refresh tokens rotate, so losing a write signs the user out.
/// `load` must report a locked store as an error, never as a missing record.
/// Do not call back into this crate from these methods: a lock may be held.
pub trait SecretStore: Send + Sync {
    /// Read a record, or `None` when it was never saved or was removed.
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError>;
    /// Replace a record.
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError>;
    /// Delete a record. Deleting a missing record succeeds.
    fn remove(&self, key: &str) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let text = format!(
            "{:?} {:?}",
            Secret::new("token-value"),
            SecretBytes::new(b"token-value".to_vec())
        );
        assert_eq!(text, "[redacted] [redacted]");
    }
}
