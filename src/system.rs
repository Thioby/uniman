use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr {
    network: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn new(ip: IpAddr, prefix: u8) -> Result<Self, String> {
        let network = match ip {
            IpAddr::V4(ip) if prefix <= 32 => Ipv4Addr::from(u32::from(ip) & mask_v4(prefix)).into(),
            IpAddr::V6(ip) if prefix <= 128 => Ipv6Addr::from(u128::from(ip) & mask_v6(prefix)).into(),
            _ => return Err(format!("invalid prefix /{prefix}")),
        };
        Ok(Self { network, prefix })
    }

    pub fn host(ip: IpAddr) -> Self {
        Self { network: ip, prefix: if ip.is_ipv4() { 32 } else { 128 } }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.network, ip) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => u32::from(ip) & mask_v4(self.prefix) == u32::from(network),
            (IpAddr::V6(network), IpAddr::V6(ip)) => u128::from(ip) & mask_v6(self.prefix) == u128::from(network),
            _ => false,
        }
    }
}

fn mask_v4(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)
}

fn mask_v6(prefix: u8) -> u128 {
    u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0)
}

impl FromStr for Cidr {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let invalid = || format!("invalid network: {text}");
        match text.split_once('/') {
            Some((ip, prefix)) => {
                Self::new(ip.parse().map_err(|_| invalid())?, prefix.parse().map_err(|_| invalid())?).map_err(|_| invalid())
            }
            None => Ok(Self::host(text.parse().map_err(|_| invalid())?)),
        }
    }
}

impl TryFrom<String> for Cidr {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Cidr> for String {
    fn from(cidr: Cidr) -> Self {
        cidr.to_string()
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}/{}", self.network, self.prefix)
    }
}

/// macOS treats 0.0.0.0/1 and ::/1 as default routes, which leaves sockets pinned to the physical interface unreachable.
const EVERYTHING_IPV4: [&str; 8] =
    ["1.0.0.0/8", "2.0.0.0/7", "4.0.0.0/6", "8.0.0.0/5", "16.0.0.0/4", "32.0.0.0/3", "64.0.0.0/2", "128.0.0.0/1"];
const EVERYTHING_IPV6: [&str; 8] =
    ["100::/8", "200::/7", "400::/6", "800::/5", "1000::/4", "2000::/3", "4000::/2", "8000::/1"];

/// The address ranges home networks use: RFC 1918 and IPv6 unique local addresses.
pub const PRIVATE_IPV4: [&str; 3] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"];
pub const PRIVATE_IPV6: [&str; 1] = ["fd00::/8"];

pub fn parsed(networks: &[&str]) -> Vec<Cidr> {
    networks.iter().map(|network| network.parse().expect("constant networks are valid")).collect()
}

#[derive(Debug, Clone)]
pub enum Routing {
    Full,
    Split(Vec<Cidr>),
}

impl Routing {
    pub fn networks(&self, services: &[IpAddr], has_ipv6: bool) -> Vec<Cidr> {
        match self {
            Self::Full => EVERYTHING_IPV4
                .iter()
                .chain(EVERYTHING_IPV6.iter().filter(|_| has_ipv6))
                .map(|network| network.parse().expect("constant networks are valid"))
                .collect(),
            Self::Split(networks) => {
                let usable = |network: &&Cidr| has_ipv6 || network.network.is_ipv4();
                let mut all: Vec<Cidr> = networks.iter().filter(usable).copied().collect();
                for service in services.iter().filter(|service| service.is_ipv4() || has_ipv6) {
                    if !all.iter().any(|network| network.contains(*service)) {
                        all.push(Cidr::host(*service));
                    }
                }
                all
            }
        }
    }

    pub fn allows(&self, ip: IpAddr, services: &[IpAddr]) -> bool {
        match self {
            Self::Full => true,
            Self::Split(networks) => networks.iter().any(|network| network.contains(ip)) || services.contains(&ip),
        }
    }
}

pub fn route_commands(interface: &str, networks: &[Cidr]) -> Vec<String> {
    networks
        .iter()
        .map(|network| {
            let family = if network.network.is_ipv4() { "-inet" } else { "-inet6" };
            format!("-n add {family} -net {network} -interface {interface}")
        })
        .collect()
}

pub fn interface_commands(
    interface: &str,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
    echo_address: Option<(IpAddr, u8)>,
    mtu: usize,
) -> Vec<String> {
    let mut commands = vec![format!("{interface} mtu {mtu} up")];
    if let Some(ip) = ipv4 {
        commands.push(format!("{interface} inet {ip} {ip} netmask 255.255.255.255"));
    }
    if let Some(ip) = ipv6 {
        commands.push(format!("{interface} inet6 {ip} prefixlen 128 alias"));
    }
    match echo_address {
        Some((IpAddr::V4(ip), _)) if ipv4 != Some(ip) => {
            commands.push(format!("{interface} inet {ip} {ip} netmask 255.255.255.255 alias"));
        }
        Some((IpAddr::V6(ip), prefix)) if ipv6 != Some(ip) => {
            let prefix = if prefix == 0 { 120 } else { prefix };
            // No preferred lifetime, so the system takes the assigned address as source and keeps this one for the echo.
            // macOS accepts `deprecated` here but ignores it; with `pltime 0` the address is deprecated within a second.
            let deprecated = if ipv6.is_some() { " pltime 0" } else { "" };
            commands.push(format!("{interface} inet6 {ip} prefixlen {prefix} alias{deprecated}"));
        }
        _ => {}
    }
    commands
}

/// Whether the tunnel cannot work without this `interface_commands` step. An IPv6 address that fails is
/// logged instead, so the tunnel goes on with IPv4.
pub fn is_required_interface_command(command: &str) -> bool {
    !command.contains(" inet6 ")
}

pub fn physical_default_interface(routing_table: &str) -> Option<String> {
    routing_table.lines().find_map(|line| {
        let mut columns = line.split_whitespace();
        let is_default = columns.next() == Some("default");
        let interface = columns.nth(2)?;
        (is_default && !interface.starts_with("utun")).then(|| interface.to_owned())
    })
}

pub fn ip_commands(
    interface: &str,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
    echo_address: Option<(IpAddr, u8)>,
    networks: &[Cidr],
    mtu: usize,
) -> Vec<String> {
    let mut commands = vec![format!("link set dev {interface} mtu {mtu} up")];
    if let Some(ip) = ipv4 {
        commands.push(format!("-4 address add {ip}/32 dev {interface}"));
    }
    if let Some(ip) = ipv6 {
        commands.push(format!("-6 address add {ip}/128 dev {interface} nodad"));
    }
    match echo_address {
        Some((IpAddr::V4(ip), _)) if ipv4 != Some(ip) => {
            commands.push(format!("-4 address add {ip}/32 dev {interface}"));
        }
        Some((IpAddr::V6(ip), prefix)) if ipv6 != Some(ip) => {
            let prefix = if prefix == 0 { 120 } else { prefix };
            // Not preferred, so the system takes the assigned address as source and keeps this one for the echo.
            let deprecated = if ipv6.is_some() { " preferred_lft 0" } else { "" };
            commands.push(format!("-6 address add {ip}/{prefix} dev {interface} nodad{deprecated}"));
        }
        _ => {}
    }
    for network in networks {
        let family = if network.network.is_ipv4() { "-4" } else { "-6" };
        commands.push(format!("{family} route add {network} dev {interface}"));
    }
    commands
}

pub fn is_tunnel_name(interface: &str) -> bool {
    ["utun", "uniman", "tun", "wg"].iter().any(|prefix| interface.starts_with(prefix))
}

pub fn linux_default_interface_v4(table: &str) -> Option<String> {
    let routes = table.lines().filter_map(|line| {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [interface, "00000000", _, _, _, _, metric, "00000000", ..] = columns[..] else { return None };
        Some((metric.parse::<u32>().ok()?, interface))
    });
    lowest_metric(routes)
}

pub fn linux_default_interface_v6(table: &str) -> Option<String> {
    const REJECT: u32 = 0x200;
    let routes = table.lines().filter_map(|line| {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [destination, "00", _, _, _, metric, _, _, flags, interface] = columns[..] else { return None };
        let is_usable = u32::from_str_radix(flags, 16).ok()? & REJECT == 0;
        let is_default = destination.bytes().all(|digit| digit == b'0');
        (is_usable && is_default).then_some((u32::from_str_radix(metric, 16).ok()?, interface))
    });
    lowest_metric(routes)
}

fn lowest_metric<'a>(routes: impl Iterator<Item = (u32, &'a str)>) -> Option<String> {
    routes.filter(|(_, interface)| !is_tunnel_name(interface)).min().map(|(_, interface)| interface.to_owned())
}
