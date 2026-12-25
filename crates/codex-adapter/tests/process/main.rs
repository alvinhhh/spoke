//! Runs the real transport against a stand-in for Codex. The stand-in is this
//! test program itself, started again by the adapter. Nothing here uses an
//! installed Codex, a credential or the network.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod cases;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod stand_in;

fn main() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if std::env::args().nth(1).as_deref() == Some("app-server") {
        stand_in::serve();
    } else {
        cases::run();
    }
}
