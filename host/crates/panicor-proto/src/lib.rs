//! panicor wire protocol (`PROTOCOL_VERSION`; the update mode: `UPDATE_PROTOCOL_VERSION`, frozen).
//! See `docs/protocol.md`.
//!
//! Pure data handling without I/O, so it can be tested against the shared test vectors.

pub mod app;
pub mod link;
pub mod prov;

use std::fmt;

/// Protocol version carried in HELLO / HELLO_ACK.
pub const PROTOCOL_VERSION: u8 = 10;
/// Update mode (docs/protocol.md "Update mode"): FROZEN since firmware 1.0. HELLO in mode
/// `Update` carries this version whatever `PROTOCOL_VERSION` is, so any host can update any
/// dongle from 1.0 on. Never change it, nor the update messages.
pub const UPDATE_PROTOCOL_VERSION: u8 = 1;

/// Errors while decoding or validating protocol data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    BadMagic([u8; 2]),
    UnknownKind(u8),
    Oversize(usize),
    UnknownType(u8),
    BadLength { what: &'static str, expected: usize, actual: usize },
    BadValue(&'static str),
    InvalidConfig(&'static str),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic(m) => write!(f, "bad link magic {:02x}{:02x}", m[0], m[1]),
            Self::UnknownKind(k) => write!(f, "unknown link frame kind 0x{k:02x}"),
            Self::Oversize(n) => write!(f, "link payload too large ({n} bytes)"),
            Self::UnknownType(t) => write!(f, "unknown message type 0x{t:02x}"),
            Self::BadLength { what, expected, actual } => {
                write!(f, "{what}: expected {expected} bytes, got {actual}")
            }
            Self::BadValue(what) => write!(f, "invalid value: {what}"),
            Self::InvalidConfig(what) => write!(f, "invalid config: {what}"),
        }
    }
}

impl std::error::Error for ProtoError {}

pub(crate) fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

pub(crate) fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub(crate) fn rd_i32(b: &[u8], o: usize) -> i32 {
    rd_u32(b, o) as i32
}

pub(crate) fn rd_i16(b: &[u8], o: usize) -> i16 {
    rd_u16(b, o) as i16
}

/// Parse a hex string (whitespace allowed). Used for fingerprints and test vectors.
pub fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if digits.len() % 2 != 0 {
        return None;
    }
    digits
        .chunks(2)
        .map(|p| {
            let hi = (p[0] as char).to_digit(16)?;
            let lo = (p[1] as char).to_digit(16)?;
            Some((hi * 16 + lo) as u8)
        })
        .collect()
}

/// Lower-case hex encoding.
pub fn to_hex(data: &[u8]) -> String {
    use fmt::Write;
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(s, "{b:02x}");
    }
    s
}
