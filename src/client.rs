use crate::log::log;
use crate::broker::{Broker, ConnectResponse, pause};
use crate::dataplane::{Exit, carry};
use crate::negotiation::negotiate;
use crate::relays::RelayCache;
use crate::session::Session;
use crate::system::{Cidr, Routing};
use crate::uplink::{Uplink, forget_resolved};
use serde::Serialize;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::RawFd;
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub struct Settings {
    pub broker_url: String,
    pub client_name: String,
    pub session: Session,
    pub routing: Routing,
    pub dns_domains: Vec<String>,
    pub relays: Arc<RelayCache>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<Ipv6Addr>,
    pub echo_address: Option<(IpAddr, u8)>,
    pub networks: Vec<Cidr>,
    pub dns: Vec<IpAddr>,
    pub dns_domains: Vec<String>,
}

impl Plan {
    /// The address the tunnel uses for IPv6: the one assigned to the client, else the dedicated tunnel address.
    pub fn tunnel_ipv6(&self) -> Option<Ipv6Addr> {
        self.ipv6.or(match self.echo_address {
            Some((IpAddr::V6(ip), _)) => Some(ip),
            _ => None,
        })
    }
}

pub trait Host {
    fn uplink(&mut self) -> Uplink;
    fn link_mtu(&mut self) -> usize;
    fn attach(&mut self, plan: &Plan) -> io::Result<RawFd>;
    fn set_mtu(&mut self, mtu: usize);
    fn network_changed(&mut self) -> bool;
    /// The DNS servers of the network the computer is on that lie outside its own subnet.
    fn dns_servers(&mut self) -> Vec<IpAddr>;
    /// Changes only the routes of the attached tunnel to `plan`'s, adding before removing, and keeps the interface.
    fn update_routes(&mut self, plan: &Plan) -> io::Result<()>;
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub version: &'static str,
    pub build: Option<&'static str>,
    pub state: &'static str,
    pub endpoint: Option<SocketAddr>,
    pub address: Option<Ipv4Addr>,
    pub ipv6_address: Option<Ipv6Addr>,
    pub mtu: usize,
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub last_error: Option<String>,
}

impl Status {
    pub fn idle(state: &'static str, last_error: Option<String>) -> Self {
        Self { version: env!("CARGO_PKG_VERSION"), build: crate::build(), state, last_error, ..Self::default() }
    }
}

const NO_IPV6: &str = "the console assigned no IPv6 address, so the selected IPv6 networks cannot be reached";
const FIRST_BACKOFF: Duration = Duration::from_secs(2);
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);

pub fn run(
    settings: &Settings,
    host: &mut dyn Host,
    status: &Mutex<Status>,
    stop: &'static AtomicBool,
) -> Result<(), String> {
    let mut backoff = FIRST_BACKOFF;
    let mut attached: Option<Plan> = None;
    while !stop.load(Ordering::Relaxed) {
        enter(status, "negotiating");
        host.network_changed();
        let uplink = host.uplink();
        let local_dns = host.dns_servers();
        if let Some(plan) = &mut attached {
            keep_local_dns_outside(plan, &settings.routing, &local_dns, host);
        }
        let broker = Broker::through(uplink, &settings.broker_url, stop);
        match negotiate(&broker, uplink, settings, stop) {
            Ok(link) => {
                let endpoint = link.endpoint;
                let mut plan = plan(settings, &link.response, &local_dns);
                match settings.routing.missing_ipv6(plan.tunnel_ipv6().is_some()) {
                    (_, true) => return Err(NO_IPV6.into()),
                    (0, false) => {}
                    (missing, false) => log!("{missing} IPv6 networks left out: the console assigned no IPv6 address"),
                }
                let exit = carry(link, &mut plan, &settings.routing, host, status, stop);
                attached = Some(plan);
                match exit {
                    Exit::Stopped => break,
                    Exit::Failed(reason) => return Err(reason),
                    Exit::Lost => {
                        backoff = FIRST_BACKOFF;
                        continue;
                    }
                    Exit::NoHandshake => record(status, format!("no WireGuard handshake through {endpoint}")),
                }
            }
            Err(_) if stop.load(Ordering::Relaxed) => break,
            Err(error) if error.is_permanent() => return Err(error.to_string()),
            Err(error) => record(status, error.to_string()),
        }
        if matches!(settings.routing, Routing::Split(_)) {
            forget_resolved();
        }
        enter(status, "waiting");
        wait_for_network(backoff, host, stop);
        backoff = (backoff * 2).min(LONGEST_BACKOFF);
    }
    enter(status, "stopped");
    Ok(())
}

fn wait_for_network(limit: Duration, host: &mut dyn Host, stop: &AtomicBool) {
    let step = Duration::from_millis(500);
    for _ in 0..limit.as_millis() / step.as_millis() {
        if !pause(step, stop) || host.network_changed() {
            return;
        }
    }
}

/// Moves the network's DNS servers out of the tunnel's routes when they changed, for example on another Wi-Fi or a
/// plugged-in cable. Otherwise every lookup goes into the tunnel, and while reconnecting, so does the broker's.
pub(crate) fn keep_local_dns_outside(plan: &mut Plan, routing: &Routing, local_dns: &[IpAddr], host: &mut dyn Host) {
    let networks = routing.networks(&plan.dns, plan.tunnel_ipv6().is_some(), local_dns);
    if networks == plan.networks {
        return;
    }
    let updated = Plan { networks, ..plan.clone() };
    match host.update_routes(&updated) {
        Ok(()) => *plan = updated,
        Err(error) => log!("cannot update the routes: {error}"),
    }
}

fn plan(settings: &Settings, response: &ConnectResponse, local_dns: &[IpAddr]) -> Plan {
    let assigned = response.client_addresses();
    let ipv4 = assigned.iter().find_map(|ip| match ip {
        IpAddr::V4(ip) => Some(*ip),
        IpAddr::V6(_) => None,
    });
    let ipv6 = assigned.iter().find_map(|ip| match ip {
        IpAddr::V6(ip) => Some(*ip),
        IpAddr::V4(_) => None,
    });
    let echo_address = response.server_info.tunnel_address();
    let wants_dns = matches!(settings.routing, Routing::Full) || !settings.dns_domains.is_empty();
    let dns = if wants_dns { response.dns_addrs.clone().unwrap_or_default() } else { vec![] };
    let mut plan = Plan { ipv4, ipv6, echo_address, networks: vec![], dns, dns_domains: settings.dns_domains.clone() };
    plan.networks = settings.routing.networks(&plan.dns, plan.tunnel_ipv6().is_some(), local_dns);
    plan
}

pub fn enter(status: &Mutex<Status>, state: &'static str) {
    let mut status = status.lock().unwrap_or_else(PoisonError::into_inner);
    if status.state != state {
        log!("{state}");
        status.state = state;
    }
}

fn record(status: &Mutex<Status>, error: String) {
    log!("{error}");
    status.lock().unwrap_or_else(PoisonError::into_inner).last_error = Some(error);
}
