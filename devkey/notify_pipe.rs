//! Private one-byte events between the bundled notify process and the Mac UI.
//! Never transfer an application message, path, credential, token or error text.
pub const START: u8 = 1;
pub const KEYCHAIN: u8 = 2;
pub const KEY_FAILED: u8 = 3;
pub const UNAVAILABLE: u8 = 4;
pub const WAITING: u8 = 5;
pub const REGISTERED: u8 = 6;
pub const ACCEPTED: u8 = 7;
pub const REJECTED: u8 = 8;
pub const UNCONFIRMED: u8 = 9;
pub const ENDED: u8 = 10;

pub fn identifier(s: &str) -> bool {
    s.len() == 10
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}
