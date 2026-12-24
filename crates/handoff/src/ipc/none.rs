//! No channel here. Claude Code runs on the desktop.
use super::Endpoint;
use std::{io, time::Instant};

pub enum Listener {}
pub enum Stop {}
pub enum Stream {}

pub fn listen(_: &Endpoint) -> io::Result<(Listener, Stop)> {
    Err(io::ErrorKind::Unsupported.into())
}

impl Listener {
    pub fn accept(&self, _: Instant) -> io::Result<Option<Stream>> {
        match *self {}
    }
}

impl Stop {
    pub fn stop(&self) {
        match *self {}
    }
}

impl Stream {
    pub fn connect(_: &Endpoint, _: Instant) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn read(&self, _: &mut [u8], _: Instant) -> io::Result<usize> {
        match *self {}
    }

    pub fn write(&self, _: &[u8], _: Instant) -> io::Result<usize> {
        match *self {}
    }

    pub fn cut(&self) {
        match *self {}
    }
}
