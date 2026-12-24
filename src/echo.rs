use base64::{Engine, prelude::BASE64_STANDARD};
use ring::digest;
use std::net::IpAddr;
use std::ops::Range;

pub const SAFE_MTU: usize = 1280;
const MILESTONES: [usize; 4] = [1360, 1400, 1420, 1440];
const INTERVAL_MS: u64 = 2_000;
const TIMEOUT_MS: u64 = 3_000;
const MAX_FAILURES: u32 = 12;
const MAX_PROBE_ATTEMPTS: u32 = 2;
const SOURCE_PORT: u16 = 51_821;
const UDP_HEADER: usize = 8;
const UDP: u8 = 17;

#[derive(Clone)]
pub struct Endpoint {
    pub client: IpAddr,
    pub console: IpAddr,
    pub port: u16,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Alive,
    Dead,
}

pub struct Step {
    pub packet: Option<Vec<u8>>,
    pub verdict: Verdict,
}

struct Pending {
    id: u64,
    sent_at: u64,
    probed_mtu: Option<usize>,
}

pub struct Echo {
    endpoint: Endpoint,
    addresses: Range<usize>,
    reply_addresses: Vec<u8>,
    secret_hash: String,
    all_milestones: Vec<usize>,
    remaining_milestones: Vec<usize>,
    pending: Option<Pending>,
    next_send: u64,
    last_id: u64,
    failures: u32,
    probe_attempts: u32,
    healthy: bool,
    mtu: usize,
}

impl Echo {
    pub fn new(endpoint: Endpoint, stun_secret: &str, mtu_ceiling: usize) -> Self {
        let mut milestones: Vec<usize> = MILESTONES.into_iter().filter(|mtu| *mtu < mtu_ceiling).collect();
        if mtu_ceiling > SAFE_MTU {
            milestones.push(mtu_ceiling.min(MILESTONES[3]));
            milestones.dedup();
        }
        milestones.reverse();
        let addresses = if endpoint.console.is_ipv4() { 12..20 } else { 8..40 };
        Self {
            reply_addresses: [octets(endpoint.console), octets(endpoint.client)].concat(),
            addresses,
            endpoint,
            secret_hash: BASE64_STANDARD.encode(digest::digest(&digest::SHA256, stun_secret.as_bytes())),
            remaining_milestones: milestones.clone(),
            all_milestones: milestones,
            pending: None,
            next_send: 0,
            last_id: 0,
            failures: 0,
            probe_attempts: 0,
            healthy: false,
            mtu: SAFE_MTU,
        }
    }

    pub fn mtu(&self) -> usize {
        self.mtu
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn is_healthy(&self) -> bool {
        self.healthy
    }

    pub fn restart(&mut self, now: u64) {
        self.pending = None;
        self.next_send = now;
        self.failures = 0;
        self.probe_attempts = 0;
        self.healthy = false;
        self.mtu = SAFE_MTU;
        self.remaining_milestones = self.all_milestones.clone();
    }

    pub fn poll(&mut self, now: u64) -> Step {
        if let Some(lost) = self.pending.take_if(|pending| now >= pending.sent_at + TIMEOUT_MS) {
            self.next_send = now + INTERVAL_MS;
            self.healthy = false;
            if lost.probed_mtu.is_some() {
                self.probe_attempts += 1;
                if self.probe_attempts == MAX_PROBE_ATTEMPTS {
                    self.remaining_milestones.clear();
                }
            } else {
                self.failures += 1;
            }
        }
        if self.failures >= MAX_FAILURES {
            return Step { packet: None, verdict: Verdict::Dead };
        }
        let is_due = self.pending.is_none() && now >= self.next_send;
        Step { packet: is_due.then(|| self.send(now)), verdict: Verdict::Alive }
    }

    fn send(&mut self, now: u64) -> Vec<u8> {
        self.last_id += 1;
        let probed_mtu = if self.healthy { self.remaining_milestones.last().copied() } else { None };
        self.pending = Some(Pending { id: self.last_id, sent_at: now, probed_mtu });
        let mut json =
            format!(r#"{{"session_secret_hash":"{}","req_id":"{}","timeout":{TIMEOUT_MS}"#, self.secret_hash, self.last_id);
        if let Some(mtu) = probed_mtu {
            json.push_str(r#","pad":""#);
            let missing = mtu.saturating_sub(self.payload_offset() + json.len() + 2);
            json.extend(std::iter::repeat_n('A', missing));
            json.push('"');
        }
        json.push('}');
        udp_packet(&self.endpoint, json.as_bytes())
    }

    pub fn receive(&mut self, packet: &[u8], now: u64) -> bool {
        if !self.is_reply(packet) {
            return false;
        }
        let id = serde_json::from_slice(&packet[self.payload_offset()..]).ok().and_then(|json: serde_json::Value| {
            let id = &json["req_id"];
            id.as_u64().or_else(|| id.as_str()?.parse().ok())
        });
        if let Some(answered) = self.pending.take_if(|pending| Some(pending.id) == id) {
            self.next_send = now.max(answered.sent_at + INTERVAL_MS);
            self.failures = 0;
            self.healthy = true;
            if let Some(mtu) = answered.probed_mtu {
                self.mtu = mtu;
                self.probe_attempts = 0;
                self.remaining_milestones.pop();
            }
        }
        true
    }

    fn payload_offset(&self) -> usize {
        self.addresses.end + UDP_HEADER
    }

    fn is_reply(&self, packet: &[u8]) -> bool {
        let ip_header = self.addresses.end;
        let (first_byte, protocol) = if self.endpoint.console.is_ipv4() { (0x45, 9) } else { (0x60, 6) };
        packet.len() > self.payload_offset()
            && packet[protocol] == UDP
            && packet[0] == first_byte
            && packet[self.addresses.clone()] == self.reply_addresses
            && packet[ip_header..ip_header + 2] == self.endpoint.port.to_be_bytes()
            && packet[ip_header + 2..ip_header + 4] == SOURCE_PORT.to_be_bytes()
    }
}

fn udp_packet(endpoint: &Endpoint, payload: &[u8]) -> Vec<u8> {
    let udp_length = (UDP_HEADER + payload.len()) as u16;
    let addresses = [octets(endpoint.client), octets(endpoint.console)].concat();
    let mut packet = Vec::with_capacity(40 + usize::from(udp_length));
    if endpoint.console.is_ipv4() {
        packet.extend([0x45, 0]);
        packet.extend((20 + udp_length).to_be_bytes());
        packet.extend([0, 0, 0x40, 0, 64, UDP, 0, 0]);
        packet.extend(&addresses);
        let checksum = !fold(sum(&packet));
        packet[10..12].copy_from_slice(&checksum.to_be_bytes());
    } else {
        packet.extend([0x60, 0, 0, 0]);
        packet.extend(udp_length.to_be_bytes());
        packet.extend([UDP, 64]);
        packet.extend(&addresses);
    }
    let udp = packet.len();
    packet.extend(SOURCE_PORT.to_be_bytes());
    packet.extend(endpoint.port.to_be_bytes());
    packet.extend(udp_length.to_be_bytes());
    packet.extend([0, 0]);
    packet.extend(payload);
    let pseudo_header = sum(&addresses) + u32::from(UDP) + u32::from(udp_length);
    let checksum = match !fold(pseudo_header + sum(&packet[udp..])) {
        0 => 0xffff,
        checksum => checksum,
    };
    packet[udp + 6..udp + 8].copy_from_slice(&checksum.to_be_bytes());
    packet
}

fn sum(bytes: &[u8]) -> u32 {
    bytes.chunks(2).map(|pair| u32::from(pair[0]) << 8 | u32::from(pair.get(1).copied().unwrap_or(0))).sum()
}

fn fold(mut sum: u32) -> u16 {
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

fn octets(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    }
}
