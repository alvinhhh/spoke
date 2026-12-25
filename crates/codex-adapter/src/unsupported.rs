//! Systems where Codex cannot be contained yet. Nothing is started here.

use super::{Error, Program, Result};
use serde_json::Value;
use std::time::Duration;

pub(super) enum Process {}

impl Process {
    pub(super) fn start(_: &Program, _: &str) -> Result<Self> {
        Err(Error::UnsupportedPlatform)
    }

    pub(super) fn home(&self) -> &str {
        match *self {}
    }

    pub(super) fn work(&self) -> &str {
        match *self {}
    }

    pub(super) fn send(&self, _: &Value) {
        match *self {}
    }

    pub(super) fn receive(&self, _: Duration) -> Result<Option<Vec<u8>>> {
        match *self {}
    }
}
