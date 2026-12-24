use std::net::SocketAddr;
use uniman::nomination::{Nomination, parse_wait};

fn address(port: u16) -> SocketAddr {
    ([203, 0, 113, 5], port).into()
}

#[test]
fn selects_address_after_full_sequence() {
    let mut nomination = Nomination::default();
    for wait in [2000, 1000, 500, 250] {
        nomination.observe(address(1), Some(wait));
        assert_eq!(nomination.selected(), None);
    }
    nomination.observe(address(1), Some(125));
    assert_eq!(nomination.selected(), Some(address(1)));
}

#[test]
fn tolerates_retransmitted_step() {
    let mut nomination = Nomination::default();
    for wait in [2000, 2000, 1000, 1000, 500, 250, 125] {
        nomination.observe(address(1), Some(wait));
    }
    assert_eq!(nomination.selected(), Some(address(1)));
}

#[test]
fn does_not_mix_steps_from_different_addresses() {
    let mut nomination = Nomination::default();
    for wait in [2000, 1000, 500] {
        nomination.observe(address(1), Some(wait));
    }
    for wait in [250, 125] {
        nomination.observe(address(2), Some(wait));
    }
    assert_eq!(nomination.selected(), None);
}

#[test]
fn remembers_first_inbound_address_as_fallback() {
    let mut nomination = Nomination::default();
    nomination.observe(address(7), None);
    nomination.observe(address(8), None);
    assert_eq!(nomination.first_inbound(), Some(address(7)));
    assert_eq!(nomination.selected(), None);
}

#[test]
fn reads_wait_from_json_payload() {
    assert_eq!(parse_wait(br#"{"wait": 2000}"#), Some(2000));
    assert_eq!(parse_wait(b"garbage"), None);
}
