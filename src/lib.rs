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
