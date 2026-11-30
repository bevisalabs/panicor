//! Link layer framing over the CDC-ACM byte stream.

use crate::ProtoError;

pub const MAGIC: [u8; 2] = [0x50, 0x4B];
pub const HEADER_LEN: usize = 5;
pub const MAX_PAYLOAD: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Hello = 0x01,
    HelloAck = 0x02,
    Tls = 0x03,
    ProvReq = 0x04,
    ProvRsp = 0x05,
}

impl TryFrom<u8> for Kind {
    type Error = ProtoError;
    fn try_from(v: u8) -> Result<Self, ProtoError> {
        Ok(match v {
            0x01 => Self::Hello,
            0x02 => Self::HelloAck,
            0x03 => Self::Tls,
            0x04 => Self::ProvReq,
            0x05 => Self::ProvRsp,
            other => return Err(ProtoError::UnknownKind(other)),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Session = 1,
    Provision = 2,
    /// Frozen since 1.0: only the update messages, version `UPDATE_PROTOCOL_VERSION`.
    Update = 3,
}

impl Mode {
    /// The HELLO version for this mode.
    pub fn version(self) -> u8 {
        match self {
            Self::Update => crate::UPDATE_PROTOCOL_VERSION,
            _ => crate::PROTOCOL_VERSION,
        }
    }
}

/// HELLO_ACK status codes.
pub mod ack {
    pub const OK: u8 = 0;
    pub const UNSUPPORTED_VERSION: u8 = 1;
    pub const UNSUPPORTED_MODE: u8 = 2;
    pub const NOT_PROVISIONED: u8 = 3;
    pub const LOCKED: u8 = 4;

    pub fn describe(status: u8) -> &'static str {
        match status {
            OK => "ok",
            UNSUPPORTED_VERSION => "unsupported protocol version",
            UNSUPPORTED_MODE => "unsupported mode",
            NOT_PROVISIONED => "device is not provisioned",
            LOCKED => "device is locked (already provisioned)",
            _ => "unknown status",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub payload: Vec<u8>,
}

/// Append one encoded frame to `out`.
pub fn encode(kind: Kind, payload: &[u8], out: &mut Vec<u8>) -> Result<(), ProtoError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(ProtoError::Oversize(payload.len()));
    }
    out.extend_from_slice(&MAGIC);
    out.push(kind as u8);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

pub fn hello(mode: Mode) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 2);
    encode(Kind::Hello, &[mode.version(), mode as u8], &mut out).expect("small");
    out
}

/// Parsed HELLO_ACK payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelloAck {
    pub version: u8,
    pub mode: u8,
    pub status: u8,
}

impl HelloAck {
    pub fn decode(payload: &[u8]) -> Result<Self, ProtoError> {
        if payload.len() != 3 {
            return Err(ProtoError::BadLength { what: "HELLO_ACK", expected: 3, actual: payload.len() });
        }
        Ok(Self { version: payload[0], mode: payload[1], status: payload[2] })
    }

    pub fn encode(&self) -> [u8; 3] {
        [self.version, self.mode, self.status]
    }
}

/// Strict incremental decoder: any malformed header is an error. Only the host's HELLO phase
/// resynchronises ([`Decoder::resync`], or a fresh decoder on a HELLO retry): before
/// HELLO_ACK the device may still be sending the previous session; inside a session there
/// is no resync.
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Drop at least one byte, then everything up to the next possible frame start (MAGIC).
    pub fn resync(&mut self) {
        let start = (1..self.buf.len())
            .find(|&i| self.buf[i] == MAGIC[0] && self.buf.get(i + 1).is_none_or(|&b| b == MAGIC[1]))
            .unwrap_or(self.buf.len());
        self.buf.drain(..start);
    }

    /// Bytes buffered but not yet returned as a frame.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, ProtoError> {
        if self.buf.len() < HEADER_LEN {
            // Still validate the magic as early as possible.
            if let Some(i) = (0..self.buf.len().min(2)).find(|&i| self.buf[i] != MAGIC[i]) {
                let mut m = [0u8; 2];
                m[..=i].copy_from_slice(&self.buf[..=i]);
                return Err(ProtoError::BadMagic(m));
            }
            return Ok(None);
        }
        if self.buf[0..2] != MAGIC {
            return Err(ProtoError::BadMagic([self.buf[0], self.buf[1]]));
        }
        let kind = Kind::try_from(self.buf[2])?;
        let len = crate::rd_u16(&self.buf, 3) as usize;
        if len > MAX_PAYLOAD {
            return Err(ProtoError::Oversize(len));
        }
        if self.buf.len() < HEADER_LEN + len {
            return Ok(None);
        }
        let payload = self.buf[HEADER_LEN..HEADER_LEN + len].to_vec();
        self.buf.drain(..HEADER_LEN + len);
        Ok(Some(Frame { kind, payload }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resync_finds_the_next_frame() {
        let mut wire = vec![0x17, 0x03, MAGIC[0], 0x00, 0xff];
        encode(Kind::HelloAck, &[2, 1, 0], &mut wire).unwrap();
        let mut d = Decoder::new();
        d.push(&wire);
        let mut skipped = 0;
        let f = loop {
            match d.next_frame() {
                Ok(Some(f)) => break f,
                Ok(None) => panic!("frame expected"),
                Err(_) => {
                    d.resync();
                    skipped += 1;
                }
            }
        };
        assert_eq!(f.kind, Kind::HelloAck);
        assert!(skipped >= 1);
        d.push(&[MAGIC[0]]);
        d.resync();
        assert_eq!(d.pending(), 0, "a lone byte is dropped");
    }

    #[test]
    fn roundtrip_and_split_delivery() {
        let mut wire = Vec::new();
        encode(Kind::Tls, &[1, 2, 3], &mut wire).unwrap();
        encode(Kind::Hello, &[1, 1], &mut wire).unwrap();
        let mut d = Decoder::new();
        for b in &wire {
            d.push(std::slice::from_ref(b));
        }
        assert_eq!(d.next_frame().unwrap().unwrap(), Frame { kind: Kind::Tls, payload: vec![1, 2, 3] });
        assert_eq!(d.next_frame().unwrap().unwrap(), Frame { kind: Kind::Hello, payload: vec![1, 1] });
        assert_eq!(d.next_frame().unwrap(), None);
    }

    #[test]
    fn rejects_bad_magic_early() {
        let mut d = Decoder::new();
        d.push(&[0x50, 0x00]);
        assert!(matches!(d.next_frame(), Err(ProtoError::BadMagic(_))));
        let mut d = Decoder::new();
        d.push(&[0x00]);
        assert!(matches!(d.next_frame(), Err(ProtoError::BadMagic(_))));
    }

    #[test]
    fn rejects_oversize_and_unknown_kind() {
        let mut d = Decoder::new();
        d.push(&[0x50, 0x4B, 0x03, 0x01, 0x04]);
        assert_eq!(d.next_frame(), Err(ProtoError::Oversize(0x401)));
        let mut d = Decoder::new();
        d.push(&[0x50, 0x4B, 0x09, 0x00, 0x00]);
        assert_eq!(d.next_frame(), Err(ProtoError::UnknownKind(9)));
        assert!(encode(Kind::Tls, &[0u8; MAX_PAYLOAD + 1], &mut Vec::new()).is_err());
    }
}
