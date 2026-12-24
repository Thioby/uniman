use crate::log::log;
use crate::client::Settings;
use crate::broker::{Broker, ConnectResponse, Error, random_bytes};
use crate::candidates::{Candidate, Kind, local_addresses, rank, stun_server};
use crate::nomination::{Nomination, parse_wait};
use crate::sockets::Sockets;
use crate::stun::{Class, Message, binding_request, binding_success};
use crate::uplink::{Uplink, resolve};
use base64::{Engine, prelude::BASE64_STANDARD};
use boringtun::x25519::{PublicKey, StaticSecret};
use serde_json::{Value, json};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const NOMINATION_TIMEOUT: Duration = Duration::from_secs(40);
const BURST_DURATION: Duration = Duration::from_secs(5);
const BURST_INTERVAL: Duration = Duration::from_millis(400);
const HOLD_INTERVAL: Duration = Duration::from_secs(5);
const REFLEX_ATTEMPTS: u32 = 6;
const REFLEX_INTERVAL: Duration = Duration::from_millis(500);
const CONFIRMATION_DELAY: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(50);

pub struct Link {
    pub sockets: Sockets,
    pub endpoint: SocketAddr,
    pub candidates: Vec<Candidate>,
    pub responder: Responder,
    pub private_key: StaticSecret,
    pub console_key: PublicKey,
    pub response: ConnectResponse,
}

pub struct Responder {
    pub secret: String,
    nomination: Nomination,
    reachable: Vec<SocketAddr>,
}

impl Responder {
    fn new() -> Self {
        let secret = BASE64_STANDARD.encode(random_bytes::<32>());
        Self { secret, nomination: Nomination::default(), reachable: vec![] }
    }

    pub fn handle(&mut self, datagram: &[u8], from: SocketAddr, sockets: &Sockets) {
        let Some(message) = Message::parse(datagram) else { return };
        if !message.is_authentic(self.secret.as_bytes()) {
            return;
        }
        match message.class() {
            Class::Request => {
                sockets.send(&binding_success(message.transaction(), self.secret.as_bytes()), from);
                self.nomination.observe(from, message.data().and_then(parse_wait));
            }
            Class::Success if !self.reachable.contains(&from) => self.reachable.push(from),
            _ => {}
        }
    }

    pub fn nominated(&self) -> Option<SocketAddr> {
        self.nomination.selected()
    }

    fn answer_pending(&mut self, sockets: &Sockets) {
        sockets.wait_readable(STEP);
        let mut buffer = [0; 2048];
        for socket in sockets.all() {
            while let Ok((length, from)) = socket.recv_from(&mut buffer) {
                self.handle(&buffer[..length], from, sockets);
            }
        }
    }

    fn fallback(&self, candidates: &[Candidate]) -> Option<SocketAddr> {
        let reachable = candidates.iter().map(|candidate| candidate.addr).find(|addr| self.reachable.contains(addr));
        self.nomination.first_inbound().or(reachable)
    }
}

pub fn negotiate(
    broker: &Broker,
    uplink: Uplink,
    settings: &Settings,
    stop: &AtomicBool,
) -> Result<Link, Error> {
    let started = Instant::now();
    let relays = match settings.relays.recall(&settings.session) {
        Some(remembered) => {
            log!("using the remembered relay configuration");
            let replacement = confirm_in_background(broker, settings, &remembered);
            let outcome = negotiate_through(remembered, &replacement, broker, uplink, settings, started, stop);
            match replacement.get() {
                Some(current) if outcome.is_err() && !stop.load(Ordering::Relaxed) => current.clone(),
                _ => return outcome,
            }
        }
        None => {
            let current = broker.ice_configuration(&settings.session)?;
            log!("relay configuration received after {:.1?}", started.elapsed());
            settings.relays.remember(&settings.session, current.clone());
            current
        }
    };
    negotiate_through(relays, &OnceLock::new(), broker, uplink, settings, started, stop)
}

fn confirm_in_background(broker: &Broker, settings: &Settings, remembered: &Value) -> Arc<OnceLock<Value>> {
    let replacement = Arc::new(OnceLock::new());
    let (outcome, broker, remembered) = (replacement.clone(), broker.clone(), remembered.clone());
    let (cache, session) = (settings.relays.clone(), settings.session.clone());
    thread::spawn(move || {
        let answer = broker.pause(CONFIRMATION_DELAY).and_then(|()| broker.ice_configuration(&session));
        match answer {
            Ok(current) if current == remembered => log!("remembered relay configuration is current"),
            Ok(current) => {
                log!("remembered relay configuration is outdated");
                cache.remember(&session, current.clone());
                let _ = outcome.set(current);
            }
            Err(error) => log!("cannot confirm the relay configuration: {error}"),
        }
    });
    replacement
}

fn negotiate_through(
    ice_servers: Value,
    replacement: &OnceLock<Value>,
    broker: &Broker,
    uplink: Uplink,
    settings: &Settings,
    started: Instant,
    stop: &AtomicBool,
) -> Result<Link, Error> {
    let is_outdated = || replacement.get().is_some();
    let sockets = Sockets::open(uplink).map_err(|error| Error::Unavailable(format!("cannot open UDP: {error}")))?;
    let mut local: Vec<Candidate> = local_addresses()
        .into_iter()
        .filter(|ip| ip.is_ipv4() || sockets.ipv6.is_some())
        .map(|ip| Candidate { kind: Kind::Iface, addr: SocketAddr::new(ip, sockets.port) })
        .collect();
    let stun = stun_server(&ice_servers).ok_or(io::ErrorKind::NotFound.into());
    match stun.and_then(|stun| discover_reflex(&sockets, &stun, stop)) {
        Ok(addr) => local.push(Candidate { kind: Kind::Reflex, addr }),
        Err(error) if local.is_empty() => return Err(Error::Unavailable(format!("no usable address: {error}"))),
        Err(error) => log!("public address unknown, relay may not work: {error}"),
    }

    log!("public address checked after {:.1?}", started.elapsed());

    let private_key = StaticSecret::from(random_bytes::<32>());
    let mut responder = Responder::new();
    let client_info = json!({
        "wg_pub_key": BASE64_STANDARD.encode(PublicKey::from(&private_key).as_bytes()),
        "stun_session_secret": responder.secret,
        "peer_desc": {"candidates": local, "ice_config": ice_servers, "is_master": false},
    });
    let is_answered = AtomicBool::new(false);
    let response = thread::scope(|scope| {
        scope.spawn(|| {
            while !is_answered.load(Ordering::Relaxed) {
                responder.answer_pending(&sockets);
            }
        });
        let response = broker.connect(&settings.session, &settings.client_name, client_info, &is_outdated);
        is_answered.store(true, Ordering::Relaxed);
        response
    })?;

    log!("console answered after {:.1?}", started.elapsed());

    let console_key = BASE64_STANDARD
        .decode(&response.server_info.wg_pub_key)
        .ok()
        .and_then(|key| <[u8; 32]>::try_from(key).ok())
        .map(PublicKey::from)
        .ok_or_else(|| Error::Unavailable("console sent an invalid WireGuard key".into()))?;
    let mut candidates = response.server_info.candidates();
    rank(&mut candidates);
    let endpoint = await_nomination(&mut responder, &sockets, &candidates, &|| is_outdated() || stop.load(Ordering::Relaxed))?;
    let kind = candidates.iter().find(|candidate| candidate.addr == endpoint).map(|candidate| candidate.kind);
    let choice = if responder.nominated().is_some() { "nominated" } else { "fallback" };
    log!("path {endpoint} ({kind:?}, {choice}) ready after {:.1?}", started.elapsed());
    Ok(Link { sockets, endpoint, candidates, responder, private_key, console_key, response })
}

fn discover_reflex(sockets: &Sockets, server: &str, stop: &AtomicBool) -> io::Result<SocketAddr> {
    let server = resolve(server)?.into_iter().find(SocketAddr::is_ipv4).ok_or(io::ErrorKind::NotFound)?;
    let transaction = random_bytes();
    let request = binding_request(transaction, None);
    let mut buffer = [0; 2048];
    for _ in 0..REFLEX_ATTEMPTS {
        sockets.ipv4.send_to(&request, server)?;
        let deadline = Instant::now() + REFLEX_INTERVAL;
        while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
            sockets.wait_readable(STEP);
            while let Ok((length, from)) = sockets.ipv4.recv_from(&mut buffer) {
                let reflex = Message::parse(&buffer[..length])
                    .filter(|message| from == server && message.transaction() == transaction)
                    .and_then(|message| message.mapped_address());
                if let Some(reflex) = reflex {
                    return Ok(reflex);
                }
            }
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

fn await_nomination(
    responder: &mut Responder,
    sockets: &Sockets,
    candidates: &[Candidate],
    is_abandoned: &dyn Fn() -> bool,
) -> Result<SocketAddr, Error> {
    let started = Instant::now();
    let mut next_probe = started;
    while started.elapsed() < NOMINATION_TIMEOUT {
        if let Some(endpoint) = responder.nominated() {
            return Ok(endpoint);
        }
        if is_abandoned() {
            return Err(Error::Stopped);
        }
        if Instant::now() >= next_probe {
            for candidate in candidates {
                let probe = binding_request(random_bytes(), Some(responder.secret.as_bytes()));
                sockets.send(&probe, candidate.addr);
            }
            next_probe += if started.elapsed() < BURST_DURATION { BURST_INTERVAL } else { HOLD_INTERVAL };
        }
        responder.answer_pending(sockets);
    }
    responder.fallback(candidates).ok_or_else(|| Error::Unavailable("no path to the console".into()))
}
