use std::net::IpAddr;
use uniman::candidates::{Candidate, Kind, is_advertisable, rank, stun_server};

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn advertises_only_global_unicast_addresses() {
    for good in ["192.168.10.42", "100.64.1.1", "2a00::1"] {
        assert!(is_advertisable(ip(good)), "{good}");
    }
    for bad in ["127.0.0.1", "169.254.1.1", "::1", "fe80::1", "fd00::1", "224.0.0.1", "0.0.0.0"] {
        assert!(!is_advertisable(ip(bad)), "{bad}");
    }
}

#[test]
fn ranks_direct_before_relay_and_prefers_ipv6() {
    let candidate = |kind, addr: &str| Candidate { kind, addr: addr.parse().unwrap() };
    let mut all = vec![
        candidate(Kind::Turn, "1.1.1.1:1"),
        candidate(Kind::Reflex, "2.2.2.2:2"),
        candidate(Kind::Iface, "10.0.0.1:3"),
        candidate(Kind::Reflex, "[2a00::1]:4"),
    ];
    rank(&mut all);
    assert_eq!(all.iter().map(|c| c.addr.port()).collect::<Vec<_>>(), [3, 4, 2, 1]);
}

#[test]
fn serializes_like_the_official_client() {
    let candidate = Candidate { kind: Kind::Reflex, addr: "1.2.3.4:5".parse().unwrap() };
    assert_eq!(serde_json::to_string(&candidate).unwrap(), r#"{"type":"reflex","addr":"1.2.3.4:5"}"#);
}

#[test]
fn finds_first_stun_server_with_default_port() {
    let servers = serde_json::json!([{"urls": ["turn:t.example:3478?transport=udp"]}, {"urls": ["stun:s.example"]}]);
    assert_eq!(stun_server(&servers).as_deref(), Some("s.example:3478"));
    let explicit = serde_json::json!([{"urls": ["stun:s.example:19302"]}]);
    assert_eq!(stun_server(&explicit).as_deref(), Some("s.example:19302"));
}

#[test]
fn brackets_ipv6_stun_servers() {
    let bare = serde_json::json!([{"urls": ["stun:2001:db8::1"]}]);
    assert_eq!(stun_server(&bare).as_deref(), Some("[2001:db8::1]:3478"));
    let bracketed = serde_json::json!([{"urls": ["stun:[2001:db8::1]:19302"]}]);
    assert_eq!(stun_server(&bracketed).as_deref(), Some("[2001:db8::1]:19302"));
}
