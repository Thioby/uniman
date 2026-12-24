use crate::platform;
use socket2::Socket;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::num::NonZeroU32;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Uplink {
    pub ipv4: Option<NonZeroU32>,
    pub ipv6: Option<NonZeroU32>,
}

impl Uplink {
    pub fn pin(&self, socket: &Socket, is_ipv4: bool) -> io::Result<()> {
        platform::pin(socket, is_ipv4, if is_ipv4 { self.ipv4 } else { self.ipv6 })
    }
}

static REMEMBERED: Mutex<Vec<(String, Vec<SocketAddr>)>> = Mutex::new(Vec::new());

/// Remembers answers because the tunnel's own DNS is unreachable while a full tunnel is being renegotiated.
pub fn resolve(host_and_port: &str) -> io::Result<Vec<SocketAddr>> {
    if let Some((_, addresses)) = remembered().iter().find(|(host, _)| host == host_and_port) {
        return Ok(addresses.clone());
    }
    let addresses: Vec<SocketAddr> = host_and_port.to_socket_addrs()?.collect();
    if addresses.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    remembered().push((host_and_port.to_owned(), addresses.clone()));
    Ok(addresses)
}

pub fn forget_resolved() {
    remembered().clear();
}

fn remembered() -> MutexGuard<'static, Vec<(String, Vec<SocketAddr>)>> {
    REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner)
}
