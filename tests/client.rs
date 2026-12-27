#[path = "common/console.rs"]
mod console;
mod common;

use common::fake_broker;
use console::{ConsoleState, accept_connection, dual_stack_stun_server, stun_server};
use serde_json::{Value, json};
use std::io;
use std::net::IpAddr;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uniman::client::{Host, Plan, Settings, Status, run};
use uniman::platform::FRAME_HEADER;
use uniman::relays::RelayCache;
use uniman::session::Session;
use uniman::system::Routing;
use uniman::uplink::Uplink;

struct FakeHost {
    device: UnixDatagram,
    plans: Arc<Mutex<Vec<Plan>>>,
    mtu: Arc<Mutex<usize>>,
    network_changed: Arc<AtomicBool>,
    dns: Arc<Mutex<Vec<IpAddr>>>,
    route_updates: Arc<AtomicUsize>,
}

impl Host for FakeHost {
    fn uplink(&mut self) -> Uplink {
        Uplink::default()
    }
    fn link_mtu(&mut self) -> usize {
        1500
    }
    fn attach(&mut self, plan: &Plan) -> io::Result<RawFd> {
        self.plans.lock().unwrap().push(plan.clone());
        Ok(self.device.as_raw_fd())
    }
    fn set_mtu(&mut self, mtu: usize) {
        *self.mtu.lock().unwrap() = mtu;
    }
    fn network_changed(&mut self) -> bool {
        self.network_changed.swap(false, Ordering::SeqCst)
    }
    fn dns_servers(&mut self) -> Vec<IpAddr> {
        self.dns.lock().unwrap().clone()
    }
    fn update_routes(&mut self, plan: &Plan) -> io::Result<()> {
        self.route_updates.fetch_add(1, Ordering::SeqCst);
        self.plans.lock().unwrap().push(plan.clone());
        Ok(())
    }
}

struct Scenario {
    applications: UnixDatagram,
    console: Arc<ConsoleState>,
    plans: Arc<Mutex<Vec<Plan>>>,
    mtu: Arc<Mutex<usize>>,
    network_changed: Arc<AtomicBool>,
    dns: Arc<Mutex<Vec<IpAddr>>>,
    route_updates: Arc<AtomicUsize>,
    status: Arc<Mutex<Status>>,
    stop: &'static AtomicBool,
    client: std::thread::JoinHandle<Result<(), String>>,
    relays: Arc<RelayCache>,
}

fn session() -> Session {
    Session { token: "t".into(), secret: "s".into() }
}

fn settings(broker_url: &str, routing: Routing) -> Settings {
    Settings {
        broker_url: broker_url.into(),
        client_name: "mac".into(),
        session: session(),
        routing,
        dns_domains: vec![],
        relays: Arc::default(),
    }
}

fn start(routing: Routing) -> Scenario {
    start_with(routing, json!({}))
}

struct Relays {
    remembered: Option<Value>,
    current: Option<Value>,
    outdated_reply: OutdatedReply,
}

#[derive(Clone, Copy, PartialEq)]
enum OutdatedReply {
    Missing,
    WithoutPath,
}

fn relay_configuration(username: &str) -> Value {
    json!([{"urls": [format!("stun:{}", stun_server())], "username": username}])
}

fn start_with(routing: Routing, server_overrides: Value) -> Scenario {
    let relays = Relays {
        remembered: None,
        current: Some(relay_configuration("current")),
        outdated_reply: OutdatedReply::Missing,
    };
    start_through(relays, routing, server_overrides)
}

fn start_through(relays: Relays, routing: Routing, server_overrides: Value) -> Scenario {
    launch(relays, routing, server_overrides, vec![])
}

fn start_on_network_with_dns(routing: Routing, local_dns: &[&str]) -> Scenario {
    let relays = Relays {
        remembered: None,
        current: Some(relay_configuration("current")),
        outdated_reply: OutdatedReply::Missing,
    };
    launch(relays, routing, json!({}), local_dns.iter().map(|server| server.parse().unwrap()).collect())
}

fn launch(relays: Relays, routing: Routing, server_overrides: Value, local_dns: Vec<IpAddr>) -> Scenario {
    let console = Arc::new(ConsoleState::default());
    let mut answer = Value::Null;
    let configuration = relays.current.clone().map_or(Value::Null, |current| {
        json!({"response_type": "ICE_CONFIGURATION", "ice_configuration": current})
    });
    let state = console.clone();
    let remembered = relays.remembered.clone();
    let broker = fake_broker(Box::new(move |method, path, body| match method {
        _ if state.is_broker_down.load(Ordering::SeqCst) => (503, String::new()),
        "POST" => {
            let envelope: Value = serde_json::from_str(body).unwrap();
            let payload = &envelope["payload"];
            if payload["request_type"] != "CONNECT" {
                return (200, json!({"teleportRequestId": "relays"}).to_string());
            }
            let used = &payload["client_info"]["peer_desc"]["ice_config"];
            let is_outdated = relays.current.as_ref().is_some_and(|current| current != used);
            state.is_unreachable.store(is_outdated, Ordering::SeqCst);
            answer = accept_connection(&payload["client_info"], state.clone(), &server_overrides);
            if is_outdated && relays.outdated_reply == OutdatedReply::Missing {
                answer = Value::Null;
            }
            (200, json!({"teleportRequestId": "connect"}).to_string())
        }
        "GET" if path.contains("/relays") => (200, configuration.to_string()),
        "GET" => (200, answer.to_string()),
        _ => (204, String::new()),
    }));
    let (device, applications) = UnixDatagram::pair().unwrap();
    device.set_nonblocking(true).unwrap();
    applications.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (plans, mtu, network_changed): (Arc<Mutex<Vec<Plan>>>, _, _) = Default::default();
    let status = Arc::new(Mutex::new(Status::default()));
    let stop: &'static AtomicBool = Box::leak(Box::default());
    let dns = Arc::new(Mutex::new(local_dns));
    let route_updates = Arc::new(AtomicUsize::new(0));
    let mut host = FakeHost {
        device,
        plans: Arc::clone(&plans),
        mtu: Arc::clone(&mtu),
        network_changed: Arc::clone(&network_changed),
        dns: Arc::clone(&dns),
        route_updates: Arc::clone(&route_updates),
    };
    let settings = settings(&broker.url, routing);
    let relays = settings.relays.clone();
    if let Some(remembered) = remembered {
        relays.remember(&session(), remembered);
    }
    let shared = status.clone();
    let client = std::thread::spawn(move || run(&settings, &mut host, &shared, stop));
    Scenario { applications, console, plans, mtu, network_changed, dns, route_updates, status, stop, client, relays }
}

fn packet(destination: [u8; 4], marker: u8) -> Vec<u8> {
    let mut packet = [0, 0, 0, 2][..FRAME_HEADER].to_vec();
    packet.extend([0x45, 0, 0, 24, 0, 0, 0, 0, 64, 1, 0, 0, 192, 168, 2, 2]);
    packet.extend(destination);
    packet.extend([marker; 4]);
    packet
}

impl Scenario {
    fn round_trips(&self, destination: [u8; 4], marker: u8) -> bool {
        let sent = packet(destination, marker);
        self.applications.send(&sent).unwrap();
        let mut received = [0; 2048];
        while let Ok(length) = self.applications.recv(&mut received) {
            if received[length - 4..length] == [marker; 4] {
                assert_eq!(received[..FRAME_HEADER], [0, 0, 0, 2][..FRAME_HEADER]);
                assert_eq!(received[FRAME_HEADER + 12..FRAME_HEADER + 16], destination);
                return true;
            }
        }
        false
    }

    fn wait_until(&self, limit: u64, condition: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(limit);
        while !condition(self) {
            assert!(!self.client.is_finished(), "client exited early");
            assert!(Instant::now() < deadline, "timed out; status {:?}", self.status.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_connected(&self) {
        self.wait_until(10, |scenario| scenario.status.lock().unwrap().state == "connected");
    }

    fn finish(self) {
        self.stop.store(true, Ordering::SeqCst);
        self.client.join().unwrap().unwrap();
    }
}

#[test]
fn carries_packets_after_full_negotiation() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    assert_eq!(scenario.console.answered_nominations.load(Ordering::SeqCst), 5);
    assert!(scenario.round_trips([8, 8, 8, 8], 0xab));
    let plan = scenario.plans.lock().unwrap()[0].clone();
    assert_eq!(plan.ipv4, Some("192.168.2.2".parse().unwrap()));
    assert_eq!(plan.echo_address, Some(("fd00::2".parse().unwrap(), 120)));
    assert!(plan.networks.iter().any(|network| network.contains("8.8.8.8".parse().unwrap())));
    assert!(scenario.status.lock().unwrap().endpoint.is_some());
    scenario.finish();
}

#[test]
fn split_routing_drops_packets_from_unrequested_sources() {
    let scenario = start(Routing::Split(vec!["192.168.1.0/24".parse().unwrap()]));
    scenario.wait_connected();
    assert!(scenario.round_trips([192, 168, 1, 10], 1));
    assert!(!scenario.round_trips([8, 8, 8, 8], 2));
    scenario.finish();
}

#[test]
fn raises_mtu_when_padded_echo_returns() {
    let scenario = start(Routing::Full);
    scenario.wait_until(12, |scenario| *scenario.mtu.lock().unwrap() == 1400);
    scenario.finish();
}

#[test]
fn follows_console_to_a_new_address() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    assert!(scenario.round_trips([8, 8, 8, 8], 1));
    let before = scenario.status.lock().unwrap().endpoint;
    scenario.console.should_roam.store(true, Ordering::SeqCst);
    scenario.wait_until(5, |scenario| scenario.status.lock().unwrap().endpoint != before);
    assert!(scenario.round_trips([8, 8, 8, 8], 2));
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1);
    scenario.finish();
}

#[test]
fn survives_network_change_without_renegotiating_when_console_answers() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    scenario.network_changed.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_secs(6));
    assert!(scenario.round_trips([8, 8, 8, 8], 3));
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1);
    scenario.finish();
}

#[test]
fn renegotiates_after_network_change_when_console_is_unreachable() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    for _ in 0..100 {
        assert!(scenario.round_trips([8, 8, 8, 8], 4));
    }
    let received = |scenario: &Scenario| scenario.status.lock().unwrap().received_bytes;
    scenario.wait_until(2, |scenario| received(scenario) >= 2400);
    scenario.console.is_silent.store(true, Ordering::SeqCst);
    scenario.network_changed.store(true, Ordering::SeqCst);
    scenario.wait_until(12, |scenario| scenario.console.connections.load(Ordering::SeqCst) == 2);
    scenario.console.is_silent.store(false, Ordering::SeqCst);
    scenario.wait_connected();
    assert!(scenario.round_trips([8, 8, 8, 8], 4));
    assert!(received(&scenario) >= 2400);
    scenario.finish();
}

#[test]
fn renegotiates_quickly_when_first_handshake_gets_no_answer() {
    let scenario = start(Routing::Full);
    scenario.console.is_silent.store(true, Ordering::SeqCst);
    scenario.wait_until(16, |scenario| scenario.console.connections.load(Ordering::SeqCst) == 2);
    scenario.console.is_silent.store(false, Ordering::SeqCst);
    scenario.wait_connected();
    assert!(scenario.round_trips([8, 8, 8, 8], 5));
    scenario.finish();
}

#[test]
fn remembers_the_relay_configuration_after_connecting() {
    let scenario = start(Routing::Full);
    assert_eq!(scenario.relays.recall(&session()), None);
    scenario.wait_connected();
    assert_eq!(scenario.relays.recall(&session()).unwrap()[0]["username"], "current");
    let someone_else = Session { token: "other".into(), secret: "s".into() };
    assert_eq!(scenario.relays.recall(&someone_else), None);
    scenario.finish();
}

#[test]
fn connects_with_remembered_relays_before_the_console_confirms_them() {
    let relays = Relays {
        remembered: Some(relay_configuration("current")),
        current: None,
        outdated_reply: OutdatedReply::Missing,
    };
    let scenario = start_through(relays, Routing::Full, json!({}));
    scenario.wait_connected();
    assert!(scenario.round_trips([8, 8, 8, 8], 6));
    scenario.finish();
}

#[test]
fn a_failed_attempt_keeps_the_remembered_relays() {
    let (device, _applications) = UnixDatagram::pair().unwrap();
    let mut host = FakeHost {
        device,
        plans: Arc::default(),
        mtu: Arc::default(),
        network_changed: Arc::default(),
        dns: Arc::default(),
        route_updates: Arc::default(),
    };
    let settings = settings("http://127.0.0.1:1", Routing::Full);
    let relays = relay_configuration("current");
    settings.relays.remember(&session(), relays.clone());
    let stop: &'static AtomicBool = Box::leak(Box::default());
    let status = Mutex::new(Status::default());
    std::thread::scope(|scope| {
        scope.spawn(|| run(&settings, &mut host, &status, stop));
        let deadline = Instant::now() + Duration::from_secs(10);
        while status.lock().unwrap().state != "waiting" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, Ordering::SeqCst);
    });
    assert!(status.lock().unwrap().last_error.is_some());
    assert_eq!(settings.relays.recall(&session()), Some(relays));
}

fn starts_over_with_current_relays(outdated_reply: OutdatedReply) {
    let current = relay_configuration("current");
    let relays =
        Relays { remembered: Some(relay_configuration("outdated")), current: Some(current.clone()), outdated_reply };
    let scenario = start_through(relays, Routing::Full, json!({}));
    scenario.wait_connected();
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 2);
    assert_eq!(scenario.relays.recall(&session()), Some(current));
    assert!(scenario.round_trips([8, 8, 8, 8], 7));
    scenario.finish();
}

#[test]
fn starts_over_when_outdated_relays_get_no_answer() {
    starts_over_with_current_relays(OutdatedReply::Missing);
}

#[test]
fn starts_over_when_outdated_relays_lead_nowhere() {
    starts_over_with_current_relays(OutdatedReply::WithoutPath);
}

#[test]
fn stops_promptly_while_connected() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    let started = Instant::now();
    scenario.finish();
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn echo_uses_the_dedicated_tunnel_address() {
    let scenario = start_with(Routing::Full, json!({"tunnel_addr": "10.9.0.2", "udp_echo_addr": "10.9.0.1"}));
    scenario.wait_until(12, |scenario| *scenario.mtu.lock().unwrap() == 1360);
    assert_eq!(*scenario.console.echo_client.lock().unwrap(), Some([10, 9, 0, 2]));
    scenario.finish();
}

fn private_ipv4() -> Routing {
    Routing::Split(uniman::system::parsed(&uniman::system::PRIVATE_IPV4))
}

fn routes(plan: &Plan, address: &str) -> bool {
    plan.networks.iter().any(|network| network.contains(address.parse().unwrap()))
}

#[test]
fn keeps_the_local_dns_server_outside_the_tunnel() {
    let scenario = start_on_network_with_dns(private_ipv4(), &["10.1.0.53"]);
    scenario.wait_connected();
    let plan = scenario.plans.lock().unwrap()[0].clone();
    assert!(!routes(&plan, "10.1.0.53"));
    assert!(routes(&plan, "10.1.0.52") && routes(&plan, "10.200.0.1") && routes(&plan, "192.168.1.1"));
    scenario.finish();
}

#[test]
fn moves_a_new_local_dns_server_out_of_the_routes_while_reconnecting() {
    let scenario = start_on_network_with_dns(private_ipv4(), &[]);
    scenario.wait_connected();
    assert!(routes(&scenario.plans.lock().unwrap()[0], "10.1.0.53"));
    *scenario.dns.lock().unwrap() = vec!["10.1.0.53".parse().unwrap()];
    scenario.console.is_broker_down.store(true, Ordering::SeqCst);
    scenario.console.is_silent.store(true, Ordering::SeqCst);
    scenario.network_changed.store(true, Ordering::SeqCst);
    let last = |scenario: &Scenario| scenario.plans.lock().unwrap().last().cloned().unwrap();
    scenario.wait_until(15, |scenario| !routes(&last(scenario), "10.1.0.53"));
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1, "routes moved before reconnecting");
    assert!(routes(&last(&scenario), "10.1.0.52"));
    assert!(scenario.route_updates.load(Ordering::SeqCst) >= 1, "only the routes changed");
    scenario.finish();
}

#[test]
fn moves_a_new_local_dns_server_out_of_the_routes_when_the_network_changes() {
    let scenario = start_on_network_with_dns(private_ipv4(), &["192.168.178.1"]);
    scenario.wait_connected();
    *scenario.dns.lock().unwrap() = vec!["10.1.0.53".parse().unwrap()];
    scenario.network_changed.store(true, Ordering::SeqCst);
    let last = |scenario: &Scenario| scenario.plans.lock().unwrap().last().cloned().unwrap();
    scenario.wait_until(3, |scenario| !routes(&last(scenario), "10.1.0.53"));
    assert!(routes(&last(&scenario), "192.168.178.1"), "the old network's DNS server is routed again");
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1);
    assert_eq!(scenario.route_updates.load(Ordering::SeqCst), 1);
    scenario.wait_connected();
    assert!(scenario.round_trips([10, 1, 0, 52], 6));
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1, "the tunnel survived the network change");
    scenario.finish();
}

#[test]
fn picks_up_a_dns_server_that_arrives_after_the_network_change() {
    let scenario = start_on_network_with_dns(private_ipv4(), &[]);
    scenario.wait_connected();
    scenario.network_changed.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_secs(1));
    *scenario.dns.lock().unwrap() = vec!["10.1.0.53".parse().unwrap()];
    let last = |scenario: &Scenario| scenario.plans.lock().unwrap().last().cloned().unwrap();
    scenario.wait_until(8, |scenario| !routes(&last(scenario), "10.1.0.53"));
    assert_eq!(scenario.console.connections.load(Ordering::SeqCst), 1);
    scenario.finish();
}

#[test]
fn fails_when_only_ipv6_networks_are_selected_and_the_console_assigns_no_ipv6() {
    let scenario = start_with(Routing::Split(vec!["fd00::/8".parse().unwrap()]), json!({"tunnel_addr": null}));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !scenario.client.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let error = scenario.client.join().unwrap().unwrap_err();
    assert!(error.contains("no IPv6 address"), "{error}");
    assert!(scenario.plans.lock().unwrap().is_empty(), "no tunnel without routes");
}

#[test]
fn routes_ipv6_through_an_assigned_ipv6_address() {
    let scenario = start_with(Routing::Full, json!({"client_ip": "192.168.2.2/32,fd00:2::2/128", "tunnel_addr": null}));
    scenario.wait_connected();
    let plan = scenario.plans.lock().unwrap()[0].clone();
    assert_eq!(plan.ipv6, Some("fd00:2::2".parse().unwrap()));
    assert!(plan.networks.iter().any(|network| network.contains("2606:4700::1".parse().unwrap())));
    scenario.wait_until(2, |scenario| scenario.status.lock().unwrap().ipv6_address == plan.ipv6);
    assert_eq!(scenario.status.lock().unwrap().address, Some("192.168.2.2".parse().unwrap()));
    scenario.finish();
}

#[test]
fn keeps_ipv6_outside_a_full_tunnel_without_an_ipv6_address() {
    let scenario = start_with(Routing::Full, json!({"tunnel_addr": null}));
    scenario.wait_connected();
    let plan = scenario.plans.lock().unwrap()[0].clone();
    assert_eq!(plan.tunnel_ipv6(), None);
    assert!(!plan.networks.iter().any(|network| network.contains("2606:4700::1".parse().unwrap())));
    scenario.finish();
}

#[test]
fn announces_a_public_address_for_each_family() {
    assert_reflex_for_each_family(0);
}

#[test]
fn retries_ipv4_after_ipv6_answered() {
    assert_reflex_for_each_family(1);
}

fn assert_reflex_for_each_family(lost_ipv4: usize) {
    let Some(port) = dual_stack_stun_server(lost_ipv4) else {
        eprintln!("skipped: localhost does not resolve to 127.0.0.1 and ::1");
        return;
    };
    let relays = Relays {
        remembered: None,
        current: Some(json!([{"urls": [format!("stun:localhost:{port}")]}])),
        outdated_reply: OutdatedReply::Missing,
    };
    let scenario = start_through(relays, Routing::Full, json!({}));
    scenario.wait_connected();
    let announced = scenario.console.announced.lock().unwrap().clone();
    let reflexes: Vec<&str> = announced
        .iter()
        .filter(|candidate| candidate["type"] == "reflex")
        .filter_map(|candidate| candidate["addr"].as_str())
        .collect();
    assert_eq!(reflexes.len(), 2, "{reflexes:?}");
    assert!(reflexes[0].starts_with("127.0.0.1:"), "{reflexes:?}");
    assert!(reflexes[1].starts_with("[::1]:"), "{reflexes:?}");
    scenario.finish();
}

#[test]
fn still_asks_for_connection_without_stun_server() {
    let connect = Arc::new(Mutex::new(Value::Null));
    let seen = connect.clone();
    let broker = fake_broker(Box::new(move |method, _, body| match method {
        "POST" => {
            let envelope: Value = serde_json::from_str(body).unwrap();
            if envelope["payload"]["request_type"] == "CONNECT" {
                *seen.lock().unwrap() = envelope["payload"].clone();
                return (403, String::new());
            }
            (200, json!({"teleportRequestId": "r"}).to_string())
        }
        "GET" => (200, json!({"response_type": "ICE_CONFIGURATION", "ice_configuration": []}).to_string()),
        _ => (204, String::new()),
    }));
    let (device, _applications) = UnixDatagram::pair().unwrap();
    let mut host = FakeHost {
        device,
        plans: Arc::default(),
        mtu: Arc::default(),
        network_changed: Arc::default(),
        dns: Arc::default(),
        route_updates: Arc::default(),
    };
    let settings = settings(&broker.url, Routing::Full);
    let stop: &'static AtomicBool = Box::leak(Box::default());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        stop.store(true, Ordering::SeqCst);
    });
    assert!(run(&settings, &mut host, &Mutex::default(), stop).is_err());
    let candidates = connect.lock().unwrap()["client_info"]["peer_desc"]["candidates"].clone();
    assert!(candidates.as_array().unwrap().iter().all(|candidate| candidate["type"] == "iface"));
}

#[test]
#[ignore = "benchmark, run in release mode"]
fn measures_encryption_throughput() {
    let scenario = start(Routing::Full);
    scenario.wait_connected();
    socket2::SockRef::from(&scenario.applications).set_send_buffer_size(1 << 20).unwrap();
    let mut frame = packet([8, 8, 8, 8], 9);
    frame.resize(FRAME_HEADER + 1420, 9);
    frame[FRAME_HEADER + 2..FRAME_HEADER + 4].copy_from_slice(&1420u16.to_be_bytes());
    scenario.applications.set_nonblocking(true).unwrap();
    let mut received = [0; 2048];
    let (started, mut sent, mut returned) = (Instant::now(), 0u64, 0u64);
    while started.elapsed() < Duration::from_secs(5) {
        sent += scenario.applications.send(&frame).unwrap_or(0) as u64;
        while let Ok(length) = scenario.applications.recv(&mut received) {
            returned += length as u64;
        }
    }
    let gigabits = |bytes: u64| bytes as f64 * 8.0 / 5e9;
    println!("sent {:.2} Gbit/s, returned {:.2} Gbit/s", gigabits(sent), gigabits(returned));
    scenario.finish();
}
