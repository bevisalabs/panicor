//! Provisioning commands (PROV_REQ / PROV_RSP payloads).

use crate::ProtoError;

pub const CMD_INFO: u8 = 0x01;
pub const CMD_GENKEY: u8 = 0x02;
pub const CMD_SET_CERT: u8 = 0x03;
pub const CMD_SET_CA: u8 = 0x04;
pub const CMD_SET_HOST_PIN: u8 = 0x05;
pub const CMD_COMMIT: u8 = 0x06;

pub const MAX_CERT_LEN: usize = 1000;
pub const PUBKEY_LEN: usize = 65;

pub mod status {
    pub const OK: u8 = 0;
    pub const BAD_REQUEST: u8 = 1;
    pub const WRONG_STATE: u8 = 2;
    pub const INTERNAL: u8 = 3;
    pub const LOCKED: u8 = 4;
    /// GENKEY would burn the key irreversibly, but the request did not confirm it.
    pub const CONFIRM_REQUIRED: u8 = 5;

    pub fn describe(s: u8) -> &'static str {
        match s {
            OK => "ok",
            BAD_REQUEST => "bad request",
            WRONG_STATE => "wrong state",
            INTERNAL => "internal device error",
            LOCKED => "device is locked",
            CONFIRM_REQUIRED => "generating the key is irreversible and was not confirmed",
            _ => "unknown status",
        }
    }
}

/// GENKEY request flags (one byte).
pub mod genkey {
    /// The host confirms that the device may burn a new key irreversibly (eFuse backend).
    pub const BURN_CONFIRMED: u8 = 0x01;
    const KNOWN: u8 = BURN_CONFIRMED;

    pub fn request(burn_confirmed: bool) -> [u8; 1] {
        [if burn_confirmed { BURN_CONFIRMED } else { 0 }]
    }

    /// Request data → burn confirmed. Exactly one byte, no unknown bits.
    pub fn parse(data: &[u8]) -> Result<bool, crate::ProtoError> {
        match data {
            [f] if f & !KNOWN == 0 => Ok(f & BURN_CONFIRMED != 0),
            [_] => Err(crate::ProtoError::BadValue("GENKEY flags")),
            _ => Err(crate::ProtoError::BadLength { what: "GENKEY", expected: 1, actual: data.len() }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceProvState {
    Empty,
    Key,
    Committed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBackend {
    /// Key in flash (development only).
    Software,
    /// ATECC608B secure element (ESP32-S3 firmware; dropped with the ESP32-H2 port).
    Atecc608b,
    /// P-256 key in an eFuse key block, used by the ECDSA peripheral (ESP32-H2).
    EfuseEcdsa,
}

impl KeyBackend {
    /// Whether creating the key is irreversible (needs `genkey::BURN_CONFIRMED`).
    pub fn generation_is_irreversible(self) -> bool {
        matches!(self, Self::EfuseEcdsa)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub firmware: [u8; 3],
    pub state: DeviceProvState,
    pub backend: KeyBackend,
    pub serial: [u8; 6],
}

impl Info {
    pub const LEN: usize = 11;

    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        if b.len() != Self::LEN {
            return Err(ProtoError::BadLength { what: "INFO", expected: Self::LEN, actual: b.len() });
        }
        let state = match b[3] {
            0 => DeviceProvState::Empty,
            1 => DeviceProvState::Key,
            2 => DeviceProvState::Committed,
            _ => return Err(ProtoError::BadValue("provisioning state")),
        };
        let backend = match b[4] {
            1 => KeyBackend::Software,
            2 => KeyBackend::Atecc608b,
            3 => KeyBackend::EfuseEcdsa,
            _ => return Err(ProtoError::BadValue("key backend")),
        };
        let mut serial = [0u8; 6];
        serial.copy_from_slice(&b[5..11]);
        Ok(Self { firmware: [b[0], b[1], b[2]], state, backend, serial })
    }

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0..3].copy_from_slice(&self.firmware);
        b[3] = match self.state {
            DeviceProvState::Empty => 0,
            DeviceProvState::Key => 1,
            DeviceProvState::Committed => 2,
        };
        b[4] = match self.backend {
            KeyBackend::Software => 1,
            KeyBackend::Atecc608b => 2,
            KeyBackend::EfuseEcdsa => 3,
        };
        b[5..].copy_from_slice(&self.serial);
        b
    }

    pub fn serial_hex(&self) -> String {
        crate::to_hex(&self.serial)
    }
}

/// Split a PROV_RSP payload into `(cmd, status, data)`.
pub fn split_response(payload: &[u8]) -> Result<(u8, u8, &[u8]), ProtoError> {
    if payload.len() < 2 {
        return Err(ProtoError::BadLength { what: "PROV_RSP", expected: 2, actual: payload.len() });
    }
    Ok((payload[0], payload[1], &payload[2..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genkey_flags_round_trip() {
        assert_eq!(genkey::parse(&genkey::request(true)), Ok(true));
        assert_eq!(genkey::parse(&genkey::request(false)), Ok(false));
    }

    #[test]
    fn genkey_flags_are_strict() {
        assert!(genkey::parse(&[]).is_err(), "the flag byte is mandatory");
        assert!(genkey::parse(&[0x02]).is_err(), "unknown bits");
        assert!(genkey::parse(&[0x01, 0x00]).is_err(), "trailing data");
    }

    #[test]
    fn info_backend_codes() {
        for (backend, code) in [(KeyBackend::Software, 1), (KeyBackend::Atecc608b, 2), (KeyBackend::EfuseEcdsa, 3)] {
            let i = Info { firmware: [1, 2, 3], state: DeviceProvState::Empty, backend, serial: [0; 6] };
            let b = i.encode();
            assert_eq!(b[4], code);
            assert_eq!(Info::decode(&b), Ok(i));
        }
        assert!(KeyBackend::EfuseEcdsa.generation_is_irreversible());
        assert!(!KeyBackend::Software.generation_is_irreversible());
    }
}
