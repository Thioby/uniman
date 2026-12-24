use crate::client::{Host, Plan, Status, enter};
use crate::echo::{Echo, Endpoint, SAFE_MTU, Verdict};
use crate::negotiation::{Link, Responder};
use crate::sockets::Sockets;
use crate::stun::is_stun;
use crate::system::Routing;
use boringtun::noise::{Tunn, TunnResult};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;
use std::{io, ptr};

const KEEPALIVE_SECONDS: u16 = 25;
const TICK_MS: u64 = 500;
const HANDSHAKE_LIMIT_MS: u64 = 10_000;
const HANDSHAKE_RETRY_MS: u64 = 2_000;
const ROAM_LIMIT_MS: u64 = 4_000;
const RECOVERY_LIMIT_MS: u64 = 30_000;
const RECENT_TRAFFIC_MS: u64 = 15_000;
const SILENCE_LIMIT_MS: u64 = 180_000;
const PACKETS_PER_TURN: usize = 128;
const BUFFER: usize = 65_536;
const FAMILY_HEADER: usize = 4;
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
    search: Option<Search>,
    last_authentic: u64,
    routing: &'a Routing,
    services: &'a [IpAddr],
    started: Instant,
    output: Box<[u8]>,
}

pub fn carry(
    link: Link,
    plan: &Plan,
    routing: &Routing,
    host: &mut dyn Host,
    status: &Mutex<Status>,
    stop: &AtomicBool,
) -> Exit {
    enter(status, "handshaking");
    let queue = match EventQueue::new() {
        Ok(queue) => queue,
        Err(error) => return Exit::Failed(format!("kqueue: {error}")),
    };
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
        search: Some(Search { deadline: HANDSHAKE_LIMIT_MS, next_handshake: 0 }),
        last_authentic: 0,
        routing,
        services: &plan.dns,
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
    Exit::Stopped
}

fn echo_endpoint(link: &Link, plan: &Plan) -> Option<Endpoint> {
    let (console, port) = link.response.server_info.echo_service()?;
    let dedicated = plan.echo_address.map(|(ip, _)| ip);
    let client = dedicated.into_iter().chain(plan.ipv4.map(IpAddr::V4)).find(|ip| ip.is_ipv4() == console.is_ipv4())?;
    Some(Endpoint { client, console, port })
}

impl Dataplane<'_> {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn tick(&mut self, now: u64, host: &mut dyn Host) -> Result<(), Exit> {
        if host.network_changed() {
            self.sockets.pin(host.uplink());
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
            if length <= FAMILY_HEADER as isize {
                return;
            }
            self.send_through_tunnel(&input[FAMILY_HEADER..length as usize]);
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
            match self.tunnel.decapsulate(None, pending, &mut self.output[FAMILY_HEADER..]) {
                TunnResult::WriteToNetwork([COOKIE_REPLY, rest @ ..]) => {
                    let length = rest.len() + 1;
                    self.sockets.send(&self.output[FAMILY_HEADER..FAMILY_HEADER + length], from);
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
        let frame = &mut self.output[..FAMILY_HEADER + length];
        if let Some(echo) = &mut self.echo
            && echo.receive(&frame[FAMILY_HEADER..], now)
        {
            return;
        }
        if let Some(device) = self.device
            && self.routing.allows(source, self.services)
        {
            frame[..FAMILY_HEADER].copy_from_slice(&(family as u32).to_be_bytes());
            unsafe { libc::write(device, frame.as_ptr().cast(), frame.len()) };
        }
    }

    fn report(&self, status: &Mutex<Status>, plan: &Plan) {
        let (_, sent, received, _, _) = self.tunnel.stats();
        let mut status = status.lock().unwrap_or_else(PoisonError::into_inner);
        status.endpoint = Some(self.endpoint);
        status.address = plan.ipv4;
        status.mtu = self.applied_mtu;
        status.sent_bytes = sent as u64;
        status.received_bytes = received as u64;
        if self.device.is_some() {
            status.state = if self.search.is_some() { "recovering" } else { "connected" };
            status.last_error = None;
        }
    }
}

fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> Option<(usize, SocketAddr)> {
    socket.recv_from(buffer).ok()
}

struct EventQueue(OwnedFd);

impl EventQueue {
    fn new() -> io::Result<Self> {
        match unsafe { libc::kqueue() } {
            -1 => Err(io::Error::last_os_error()),
            descriptor => Ok(Self(unsafe { OwnedFd::from_raw_fd(descriptor) })),
        }
    }

    fn watch(&self, descriptor: RawFd) {
        let change = event(descriptor as usize);
        unsafe { libc::kevent(self.0.as_raw_fd(), &change, 1, ptr::null_mut(), 0, ptr::null()) };
    }

    fn wait(&self, milliseconds: u64) -> impl Iterator<Item = RawFd> + use<> {
        let timeout = libc::timespec {
            tv_sec: (milliseconds / 1000) as libc::time_t,
            tv_nsec: (milliseconds % 1000 * 1_000_000) as libc::c_long,
        };
        let mut ready = [event(0); 4];
        let count = unsafe { libc::kevent(self.0.as_raw_fd(), ptr::null(), 0, ready.as_mut_ptr(), 4, &timeout) };
        ready.into_iter().take(count.max(0) as usize).map(|event| event.ident as RawFd)
    }
}

fn event(ident: usize) -> libc::kevent {
    libc::kevent {
        ident,
        filter: libc::EVFILT_READ,
        flags: libc::EV_ADD,
        fflags: 0,
        data: 0,
        udata: ptr::null_mut(),
    }
}
