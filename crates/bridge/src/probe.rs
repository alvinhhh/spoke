//! A dedicated test build replaces the mail engine entirely. Only the synthetic
//! browser-return check is reachable, even with an existing directory and key.
use serde::Deserialize;
use serde_json::{Value, json};
use spoke_core::{Cancel, Error};
use spoke_plan::probe::Probe;
use std::sync::{Mutex, atomic::Ordering};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    CallbackProbe { action: Action },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Start,
    Status,
    Cancel,
}

#[derive(Default)]
pub struct Session(Mutex<Option<Probe>>);

impl Session {
    pub fn run(&self, payload: &str, cancel: &Cancel) -> Result<Value, Error> {
        let Command::CallbackProbe { action } = serde_json::from_str(payload)?;
        let mut active = self.0.lock().map_err(|_| Error::Internal)?;
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        match action {
            Action::Start => {
                if active.as_ref().is_some_and(|p| p.status() == "waiting") {
                    return Err(Error::Conflict);
                }
                let (probe, url) = Probe::start().map_err(|_| Error::Unavailable)?;
                if cancel.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                *active = Some(probe);
                Ok(json!({"status":"waiting","url":url}))
            }
            Action::Status => Ok(json!({"status":active.as_ref().map_or("idle", Probe::status)})),
            Action::Cancel => {
                *active = None;
                Ok(json!({"status":"idle"}))
            }
        }
    }
}
