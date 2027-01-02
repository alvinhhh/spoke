//! What a sync remembers between calls. The caller stores it as opaque text.
use super::{session::Mark, uids::Uids};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) const VERSION: u8 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct State {
    #[serde(rename = "v")]
    version: u8,
    /// Nothing was left to do, so the next call starts a new round of checks.
    #[serde(rename = "i", default, skip_serializing_if = "is_default")]
    pub idle: bool,
    /// The folder whose flags are compared in this round, see `Folder::check`.
    #[serde(rename = "t", default, skip_serializing_if = "is_default")]
    pub turn: u32,
    /// A batched STATUS lost the connection. Ask separately to find the folder.
    #[serde(rename = "p", default, skip_serializing_if = "is_default")]
    pub isolate: bool,
    /// Newly deferred messages since the last verified UID, across pages and folders.
    #[serde(rename = "holds", default, skip_serializing_if = "is_default")]
    pub consecutive_holds: u8,
    #[serde(rename = "f")]
    pub folders: Vec<Folder>,
    #[serde(rename = "g", default, skip_serializing_if = "is_default")]
    pub gone: Vec<Gone>,
    /// Destinations fully inventoried on this page, even in a partial pass.
    #[serde(rename = "complete", default, skip_serializing_if = "Vec::is_empty")]
    pub covered: Vec<String>,
}

/// One folder. `have` and `want` never share a message, and together they are all
/// messages that the server had when the folder was last listed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Folder {
    #[serde(rename = "n")]
    pub name: String,
    /// Role from LIST. An empty role is a regular folder. Old cursors omit it.
    #[serde(rename = "role", default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// A new, newly populated or renumbered mailbox may contain moved mail.
    #[serde(rename = "new", default, skip_serializing_if = "is_default")]
    pub new_destination: bool,
    #[serde(rename = "v", default, skip_serializing_if = "is_default")]
    pub validity: u32,
    /// UIDVALIDITY confirmed on this page. The cached validity can survive
    /// several pages while this folder is inaccessible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<u32>,
    #[serde(rename = "x", default, skip_serializing_if = "is_default")]
    pub next: u32,
    /// Changes up to here are known. Zero if the server does not number them.
    #[serde(rename = "m", default, skip_serializing_if = "is_default")]
    pub modseq: u64,
    /// The state for which the folder was opened last. `None` before the first time.
    #[serde(rename = "s", default, skip_serializing_if = "is_default")]
    pub mark: Option<Mark>,
    /// The flags have to be compared, because the server does not number its changes.
    #[serde(rename = "k", default, skip_serializing_if = "is_default")]
    pub check: bool,
    /// Successful pages left on which to visit this folder last.
    #[serde(rename = "b", default, skip_serializing_if = "is_default")]
    pub cooldown: u8,
    /// An interrupted group FETCH needs a few individual probes.
    #[serde(rename = "split", default, skip_serializing_if = "is_default")]
    pub isolate_fetch: bool,
    /// Try peers before this interrupted UID. If that also failed (split),
    /// probe its header separately before resuming the split.
    #[serde(rename = "last", default, skip_serializing_if = "Option::is_none")]
    pub retry_last: Option<u32>,
    /// Even the individual header requests failed. These UIDs remain in
    /// want or stale. Try them separately after other mail on the next pass.
    #[serde(rename = "hold", default, skip_serializing_if = "Uids::is_empty")]
    pub defer_fetch: Uids,
    #[serde(rename = "retry", default, skip_serializing_if = "Uids::is_empty")]
    pub retry_fetch: Uids,
    /// STATUS broke the connection. Retry on the next round.
    #[serde(rename = "q", default, skip_serializing_if = "is_default")]
    pub defer_status: bool,
    /// A refused visit must not consume another page's budget in this round.
    #[serde(rename = "defer", default, skip_serializing_if = "is_default")]
    pub defer_visit: bool,
    /// The date of the oldest message returned so far.
    #[serde(rename = "d", default, skip_serializing_if = "is_default")]
    pub front: Option<i64>,
    /// Returned to the caller.
    #[serde(rename = "h", default, skip_serializing_if = "is_default")]
    pub have: Uids,
    /// Not returned yet.
    #[serde(rename = "w", default, skip_serializing_if = "is_default")]
    pub want: Uids,
    /// Returned, but changed since then.
    #[serde(rename = "c", default, skip_serializing_if = "is_default")]
    pub stale: Uids,
    /// Flags as they were returned, for a server that does not number changes.
    #[serde(rename = "u", default, skip_serializing_if = "is_default")]
    pub unseen: Uids,
    #[serde(rename = "l", default, skip_serializing_if = "is_default")]
    pub flagged: Uids,
    #[serde(rename = "r", default, skip_serializing_if = "is_default")]
    pub deleted: Uids,
    /// Only labeled UIDs have entries. An empty map means we checked, while
    /// older cursors and folders using CONDSTORE have no map.
    #[serde(rename = "a", default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<BTreeMap<u32, String>>,
}

/// Messages that were returned and have to be reported as removed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Gone {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "v")]
    pub validity: u32,
    #[serde(rename = "u")]
    pub uids: Uids,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl State {
    pub fn read(cursor: Option<&str>) -> Result<Self> {
        let Some(text) = cursor else {
            return Ok(Self {
                version: VERSION,
                idle: true,
                ..Self::default()
            });
        };
        serde_json::from_str(text)
            .ok()
            .filter(|state: &Self| state.version == VERSION)
            .ok_or(Error::Expired)
    }

    pub fn write(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|_| Error::Protocol)
    }
}

impl Folder {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Changed messages, and new ones that arrived above those already returned.
    pub fn news(&self) -> Uids {
        match self.have.min() {
            Some(low) => self.stale.or(&self.want.above(low)),
            None => Uids::default(),
        }
    }

    /// Forgets a message that the server no longer has.
    pub fn forget(&mut self, uid: u32) {
        if self.retry_last == Some(uid) {
            self.retry_last = None;
        }
        if let Some(keywords) = &mut self.keywords {
            keywords.remove(&uid);
        }
        for set in [
            &mut self.have,
            &mut self.want,
            &mut self.stale,
            &mut self.defer_fetch,
            &mut self.retry_fetch,
            &mut self.unseen,
            &mut self.flagged,
            &mut self.deleted,
        ] {
            set.remove(uid);
        }
    }
}
