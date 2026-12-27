pub mod broker;
pub mod candidates;
pub mod cli;
pub mod client;
pub mod control;
pub mod daemon;
mod dataplane;
pub mod echo;
pub mod invite;
mod log;
mod negotiation;
pub mod nomination;
#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
pub mod platform;
pub mod relays;
pub mod session;
mod sockets;
pub mod stun;
pub mod system;
pub mod traffic;
mod unix;
pub mod uplink;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static BUILD: std::sync::LazyLock<Option<String>> =
    std::sync::LazyLock::new(|| fingerprint(&std::env::current_exe().ok()?));

/// Identifies a uniman binary, so the apps notice a service from another build with the same version.
pub fn fingerprint(path: &std::path::Path) -> Option<String> {
    let digest = ring::digest::digest(&ring::digest::SHA256, &std::fs::read(path).ok()?);
    Some(digest.as_ref()[..16].iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The fingerprint of the running binary, read once at the first call.
pub fn build() -> Option<&'static str> {
    BUILD.as_deref()
}
