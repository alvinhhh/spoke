use crate::{Error, Result};
use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Instant,
};
use url::Url;

pub(super) fn origin(raw: &str) -> Result<Url> {
    if raw.len() > 512 || !raw.is_ascii() {
        return Err(Error::Invalid);
    }
    let url = Url::parse(raw).map_err(|_| Error::Invalid)?;
    let host = url.domain().ok_or(Error::Invalid)?;
    // Compare the original spelling to catch empty credentials, escaped
    // delimiters, backslashes, whitespace and paths erased by normalization.
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let canonical = url.origin().ascii_serialization();
    if url.scheme() != "https"
        || url.port() == Some(0)
        || !(raw.eq_ignore_ascii_case(&canonical)
            || (url.port().is_none() && raw.eq_ignore_ascii_case(&format!("{canonical}:443"))))
        || host.len() > 253
        || !host.contains('.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || matches!(
            host.rsplit('.').next(),
            Some(
                "localhost"
                    | "local"
                    | "internal"
                    | "lan"
                    | "home"
                    | "arpa"
                    | "onion"
                    | "invalid"
                    | "test"
                    | "example"
            )
        )
    {
        return Err(Error::Invalid);
    }
    Ok(url)
}

// The OS resolver has no portable deadline. Bound outstanding lookups even if
// a resolver stalls after its caller times out. The thread holds no capability
// and can never initiate an HTTP request.
static LOOKUPS: AtomicUsize = AtomicUsize::new(0);
struct Lookup;

impl Drop for Lookup {
    fn drop(&mut self) {
        LOOKUPS.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn resolve(host: &str, deadline: Instant) -> Result<Vec<SocketAddr>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let absolute = format!("{host}.");
    let slot = Lookup;
    if LOOKUPS.fetch_add(1, Ordering::Relaxed) >= 8 {
        return Err(Error::Offline);
    }
    std::thread::Builder::new()
        .spawn(move || {
            let result = (absolute.as_str(), 0)
                .to_socket_addrs()
                .map_err(|_| Error::Offline)
                .and_then(checked);
            drop(slot);
            let _ = tx.send(result);
        })
        .map_err(|_| Error::Offline)?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| Error::Offline)?
}

pub(super) fn checked(answers: impl Iterator<Item = SocketAddr>) -> Result<Vec<SocketAddr>> {
    let addresses: Vec<_> = answers.collect();
    if addresses.is_empty() {
        return Err(Error::Offline);
    }
    if !addresses.iter().all(|addr| public(addr.ip())) {
        return Err(Error::Forbidden);
    }
    Ok(addresses)
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !matches!(
            v4.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        // Global unicast only, excluding protocol assignments, documentation
        // and transition ranges. This also excludes mapped IPv4 and NAT64.
        IpAddr::V6(v6) => {
            let [a, b, ..] = v6.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002 | 0x3ffe, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}
