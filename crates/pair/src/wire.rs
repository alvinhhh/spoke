//! Everything that can cross the connection. An unknown field or message is an
//! error. Nothing here can carry a credential, a command, a mailbox query, a
//! recipient, an attachment or a request to send. Nor does anything name the
//! account or thread that a draft is for.

use crate::{Error, draft::Brief};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Largest message while pairing, when the other side is not trusted yet.
pub(crate) const PAIRING_FRAME: usize = 1024;
/// Largest message between paired devices. Fits every valid request and draft.
pub(crate) const FRAME: usize = 48 * 1024;

pub(crate) type Secret = [u8; 16];
pub(crate) type RequestId = [u8; 16];

/// Phone to desktop, first message while pairing.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Join {
    #[serde(with = "b64")]
    pub(crate) secret: Secret,
    pub(crate) name: String,
}

/// Desktop to phone once the secret was accepted.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Welcome {
    pub(crate) name: String,
}

/// Phone to desktop for the rest of pairing.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Decision {
    Approve,
    Decline,
    /// The phone saved the pairing.
    Saved,
}

/// The only things a paired phone can ask.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Ask {
    Status,
    Draft(Order),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Order {
    #[serde(with = "b64")]
    pub(crate) id: RequestId,
    /// Seconds until the approval ends. A length and not a time, so the two
    /// clocks need not agree.
    pub(crate) expires_in: u64,
    pub(crate) brief: Brief,
}

/// The only thing a desktop can return.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Answer {
    #[serde(with = "b64")]
    pub(crate) id: RequestId,
    pub(crate) text: String,
}

/// Every message from a desktop.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reply<T> {
    Ok(T),
    Refused(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reason {
    Invitation,
    Declined,
    Expired,
    Replayed,
    Failed,
    Busy,
    Invalid,
}

impl From<Reason> for Error {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::Invitation => Self::Invitation,
            Reason::Declined => Self::Declined,
            Reason::Expired => Self::Expired,
            Reason::Replayed => Self::Replayed,
            Reason::Failed => Self::Failed,
            Reason::Busy => Self::Busy,
            Reason::Invalid => Self::Protocol,
        }
    }
}

/// Fixed-size bytes as unpadded URL-safe base64.
pub(crate) mod b64 {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use zeroize::Zeroizing;

    pub(crate) fn encode(bytes: &[u8]) -> Zeroizing<String> {
        Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes))
    }

    pub(crate) fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
        let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(text).ok()?);
        bytes.as_slice().try_into().ok()
    }

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(&encode(bytes))
    }

    pub(crate) fn deserialize<'de, D, const N: usize>(input: D) -> Result<[u8; N], D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = Zeroizing::new(String::deserialize(input)?);
        decode(&text).ok_or_else(|| D::Error::custom("bad base64 or length"))
    }
}
