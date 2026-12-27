pub mod service;

use crate::client::{Host, Plan};
use crate::echo::SAFE_MTU;
use crate::log::log;
use crate::system::{
    interface_commands, is_required_interface_command, physical_default_interface, route_changes, route_commands,
    off_link, route_delete_commands, scutil_servers,
};
use crate::candidates::interface_networks;
use crate::unix::{
    NetworkWatch, check, clock, execute, interface_index, interface_mtu, open_descriptor, set_interface_mtu,
};
use crate::uplink::Uplink;
use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use socket2::Socket;
use std::io;
use std::mem::{size_of, zeroed};
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::process::{Command, Stdio};
use std::time::Duration;
use system_configuration::dynamic_store::{SCDynamicStore, SCDynamicStoreBuilder};

pub const FRAME_HEADER: usize = 4;
const DNS_KEY: &str = "State:/Network/Service/uniman/DNS";
const UTUN_CONTROL: &[u8] = b"com.apple.net.utun_control";
const ADMIN_GROUP: u32 = 80;

struct Attached {
    device: OwnedFd,
    name: String,
    plan: Plan,
    _dns: Option<SCDynamicStore>,
}

#[derive(Default)]
pub struct SystemHost {
    attached: Option<Attached>,
    network: NetworkWatch,
    uplink_name: Option<String>,
}

impl Host for SystemHost {
    fn uplink(&mut self) -> Uplink {
        let ipv4 = default_interface("inet");
        let ipv6 = default_interface("inet6");
        let uplink = Uplink {
            ipv4: ipv4.as_deref().and_then(interface_index),
            ipv6: ipv6.as_deref().and_then(interface_index),
        };
        self.uplink_name = ipv4.or(ipv6);
        uplink
    }

    fn link_mtu(&mut self) -> usize {
        self.uplink_name.as_deref().and_then(|name| interface_mtu(name).ok()).unwrap_or(1500)
    }

    fn attach(&mut self, plan: &Plan) -> io::Result<RawFd> {
        if let Some(attached) = self.attached.as_ref().filter(|attached| attached.plan == *plan) {
            return Ok(attached.device.as_raw_fd());
        }
        self.attached = None;
        let (device, name) = open_utun()?;
        for command in interface_commands(&name, plan.ipv4, plan.ipv6, plan.echo_address, SAFE_MTU) {
            match execute("/sbin/ifconfig", &command) {
                Err(error) if is_required_interface_command(&command) => return Err(error),
                Err(error) => log!("ifconfig {command}: {error}"),
                Ok(()) => {}
            }
        }
        for command in route_commands(&name, &plan.networks) {
            if let Err(error) = execute("/sbin/route", &command) {
                log!("route {command}: {error}");
            }
        }
        let dns = if plan.dns.is_empty() { None } else { publish_dns(&plan.dns, &plan.dns_domains) };
        let descriptor = device.as_raw_fd();
        log!("tunnel interface {name}");
        self.attached = Some(Attached { device, name, plan: plan.clone(), _dns: dns });
        Ok(descriptor)
    }

    fn set_mtu(&mut self, mtu: usize) {
        if let Some(attached) = &self.attached
            && let Err(error) = set_interface_mtu(&attached.name, mtu)
        {
            log!("cannot set MTU {mtu}: {error}");
        }
    }

    fn dns_servers(&mut self) -> Vec<IpAddr> {
        let Some(interface) = &self.uplink_name else { return vec![] };
        let output = Command::new("/usr/sbin/scutil").arg("--dns").stdin(Stdio::null()).output();
        let servers =
            output.map_or_else(|_| vec![], |output| scutil_servers(&String::from_utf8_lossy(&output.stdout), interface));
        off_link(servers, &interface_networks(interface))
    }

    fn update_routes(&mut self, plan: &Plan) -> io::Result<()> {
        let Some(attached) = &mut self.attached else { return Ok(()) };
        let (added, removed) = route_changes(&attached.plan.networks, &plan.networks);
        let adds = route_commands(&attached.name, &added);
        for command in adds.into_iter().chain(route_delete_commands(&attached.name, &removed)) {
            if let Err(error) = execute("/sbin/route", &command) {
                log!("route {command}: {error}");
            }
        }
        log!("routes updated: {} added, {} removed", added.len(), removed.len());
        attached.plan = plan.clone();
        Ok(())
    }

    fn network_changed(&mut self) -> bool {
        self.network.has_changed()
    }
}

pub fn admin_group() -> Option<u32> {
    Some(ADMIN_GROUP)
}

pub fn pin(socket: &Socket, is_ipv4: bool, interface: Option<NonZeroU32>) -> io::Result<()> {
    if is_ipv4 { socket.bind_device_by_index_v4(interface) } else { socket.bind_device_by_index_v6(interface) }
}

pub fn forbid_fragmentation(is_ipv4: bool) -> (libc::c_int, libc::c_int, libc::c_int) {
    if is_ipv4 {
        (libc::IPPROTO_IP, libc::IP_DONTFRAG, 1)
    } else {
        (libc::IPPROTO_IPV6, libc::IPV6_DONTFRAG, 1)
    }
}

pub fn open_route_events() -> io::Result<OwnedFd> {
    open_descriptor(libc::PF_ROUTE, libc::SOCK_RAW, 0)
}

pub fn time_asleep() -> Duration {
    clock(libc::CLOCK_MONOTONIC_RAW).saturating_sub(clock(libc::CLOCK_UPTIME_RAW))
}

fn default_interface(family: &str) -> Option<String> {
    let output = Command::new("/usr/sbin/netstat").args(["-rn", "-f", family]).output().ok()?;
    physical_default_interface(&String::from_utf8_lossy(&output.stdout))
}

fn open_utun() -> io::Result<(OwnedFd, String)> {
    let device = open_descriptor(libc::PF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL)?;
    unsafe {
        let mut info: libc::ctl_info = zeroed();
        info.ctl_name.iter_mut().zip(UTUN_CONTROL).for_each(|(slot, byte)| *slot = *byte as libc::c_char);
        check(libc::ioctl(device.as_raw_fd(), libc::CTLIOCGINFO, &mut info))?;
        let mut address: libc::sockaddr_ctl = zeroed();
        address.sc_len = size_of::<libc::sockaddr_ctl>() as u8;
        address.sc_family = libc::AF_SYSTEM as u8;
        address.ss_sysaddr = libc::AF_SYS_CONTROL as u16;
        address.sc_id = info.ctl_id;
        let length = size_of::<libc::sockaddr_ctl>() as libc::socklen_t;
        check(libc::connect(device.as_raw_fd(), (&raw const address).cast(), length))?;
        let mut name = [0u8; libc::IFNAMSIZ];
        let mut length = name.len() as libc::socklen_t;
        check(libc::getsockopt(
            device.as_raw_fd(),
            libc::SYSPROTO_CONTROL,
            libc::UTUN_OPT_IFNAME,
            name.as_mut_ptr().cast(),
            &mut length,
        ))?;
        let name = name.iter().take_while(|byte| **byte != 0).map(|byte| char::from(*byte)).collect();
        Ok((device, name))
    }
}

/// Session keys vanish together with the process, so even SIGKILL cannot leave broken DNS behind.
fn publish_dns(servers: &[IpAddr], domains: &[String]) -> Option<SCDynamicStore> {
    let store = SCDynamicStoreBuilder::new("uniman").session_keys(true).build()?;
    let servers: Vec<CFString> = servers.iter().map(|ip| CFString::new(&ip.to_string())).collect();
    let everything = [String::new()];
    let domains = if domains.is_empty() { &everything } else { domains };
    let domains: Vec<CFString> = domains.iter().map(|domain| CFString::new(domain)).collect();
    let settings = CFDictionary::from_CFType_pairs(&[
        (CFString::new("ServerAddresses"), CFArray::from_CFTypes(&servers)),
        (CFString::new("SupplementalMatchDomains"), CFArray::from_CFTypes(&domains)),
    ]);
    let settings = unsafe { CFDictionary::wrap_under_get_rule(settings.as_concrete_TypeRef()) };
    let is_published = store.set(DNS_KEY, settings);
    if !is_published {
        log!("cannot publish DNS settings");
    }
    is_published.then_some(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_loopback_mtu() {
        assert_eq!(interface_mtu("lo0").unwrap(), 16384);
    }

    #[test]
    fn quiet_network_is_not_reported_as_changed() {
        let mut host = SystemHost::default();
        host.network_changed();
        assert!(!host.network_changed());
    }

    #[test]
    #[ignore = "needs root"]
    fn attaches_and_cleans_up_real_interface() {
        let mut host = SystemHost::default();
        let plan = Plan {
            ipv4: Some("198.51.100.2".parse().unwrap()),
            ipv6: None,
            echo_address: Some(("fd00:face::2".parse().unwrap(), 120)),
            networks: vec!["203.0.113.0/24".parse().unwrap()],
            dns: vec!["203.0.113.1".parse().unwrap()],
            dns_domains: vec!["uniman.test".into()],
        };
        let resolvers = || {
            let output = Command::new("/usr/sbin/scutil").arg("--dns").output().unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let descriptor = host.attach(&plan).unwrap();
        assert_eq!(host.attach(&plan).unwrap(), descriptor);
        host.set_mtu(1400);
        let name = host.attached.as_ref().unwrap().name.clone();
        assert_eq!(interface_mtu(&name).unwrap(), 1400);
        std::thread::sleep(Duration::from_millis(500));
        assert!(resolvers().contains("uniman.test"));
        let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        probe.send_to(b"ping", "203.0.113.9:9").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let mut frame = [0u8; 2048];
        let mut destinations = vec![];
        while unsafe { libc::read(descriptor, frame.as_mut_ptr().cast(), frame.len()) } > 0 {
            destinations.push(frame[20..24].to_vec());
        }
        assert!(destinations.contains(&vec![203, 0, 113, 9]));
        drop(host);
        std::thread::sleep(Duration::from_millis(500));
        assert!(interface_mtu(&name).is_err());
        assert!(!resolvers().contains("uniman.test"));
    }
}
