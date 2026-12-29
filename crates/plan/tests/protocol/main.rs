//! End-to-end protocol tests against a synthetic OpenAI.
//!
//! Nothing here uses the network, a real account, or a stored key. The
//! browser step uses the real loopback listener.
mod fixture;

mod binding;
mod cancel;
mod identity;
mod inference;
mod mail;
mod renewal;
mod secrets;
mod sign_in;
