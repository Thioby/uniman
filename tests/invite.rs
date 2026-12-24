use uniman::invite::{device_token, parse_invite};

const UUID: &str = "123e4567-e89b-12d3-a456-426614174000";

#[test]
fn accepts_teleport_link() {
    let link = format!("https://teleport.ui.link/{UUID}");
    assert_eq!(parse_invite(&link).unwrap(), UUID);
}

#[test]
fn normalizes_bare_uuid_to_lowercase() {
    assert_eq!(parse_invite(&UUID.to_uppercase()).unwrap(), UUID);
}

#[test]
fn rejects_foreign_host() {
    assert!(parse_invite(&format!("https://evil.example/{UUID}")).is_err());
}

#[test]
fn rejects_malformed_uuid() {
    assert!(parse_invite("https://teleport.ui.link/123e4567").is_err());
    assert!(parse_invite("123e4567-e89b-12d3-a456-42661417400g").is_err());
}

#[test]
fn rejects_query_string() {
    assert!(parse_invite(&format!("https://teleport.ui.link/{UUID}?a=1")).is_err());
}

#[test]
fn derives_device_token_matching_openssl() {
    assert_eq!(device_token(UUID), "AgaXibvD8XtXgrkg7UYF5lnnjyIr3quSCrRou1EYvg9SwwLbejsK7gLsehKCWI19mGPF9Fcnxu2pzZuyMtIoNw");
}
