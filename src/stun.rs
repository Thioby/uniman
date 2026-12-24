use ring::hmac;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const HEADER: usize = 20;
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const MESSAGE_INTEGRITY: u16 = 0x0008;
const DATA: u16 = 0x0013;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

pub type Transaction = [u8; 12];

#[derive(Debug, PartialEq)]
pub enum Class {
    Request,
    Success,
    Other,
}

pub struct Message<'a> {
    bytes: &'a [u8],
}

impl<'a> Message<'a> {
    pub fn parse(datagram: &'a [u8]) -> Option<Self> {
        if !is_stun(datagram) {
            return None;
        }
        let length = usize::from(u16_at(datagram, 2));
        let bytes = datagram.get(..HEADER + length)?;
        let mut offset = HEADER;
        while offset < bytes.len() {
            let header = bytes.get(offset..offset + 4)?;
            offset += 4 + padded(usize::from(u16_at(header, 2)));
        }
        (offset == bytes.len()).then_some(Self { bytes })
    }

    pub fn class(&self) -> Class {
        match u16_at(self.bytes, 0) {
            BINDING_REQUEST => Class::Request,
            BINDING_SUCCESS => Class::Success,
            _ => Class::Other,
        }
    }

    pub fn transaction(&self) -> Transaction {
        self.bytes[8..HEADER].try_into().expect("header was validated")
    }

    pub fn is_authentic(&self, key: &[u8]) -> bool {
        let Some((offset, tag)) = self.attribute(MESSAGE_INTEGRITY) else { return false };
        let mut signed = self.bytes[..offset].to_vec();
        set_length(&mut signed, offset + 24 - HEADER);
        hmac::verify(&hmac_key(key), &signed, tag).is_ok()
    }

    pub fn data(&self) -> Option<&'a [u8]> {
        self.attribute(DATA).map(|(_, value)| value)
    }

    pub fn mapped_address(&self) -> Option<SocketAddr> {
        let (_, value) = self.attribute(XOR_MAPPED_ADDRESS)?;
        let port = u16_at(value.get(2..4)?, 0) ^ 0x2112;
        let mut address = value[4..].to_vec();
        address.iter_mut().zip(&self.bytes[4..HEADER]).for_each(|(byte, mask)| *byte ^= mask);
        let ip = match value[1] {
            1 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(address).ok()?)),
            2 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(address).ok()?)),
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }

    fn attribute(&self, wanted: u16) -> Option<(usize, &'a [u8])> {
        let mut offset = HEADER;
        while offset < self.bytes.len() {
            let length = usize::from(u16_at(self.bytes, offset + 2));
            if u16_at(self.bytes, offset) == wanted {
                return Some((offset, &self.bytes[offset + 4..offset + 4 + length]));
            }
            offset += 4 + padded(length);
        }
        None
    }
}

#[inline]
pub fn is_stun(datagram: &[u8]) -> bool {
    datagram.len() >= HEADER && datagram[0] <= 1 && datagram[4..8] == COOKIE
}

pub fn binding_request(transaction: Transaction, key: Option<&[u8]>) -> Vec<u8> {
    let message = header(BINDING_REQUEST, transaction);
    match key {
        Some(key) => sign(message, key),
        None => message,
    }
}

pub fn binding_success(transaction: Transaction, key: &[u8]) -> Vec<u8> {
    sign(header(BINDING_SUCCESS, transaction), key)
}

fn header(kind: u16, transaction: Transaction) -> Vec<u8> {
    let mut message = Vec::with_capacity(HEADER + 24);
    message.extend(kind.to_be_bytes());
    message.extend([0, 0]);
    message.extend(COOKIE);
    message.extend(transaction);
    message
}

fn sign(mut message: Vec<u8>, key: &[u8]) -> Vec<u8> {
    let length = message.len() + 24 - HEADER;
    set_length(&mut message, length);
    let tag = hmac::sign(&hmac_key(key), &message);
    message.extend(MESSAGE_INTEGRITY.to_be_bytes());
    message.extend(20u16.to_be_bytes());
    message.extend(tag.as_ref());
    message
}

fn hmac_key(key: &[u8]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key)
}

fn set_length(message: &mut [u8], length: usize) {
    message[2..4].copy_from_slice(&(length as u16).to_be_bytes());
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn padded(length: usize) -> usize {
    length.next_multiple_of(4)
}
