use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use uniman::stun::{Class, Message, binding_request, binding_success};

#[derive(Default)]
pub struct ConsoleState {
    pub is_silent: AtomicBool,
    pub is_unreachable: AtomicBool,
    pub is_broker_down: AtomicBool,
    pub should_roam: AtomicBool,
    pub answered_nominations: AtomicUsize,
    pub connections: AtomicUsize,
    pub echo_client: Mutex<Option<[u8; 4]>>,
    pub announced: Mutex<Vec<Value>>,
}

pub fn stun_server() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap();
    std::thread::spawn(move || reflect_addresses(socket, 0));
    address
}

/// Answers on 127.0.0.1 and ::1 with the same port, ignoring the first `lost_ipv4` requests over IPv4.
/// Returns None where `localhost` does not resolve to both, as on hosts that map it to 127.0.0.1 only.
pub fn dual_stack_stun_server(lost_ipv4: usize) -> Option<u16> {
    for _ in 0..20 {
        let ipv4 = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = ipv4.local_addr().unwrap().port();
        if let Ok(ipv6) = UdpSocket::bind(("::1", port)) {
            let resolved: Vec<SocketAddr> = ("localhost", port).to_socket_addrs().ok()?.collect();
            if !resolved.contains(&ipv4.local_addr().unwrap()) || !resolved.contains(&ipv6.local_addr().unwrap()) {
                return None;
            }
            std::thread::spawn(move || reflect_addresses(ipv4, lost_ipv4));
            std::thread::spawn(move || reflect_addresses(ipv6, 0));
            return Some(port);
        }
    }
    None
}

fn reflect_addresses(socket: UdpSocket, mut lost: usize) {
    let mut buffer = [0; 1500];
    while let Ok((length, from)) = socket.recv_from(&mut buffer) {
        if lost > 0 {
            lost -= 1;
            continue;
        }
        let mut reply = buffer[..length].to_vec();
        let (family, mut address) = match from.ip() {
            std::net::IpAddr::V4(ip) => (1, ip.octets().to_vec()),
            std::net::IpAddr::V6(ip) => (2, ip.octets().to_vec()),
        };
        address.iter_mut().zip(&buffer[4..20]).for_each(|(byte, mask)| *byte ^= mask);
        reply[0] = 1;
        reply[3] = 8 + address.len() as u8;
        reply.extend([0, 0x20, 0, 4 + address.len() as u8, 0, family]);
        reply.extend((from.port() ^ 0x2112).to_be_bytes());
        reply.extend(address);
        socket.send_to(&reply, from).unwrap();
    }
}

fn nomination(step: u8, key: &[u8], wait: u32) -> Vec<u8> {
    let payload = format!("{{\"wait\":{wait}}}");
    let mut message = binding_request([step; 12], None);
    message.extend([0, 0x13, 0, payload.len() as u8]);
    message.extend(payload.as_bytes());
    message.resize(message.len().next_multiple_of(4), 0);
    let length = message.len() - 20 + 24;
    message[3] = length as u8;
    let tag = ring::hmac::sign(&ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key), &message);
    message.extend([0, 8, 0, 20]);
    message.extend(tag.as_ref());
    message
}

pub fn accept_connection(client_info: &Value, state: Arc<ConsoleState>, server_overrides: &Value) -> Value {
    let secret = client_info["stun_session_secret"].as_str().unwrap().to_owned();
    let peer_key: [u8; 32] =
        BASE64_STANDARD.decode(client_info["wg_pub_key"].as_str().unwrap()).unwrap().try_into().unwrap();
    assert_eq!(client_info["peer_desc"]["is_master"], false);
    assert!(client_info["peer_desc"]["ice_config"].is_array());
    *state.announced.lock().unwrap() = client_info["peer_desc"]["candidates"].as_array().unwrap().clone();
    let reflex = client_info["peer_desc"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["type"] == "reflex")
        .expect("client must announce its reflex candidate");
    let client: SocketAddr = reflex["addr"].as_str().unwrap().parse().unwrap();
    let private = StaticSecret::from([state.connections.load(Ordering::SeqCst) as u8 + 1; 32]);
    let public = PublicKey::from(&private);
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    state.connections.fetch_add(1, Ordering::SeqCst);
    let tunnel = Tunn::new(private, PublicKey::from(peer_key), None, None, 7, None);
    if !state.is_unreachable.load(Ordering::SeqCst) {
        std::thread::spawn(move || serve(socket, client, secret, tunnel, state));
    }
    let mut response = json!({
        "response_type": "CONNECT_RESPONSE",
        "client_ip": "192.168.2.2",
        "dns_addrs": ["192.168.2.1"],
        "server_info": {
            "wg_pub_key": BASE64_STANDARD.encode(public.as_bytes()),
            "tunnel_addr": "fd00::2",
            "tunnel_mask": 120,
            "udp_echo_addr": "192.168.2.1",
            "udp_echo_port": 51821,
            "peer_desc": {
                "is_master": true,
                "candidates": [{"type": "iface", "addr": format!("127.0.0.1:{port}")}, {"type": "future", "addr": "?"}]
            }
        }
    });
    for (name, value) in server_overrides.as_object().unwrap() {
        match name.as_str() {
            "client_ip" => response[name] = value.clone(),
            _ => response["server_info"][name] = value.clone(),
        }
    }
    response
}

fn serve(mut socket: UdpSocket, client: SocketAddr, secret: String, mut tunnel: Tunn, state: Arc<ConsoleState>) {
    let key = secret.as_bytes();
    let mut buffer = vec![0; 65536];
    let mut output = vec![0; 65536];
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for (step, wait) in [2000, 1000, 500, 250, 125].into_iter().enumerate() {
        socket.send_to(&nomination(step as u8, key, wait), client).unwrap();
        loop {
            let (length, from) = socket.recv_from(&mut buffer).expect("client must answer nominations");
            let message = Message::parse(&buffer[..length]).unwrap();
            assert!(message.is_authentic(key));
            assert_eq!(message.data(), None);
            if message.class() == Class::Success {
                assert_eq!(message.transaction(), [step as u8; 12]);
                state.answered_nominations.fetch_add(1, Ordering::SeqCst);
                break;
            }
            socket.send_to(&binding_success(message.transaction(), key), from).unwrap();
        }
    }
    let connection = state.connections.load(Ordering::SeqCst);
    socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    while state.connections.load(Ordering::SeqCst) == connection {
        if state.should_roam.swap(false, Ordering::SeqCst) {
            socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            if let TunnResult::WriteToNetwork(packet) = tunnel.encapsulate(&[], &mut output) {
                socket.send_to(packet, client).unwrap();
            }
        }
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        if state.is_silent.load(Ordering::SeqCst) || Message::parse(&buffer[..length]).is_some() {
            continue;
        }
        let mut datagram = &buffer[..length];
        loop {
            match tunnel.decapsulate(None, datagram, &mut output) {
                TunnResult::WriteToNetwork(packet) => {
                    socket.send_to(packet, from).unwrap();
                    datagram = &[];
                }
                TunnResult::WriteToTunnelV4(packet, _) => {
                    let reply = reflect(packet, &secret, &state);
                    if let TunnResult::WriteToNetwork(packet) = tunnel.encapsulate(&reply, &mut output) {
                        socket.send_to(packet, from).unwrap();
                    }
                    break;
                }
                _ => break,
            }
        }
    }
}

fn reflect(packet: &[u8], secret: &str, state: &ConsoleState) -> Vec<u8> {
    let mut reply = packet.to_vec();
    reply[12..16].copy_from_slice(&packet[16..20]);
    reply[16..20].copy_from_slice(&packet[12..16]);
    if packet[9] == 17 && packet[22..24] == 51821u16.to_be_bytes() {
        *state.echo_client.lock().unwrap() = packet[12..16].try_into().ok();
        let request: Value = serde_json::from_slice(&packet[28..]).unwrap();
        let hash = ring::digest::digest(&ring::digest::SHA256, secret.as_bytes());
        assert_eq!(request["session_secret_hash"], BASE64_STANDARD.encode(hash));
        let body = json!({"req_id": request["req_id"]}).to_string();
        reply.truncate(28);
        reply.extend(body.as_bytes());
        let total = reply.len() as u16;
        reply[2..4].copy_from_slice(&total.to_be_bytes());
        reply[24..26].copy_from_slice(&(total - 20).to_be_bytes());
        reply[20..22].copy_from_slice(&packet[22..24]);
        reply[22..24].copy_from_slice(&packet[20..22]);
    }
    reply
}
