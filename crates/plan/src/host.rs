//! Identifiers supplied by the native app, and the ones this crate issues.

use crate::{Error, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Stable, opaque identifier for this installation.
///
/// The native app creates it once, stores it before the first sign-in, and
/// supplies the same value on every launch. This crate never generates or
/// replaces it, because a new value would look like a new device. It is not a
/// credential. Never derive it from an email address or user ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostId(String);

impl HostId {
    /// Accepts the three documented formats: `urn:uuid:` with a version 4
    /// UUID, an RFC 9278 `urn:ietf:params:oauth:jwk-thumbprint:` URI, or
    /// `did:key:`.
    pub fn parse(value: &str) -> Result<Self> {
        let valid = if let Some(uuid) = value.strip_prefix("urn:uuid:") {
            is_uuid_v4(uuid)
        } else if let Some(rest) = value.strip_prefix("urn:ietf:params:oauth:jwk-thumbprint:") {
            is_thumbprint(rest)
        } else if let Some(key) = value.strip_prefix("did:key:z") {
            (16..=200).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() && !matches!(b, b'0' | b'O' | b'I' | b'l'))
        } else {
            false
        };
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Error::because(ErrorKind::InvalidInput, "host_id"))
        }
    }

    /// The exact stored value.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HostId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        Self::parse(&value)
    }
}

impl From<HostId> for String {
    fn from(value: HostId) -> Self {
        value.0
    }
}

fn is_uuid_v4(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b' | b'A' | b'B'),
            _ => b.is_ascii_hexdigit(),
        })
}

fn is_thumbprint(text: &str) -> bool {
    let Some((hash, digest)) = text.split_once(':') else {
        return false;
    };
    let length = match hash {
        "sha-256" => 43,
        "sha-384" => 64,
        "sha-512" => 86,
        _ => return false,
    };
    digest.len() == length
        && digest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Whether a local account holds sample data or somebody's real mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    /// The built-in synthetic inbox.
    Sample,
    /// A connected mailbox. Drafting on this route stays disabled.
    Real,
}

/// The Spoke account that owns a ChatGPT connection.
///
/// Credentials are sealed to this value. Loading them for another account, or
/// for the same ID with a different kind, is refused.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAccount {
    id: String,
    kind: AccountKind,
}

impl LocalAccount {
    /// A built-in sample account.
    pub fn sample(id: &str) -> Result<Self> {
        Self::new(id, AccountKind::Sample)
    }

    /// A connected mailbox.
    pub fn real(id: &str) -> Result<Self> {
        Self::new(id, AccountKind::Real)
    }

    fn new(id: &str, kind: AccountKind) -> Result<Self> {
        if id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return Err(Error::because(ErrorKind::InvalidInput, "account"));
        }
        Ok(Self {
            id: id.to_owned(),
            kind,
        })
    }

    /// The app's own account ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Sample or real.
    pub fn kind(&self) -> AccountKind {
        self.kind
    }
}

impl std::fmt::Debug for LocalAccount {
    // The ID may be an email address, so keep it out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalAccount")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Names one ChatGPT registration on this device.
///
/// Issued by [`begin_sign_in`](crate::PlanClient::begin_sign_in). It is not a
/// secret, and it is the key used with the [`SecretStore`](crate::SecretStore).
/// Keep it with the Spoke account.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ConnectionId(Arc<str>);

impl ConnectionId {
    pub(crate) fn random() -> Self {
        Self(random_id("plan_").into())
    }

    /// Restore an ID saved by the app.
    pub fn parse(value: &str) -> Result<Self> {
        let valid = value.strip_prefix("plan_").is_some_and(|hex| {
            hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if valid {
            Ok(Self(value.into()))
        } else {
            Err(Error::because(ErrorKind::InvalidInput, "connection"))
        }
    }

    /// The value to save.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ConnectionId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        Self::parse(&value)
    }
}

impl From<ConnectionId> for String {
    fn from(value: ConnectionId) -> Self {
        value.0.as_ref().to_owned()
    }
}

/// 128 random bits as lowercase hex, with a readable prefix.
pub(crate) fn random_id(prefix: &str) -> String {
    use std::fmt::Write;
    let mut text = String::from(prefix);
    for byte in rand::random::<[u8; 16]>() {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_id_accepts_only_documented_formats() {
        let thumb = "urn:ietf:params:oauth:jwk-thumbprint:sha-256:NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs";
        for good in [
            "urn:uuid:3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f",
            // Swift prints UUIDs in uppercase.
            "urn:uuid:3F2B8C1E-9A4D-4F6B-AC2D-1E5A7B9C0D3F",
            thumb,
            "did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK",
        ] {
            assert_eq!(HostId::parse(good).unwrap().as_str(), good);
        }
        for bad in [
            "",
            "alex@example.com",
            "3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f",
            // Version 1 UUIDs carry a MAC address and a timestamp.
            "urn:uuid:3f2b8c1e-9a4d-1f6b-8c2d-1e5a7b9c0d3f",
            "urn:uuid:3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f&client_id=evil",
            "did:web:example.com",
            "urn:ietf:params:oauth:jwk-thumbprint:sha-256:short",
        ] {
            assert_eq!(
                HostId::parse(bad).unwrap_err().kind(),
                ErrorKind::InvalidInput,
                "{bad}"
            );
        }
    }

    #[test]
    fn connection_ids_round_trip_and_reject_foreign_text() {
        let id = ConnectionId::random();
        assert_eq!(ConnectionId::parse(id.as_str()).unwrap(), id);
        assert_ne!(ConnectionId::random(), id);
        for bad in ["", "plan_", "plan_../../etc/passwd", "PLAN_00"] {
            assert!(ConnectionId::parse(bad).is_err());
        }
        assert!(serde_json::from_str::<ConnectionId>("\"plan_nope\"").is_err());
    }

    #[test]
    fn account_debug_hides_the_id() {
        let account = LocalAccount::real("alex@example.com").unwrap();
        assert!(!format!("{account:?}").contains("alex"));
        assert!(LocalAccount::sample(" ").is_err());
        assert!(LocalAccount::sample("a\nb").is_err());
    }
}
