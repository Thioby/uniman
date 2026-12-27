use crate::client::{Host, Plan, Status, enter, keep_local_dns_outside};
use crate::echo::{Echo, Endpoint, SAFE_MTU, Verdict};
use crate::negotiation::{Link, Responder};
use crate::platform::FRAME_HEADER;
use crate::sockets::Sockets;
use crate::stun::is_stun;
use crate::system::Routing;
use boringtun::noise::{Tunn, TunnResult};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

const KEEPALIVE_SECONDS: u16 = 25;
const TICK_MS: u64 = 500;
const HANDSHAKE_LIMIT_MS: u64 = 10_000;
const HANDSHAKE_RETRY_MS: u64 = 2_000;
const ROAM_LIMIT_MS: u64 = 4_000;
const RECOVERY_LIMIT_MS: u64 = 30_000;
const RECENT_TRAFFIC_MS: u64 = 15_000;
/// How often the network's DNS servers are read again while connected. DHCP often hands them out a moment after the
/// network change, and a renewal can change them without one.
const DNS_CHECK_MS: u64 = 5_000;
const SILENCE_LIMIT_MS: u64 = 180_000;
const PACKETS_PER_TURN: usize = 128;
const BUFFER: usize = 65_536;
const COOKIE_REPLY: u8 = 3;

pub enum Exit {
    Stopped,
    Lost,
    NoHandshake,
    Failed(String),
}

struct Search {
    deadline: u64,
    next_handshake: u64,
}

struct Dataplane<'a> {
    tunnel: Tunn,
    sockets: Sockets,
    endpoint: SocketAddr,
    fallbacks: Vec<SocketAddr>,
    responder: Responder,
    was_nominated: bool,
    device: Option<RawFd>,
    echo: Option<Echo>,
    applied_mtu: usize,
    reported_bytes: (u64, u64),
    search: Option<Search>,
    last_authentic: u64,
    dns_check_due: u64,
    routing: &'a Routing,
    services: Vec<IpAddr>,
    started: Instant,
    output: Box<[u8]>,
}

pub fn carry(
    link: Link,
    plan: &mut Plan,
    routing: &Routing,
    host: &mut dyn Host,
    status: &Mutex<Status>,
    stop: &AtomicBool,
) -> Exit {
    enter(status, "handshaking");
    let mut queue = EventQueue(vec![]);
    for socket in link.sockets.all() {
        queue.watch(socket.as_raw_fd());
    }
    let echo_endpoint = echo_endpoint(&link, plan);
    let secret = link.responder.secret.clone();
    let mut plane = Dataplane {
        tunnel: Tunn::new(link.private_key, link.console_key, None, Some(KEEPALIVE_SECONDS), 1, None),
        was_nominated: link.responder.nominated().is_some(),
        fallbacks: link.candidates.iter().map(|candidate| candidate.addr).collect(),
        sockets: link.sockets,
        endpoint: link.endpoint,
        responder: link.responder,
        device: None,
        echo: None,
        applied_mtu: SAFE_MTU,
        reported_bytes: (0, 0),
        search: Some(Search { deadline: HANDSHAKE_LIMIT_MS, next_handshake: 0 }),
        last_authentic: 0,
        dns_check_due: DNS_CHECK_MS,
        routing,
        services: plan.dns.clone(),
        started: Instant::now(),
        output: vec![0; BUFFER].into(),
    };
    let mut input = vec![0; BUFFER];
    let mut next_tick = 0;
    while !stop.load(Ordering::Relaxed) {
        let now = plane.now();
        if now >= next_tick {
            next_tick = now + TICK_MS;
            if let Err(exit) = plane.tick(now, host) {
                return exit;
            }
            if plane.device.is_some() && now >= plane.dns_check_due {
                plane.dns_check_due = now + DNS_CHECK_MS;
                let local_dns = host.dns_servers();
                keep_local_dns_outside(plan, routing, &local_dns, host);
            }
            plane.report(status, plan);
        }
        for descriptor in queue.wait(next_tick - now) {
            if Some(descriptor) == plane.device {
                plane.drain_device(descriptor, &mut input);
            } else {
                plane.drain_network(descriptor, &mut input);
            }
        }
        if plane.device.is_none() && plane.search.is_none() {
            match host.attach(plan) {
                Ok(device) => {
                    queue.watch(device);
                    plane.device = Some(device);
                }
                Err(error) => return Exit::Failed(format!("cannot configure the tunnel interface: {error}")),
            }
            let overhead = if plane.endpoint.is_ipv4() { 60 } else { 80 };
            let ceiling = host.link_mtu().min(1500).saturating_sub(overhead).max(SAFE_MTU);
            host.set_mtu(SAFE_MTU);
            plane.echo = echo_endpoint.clone().map(|endpoint| Echo::new(endpoint, &secret, ceiling));
            enter(status, "connected");
            next_tick = 0;
        }
    }
    plane.report(status, plan);
    Exit::Stopped
}

fn echo_endpoint(link: &Link, plan: &Plan) -> Option<Endpoint> {
    let (console, port) = link.response.server_info.echo_service()?;
    let dedicated = plan.echo_address.map(|(ip, _)| ip);
    let assigned = plan.ipv4.map(IpAddr::V4).into_iter().chain(plan.ipv6.map(IpAddr::V6));
    let client = dedicated.into_iter().chain(assigned).find(|ip| ip.is_ipv4() == console.is_ipv4())?;
    Some(Endpoint { client, console, port })
}

impl Dataplane<'_> {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn tick(&mut self, now: u64, host: &mut dyn Host) -> Result<(), Exit> {
        if host.network_changed() {
            self.sockets.pin(host.uplink());
            self.dns_check_due = now;
            if self.device.is_some() {
                self.begin_search(now, ROAM_LIMIT_MS);
            }
        }
        match self.tunnel.update_timers(&mut self.output) {
            TunnResult::WriteToNetwork(packet) => self.sockets.send(packet, self.endpoint),
            TunnResult::Err(_) if self.search.is_none() => self.begin_search(now, RECOVERY_LIMIT_MS),
            _ => {}
        }
        if let Some(search) = &mut self.search {
            if now >= search.deadline {
                return Err(if self.device.is_some() { Exit::Lost } else { Exit::NoHandshake });
            }
            if now >= search.next_handshake {
                search.next_handshake = now + HANDSHAKE_RETRY_MS;
                self.broadcast_handshake();
            }
            return Ok(());
        }
        if now.saturating_sub(self.last_authentic) > SILENCE_LIMIT_MS {
            self.begin_search(now, RECOVERY_LIMIT_MS);
        }
        self.check_echo(now, host);
        Ok(())
    }

    fn check_echo(&mut self, now: u64, host: &mut dyn Host) {
        let Some(echo) = &mut self.echo else { return };
        let step = echo.poll(now);
        if let Some(request) = step.packet {
            self.send_through_tunnel(&request);
        }
        if step.verdict == Verdict::Dead {
            if now.saturating_sub(self.last_authentic) < RECENT_TRAFFIC_MS {
                self.restart_echo(now);
            } else {
                self.begin_search(now, RECOVERY_LIMIT_MS);
            }
        }
        let mtu = self.echo.as_ref().map_or(SAFE_MTU, Echo::mtu);
        if mtu != self.applied_mtu {
            host.set_mtu(mtu);
            self.applied_mtu = mtu;
        }
    }

    fn restart_echo(&mut self, now: u64) {
        if let Some(echo) = &mut self.echo {
            echo.restart(now);
        }
    }

    fn begin_search(&mut self, now: u64, limit: u64) {
        self.search = Some(Search { deadline: now + limit, next_handshake: now });
    }

    fn broadcast_handshake(&mut self) {
        if let TunnResult::WriteToNetwork(packet) = self.tunnel.format_handshake_initiation(&mut self.output, true) {
            self.sockets.send(packet, self.endpoint);
            for fallback in self.fallbacks.iter().filter(|fallback| **fallback != self.endpoint) {
                self.sockets.send(packet, *fallback);
            }
        }
    }

    fn send_through_tunnel(&mut self, packet: &[u8]) {
        if let TunnResult::WriteToNetwork(datagram) = self.tunnel.encapsulate(packet, &mut self.output) {
            self.sockets.send(datagram, self.endpoint);
        }
    }

    fn drain_device(&mut self, device: RawFd, input: &mut [u8]) {
        for _ in 0..PACKETS_PER_TURN {
            let length = unsafe { libc::read(device, input.as_mut_ptr().cast(), input.len()) };
            if length <= FRAME_HEADER as isize {
                return;
            }
            self.send_through_tunnel(&input[FRAME_HEADER..length as usize]);
        }
    }

    fn drain_network(&mut self, descriptor: RawFd, input: &mut [u8]) {
        for _ in 0..PACKETS_PER_TURN {
            let Some(socket) = self.sockets.all().find(|socket| socket.as_raw_fd() == descriptor) else { return };
            let Some((length, from)) = receive(socket, input) else { return };
            self.accept(&input[..length], from);
        }
    }

    #[inline]
    fn accept(&mut self, datagram: &[u8], from: SocketAddr) {
        if is_stun(datagram) {
            self.responder.handle(datagram, from, &self.sockets);
            if !self.was_nominated && let Some(nominated) = self.responder.nominated() {
                self.was_nominated = true;
                self.endpoint = nominated;
            }
            return;
        }
        let mut pending = datagram;
        loop {
            match self.tunnel.decapsulate(None, pending, &mut self.output[FRAME_HEADER..]) {
                TunnResult::WriteToNetwork([COOKIE_REPLY, rest @ ..]) => {
                    let length = rest.len() + 1;
                    self.sockets.send(&self.output[FRAME_HEADER..FRAME_HEADER + length], from);
                    return;
                }
                TunnResult::WriteToNetwork(reply) => {
                    self.sockets.send(reply, from);
                    pending = &[];
                }
                TunnResult::WriteToTunnelV4(packet, source) => {
                    let length = packet.len();
                    self.deliver(length, source.into(), libc::AF_INET);
                    break;
                }
                TunnResult::WriteToTunnelV6(packet, source) => {
                    let length = packet.len();
                    self.deliver(length, source.into(), libc::AF_INET6);
                    break;
                }
                TunnResult::Done => break,
                TunnResult::Err(_) => return,
            }
        }
        self.confirm(from);
    }

    #[inline]
    fn confirm(&mut self, from: SocketAddr) {
        self.last_authentic = self.now();
        self.endpoint = from;
        if self.search.is_some() && self.tunnel.time_since_last_handshake().is_some() {
            self.search = None;
            self.restart_echo(self.last_authentic);
        }
    }

    #[inline]
    fn deliver(&mut self, length: usize, source: IpAddr, family: i32) {
        let now = self.now();
        let frame = &mut self.output[..FRAME_HEADER + length];
        if let Some(echo) = &mut self.echo
            && echo.receive(&frame[FRAME_HEADER..], now)
        {
            return;
        }
        if let Some(device) = self.device
            && self.routing.allows(source, &self.services)
        {
            frame[..FRAME_HEADER].copy_from_slice(&(family as u32).to_be_bytes()[..FRAME_HEADER]);
            unsafe { libc::write(device, frame.as_ptr().cast(), frame.len()) };
        }
    }

    fn report(&mut self, status: &Mutex<Status>, plan: &Plan) {
        let (_, sent, received, _, _) = self.tunnel.stats();
        let (sent, received) = (sent as u64, received as u64);
        let (reported_sent, reported_received) = std::mem::replace(&mut self.reported_bytes, (sent, received));
        let mut status = status.lock().unwrap_or_else(PoisonError::into_inner);
        status.endpoint = Some(self.endpoint);
        status.address = plan.ipv4;
        status.ipv6_address = plan.tunnel_ipv6();
        status.mtu = self.applied_mtu;
        status.sent_bytes += sent - reported_sent;
        status.received_bytes += received - reported_received;
        if self.device.is_some() {
            status.state = if self.search.is_some() { "recovering" } else { "connected" };
            status.last_error = None;
        }
    }
}

fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> Option<(usize, SocketAddr)> {
    socket.recv_from(buffer).ok()
}

struct EventQueue(Vec<libc::pollfd>);

impl EventQueue {
    fn watch(&mut self, descriptor: RawFd) {
        self.0.push(libc::pollfd { fd: descriptor, events: libc::POLLIN, revents: 0 });
    }

    fn wait(&mut self, milliseconds: u64) -> impl Iterator<Item = RawFd> {
        unsafe { libc::poll(self.0.as_mut_ptr(), self.0.len() as libc::nfds_t, milliseconds as i32) };
        self.0.iter().filter(|entry| entry.revents != 0).map(|entry| entry.fd)
    }
}
