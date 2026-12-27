mod common;
use common::fake_broker;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use uniman::broker::{Broker, Error};
use uniman::session::Session;

static RUNNING: AtomicBool = AtomicBool::new(false);

fn broker(url: &str) -> Broker {
    Broker::new(url, &RUNNING).with_poll_interval(Duration::from_millis(1))
}

fn session() -> Session {
    Session { token: "tok+/=".into(), secret: "sec".into() }
}

#[test]
fn pairs_after_pending_polls_and_releases_request() {
    let mut polls = 0;
    let fake = fake_broker(Box::new(move |method, _, body| match method {
        "POST" => {
            let envelope: Value = serde_json::from_str(body).unwrap();
            assert_eq!(envelope["token"].as_str().unwrap().len(), 86);
            assert_eq!(envelope["payload"]["request_type"], "REQUEST_ACCESS");
            assert_eq!(envelope["payload"]["secret"], "123e4567-e89b-12d3-a456-426614174000");
            assert_eq!(envelope["payload"]["client_id"].as_str().unwrap().len(), 36);
            assert_eq!(envelope["payload"]["client_name"], "mac");
            (200, json!({"teleportRequestId": "r1"}).to_string())
        }
        "GET" => {
            polls += 1;
            match polls {
                1 => (202, String::new()),
                2 => (200, String::new()),
                3 => (503, "busy".into()),
                _ => (200, json!({"response_type": "ACCESS_GRANTED", "token": "a", "secret": "b"}).to_string()),
            }
        }
        _ => (204, String::new()),
    }));
    let paired = broker(&fake.url).pair("123e4567-e89b-12d3-a456-426614174000", "mac").unwrap();
    assert_eq!(paired, Session { token: "a".into(), secret: "b".into() });
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    assert!(requests[5].starts_with("DELETE /teleport/r1?token="));
}

#[test]
fn fetches_ice_servers_with_encoded_token() {
    let servers = json!([{"urls": ["stun:s.example:3478"], "username": "", "credential": ""}]);
    let expected = servers.clone();
    let fake = fake_broker(Box::new(move |method, _, _| match method {
        "POST" => (200, json!({"teleportRequestId": "r2"}).to_string()),
        "GET" => (200, json!({"response_type": "ICE_CONFIGURATION", "ice_configuration": servers}).to_string()),
        _ => (200, String::new()),
    }));
    assert_eq!(broker(&fake.url).ice_configuration(&session()).unwrap(), expected);
    assert_eq!(fake.requests.lock().unwrap()[1], "GET /teleport/r2?token=tok%2B%2F%3D");
}

#[test]
fn stops_immediately_on_permanent_error() {
    let fake = fake_broker(Box::new(|method, _, _| match method {
        "POST" => (200, json!({"teleportRequestId": "r3"}).to_string()),
        "GET" => (404, String::new()),
        _ => (200, String::new()),
    }));
    assert!(matches!(broker(&fake.url).ice_configuration(&session()), Err(Error::Rejected(404))));
    assert_eq!(fake.requests.lock().unwrap().iter().filter(|line| line.starts_with("GET")).count(), 1);
}

#[test]
fn gives_up_after_more_than_five_consecutive_transient_errors() {
    let fake = fake_broker(Box::new(|method, _, _| match method {
        "POST" => (200, json!({"teleportRequestId": "r4"}).to_string()),
        "GET" => (500, String::new()),
        _ => (200, String::new()),
    }));
    assert!(matches!(broker(&fake.url).ice_configuration(&session()), Err(Error::Unavailable(_))));
    assert_eq!(fake.requests.lock().unwrap().iter().filter(|line| line.starts_with("GET")).count(), 6);
}

#[test]
fn does_not_follow_redirects() {
    let fake = fake_broker(Box::new(|_, _, _| (302, String::new())));
    assert!(matches!(broker(&fake.url).ice_configuration(&session()), Err(Error::Rejected(302))));
}

fn console_answering(response: Value) -> common::FakeBroker {
    fake_broker(Box::new(move |method, _, _| match method {
        "POST" => (200, json!({"teleportRequestId": "r5"}).to_string()),
        "GET" => (200, response.to_string()),
        _ => (200, String::new()),
    }))
}

fn polls(fake: &common::FakeBroker) -> usize {
    fake.requests.lock().unwrap().iter().filter(|line| line.starts_with("GET")).count()
}

#[test]
fn revoked_or_disabled_access_is_permanent() {
    for refusal in ["TELEPORT_CLIENT_NOT_FOUND", "TELEPORT_DISABLED", "TOKEN_NOT_FOUND", "TOKEN_EXPIRED"] {
        let fake = console_answering(json!({"response_type": refusal}));
        let error = broker(&fake.url).ice_configuration(&session()).unwrap_err();
        assert!(error.is_permanent() && error.to_string().contains(refusal), "{error}");
        assert_eq!(polls(&fake), 1);
    }
}

#[test]
fn offline_console_is_reported_at_once_but_can_be_retried() {
    for failure in ["TELEPORT_SITE_GATEWAY_NOT_FOUND", "ICE_CONFIGURATION_ERROR", "TELEPORT_REQUEST_ERROR"] {
        let fake = console_answering(json!({"response_type": failure}));
        let error = broker(&fake.url).ice_configuration(&session()).unwrap_err();
        assert!(!error.is_permanent() && error.to_string().contains(failure), "{error}");
        assert_eq!(polls(&fake), 1);
    }
}

#[test]
fn accepts_nulls_and_prefixed_client_address() {
    let fake = console_answering(json!({
        "response_type": "CONNECT_RESPONSE",
        "client_ip": "192.168.2.2/32",
        "dns_addrs": null,
        "server_info": {
            "wg_pub_key": "k", "tunnel_addr": null, "tunnel_mask": null,
            "udp_echo_addr": null, "udp_echo_port": null, "peer_desc": {"candidates": []}
        }
    }));
    let response = broker(&fake.url).connect(&session(), "mac", json!({}), &|| false).unwrap();
    assert_eq!(response.client_addresses(), ["192.168.2.2".parse::<std::net::IpAddr>().unwrap()]);
    assert_eq!(response.server_info.tunnel_address(), None);
}

#[test]
fn accepts_one_client_address_per_family() {
    let fake = console_answering(json!({
        "response_type": "CONNECT_RESPONSE",
        "client_ip": "192.168.2.2/32, fd00:2::2/128",
        "server_info": {"wg_pub_key": "k", "peer_desc": {"candidates": []}}
    }));
    let response = broker(&fake.url).connect(&session(), "mac", json!({}), &|| false).unwrap();
    let expected: Vec<std::net::IpAddr> = vec!["192.168.2.2".parse().unwrap(), "fd00:2::2".parse().unwrap()];
    assert_eq!(response.client_addresses(), expected);
}
