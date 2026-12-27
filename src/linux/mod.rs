pub mod service;

use crate::client::{Host, Plan};
use crate::echo::SAFE_MTU;
use crate::log::log;
use crate::system::{
    ip_commands, ip_route_commands, linux_default_interface_v4, linux_default_interface_v6, resolv_conf_servers,
    off_link, resolvectl_servers, route_changes,
};
use crate::candidates::interface_networks;
use crate::unix::{
    NetworkWatch, check, clock, execute, execute_each, interface_index, interface_mtu, interface_request,
    open_descriptor, set_interface_mtu,
};
use crate::uplink::Uplink;
use socket2::Socket;
use std::ffi::CStr;
use std::fs::{self, OpenOptions};
use std::io;
use std::mem::{size_of, zeroed};
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const FRAME_HEADER: usize = 0;
const NAME_PATTERN: &str = "uniman%d";
const STRICT: &str = "1";
const LOOSE: &str = "2";

struct Attached {
    device: OwnedFd,
    name: String,
    plan: Plan,
}

#[derive(Default)]
pub struct SystemHost {
    attached: Option<Attached>,
    network: NetworkWatch,
    uplink_name: Option<String>,
    reverse_path: Option<LooseReversePath>,
}

impl Host for SystemHost {
    fn uplink(&mut self) -> Uplink {
        let read = |path| fs::read_to_string(path).unwrap_or_default();
        let ipv4 = linux_default_interface_v4(&read("/proc/net/route"));
        let ipv6 = linux_default_interface_v6(&read("/proc/net/ipv6_route"));
        let uplink = Uplink {
            ipv4: ipv4.as_deref().and_then(interface_index),
            ipv6: ipv6.as_deref().and_then(interface_index),
        };
        if self.attached.is_some() {
            self.accept_replies_from(ipv4.as_deref());
        }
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
        self.accept_replies_from(self.uplink_name.clone().as_deref());
        let (device, name) = open_tun()?;
        for command in ip_commands(&name, plan.ipv4, plan.ipv6, plan.echo_address, &plan.networks, SAFE_MTU) {
            match execute("ip", &command) {
                Err(error) if command.starts_with("link") || command.starts_with("-4 address") => return Err(error),
                Err(error) => log!("ip {command}: {error}"),
                Ok(()) => {}
            }
        }
        if !plan.dns.is_empty()
            && let Err(error) = publish_dns(&name, &plan.dns, &plan.dns_domains)
        {
            log!("cannot set DNS, systemd-resolved is required: {error}");
        }
        let descriptor = device.as_raw_fd();
        log!("tunnel interface {name}");
        self.attached = Some(Attached { device, name, plan: plan.clone() });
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
        let interface = self.uplink_name.as_deref().unwrap_or_default();
        let servers = match Command::new("resolvectl").arg("dns").stdin(Stdio::null()).output() {
            Ok(output) if output.status.success() => resolvectl_servers(&String::from_utf8_lossy(&output.stdout), interface),
            _ => resolv_conf_servers(&fs::read_to_string("/etc/resolv.conf").unwrap_or_default()),
        };
        off_link(servers, &interface_networks(interface))
    }

    fn update_routes(&mut self, plan: &Plan) -> io::Result<()> {
        let Some(attached) = &mut self.attached else { return Ok(()) };
        let (added, removed) = route_changes(&attached.plan.networks, &plan.networks);
        let adds = ip_route_commands("add", &attached.name, &added);
        for command in adds.into_iter().chain(ip_route_commands("del", &attached.name, &removed)) {
            if let Err(error) = execute("ip", &command) {
                log!("ip {command}: {error}");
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

impl SystemHost {
    fn accept_replies_from(&mut self, interface: Option<&str>) {
        let setting = interface.map(|name| PathBuf::from(format!("/proc/sys/net/ipv4/conf/{name}/rp_filter")));
        if self.reverse_path.as_ref().map(|loose| &loose.setting) != setting.as_ref() {
            self.reverse_path = None;
            self.reverse_path = setting.and_then(LooseReversePath::apply);
        }
    }
}

/// Strict reverse path filtering drops the console's packets, because the best route back to it leads into the tunnel.
struct LooseReversePath {
    setting: PathBuf,
    previous: String,
}

impl LooseReversePath {
    fn apply(setting: PathBuf) -> Option<Self> {
        let previous = fs::read_to_string(&setting).ok()?;
        let for_all = fs::read_to_string("/proc/sys/net/ipv4/conf/all/rp_filter").ok()?;
        if previous.trim() == LOOSE || (previous.trim() != STRICT && for_all.trim() != STRICT) {
            return None;
        }
        if let Err(error) = fs::write(&setting, LOOSE) {
            log!("cannot relax {}: {error}", setting.display());
            return None;
        }
        Some(Self { setting, previous })
    }
}

impl Drop for LooseReversePath {
    fn drop(&mut self) {
        let _ = fs::write(&self.setting, &self.previous);
    }
}

pub fn admin_group() -> Option<u32> {
    [c"sudo", c"wheel"].iter().find_map(|name| unsafe { libc::getgrnam(name.as_ptr()).as_ref() }.map(|group| group.gr_gid))
}

pub fn pin(socket: &Socket, _is_ipv4: bool, interface: Option<NonZeroU32>) -> io::Result<()> {
    let Some(index) = interface else {
        let _ = socket.bind_device(None);
        return Ok(());
    };
    let mut name = [0; libc::IFNAMSIZ];
    if unsafe { libc::if_indextoname(index.get(), name.as_mut_ptr()) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    socket.bind_device(Some(text(&name).as_bytes()))
}

pub fn forbid_fragmentation(is_ipv4: bool) -> (libc::c_int, libc::c_int, libc::c_int) {
    if is_ipv4 {
        (libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, libc::IP_PMTUDISC_PROBE)
    } else {
        (libc::IPPROTO_IPV6, libc::IPV6_MTU_DISCOVER, libc::IPV6_PMTUDISC_PROBE)
    }
}

pub fn open_route_events() -> io::Result<OwnedFd> {
    let events = open_descriptor(libc::AF_NETLINK, libc::SOCK_RAW, libc::NETLINK_ROUTE)?;
    let mut address: libc::sockaddr_nl = unsafe { zeroed() };
    address.nl_family = libc::AF_NETLINK as u16;
    address.nl_groups = (libc::RTMGRP_LINK
        | libc::RTMGRP_IPV4_IFADDR
        | libc::RTMGRP_IPV4_ROUTE
        | libc::RTMGRP_IPV6_IFADDR
        | libc::RTMGRP_IPV6_ROUTE) as u32;
    let length = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    check(unsafe { libc::bind(events.as_raw_fd(), (&raw const address).cast(), length) })?;
    Ok(events)
}

pub fn time_asleep() -> Duration {
    clock(libc::CLOCK_BOOTTIME).saturating_sub(clock(libc::CLOCK_MONOTONIC))
}

fn open_tun() -> io::Result<(OwnedFd, String)> {
    let device: OwnedFd =
        OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/net/tun")?.into();
    let mut request = interface_request(NAME_PATTERN);
    request.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
    check(unsafe { libc::ioctl(device.as_raw_fd(), libc::TUNSETIFF as _, &mut request) })?;
    Ok((device, text(&request.ifr_name)))
}

fn text(characters: &[libc::c_char]) -> String {
    unsafe { CStr::from_ptr(characters.as_ptr()) }.to_string_lossy().into_owned()
}

fn publish_dns(interface: &str, servers: &[IpAddr], domains: &[String]) -> io::Result<()> {
    let servers: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
    let domains: Vec<String> =
        if domains.is_empty() { vec!["~.".into()] } else { domains.iter().map(|domain| format!("~{domain}")).collect() };
    for (setting, values) in [("dns", servers), ("domain", domains)] {
        let arguments: Vec<&str> = [setting, interface].into_iter().chain(values.iter().map(String::as_str)).collect();
        execute_each("resolvectl", &arguments)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::Routing;
    use socket2::{Domain, Type};
    use std::net::{SocketAddr, UdpSocket};

    #[test]
    fn reads_loopback_mtu() {
        assert_eq!(interface_mtu("lo").unwrap(), 65536);
    }

    #[test]
    fn quiet_network_is_not_reported_as_changed() {
        let mut host = SystemHost::default();
        host.network_changed();
        assert!(!host.network_changed());
    }

    #[test]
    #[ignore = "needs root and internet"]
    fn full_tunnel_captures_traffic_but_not_pinned_sockets() {
        let mut host = SystemHost::default();
        let uplink = host.uplink();
        let filter = format!("/proc/sys/net/ipv4/conf/{}/rp_filter", host.uplink_name.clone().unwrap());
        let filter_before = fs::read_to_string(&filter).unwrap();
        let plan = Plan {
            ipv4: Some("198.51.100.2".parse().unwrap()),
            ipv6: None,
            echo_address: Some(("fd00:face::2".parse().unwrap(), 120)),
            networks: Routing::Full.networks(&[], false, &[]),
            dns: vec![],
            dns_domains: vec![],
        };
        let descriptor = host.attach(&plan).unwrap();
        assert_eq!(host.attach(&plan).unwrap(), descriptor);
        assert_eq!(host.uplink(), uplink);
        host.set_mtu(1400);
        let name = host.attached.as_ref().unwrap().name.clone();
        assert_eq!(interface_mtu(&name).unwrap(), 1400);

        let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
        probe.send_to(b"ping", "203.0.113.9:9").unwrap();
        let mut frame = [0u8; 2048];
        let mut destinations = vec![];
        while unsafe { libc::read(descriptor, frame.as_mut_ptr().cast(), frame.len()) } > 0 {
            destinations.push(frame[16..20].to_vec());
        }
        assert!(destinations.contains(&vec![203, 0, 113, 9]));

        let server: SocketAddr = "1.1.1.1:443".parse().unwrap();
        let reaches_internet = |is_pinned: bool| {
            let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
            if is_pinned {
                uplink.pin(&socket, true).unwrap();
            }
            socket.connect_timeout(&server.into(), Duration::from_secs(3)).is_ok()
        };
        assert!(reaches_internet(true));
        assert!(!reaches_internet(false));

        drop(host);
        assert!(interface_mtu(&name).is_err());
        assert_eq!(fs::read_to_string(&filter).unwrap(), filter_before);
        assert!(reaches_internet(false));
    }
}
