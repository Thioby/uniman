use uniman::echo::{Echo, Endpoint, Verdict};

fn echo(ceiling: usize) -> Echo {
    let endpoint = Endpoint {
        client: "192.168.2.2".parse().unwrap(),
        console: "192.168.2.1".parse().unwrap(),
        port: 51821,
    };
    Echo::new(endpoint, "c2VjcmV0", ceiling)
}

fn body(packet: &[u8]) -> serde_json::Value {
    serde_json::from_slice(&packet[28..]).unwrap()
}

fn reply_to(packet: &[u8], numeric_id: bool) -> Vec<u8> {
    let request = body(packet);
    let id = request["req_id"].as_str().unwrap();
    let json = if numeric_id { format!("{{\"req_id\":{id}}}") } else { format!("{{\"req_id\":\"{id}\"}}") };
    let mut reply = packet[..28].to_vec();
    reply[12..16].copy_from_slice(&packet[16..20]);
    reply[16..20].copy_from_slice(&packet[12..16]);
    reply[20..22].copy_from_slice(&packet[22..24]);
    reply[22..24].copy_from_slice(&packet[20..22]);
    let total = (28 + json.len()) as u16;
    reply[2..4].copy_from_slice(&total.to_be_bytes());
    reply[24..26].copy_from_slice(&(total - 20).to_be_bytes());
    reply.extend(json.as_bytes());
    reply
}

fn ones_complement(bytes: &[u8]) -> u16 {
    let mut sum: u32 = bytes.chunks(2).map(|pair| u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0))).sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

#[test]
fn request_is_valid_ipv4_udp_with_spec_json() {
    let mut echo = echo(1280);
    let packet = echo.poll(0).packet.unwrap();
    assert_eq!(packet[0], 0x45);
    assert_eq!(ones_complement(&packet[..20]), 0xffff);
    assert_eq!(&packet[12..20], &[192, 168, 2, 2, 192, 168, 2, 1]);
    assert_eq!(u16::from_be_bytes([packet[22], packet[23]]), 51821);
    let mut pseudo = packet[12..20].to_vec();
    pseudo.extend([0, 17, packet[24], packet[25]]);
    pseudo.extend(&packet[20..]);
    assert_eq!(ones_complement(&pseudo), 0xffff);
    let json = body(&packet);
    assert_eq!(json["session_secret_hash"], "HBGF4C/z4js+WhxbyGzxXUEmyqPc3g/bbpOtxN7sEZ4=");
    assert_eq!(json["req_id"], "1");
    assert_eq!(json["timeout"], 3000);
}

#[test]
fn accepts_string_and_numeric_reply_ids() {
    let mut echo = echo(1280);
    let first = echo.poll(0).packet.unwrap();
    assert!(echo.receive(&reply_to(&first, false), 10));
    let second = echo.poll(2_010).packet.unwrap();
    assert!(echo.receive(&reply_to(&second, true), 2_020));
}

#[test]
fn ignores_unrelated_traffic() {
    let mut echo = echo(1280);
    let mut other = reply_to(&echo.poll(0).packet.unwrap(), false);
    other[21] ^= 1;
    assert!(!echo.receive(&other, 10));
    assert!(!echo.receive(&[0x45; 10], 10));
}

#[test]
fn waits_two_seconds_between_requests() {
    let mut echo = echo(1280);
    let first = echo.poll(0).packet.unwrap();
    echo.receive(&reply_to(&first, false), 100);
    assert!(echo.poll(1_000).packet.is_none());
    assert!(echo.poll(2_100).packet.is_some());
}

#[test]
fn reports_dead_after_twelve_timeouts() {
    let mut echo = echo(1280);
    let mut now = 0;
    let mut sent = 0;
    loop {
        let step = echo.poll(now);
        sent += usize::from(step.packet.is_some());
        if step.verdict == Verdict::Dead {
            break;
        }
        now += 500;
        assert!(now < 120_000);
    }
    assert_eq!(sent, 12);
    assert!((55_000..=62_000).contains(&now), "{now}");
}

#[test]
fn climbs_mtu_milestones_up_to_ceiling() {
    let mut echo = echo(1420);
    let mut now = 0;
    let mut raised = vec![];
    for _ in 0..10 {
        let packet = echo.poll(now).packet.unwrap();
        let before = echo.mtu();
        echo.receive(&reply_to(&packet, false), now + 10);
        if echo.mtu() != before {
            assert_eq!(packet.len(), echo.mtu());
            raised.push(echo.mtu());
        }
        now += 2_100;
    }
    assert_eq!(raised, [1360, 1400, 1420]);
}

#[test]
fn stops_climbing_after_two_lost_probes_without_counting_as_failure() {
    let mut echo = echo(1440);
    let mut now = 0;
    let mut lost = 0;
    for _ in 0..200 {
        if let Some(packet) = echo.poll(now).packet {
            if packet.len() > 1360 {
                lost += 1;
            } else {
                echo.receive(&reply_to(&packet, false), now);
            }
        }
        now += 500;
    }
    assert_eq!(echo.mtu(), 1360);
    assert_eq!(lost, 2);
    assert_eq!(echo.failures(), 0);
}

fn ipv6_echo() -> Echo {
    let endpoint =
        Endpoint { client: "fd00::2".parse().unwrap(), console: "fd00::1".parse().unwrap(), port: 51821 };
    Echo::new(endpoint, "c2VjcmV0", 1420)
}

fn ipv6_reply_to(request: &[u8]) -> Vec<u8> {
    let json: serde_json::Value = serde_json::from_slice(&request[48..]).unwrap();
    let body = serde_json::json!({"req_id": json["req_id"]}).to_string();
    let mut reply = request[..48].to_vec();
    reply[8..24].copy_from_slice(&request[24..40]);
    reply[24..40].copy_from_slice(&request[8..24]);
    reply[40..42].copy_from_slice(&request[42..44]);
    reply[42..44].copy_from_slice(&request[40..42]);
    let length = (8 + body.len()) as u16;
    reply[4..6].copy_from_slice(&length.to_be_bytes());
    reply[44..46].copy_from_slice(&length.to_be_bytes());
    reply.extend(body.as_bytes());
    reply
}

#[test]
fn ipv6_request_has_valid_headers_and_checksum() {
    let packet = ipv6_echo().poll(0).packet.unwrap();
    assert_eq!((packet[0], packet[6]), (0x60, 17));
    assert_eq!(usize::from(u16::from_be_bytes([packet[4], packet[5]])), packet.len() - 40);
    let mut pseudo = packet[8..40].to_vec();
    pseudo.extend([0, 17, packet[44], packet[45]]);
    pseudo.extend(&packet[40..]);
    assert_eq!(ones_complement(&pseudo), 0xffff);
}

#[test]
fn ipv6_echo_raises_mtu() {
    let mut echo = ipv6_echo();
    let first = echo.poll(0).packet.unwrap();
    assert!(echo.receive(&ipv6_reply_to(&first), 10));
    let probe = echo.poll(2_100).packet.unwrap();
    assert_eq!(probe.len(), 1360);
    assert!(echo.receive(&ipv6_reply_to(&probe), 2_110));
    assert_eq!(echo.mtu(), 1360);
}
