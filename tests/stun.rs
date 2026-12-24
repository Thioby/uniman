use uniman::stun::{Class, Message, binding_request, binding_success, is_stun};

const RFC5769_PASSWORD: &[u8] = b"VOkJxbRl1RmTxUk/WvJxBt";
const RFC5769_REQUEST: &[u8] = b"\x00\x01\x00\x58\x21\x12\xa4\x42\xb7\xe7\xa7\x01\xbc\x34\xd6\x86\xfa\x87\xdf\xae\
\x80\x22\x00\x10STUN test client\x00\x24\x00\x04\x6e\x00\x01\xff\x80\x29\x00\x08\x93\x2f\xf9\xb1\x51\x26\x3b\x36\
\x00\x06\x00\x09\x65\x76\x74\x6a\x3a\x68\x36\x76\x59\x20\x20\x20\
\x00\x08\x00\x14\x9a\xea\xa7\x0c\xbf\xd8\xcb\x56\x78\x1e\xf2\xb5\xb2\xd3\xf2\x49\xc1\xb5\x71\xa2\
\x80\x28\x00\x04\xe5\x7a\x3b\xcf";
const RFC5769_IPV4_RESPONSE: &[u8] = b"\x01\x01\x00\x3c\x21\x12\xa4\x42\xb7\xe7\xa7\x01\xbc\x34\xd6\x86\xfa\x87\xdf\xae\
\x80\x22\x00\x0b\x74\x65\x73\x74\x20\x76\x65\x63\x74\x6f\x72\x20\
\x00\x20\x00\x08\x00\x01\xa1\x47\xe1\x12\xa6\x43\
\x00\x08\x00\x14\x2b\x91\xf5\x99\xfd\x9e\x90\xc3\x8c\x74\x89\xf9\x2a\xf9\xba\x53\xf0\x6b\xe7\xd7\
\x80\x28\x00\x04\xc0\x7d\x4c\x96";

#[test]
fn verifies_rfc5769_request() {
    let message = Message::parse(RFC5769_REQUEST).unwrap();
    assert_eq!(message.class(), Class::Request);
    assert!(message.is_authentic(RFC5769_PASSWORD));
    assert!(!message.is_authentic(b"wrong"));
}

#[test]
fn reads_mapped_address_from_rfc5769_response() {
    let message = Message::parse(RFC5769_IPV4_RESPONSE).unwrap();
    assert_eq!(message.class(), Class::Success);
    assert!(message.is_authentic(RFC5769_PASSWORD));
    assert_eq!(message.mapped_address(), Some("192.0.2.1:32853".parse().unwrap()));
}

#[test]
fn rejects_tampered_message() {
    let mut tampered = RFC5769_REQUEST.to_vec();
    tampered[30] ^= 1;
    assert!(!Message::parse(&tampered).unwrap().is_authentic(RFC5769_PASSWORD));
}

#[test]
fn rejects_truncated_message() {
    assert!(Message::parse(&RFC5769_REQUEST[..60]).is_none());
}

#[test]
fn signed_request_round_trips_without_data() {
    let bytes = binding_request([7; 12], Some(b"key"));
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.transaction(), [7; 12]);
    assert!(message.is_authentic(b"key"));
    assert_eq!(message.data(), None);
}

#[test]
fn unsigned_request_is_bare_header() {
    assert_eq!(binding_request([7; 12], None).len(), 20);
}

#[test]
fn success_carries_only_transaction_and_integrity() {
    let bytes = binding_success([9; 12], b"key");
    let message = Message::parse(&bytes).unwrap();
    assert_eq!(message.class(), Class::Success);
    assert_eq!(message.transaction(), [9; 12]);
    assert!(message.is_authentic(b"key"));
    assert_eq!(bytes.len(), 44);
}

#[test]
fn reads_padded_data_attribute() {
    let mut bytes = binding_request([1; 12], None);
    let payload = br#"{"wait":125}x"#;
    bytes.extend([0, 0x13, 0, payload.len() as u8]);
    bytes.extend(payload);
    bytes.extend([0; 3]);
    bytes[3] = 20;
    assert_eq!(Message::parse(&bytes).unwrap().data(), Some(&payload[..]));
}

#[test]
fn wireguard_packets_are_not_stun() {
    let mut handshake = [0u8; 148];
    handshake[0] = 1;
    assert!(!is_stun(&handshake));
    assert!(is_stun(RFC5769_REQUEST));
    assert!(!is_stun(&RFC5769_REQUEST[..19]));
}
