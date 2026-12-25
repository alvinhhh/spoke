//! A UID identifies a message only within one generation of one folder.
use super::{content::Place, cursor::Gone};

/// Read just the parts of the checkpoint needed while committing a page.
/// Unknown or malformed state never authorizes merging local messages.
#[derive(Default, serde::Deserialize)]
pub struct Inventory {
    #[serde(rename = "v", default)]
    version: u8,
    #[serde(default)]
    pub complete: Vec<String>,
    #[serde(rename = "g", default)]
    gone: Vec<Gone>,
}

impl Inventory {
    pub fn read(cursor: &str) -> Self {
        let mut inventory: Self = serde_json::from_str(cursor).unwrap_or_default();
        if inventory.version != super::cursor::VERSION {
            inventory.gone.clear();
        }
        inventory
    }

    pub fn has_retirements(&self) -> bool {
        !self.gone.is_empty()
    }

    /// The caller must independently compare cached content. The checkpoint
    /// can tell us which UIDs are obsolete, never which messages are the same.
    pub fn supersedes(&self, new: &str, old: &str) -> bool {
        let (Ok(new), Ok(old)) = (Place::read(new), Place::read(old)) else {
            return false;
        };
        new.validity != old.validity
            && new.name == old.name
            && self.gone.iter().any(|group| {
                group.name == old.name
                    && group.validity == old.validity
                    && group.uids.contains(old.uid)
            })
    }
}

/// Destinations in which all potential copies have been enumerated.
pub fn covered(cursor: &str) -> Vec<String> {
    Inventory::read(cursor).complete
}
