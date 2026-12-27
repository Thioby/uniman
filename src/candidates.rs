use crate::system::{Cidr, is_tunnel_name};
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
            let family = i32::from((*interface.ifa_addr).sa_family);
            let Some(ip) = socket_ip(interface.ifa_addr, family) else { continue };
            if is_advertisable(ip) && !addresses.contains(&ip) {
                addresses.push(ip);
            }
        }
        libc::freeifaddrs(head);
    }
    addresses
}

/// The networks `name` is directly attached to: each of its addresses with its netmask.
pub fn interface_networks(name: &str) -> Vec<Cidr> {
    let mut networks = vec![];
    unsafe {
        let mut head = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return networks;
        }
        let mut entry = head;
        while !entry.is_null() {
            let interface = &*entry;
            entry = interface.ifa_next;
            if interface.ifa_addr.is_null()
                || interface.ifa_netmask.is_null()
                || std::ffi::CStr::from_ptr(interface.ifa_name).to_string_lossy() != name
            {
                continue;
            }
            // macOS leaves the family of IPv4 netmasks unset, so the address's family applies to both.
            let family = i32::from((*interface.ifa_addr).sa_family);
            let (Some(ip), Some(mask)) = (socket_ip(interface.ifa_addr, family), socket_ip(interface.ifa_netmask, family))
            else {
                continue;
            };
            let prefix = match mask {
                IpAddr::V4(mask) => u32::from(mask).count_ones(),
                IpAddr::V6(mask) => u128::from(mask).count_ones(),
            };
            if let Ok(network) = Cidr::new(ip, prefix as u8)
                && !networks.contains(&network)
            {
                networks.push(network);
            }
        }
        libc::freeifaddrs(head);
    }
    networks
}

/// # Safety
/// `address` must point to a `sockaddr_in` for `AF_INET` or a `sockaddr_in6` for `AF_INET6`.
unsafe fn socket_ip(address: *const libc::sockaddr, family: i32) -> Option<IpAddr> {
    unsafe {
        match family {
            libc::AF_INET => Some(Ipv4Addr::from(u32::from_be((*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr)).into()),
            libc::AF_INET6 => Some(Ipv6Addr::from((*address.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr).into()),
            _ => None,
        }
    }
}
