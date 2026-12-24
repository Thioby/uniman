use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use ring::digest;

const SALT: &[u8] = b"52D1FCE0AE4E5E5C8EF15BAE64A0FA570257BD6F48C7F9CD3FC82A26DB5E2976496A27971D7C23C6E6628E712C4E944BBD6DB79AACBA2369D31EB6438AD422FA";

pub fn parse_invite(invite: &str) -> Result<String, String> {
    let invite = invite.trim();
    let uuid = invite.strip_prefix("https://teleport.ui.link/").unwrap_or(invite).to_ascii_lowercase();
    if is_uuid(&uuid) { Ok(uuid) } else { Err("expected https://teleport.ui.link/<UUID>".into()) }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

pub fn device_token(uuid: &str) -> String {
    let params = scrypt::Params::new(14, 8, 1).expect("constant scrypt parameters are valid");
    let mut derived = [0; 64];
    scrypt::scrypt(uuid.as_bytes(), SALT, &params, &mut derived).expect("64 bytes is a valid scrypt output");
    BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA512, &derived))
}
