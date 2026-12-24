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
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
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
    pub echo_address: Option<(IpAddr, u8)>,
    pub networks: Vec<Cidr>,
    pub dns: Vec<IpAddr>,
    pub dns_domains: Vec<String>,
}

pub trait Host {
    fn uplink(&mut self) -> Uplink;
    fn link_mtu(&mut self) -> usize;
    fn attach(&mut self, plan: &Plan) -> io::Result<RawFd>;
    fn set_mtu(&mut self, mtu: usize);
    fn network_changed(&mut self) -> bool;
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub version: &'static str,
    pub state: &'static str,
    pub endpoint: Option<SocketAddr>,
    pub address: Option<Ipv4Addr>,
    pub mtu: usize,
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub last_error: Option<String>,
}

impl Status {
    pub fn idle(state: &'static str, last_error: Option<String>) -> Self {
        Self { version: env!("CARGO_PKG_VERSION"), state, last_error, ..Self::default() }
    }
}

const FIRST_BACKOFF: Duration = Duration::from_secs(2);
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);

pub fn run(
    settings: &Settings,
    host: &mut dyn Host,
    status: &Mutex<Status>,
    stop: &'static AtomicBool,
) -> Result<(), String> {
    let mut backoff = FIRST_BACKOFF;
    while !stop.load(Ordering::Relaxed) {
        enter(status, "negotiating");
        host.network_changed();
        let uplink = host.uplink();
        let broker = Broker::through(uplink, &settings.broker_url, stop);
        match negotiate(&broker, uplink, settings, stop) {
            Ok(link) => {
                let endpoint = link.endpoint;
                let plan = plan(settings, &link.response);
                match carry(link, &plan, &settings.routing, host, status, stop) {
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

fn plan(settings: &Settings, response: &ConnectResponse) -> Plan {
    let ipv4 = match response.client_address() {
        Some(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    };
    let echo_address = response.server_info.tunnel_address();
    let has_ipv6 = echo_address.is_some_and(|(ip, _)| ip.is_ipv6());
    let wants_dns = matches!(settings.routing, Routing::Full) || !settings.dns_domains.is_empty();
    let dns = if wants_dns { response.dns_addrs.clone().unwrap_or_default() } else { vec![] };
    let networks = settings.routing.networks(&dns, has_ipv6);
    Plan { ipv4, echo_address, networks, dns, dns_domains: settings.dns_domains.clone() }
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
