//! A private channel between two programs of the same OS user. The OS checks who is on the other
//! end, so no secret has to be stored or passed around.
#[cfg_attr(any(target_os = "macos", target_os = "linux"), path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    path = "none.rs"
)]
mod os;

pub use os::{Listener, Stop, Stream, listen};

/// Which channel to use. The app and its connector share one per OS user.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
pub struct Endpoint(String);

const NAME: &str = "org.spoke.mail.handoff";

impl Default for Endpoint {
    fn default() -> Self {
        #[cfg(feature = "test-endpoint")]
        if let Ok(channel) = std::env::var("SPOKE_HANDOFF_TEST_CHANNEL") {
            return Self::test(&channel);
        }
        Self(NAME.into())
    }
}

impl Endpoint {
    #[cfg(feature = "test-endpoint")]
    pub fn test(channel: &str) -> Self {
        assert!(
            (1..=16).contains(&channel.len())
                && channel
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        );
        Self(format!("{NAME}.{channel}"))
    }
}
