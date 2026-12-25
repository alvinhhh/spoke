//! Storage supplied by the native app.

use crate::{Error, opaque};
use zeroize::Zeroizing;

/// Largest record passed to a [`SecretStore`], in bytes. This is the most that
/// Windows Credential Manager holds in one entry.
pub const MAX_RECORD: usize = 2560;

/// An opaque record. Cleared on drop and never printed.
pub struct SecretBytes(pub(crate) Zeroizing<Vec<u8>>);
opaque!(SecretBytes);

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

/// Why native storage could not complete a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The device or keychain is locked. Trying later may work.
    #[error("credential store locked")]
    Locked,
    /// Anything else.
    #[error("credential store failed")]
    Failed,
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Locked => Self::Locked,
            StoreError::Failed => Self::Storage,
        }
    }
}

/// Protected storage supplied by the native app.
///
/// Keep the bytes unchanged in platform-protected storage that stays on this
/// device, and leave them out of backup and sync. A record holds this device's
/// private key and its paired devices, in at most [`MAX_RECORD`] bytes. Open
/// one [`Desktop`](crate::Desktop) or [`Phone`](crate::Phone) per store, in one
/// process.
///
/// Calls come from worker threads. `save` must replace the whole value at once
/// and return only when it is durable. `load` must report a locked store as an
/// error, never as a missing record: a missing record means that nothing is
/// paired. None of them should ask the user anything. Do not call back into
/// this crate from these methods: a lock may be held.
pub trait SecretStore: Send + Sync {
    /// Read a record, or `None` when it was never saved or was removed.
    fn load(&self, key: &str) -> Result<Option<SecretBytes>, StoreError>;
    /// Replace a record.
    fn save(&self, key: &str, value: &SecretBytes) -> Result<(), StoreError>;
    /// Delete a record. Deleting a missing record succeeds.
    fn remove(&self, key: &str) -> Result<(), StoreError>;
}

/// Ordinary durable storage for removals, supplied by the native app.
///
/// A secret store can be locked or fail just when the user removes a device,
/// and the app can be killed while it waits. So the removal is noted here
/// first. [`Desktop::open`](crate::Desktop::open) and
/// [`Phone::open`](crate::Phone::open) finish what is noted before they return,
/// and fail if they cannot. The note is gone once the record is up to date.
///
/// Use the app's own files or database and not the secret store, so that the
/// two do not fail together. Leave the notes out of backup and sync. They hold
/// no secret, only the ids and pairing times of removed devices.
///
/// The rules for calls are those of [`SecretStore`]. `save` must have reached
/// the disk when it returns, because a lost note can bring a device back.
pub trait Journal: Send + Sync {
    /// Read a note, or `None` when there is none.
    fn load(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
    /// Replace a note.
    fn save(&self, key: &str, note: &[u8]) -> Result<(), StoreError>;
    /// Delete a note. Deleting a missing note succeeds.
    fn remove(&self, key: &str) -> Result<(), StoreError>;
}
