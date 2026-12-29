//! One request and one reply per connection: a big-endian length, then JSON.
use crate::ipc::Stream;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io, time::Instant};

/// Raise this when the messages change. The envelope itself must stay readable forever.
const VERSION: u32 = 2;
/// Room for the longest text after JSON escaping.
const MAX_FRAME: usize = 128 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Read {
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    Return {
        handoff: String,
        body: String,
    },
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    version: u32,
    message: T,
}

pub fn send(stream: &Stream, message: &impl Serialize, until: Instant) -> io::Result<()> {
    let body = serde_json::to_vec(&Envelope {
        version: VERSION,
        message,
    })?;
    if body.len() > MAX_FRAME {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend(body);
    let mut rest = &frame[..];
    while !rest.is_empty() {
        match stream.write(rest, until)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => rest = &rest[n..],
        }
    }
    Ok(())
}

/// `Unsupported` means the other side speaks another version.
pub fn receive<T: DeserializeOwned>(stream: &Stream, until: Instant) -> io::Result<T> {
    let mut length = [0; 4];
    fill(stream, &mut length, until)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length];
    fill(stream, &mut body, until)?;
    let Version { version } = serde_json::from_slice(&body)?;
    if version != VERSION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let envelope: Envelope<T> = serde_json::from_slice(&body)?;
    Ok(envelope.message)
}

fn fill(stream: &Stream, mut buf: &mut [u8], until: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        match stream.read(buf, until)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => buf = &mut buf[n..],
        }
    }
    Ok(())
}
