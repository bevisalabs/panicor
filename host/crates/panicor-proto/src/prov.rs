//! Provisioning commands (PROV_REQ / PROV_RSP payloads).

use crate::ProtoError;

pub const CMD_INFO: u8 = 0x01;
pub const CMD_GENKEY: u8 = 0x02;
pub const CMD_SET_CERT: u8 = 0x03;
pub const CMD_SET_CA: u8 = 0x04;
pub const CMD_SET_HOST_PIN: u8 = 0x05;
pub const CMD_COMMIT: u8 = 0x06;
// 0x07 (SET_PUBKEY, ESP32-H2 only) removed in protocol v11.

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
    // 6 (public key unknown, ESP32-H2 only) removed in protocol v11.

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
    /// P-256 key in an eFuse key block, used by the ECDSA peripheral (ESP32-C5).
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
    pub security: SecurityReport,
}

/// The security eFuses as the device reads them (docs/protocol.md "Security report", PLAN.md
/// C30b): reported before enrolment, so the host can check the release state without esptool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SecurityReport {
    /// `app::state_flag` bits, as in STATUS.
    pub flags: u16,
    /// `efuse::*` bits.
    pub efuse: u16,
    /// Set bits of `SPI_BOOT_CRYPT_CNT` (3 = release).
    pub crypt_cnt: u8,
    /// Set bits of the `SECURE_VERSION` eFuse (anti-rollback).
    pub secure_version: u8,
    /// `KEY_PURPOSE_0..5`.
    pub key_purpose: [u8; 6],
    /// `RD_DIS` (bit n: BLOCK4+n not readable by software).
    pub rd_dis: u8,
    /// Secure version of the running app.
    pub app_secure_version: u16,
    /// `EFUSE_RD_RS_ERR0/1`: 4 bits per block from BLOCK1 (3 bits error count, bit 3 fail).
    pub rs_err: [u32; 2],
    pub bootloader_version: u32,
}

pub mod efuse {
    pub const SECURE_BOOT_EN: u16 = 1 << 0;
    pub const DIS_DIRECT_BOOT: u16 = 1 << 1;
    pub const DIS_DOWNLOAD_MODE: u16 = 1 << 2;
    pub const ENABLE_SECURITY_DOWNLOAD: u16 = 1 << 3;
    pub const DIS_DOWNLOAD_MANUAL_ENCRYPT: u16 = 1 << 4;
    pub const DIS_PAD_JTAG: u16 = 1 << 5;
    pub const DIS_USB_JTAG: u16 = 1 << 6;
    pub const SOFT_DIS_JTAG: u16 = 1 << 7;
    pub const REVOKE0: u16 = 1 << 8;
    pub const REVOKE1: u16 = 1 << 9;
    pub const REVOKE2: u16 = 1 << 10;
    pub const AGGRESSIVE_REVOKE: u16 = 1 << 11;
    pub const WR_DIS_CRYPT_CNT: u16 = 1 << 12;
    // bit 13: reserved (ECDSA_FORCE_USE_HARDWARE_K of the ESP32-H2 until protocol v10)
    pub const DIS_USB_SERIAL_JTAG_ROM_PRINT: u16 = 1 << 14;

    pub const NAMES: [&str; 15] = [
        "SECURE_BOOT_EN",
        "DIS_DIRECT_BOOT",
        "DIS_DOWNLOAD_MODE",
        "ENABLE_SECURITY_DOWNLOAD",
        "DIS_DOWNLOAD_MANUAL_ENCRYPT",
        "DIS_PAD_JTAG",
        "DIS_USB_JTAG",
        "SOFT_DIS_JTAG",
        "SECURE_BOOT_KEY_REVOKE0",
        "SECURE_BOOT_KEY_REVOKE1",
        "SECURE_BOOT_KEY_REVOKE2",
        "SECURE_BOOT_AGGRESSIVE_REVOKE",
        "WR_DIS.SPI_BOOT_CRYPT_CNT",
        "reserved bit 13",
        "DIS_USB_SERIAL_JTAG_ROM_PRINT",
    ];

    /// The eFuse key purposes (ESP32-C5).
    pub fn purpose_name(p: u8) -> &'static str {
        match p {
            0 => "USER",
            1 => "ECDSA_KEY_P256",
            4 => "XTS_AES_128_KEY",
            5 => "HMAC_DOWN_ALL",
            6 => "HMAC_DOWN_JTAG",
            7 => "HMAC_DOWN_DIGITAL_SIGNATURE",
            8 => "HMAC_UP",
            9 => "SECURE_BOOT_DIGEST0",
            10 => "SECURE_BOOT_DIGEST1",
            11 => "SECURE_BOOT_DIGEST2",
            12 => "KM_INIT_KEY",
            15 => "XTS_AES_128_PSRAM_KEY",
            16 => "ECDSA_KEY_P192",
            17 => "ECDSA_KEY_P384_L",
            18 => "ECDSA_KEY_P384_H",
            _ => "RESERVED",
        }
    }
}

impl SecurityReport {
    pub const LEN: usize = 32;

    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        if b.len() != Self::LEN {
            return Err(ProtoError::BadLength { what: "security report", expected: Self::LEN, actual: b.len() });
        }
        if b[13] != 0 || b[28..32].iter().any(|&x| x != 0) {
            return Err(ProtoError::BadValue("security report padding"));
        }
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut key_purpose = [0u8; 6];
        key_purpose.copy_from_slice(&b[6..12]);
        Ok(Self {
            flags: u16_at(0),
            efuse: u16_at(2),
            crypt_cnt: b[4],
            secure_version: b[5],
            key_purpose,
            rd_dis: b[12],
            app_secure_version: u16_at(14),
            rs_err: [u32_at(16), u32_at(20)],
            bootloader_version: u32_at(24),
        })
    }

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0..2].copy_from_slice(&self.flags.to_le_bytes());
        b[2..4].copy_from_slice(&self.efuse.to_le_bytes());
        b[4] = self.crypt_cnt;
        b[5] = self.secure_version;
        b[6..12].copy_from_slice(&self.key_purpose);
        b[12] = self.rd_dis;
        b[14..16].copy_from_slice(&self.app_secure_version.to_le_bytes());
        b[16..20].copy_from_slice(&self.rs_err[0].to_le_bytes());
        b[20..24].copy_from_slice(&self.rs_err[1].to_le_bytes());
        b[24..28].copy_from_slice(&self.bootloader_version.to_le_bytes());
        b
    }

    /// Error count and fail bit of an eFuse block (BLOCK1..BLOCK10); `None` for others.
    pub fn rs_errors(&self, block: usize) -> Option<(u8, bool)> {
        if !(1..=10).contains(&block) {
            return None;
        }
        let i = block - 1;
        let nibble = (self.rs_err[i / 8] >> (4 * (i % 8))) & 0xF;
        Some(((nibble & 7) as u8, nibble & 8 != 0))
    }

    /// The eFuse-derived STATUS flags (Secure Boot, flash encryption release, JTAG off, secure
    /// download), by the firmware's rules (`pc_security.c`): flash encryption needs the full,
    /// write-protected counter and no manual encryption; JTAG both hard disables and an odd
    /// soft-disable count.
    pub fn derived_flags(&self) -> u16 {
        use crate::app::state_flag;
        let has = |b: u16| self.efuse & b == b;
        let mut f = 0;
        if has(efuse::SECURE_BOOT_EN) {
            f |= state_flag::SECURE_BOOT;
        }
        if self.crypt_cnt == 3 && has(efuse::WR_DIS_CRYPT_CNT | efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT) {
            f |= state_flag::FLASH_ENCRYPTION;
        }
        if has(efuse::DIS_PAD_JTAG | efuse::DIS_USB_JTAG | efuse::SOFT_DIS_JTAG) {
            f |= state_flag::JTAG_DISABLED;
        }
        if self.efuse & (efuse::DIS_DOWNLOAD_MODE | efuse::ENABLE_SECURITY_DOWNLOAD) != 0 {
            f |= state_flag::SECURE_DOWNLOAD;
        }
        f
    }

    /// What is missing for the release state (PLAN.md C30): empty when the chip is locked
    /// down. `rd_dis` and the digests are checked per key purpose. The flags the firmware
    /// reports must agree with its eFuses: after enrolment the host sees only the flags.
    pub fn release_gaps(&self) -> Vec<String> {
        use crate::app::state_flag;
        let mut gaps = vec![];
        let mask = state_flag::SECURE_BOOT | state_flag::FLASH_ENCRYPTION | state_flag::JTAG_DISABLED | state_flag::SECURE_DOWNLOAD;
        if self.flags & mask != self.derived_flags() {
            gaps.push(format!(
                "the firmware reports the flags {} but its eFuses give {}",
                state_flag::describe(self.flags & mask),
                state_flag::describe(self.derived_flags())
            ));
        }
        let need = [
            (efuse::SECURE_BOOT_EN, "Secure Boot"),
            (efuse::DIS_DOWNLOAD_MODE, "ROM download mode disabled"),
            (efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT, "manual flash encryption disabled"),
            (efuse::DIS_PAD_JTAG, "pad JTAG disabled"),
            (efuse::DIS_USB_JTAG, "USB JTAG disabled"),
            (efuse::SOFT_DIS_JTAG, "soft JTAG disabled"),
            (efuse::WR_DIS_CRYPT_CNT, "flash encryption counter write-protected"),
        ];
        for (bit, what) in need {
            if self.efuse & bit == 0 {
                gaps.push(what.to_string());
            }
        }
        if self.efuse & efuse::AGGRESSIVE_REVOKE != 0 {
            gaps.push("aggressive key revocation is on (one failed check revokes a key)".into());
        }
        if self.crypt_cnt != 3 {
            gaps.push(format!("flash encryption release (counter {} of 3)", self.crypt_cnt));
        }
        let digests: Vec<usize> = (0..6).filter(|&k| (9..=11).contains(&self.key_purpose[k])).collect();
        if digests.is_empty() {
            gaps.push("no Secure Boot key digest".into());
        }
        let revoke = [efuse::REVOKE0, efuse::REVOKE1, efuse::REVOKE2];
        for (slot, bit) in revoke.iter().enumerate() {
            let used = self.key_purpose.contains(&(9 + slot as u8));
            if !used && self.efuse & bit == 0 {
                gaps.push(format!("unused Secure Boot digest slot {slot} not revoked"));
            }
        }
        for k in 0..6 {
            // device key, flash encryption key, TEE storage key
            if matches!(self.key_purpose[k], 1 | 4 | 8) && self.rd_dis & (1 << k) == 0 {
                gaps.push(format!("KEY{k} ({}) readable", efuse::purpose_name(self.key_purpose[k])));
            }
        }
        if !self.key_purpose.contains(&4) {
            gaps.push("no flash encryption key".into());
        }
        // release boards keep their TEE secure storage under an eFuse key (PLAN.md C46 step 5)
        if !self.key_purpose.contains(&8) {
            gaps.push("no TEE storage key (HMAC_UP)".into());
        }
        for block in 1..=10 {
            if let Some((_, true)) = self.rs_errors(block) {
                gaps.push(format!("BLOCK{block}: uncorrectable eFuse error"));
            }
        }
        gaps
    }
}

impl Info {
    pub const LEN: usize = 11 + SecurityReport::LEN;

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
            3 => KeyBackend::EfuseEcdsa,
            _ => return Err(ProtoError::BadValue("key backend")),
        };
        let mut serial = [0u8; 6];
        serial.copy_from_slice(&b[5..11]);
        let security = SecurityReport::decode(&b[11..])?;
        Ok(Self { firmware: [b[0], b[1], b[2]], state, backend, serial, security })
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
            KeyBackend::EfuseEcdsa => 3,
        };
        b[5..11].copy_from_slice(&self.serial);
        b[11..].copy_from_slice(&self.security.encode());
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
        for (backend, code) in [(KeyBackend::Software, 1), (KeyBackend::EfuseEcdsa, 3)] {
            let i = Info { firmware: [1, 2, 3], state: DeviceProvState::Empty, backend, serial: [0; 6], security: SecurityReport::default() };
            let b = i.encode();
            assert_eq!(b[4], code);
            assert_eq!(Info::decode(&b), Ok(i));
        }
        assert!(KeyBackend::EfuseEcdsa.generation_is_irreversible());
        assert!(!KeyBackend::Software.generation_is_irreversible());
        // 2 was the ATECC608B of the ESP32-S3 design: reserved, never sent
        let mut b = Info { firmware: [1, 2, 3], state: DeviceProvState::Empty, backend: KeyBackend::Software, serial: [0; 6], security: SecurityReport::default() }.encode();
        b[4] = 2;
        assert!(Info::decode(&b).is_err());
    }

    #[test]
    fn security_report_and_release_gaps() {
        use crate::app::state_flag;
        let mut r = SecurityReport {
            flags: state_flag::SECURE_BOOT | state_flag::FLASH_ENCRYPTION | state_flag::JTAG_DISABLED | state_flag::SECURE_DOWNLOAD,
            efuse: efuse::SECURE_BOOT_EN
                | efuse::DIS_DIRECT_BOOT
                | efuse::DIS_DOWNLOAD_MODE
                | efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT
                | efuse::DIS_PAD_JTAG
                | efuse::DIS_USB_JTAG
                | efuse::SOFT_DIS_JTAG
                | efuse::REVOKE2
                | efuse::WR_DIS_CRYPT_CNT,
            crypt_cnt: 3,
            secure_version: 1,
            key_purpose: [9, 10, 4, 1, 8, 0],
            rd_dis: 0b11100,
            app_secure_version: 1,
            rs_err: [0, 0],
            bootloader_version: 1,
        };
        assert_eq!(SecurityReport::decode(&r.encode()), Ok(r));
        assert!(r.release_gaps().is_empty(), "{:?}", r.release_gaps());
        // the TEE storage key (C46): missing, or readable
        let mut no_tee = r;
        no_tee.key_purpose[4] = 0;
        assert!(no_tee.release_gaps().join(";").contains("no TEE storage key"));
        no_tee.key_purpose[4] = 8;
        no_tee.rd_dis = 0b1100;
        assert!(no_tee.release_gaps().join(";").contains("KEY4 (HMAC_UP) readable"), "{:?}", no_tee.release_gaps());
        // the development devkit of 2026-11-29: KEY2 with one corrected error
        let mut dev = r;
        dev.flags = state_flag::SECURE_BOOT;
        dev.efuse = efuse::SECURE_BOOT_EN | efuse::DIS_DIRECT_BOOT;
        dev.crypt_cnt = 1;
        dev.key_purpose = [1, 9, 4, 0, 0, 0];
        dev.rd_dis = 0b101;
        dev.rs_err = [0x0010_0000, 0];
        assert_eq!(dev.rs_errors(6), Some((1, false)));
        let g = dev.release_gaps().join("; ");
        for want in ["ROM download mode", "pad JTAG", "release (counter 1 of 3)", "slot 1 not revoked", "slot 2 not revoked"] {
            assert!(g.contains(want), "{want}: {g}");
        }
        assert!(!g.contains("slot 0"), "{g}");
        assert!(!g.contains("firmware reports"), "{g}");
        r.rs_err = [0x0008_0000, 0]; // BLOCK5 failed
        assert!(r.release_gaps().join(";").contains("BLOCK5: uncorrectable"));
        let mut b = r.encode();
        b[30] = 1;
        assert!(SecurityReport::decode(&b).is_err());
    }

    /// The same cases as `test_security_flags` in firmware/components/panicor_core/test.
    #[test]
    fn flags_follow_the_efuses_by_the_firmware_rules() {
        use crate::app::state_flag as sf;
        let locked = SecurityReport {
            efuse: efuse::SECURE_BOOT_EN
                | efuse::DIS_DOWNLOAD_MODE
                | efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT
                | efuse::DIS_PAD_JTAG
                | efuse::DIS_USB_JTAG
                | efuse::SOFT_DIS_JTAG
                | efuse::WR_DIS_CRYPT_CNT,
            crypt_cnt: 3,
            ..Default::default()
        };
        let all = sf::SECURE_BOOT | sf::FLASH_ENCRYPTION | sf::JTAG_DISABLED | sf::SECURE_DOWNLOAD;
        assert_eq!(locked.derived_flags(), all);
        assert_eq!(SecurityReport::default().derived_flags(), 0);
        let without = |e: u16| SecurityReport { efuse: locked.efuse & !e, ..locked }.derived_flags();
        assert_eq!(without(efuse::SECURE_BOOT_EN), all & !sf::SECURE_BOOT);
        for e in [efuse::WR_DIS_CRYPT_CNT, efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT] {
            assert_eq!(without(e), all & !sf::FLASH_ENCRYPTION);
        }
        for e in [efuse::DIS_PAD_JTAG, efuse::DIS_USB_JTAG, efuse::SOFT_DIS_JTAG] {
            assert_eq!(without(e), all & !sf::JTAG_DISABLED);
        }
        assert_eq!(without(efuse::DIS_DOWNLOAD_MODE), all & !sf::SECURE_DOWNLOAD);
        let secure_dl = SecurityReport { efuse: (locked.efuse & !efuse::DIS_DOWNLOAD_MODE) | efuse::ENABLE_SECURITY_DOWNLOAD, ..locked };
        assert_eq!(secure_dl.derived_flags(), all);
        assert_eq!(SecurityReport { crypt_cnt: 1, ..locked }.derived_flags(), all & !sf::FLASH_ENCRYPTION);

        // a firmware whose flags claim more than its eFuses is a release gap
        let liar = SecurityReport { flags: all, efuse: locked.efuse & !efuse::SOFT_DIS_JTAG, ..locked };
        assert!(liar.release_gaps().iter().any(|g| g.contains("firmware reports")), "{:?}", liar.release_gaps());
        let honest = SecurityReport { flags: all, ..locked };
        assert!(!honest.release_gaps().iter().any(|g| g.contains("firmware reports")));
    }
}
