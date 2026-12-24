use crate::log::log;
use crate::candidates::local_addresses;
use crate::client::{Host, Plan};
use crate::echo::SAFE_MTU;
use crate::system::{interface_commands, physical_default_interface, route_commands};
use crate::uplink::Uplink;
use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use std::ffi::CString;
use std::io;
use std::mem::{size_of, zeroed};
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::process::Command;
use std::time::Duration;
use system_configuration::dynamic_store::{SCDynamicStore, SCDynamicStoreBuilder};

const DNS_KEY: &str = "State:/Network/Service/uniman/DNS";
const UTUN_CONTROL: &[u8] = b"com.apple.net.utun_control";
const SLEEP_THRESHOLD: Duration = Duration::from_secs(2);

struct Attached {
    device: OwnedFd,
    name: String,
    plan: Plan,
    _dns: Option<SCDynamicStore>,
}

pub struct MacHost {
    attached: Option<Attached>,
    route_events: Option<OwnedFd>,
    addresses: Vec<IpAddr>,
    asleep: Duration,
    uplink_name: Option<String>,
}

impl Default for MacHost {
    fn default() -> Self {
        Self {
            attached: None,
            route_events: open_descriptor(libc::PF_ROUTE, libc::SOCK_RAW, 0).ok(),
            addresses: local_addresses(),
            asleep: time_asleep(),
            uplink_name: None,
        }
    }
}

impl Host for MacHost {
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
        for command in interface_commands(&name, plan.ipv4, plan.echo_address, SAFE_MTU) {
            execute("/sbin/ifconfig", &command)?;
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

    fn network_changed(&mut self) -> bool {
        let asleep = time_asleep();
        let has_woken = asleep.saturating_sub(self.asleep) > SLEEP_THRESHOLD;
        self.asleep = asleep;
        if !self.has_route_events() {
            return has_woken;
        }
        let addresses = local_addresses();
        let has_moved = addresses != self.addresses;
        self.addresses = addresses;
        has_woken || has_moved
    }
}

impl MacHost {
    fn has_route_events(&self) -> bool {
        let Some(events) = &self.route_events else { return true };
        let mut buffer = [0u8; 2048];
        let mut has_events = false;
        while unsafe { libc::read(events.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {
            has_events = true;
        }
        has_events
    }
}

fn default_interface(family: &str) -> Option<String> {
    let output = Command::new("/usr/sbin/netstat").args(["-rn", "-f", family]).output().ok()?;
    physical_default_interface(&String::from_utf8_lossy(&output.stdout))
}

fn interface_index(name: &str) -> Option<NonZeroU32> {
    let name = CString::new(name).ok()?;
    NonZeroU32::new(unsafe { libc::if_nametoindex(name.as_ptr()) })
}

fn execute(program: &str, arguments: &str) -> io::Result<()> {
    let output = Command::new(program).args(arguments.split(' ')).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

fn open_descriptor(domain: i32, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    unsafe {
        let descriptor = OwnedFd::from_raw_fd(check(libc::socket(domain, kind, protocol))?);
        check(libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC))?;
        check(libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK))?;
        Ok(descriptor)
    }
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

fn interface_request(name: &str) -> io::Result<(OwnedFd, libc::ifreq)> {
    let socket = open_descriptor(libc::AF_INET, libc::SOCK_DGRAM, 0)?;
    let mut request: libc::ifreq = unsafe { zeroed() };
    request.ifr_name.iter_mut().zip(name.bytes()).for_each(|(slot, byte)| *slot = byte as libc::c_char);
    Ok((socket, request))
}

fn interface_mtu(name: &str) -> io::Result<usize> {
    let (socket, mut request) = interface_request(name)?;
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFMTU, &mut request) })?;
    Ok(unsafe { request.ifr_ifru.ifru_mtu } as usize)
}

fn set_interface_mtu(name: &str, mtu: usize) -> io::Result<()> {
    let (socket, mut request) = interface_request(name)?;
    request.ifr_ifru.ifru_mtu = mtu as libc::c_int;
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFMTU, &request) }).map(drop)
}

fn time_asleep() -> Duration {
    clock(libc::CLOCK_MONOTONIC_RAW).saturating_sub(clock(libc::CLOCK_UPTIME_RAW))
}

fn clock(id: libc::clockid_t) -> Duration {
    let mut time: libc::timespec = unsafe { zeroed() };
    unsafe { libc::clock_gettime(id, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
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
        let mut host = MacHost::default();
        host.network_changed();
        assert!(!host.network_changed());
    }

    #[test]
    #[ignore = "needs root"]
    fn attaches_and_cleans_up_real_interface() {
        let mut host = MacHost::default();
        let plan = Plan {
            ipv4: Some("198.51.100.2".parse().unwrap()),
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
