//! Transport for panicor: serial/pty port, link framing, pinned mutual TLS 1.3 session.

pub mod attest;
pub mod challenge;
pub mod framed;
pub mod fsutil;
pub mod ids;
pub mod json;
pub mod provider;
pub mod record;
pub mod role;
pub mod serial;
pub mod usbpath;
pub mod session;
pub mod tls;

use std::fmt;
use std::io;

use panicor_proto::ProtoError;

#[derive(Debug)]
pub enum LinkError {
    Timeout,
    Interrupted,
    Eof,
    Io(io::Error),
    Proto(ProtoError),
    Tls(rustls::Error),
    Unexpected(&'static str),
    /// HELLO_ACK with a non-OK status (`panicor_proto::link::ack`).
    Refused(u8),
    PeerClosed,
}

impl LinkError {
    pub(crate) fn from_io(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::TimedOut => Self::Timeout,
            io::ErrorKind::Interrupted => Self::Interrupted,
            io::ErrorKind::UnexpectedEof => Self::Eof,
            _ => Self::Io(e),
        }
    }
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => write!(f, "timeout"),
            Self::Interrupted => write!(f, "interrupted"),
            Self::Eof => write!(f, "device disconnected"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Proto(e) => write!(f, "protocol error: {e}"),
            Self::Tls(e) => write!(f, "TLS error: {e}"),
            Self::Unexpected(what) => write!(f, "unexpected: {what}"),
            Self::Refused(status) => write!(f, "device refused: {}", panicor_proto::link::ack::describe(*status)),
            Self::PeerClosed => write!(f, "peer closed the session"),
        }
    }
}

impl std::error::Error for LinkError {}

impl From<ProtoError> for LinkError {
    fn from(e: ProtoError) -> Self {
        Self::Proto(e)
    }
}

impl From<rustls::Error> for LinkError {
    fn from(e: rustls::Error) -> Self {
        Self::Tls(e)
    }
}

/// SHA-256 over certificate DER: the pinned fingerprint format.
pub fn fingerprint(der: &[u8]) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, der);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

/// Parse a 64-digit hex fingerprint (colons allowed).
pub fn parse_fingerprint(s: &str) -> Option<[u8; 32]> {
    let cleaned: String = s.chars().filter(|c| *c != ':').collect();
    let v = panicor_proto::parse_hex(&cleaned)?;
    v.try_into().ok()
}
