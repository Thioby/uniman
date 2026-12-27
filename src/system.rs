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

    /// This network without `ip`: the halves left over on the way down to it, or the network itself when it does not
    /// contain `ip`. Taking one address out of a /8 leaves 24 networks.
    pub fn without(self, ip: IpAddr) -> Vec<Cidr> {
        if !self.contains(ip) {
            return vec![self];
        }
        let bits = if ip.is_ipv4() { 32 } else { 128 };
        (self.prefix + 1..=bits)
            .map(|prefix| {
                let network = match ip {
                    IpAddr::V4(ip) => {
                        Ipv4Addr::from((u32::from(ip) & mask_v4(prefix)) ^ (1 << (32 - u32::from(prefix)))).into()
                    }
                    IpAddr::V6(ip) => {
                        Ipv6Addr::from((u128::from(ip) & mask_v6(prefix)) ^ (1 << (128 - u32::from(prefix)))).into()
                    }
                };
                Self { network, prefix }
            })
            .collect()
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
    /// The networks to route into the tunnel. `services` are the console's DNS servers, `local_dns` the DNS servers of
    /// the network the computer is on.
    pub fn networks(&self, services: &[IpAddr], has_ipv6: bool, local_dns: &[IpAddr]) -> Vec<Cidr> {
        match self {
            Self::Full => EVERYTHING_IPV4
                .iter()
                .chain(EVERYTHING_IPV6.iter().filter(|_| has_ipv6))
                .map(|network| network.parse().expect("constant networks are valid"))
                .collect(),
            Self::Split(networks) => {
                let usable = |network: &&Cidr| has_ipv6 || network.network.is_ipv4();
                let mut all: Vec<Cidr> = networks.iter().filter(usable).copied().collect();
                // The local DNS servers stay outside, even inside a routed range: the system sends every other lookup
                // to them, including the ones that find the console again while the tunnel is down.
                for server in local_dns.iter().filter(|server| !services.contains(server)) {
                    all = all.into_iter().flat_map(|network| network.without(*server)).collect();
                }
                // The console's DNS servers always get their own route, so a local network with the same range as
                // home does not catch them.
                for service in services.iter().filter(|service| service.is_ipv4() || has_ipv6) {
                    if !all.contains(&Cidr::host(*service)) {
                        all.push(Cidr::host(*service));
                    }
                }
                all
            }
        }
    }

    /// The requested IPv6 networks that a tunnel without an IPv6 address leaves out, and whether that is all of them.
    pub fn missing_ipv6(&self, has_ipv6: bool) -> (usize, bool) {
        match self {
            Self::Split(networks) if !has_ipv6 => {
                let missing = networks.iter().filter(|network| network.network.is_ipv6()).count();
                (missing, missing > 0 && missing == networks.len())
            }
            _ => (0, false),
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
    macos_route_commands("add", interface, networks)
}

pub fn route_delete_commands(interface: &str, networks: &[Cidr]) -> Vec<String> {
    macos_route_commands("delete", interface, networks)
}

fn macos_route_commands(action: &str, interface: &str, networks: &[Cidr]) -> Vec<String> {
    networks
        .iter()
        .map(|network| {
            let family = if network.network.is_ipv4() { "-inet" } else { "-inet6" };
            format!("-n {action} {family} -net {network} -interface {interface}")
        })
        .collect()
}

/// The routes to add and to remove to get from `old` to `new`. Adding before removing leaves no gap.
pub fn route_changes(old: &[Cidr], new: &[Cidr]) -> (Vec<Cidr>, Vec<Cidr>) {
    let added = new.iter().filter(|network| !old.contains(network)).copied().collect();
    let removed = old.iter().filter(|network| !new.contains(network)).copied().collect();
    (added, removed)
}

/// `ip` commands that add (`add`) or remove (`del`) routes through `interface`.
pub fn ip_route_commands(action: &str, interface: &str, networks: &[Cidr]) -> Vec<String> {
    networks
        .iter()
        .map(|network| {
            let family = if network.network.is_ipv4() { "-4" } else { "-6" };
            format!("{family} route {action} {network} dev {interface}")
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

/// The DNS servers systemd-resolved uses globally and on `interface`, from `resolvectl dns`.
pub fn resolvectl_servers(output: &str, interface: &str) -> Vec<IpAddr> {
    let link = format!("({interface}):");
    let lists = output.lines().filter_map(|line| {
        let line = line.trim();
        line.strip_prefix("Global:").or_else(|| line.strip_prefix("Link ")?.split_once(&link).map(|(_, rest)| rest))
    });
    unique(lists.flat_map(str::split_whitespace).filter_map(server_address))
}

/// The name servers in resolv.conf, without local stubs like systemd-resolved's 127.0.0.53.
pub fn resolv_conf_servers(text: &str) -> Vec<IpAddr> {
    let servers = text.lines().filter_map(|line| line.trim().strip_prefix("nameserver")?.split_whitespace().next());
    unique(servers.filter_map(server_address).filter(|server| !server.is_loopback()))
}

/// The name servers macOS uses on `interface`, from `scutil --dns`.
pub fn scutil_servers(output: &str, interface: &str) -> Vec<IpAddr> {
    let suffix = format!("({interface})");
    let mut servers = vec![];
    for resolver in output.split("\n\n") {
        let fields: Vec<(&str, &str)> =
            resolver.lines().filter_map(|line| line.split_once(" : ")).map(|(key, value)| (key.trim(), value)).collect();
        if fields.iter().any(|(key, value)| *key == "if_index" && value.trim().ends_with(&suffix)) {
            let named = fields.iter().filter(|(key, _)| key.starts_with("nameserver["));
            servers.extend(named.filter_map(|(_, value)| server_address(value.trim())));
        }
    }
    unique(servers.into_iter())
}

/// The DNS servers outside `networks`, the computer's own subnets. One inside stays local through its subnet's route;
/// cutting it out of a routed range would leave small routes that beat that subnet and pull the local network into the
/// tunnel.
pub fn off_link(servers: Vec<IpAddr>, networks: &[Cidr]) -> Vec<IpAddr> {
    servers.into_iter().filter(|server| !networks.iter().any(|network| network.contains(*server))).collect()
}

/// A DNS server as the tools print it, possibly with a port or a `#name` for DNS over TLS.
fn server_address(text: &str) -> Option<IpAddr> {
    let text = text.split('#').next()?;
    text.parse().ok().or_else(|| text.parse::<std::net::SocketAddr>().ok().map(|address| address.ip()))
}

fn unique(addresses: impl Iterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut all: Vec<IpAddr> = vec![];
    for address in addresses {
        if !all.contains(&address) {
            all.push(address);
        }
    }
    all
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
    commands.extend(ip_route_commands("add", interface, networks));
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
