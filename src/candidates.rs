use crate::system::is_tunnel_name;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Iface,
    Reflex,
    Turn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub addr: SocketAddr,
}

pub fn is_advertisable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !(ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_unspecified() || ip.is_broadcast())
        }
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unicast_link_local()
                || ip.is_unique_local()
                || ip.is_multicast()
                || ip.is_unspecified())
        }
    }
}

pub fn rank(candidates: &mut [Candidate]) {
    candidates.sort_by_key(|candidate| {
        let base = match candidate.kind {
            Kind::Iface => 0,
            Kind::Reflex => 10,
            Kind::Turn => 20,
        };
        base - if candidate.addr.is_ipv6() { 2 } else { 0 }
    });
}

pub fn stun_server(ice_servers: &serde_json::Value) -> Option<String> {
    let urls = ice_servers.as_array()?.iter().filter_map(|server| server["urls"].as_array()).flatten();
    let host = urls.filter_map(|url| url.as_str()?.strip_prefix("stun:")).next()?;
    let host = host.split('?').next()?;
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some(format!("[{host}]:3478"));
    }
    let has_port = host.rsplit_once(':').is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    Some(if has_port { host.to_owned() } else { format!("{host}:3478") })
}

pub fn local_addresses() -> Vec<IpAddr> {
    let mut addresses = vec![];
    unsafe {
        let mut head = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return addresses;
        }
        let mut entry = head;
        while !entry.is_null() {
            let interface = &*entry;
            entry = interface.ifa_next;
            let is_up = interface.ifa_flags & libc::IFF_UP as u32 != 0;
            let is_tunnel = is_tunnel_name(&std::ffi::CStr::from_ptr(interface.ifa_name).to_string_lossy());
            if !is_up || is_tunnel || interface.ifa_addr.is_null() {
                continue;
            }
            let ip: IpAddr = match i32::from((*interface.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let address = &*interface.ifa_addr.cast::<libc::sockaddr_in>();
                    Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)).into()
                }
                libc::AF_INET6 => {
                    Ipv6Addr::from((*interface.ifa_addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr).into()
                }
                _ => continue,
            };
            if is_advertisable(ip) && !addresses.contains(&ip) {
                addresses.push(ip);
            }
        }
        libc::freeifaddrs(head);
    }
    addresses
}
