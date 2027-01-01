//! Application messages carried inside the TLS session.

use crate::{rd_i16, rd_i32, rd_u16, rd_u32, ProtoError};

pub const TYPE_TELEMETRY: u8 = 0x01;
pub const TYPE_STATUS: u8 = 0x02;
pub const TYPE_RESPONSE: u8 = 0x03;
pub const TYPE_CONFIG: u8 = 0x10;
pub const TYPE_CHALLENGE: u8 = 0x11;
pub const TYPE_UPDATE_ACK: u8 = 0x04;
pub const TYPE_UPDATE_BEGIN: u8 = 0x12;
pub const TYPE_UPDATE_DATA: u8 = 0x13;
pub const TYPE_UPDATE_END: u8 = 0x14;
/// Update mode (frozen since 1.0).
pub const TYPE_UPDATE_STATE: u8 = 0x05;
pub const TYPE_UPDATE_QUERY: u8 = 0x15;
pub const TYPE_UPDATE_CONFIRM: u8 = 0x16;
pub const TYPE_UPDATE_BEGIN_BOOTLOADER: u8 = 0x17;
/// Update mode extension (PLAN.md C46): like UPDATE_BEGIN, a TEE image follows.
pub const TYPE_UPDATE_BEGIN_TEE: u8 = 0x19;
/// Device -> host, sessions only (protocol v8, PLAN.md C31): one log line of the device.
pub const TYPE_LOG: u8 = 0x06;
pub const LOG_TEXT: usize = 128;
pub const LOG_LEN: usize = 8 + LOG_TEXT;

/// Attestation (protocol v12, PLAN.md C46): the host fetches the bundle
/// `u16 cert_len ‖ attestation certificate (DER) ‖ ESP-TEE token (JSON)` in chunks.
pub mod attest {
    /// Host -> device: nonce 32, offset u16, reserved u16.
    pub const TYPE_REQUEST: u8 = 0x18;
    /// Device -> host: status u8, len u8, total u16, offset u16, reserved u16, data 200.
    pub const TYPE_DATA: u8 = 0x07;
    pub const NONCE_LEN: usize = 32;
    pub const REQUEST_LEN: usize = 36;
    pub const CHUNK: usize = 200;
    pub const DATA_LEN: usize = 8 + CHUNK;
    /// Largest bundle the device produces.
    pub const MAX: usize = 4096;

    pub const OK: u8 = 0;
    pub const UNSUPPORTED: u8 = 1;
    pub const FAILED: u8 = 2;
    pub const BAD_OFFSET: u8 = 3;

    pub fn describe(status: u8) -> &'static str {
        match status {
            OK => "ok",
            UNSUPPORTED => "attestation not supported (firmware without ESP-TEE)",
            FAILED => "the device could not produce the attestation",
            BAD_OFFSET => "offset beyond the attestation data",
            _ => "unknown status",
        }
    }
}

/// Firmware update over an authenticated session (docs/protocol.md, PLAN.md C29).
pub mod update {
    /// The firmware's app update slot (firmware/partitions.csv): the largest image.
    pub const SLOT_SIZE: u32 = 0x1C_0000;
    /// Image bytes per UPDATE_DATA.
    pub const CHUNK: usize = 240;
    pub const BEGIN_LEN: usize = 40;
    pub const DATA_LEN: usize = 8 + CHUNK;
    pub const END_LEN: usize = 4;
    pub const ACK_LEN: usize = 8;
    /// Update mode (frozen since 1.0).
    pub const QUERY_LEN: usize = 4;
    pub const CONFIRM_LEN: usize = 4;
    pub const STATE_LEN: usize = 128;
    pub const STAGE_CONFIRM: u8 = 4;
    /// Unacknowledged UPDATE_DATA the host may have in flight.
    pub const WINDOW: usize = 8;

    pub const STAGE_BEGIN: u8 = 1;
    pub const STAGE_DATA: u8 = 2;
    pub const STAGE_END: u8 = 3;

    pub const OK: u8 = 0;
    pub const NOT_NOW: u8 = 1;
    pub const TOO_LARGE: u8 = 2;
    pub const OLDER_VERSION: u8 = 3;
    pub const TAMPERED: u8 = 4;
    pub const BAD_OFFSET: u8 = 5;
    pub const HASH_MISMATCH: u8 = 6;
    pub const IMAGE_REJECTED: u8 = 7;
    pub const FLASH_ERROR: u8 = 8;
    pub const NO_SLOT: u8 = 9;

    pub fn describe(status: u8) -> &'static str {
        match status {
            OK => "ok",
            NOT_NOW => "not allowed now",
            TOO_LARGE => "image too large for the update slot",
            OLDER_VERSION => "older security version or firmware build than the device runs (anti-rollback)",
            TAMPERED => "device is tampered",
            BAD_OFFSET => "wrong offset or length",
            HASH_MISMATCH => "SHA-256 mismatch",
            IMAGE_REJECTED => "image rejected (format, chip or signature)",
            FLASH_ERROR => "flash error",
            NO_SLOT => "no update slot (old partition table?)",
            _ => "unknown status",
        }
    }
}

/// Signed by the epoch key in a RESPONSE: SHA-256(CHALLENGE_DOMAIN ‖ challenge).
pub const CHALLENGE_DOMAIN: &[u8] = b"panicor-challenge-v1";
/// Session chain: chain = SHA-256(chain ‖ nonce ‖ boot_count u32 LE), zero at COMMIT.
pub const RECENT_BOOTS: usize = 8;

/// Device-side detection and timing configuration, pushed by the host at arming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub frame_rate_hz: u16,
    pub sensor_rate_hz: u16,
    pub gyro_mrad_s: u32,
    pub accel_mm_s2: u32,
    pub tilt_mdeg: u32,
    pub orientation_mdeg: u32,
    pub debounce_samples: u16,
    pub baseline_samples: u16,
    pub sensor_timeout_ms: u32,
    /// Magnetic field change against the baseline, 0.01 µT (0 = off).
    pub mag_delta_cut: u32,
    /// Session nonce (random, written to the host's record before HELLO); the device folds it
    /// into its session chain.
    pub nonce: [u8; 16],
    /// Extra inputs (`input::*`, protocol v9): bit 0 the switch loop.
    pub inputs: u32,
    /// Protocol v10 (PLAN.md C34 #3): a label for the sensor's user record. All zero: none.
    /// Otherwise the device writes it if the record is empty (write-once) and reports the
    /// record in STATUS `sensor_label`.
    pub sensor_label: [u8; 16],
}

/// Bits of [`Config::inputs`].
pub mod input {
    /// Normally-closed switches in series from the switch GPIO to GND: open = motion
    /// (reason SWITCH, PLAN.md C34 #5).
    pub const SWITCH: u32 = 1 << 0;
    pub const ALL: u32 = SWITCH;
}

impl Config {
    pub const LEN: usize = 68;

    pub fn validate(&self) -> Result<(), ProtoError> {
        let in_range = |v: u32, lo: u32, hi: u32| (lo..=hi).contains(&v);
        if !in_range(self.frame_rate_hz.into(), 1, 200) {
            return Err(ProtoError::InvalidConfig("frame_rate_hz must be 1..=200"));
        }
        if !in_range(self.sensor_rate_hz.into(), 10, 400) || self.sensor_rate_hz < self.frame_rate_hz {
            return Err(ProtoError::InvalidConfig("sensor_rate_hz must be 10..=400 and >= frame_rate_hz"));
        }
        let thresholds = [
            (self.gyro_mrad_s, 35_000, "gyro_mrad_s must be 0 or 1..=35000"),
            (self.accel_mm_s2, 160_000, "accel_mm_s2 must be 0 or 1..=160000"),
            (self.tilt_mdeg, 180_000, "tilt_mdeg must be 0 or 1..=180000"),
            (self.orientation_mdeg, 180_000, "orientation_mdeg must be 0 or 1..=180000"),
            (self.mag_delta_cut, 50_000, "mag_delta_cut must be 0 or 1..=50000"),
        ];
        for (v, hi, msg) in thresholds {
            if v > hi {
                return Err(ProtoError::InvalidConfig(msg));
            }
        }
        if thresholds.iter().all(|t| t.0 == 0) {
            return Err(ProtoError::InvalidConfig("at least one threshold must be enabled"));
        }
        if !in_range(self.debounce_samples.into(), 1, 1000) {
            return Err(ProtoError::InvalidConfig("debounce_samples must be 1..=1000"));
        }
        if !in_range(self.baseline_samples.into(), 1, 1000) {
            return Err(ProtoError::InvalidConfig("baseline_samples must be 1..=1000"));
        }
        if !in_range(self.sensor_timeout_ms, 10, 10_000) {
            return Err(ProtoError::InvalidConfig("sensor_timeout_ms must be 10..=10000"));
        }
        if self.inputs & !input::ALL != 0 {
            return Err(ProtoError::InvalidConfig("inputs: unknown bits"));
        }
        Ok(())
    }

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0..2].copy_from_slice(&self.frame_rate_hz.to_le_bytes());
        b[2..4].copy_from_slice(&self.sensor_rate_hz.to_le_bytes());
        b[4..8].copy_from_slice(&self.gyro_mrad_s.to_le_bytes());
        b[8..12].copy_from_slice(&self.accel_mm_s2.to_le_bytes());
        b[12..16].copy_from_slice(&self.tilt_mdeg.to_le_bytes());
        b[16..20].copy_from_slice(&self.orientation_mdeg.to_le_bytes());
        b[20..22].copy_from_slice(&self.debounce_samples.to_le_bytes());
        b[22..24].copy_from_slice(&self.baseline_samples.to_le_bytes());
        b[24..28].copy_from_slice(&self.sensor_timeout_ms.to_le_bytes());
        b[28..32].copy_from_slice(&self.mag_delta_cut.to_le_bytes());
        b[32..48].copy_from_slice(&self.nonce);
        b[48..52].copy_from_slice(&self.inputs.to_le_bytes());
        b[52..68].copy_from_slice(&self.sensor_label);
        b
    }

    /// Decode without validating ranges (the receiver decides what to do with bad values).
    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        check_len("CONFIG", Self::LEN, b)?;
        Ok(Self {
            frame_rate_hz: rd_u16(b, 0),
            sensor_rate_hz: rd_u16(b, 2),
            gyro_mrad_s: rd_u32(b, 4),
            accel_mm_s2: rd_u32(b, 8),
            tilt_mdeg: rd_u32(b, 12),
            orientation_mdeg: rd_u32(b, 16),
            debounce_samples: rd_u16(b, 20),
            baseline_samples: rd_u16(b, 22),
            sensor_timeout_ms: rd_u32(b, 24),
            mag_delta_cut: rd_u32(b, 28),
            nonce: b[32..48].try_into().expect("16 bytes"),
            inputs: rd_u32(b, 48),
            sensor_label: b[52..68].try_into().expect("16 bytes"),
        })
    }
}

pub mod status_result {
    pub const OK: u8 = 0;
    pub const INVALID_CONFIG: u8 = 1;
    pub const SENSOR_NOT_READY: u8 = 2;
    /// The tamper mesh was cut or shorted at some point; the device never arms again.
    pub const TAMPERED: u8 = 3;

    pub fn describe(r: u8) -> &'static str {
        match r {
            OK => "ok",
            INVALID_CONFIG => "device rejected the configuration",
            SENSOR_NOT_READY => "sensor not ready",
            TAMPERED => "device reports tampering (mesh cut or shorted); do not trust it",
            _ => "unknown result",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub result: u8,
    pub firmware: [u8; 3],
    pub config_echo: [u8; Config::LEN],
    /// Device state since the current epoch (PLAN.md C14); reset to 0 at every COMMIT.
    pub state: DeviceCounters,
    /// Session chain before this session (PLAN.md C17).
    pub chain_before: [u8; 32],
    /// Boot counts of the previous counted sessions, oldest first, newest last (0 = none).
    pub recent_boots: [u32; RECENT_BOOTS],
    /// The sensor's user record as read at this session's start (protocol v10; all zero:
    /// empty or not readable).
    pub sensor_label: [u8; 16],
}

/// Counters and security flags the device reports in STATUS, authenticated by the TLS session
/// (whose handshake the epoch key signed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeviceCounters {
    /// Power-ups since COMMIT.
    pub boot_count: u32,
    /// Sessions since COMMIT, including this one.
    pub session_count: u32,
    /// Tamper mesh events since COMMIT.
    pub tamper_count: u32,
    pub flags: u16,
}

/// Bits of [`DeviceCounters::flags`].
pub mod state_flag {
    /// The one-time eFuse tamper marker is set (this die was tampered with, ever).
    pub const TAMPER_MARKER: u16 = 1 << 0;
    pub const SECURE_BOOT: u16 = 1 << 1;
    /// Flash encryption in release mode.
    pub const FLASH_ENCRYPTION: u16 = 1 << 2;
    pub const JTAG_DISABLED: u16 = 1 << 3;
    /// ROM download mode restricted (secure download) or disabled.
    pub const SECURE_DOWNLOAD: u16 = 1 << 4;
    /// The identity key is in an eFuse key block (not a development software key).
    pub const EFUSE_IDENTITY: u16 = 1 << 5;
    /// The running image came from an update and this session is the first accepted one
    /// (it confirms the image); reported as before this session.
    pub const UPDATE_PENDING: u16 = 1 << 6;

    const NAMES: [&str; 7] = [
        "tamper-marker",
        "secure-boot",
        "flash-encryption",
        "jtag-disabled",
        "secure-download",
        "efuse-identity",
        "update-pending",
    ];

    /// The release state (PLAN.md C30b): a production host arms only a device with all of these.
    pub const RELEASE: u16 = SECURE_BOOT | FLASH_ENCRYPTION | JTAG_DISABLED | SECURE_DOWNLOAD | EFUSE_IDENTITY;

    /// Names of the release flags missing in `bits` (empty: release state).
    pub fn release_missing(bits: u16) -> Vec<&'static str> {
        (1..6).filter(|i| RELEASE & (1 << i) != 0 && bits & (1 << i) == 0).map(|i| NAMES[i]).collect()
    }

    pub fn describe(bits: u16) -> String {
        let v: Vec<&str> = (0..NAMES.len()).filter(|i| bits & (1 << i) != 0).map(|i| NAMES[i]).collect();
        if v.is_empty() { "none".into() } else { v.join(",") }
    }
}

impl Status {
    pub const LEN: usize = 4 + Config::LEN + 16 + 32 + 4 * RECENT_BOOTS + 16;

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0] = self.result;
        b[1..4].copy_from_slice(&self.firmware);
        b[4..4 + Config::LEN].copy_from_slice(&self.config_echo);
        let o = 4 + Config::LEN;
        b[o..o + 4].copy_from_slice(&self.state.boot_count.to_le_bytes());
        b[o + 4..o + 8].copy_from_slice(&self.state.session_count.to_le_bytes());
        b[o + 8..o + 12].copy_from_slice(&self.state.tamper_count.to_le_bytes());
        b[o + 12..o + 14].copy_from_slice(&self.state.flags.to_le_bytes());
        b[o + 16..o + 48].copy_from_slice(&self.chain_before);
        for (i, v) in self.recent_boots.iter().enumerate() {
            b[o + 48 + 4 * i..o + 52 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        let l = o + 48 + 4 * RECENT_BOOTS;
        b[l..l + 16].copy_from_slice(&self.sensor_label);
        b
    }

    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        check_len("STATUS", Self::LEN, b)?;
        if rd_u16(b, 4 + Config::LEN + 14) != 0 {
            return Err(ProtoError::BadValue("STATUS padding"));
        }
        let mut config_echo = [0u8; Config::LEN];
        config_echo.copy_from_slice(&b[4..4 + Config::LEN]);
        let o = 4 + Config::LEN;
        Ok(Self {
            result: b[0],
            firmware: [b[1], b[2], b[3]],
            config_echo,
            state: DeviceCounters {
                boot_count: rd_u32(b, o),
                session_count: rd_u32(b, o + 4),
                tamper_count: rd_u32(b, o + 8),
                flags: rd_u16(b, o + 12),
            },
            chain_before: b[o + 16..o + 48].try_into().expect("32 bytes"),
            recent_boots: std::array::from_fn(|i| rd_u32(b, o + 48 + 4 * i)),
            sensor_label: b[o + 48 + 4 * RECENT_BOOTS..o + 64 + 4 * RECENT_BOOTS].try_into().expect("16 bytes"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DeviceState {
    Baseline = 0,
    Quiet = 1,
    Motion = 2,
    SensorFault = 3,
}

impl TryFrom<u8> for DeviceState {
    type Error = ProtoError;
    fn try_from(v: u8) -> Result<Self, ProtoError> {
        Ok(match v {
            0 => Self::Baseline,
            1 => Self::Quiet,
            2 => Self::Motion,
            3 => Self::SensorFault,
            _ => return Err(ProtoError::BadValue("telemetry state")),
        })
    }
}

/// Bits of `Telemetry::reasons`.
pub mod reason {
    pub const GYRO: u16 = 1 << 0;
    pub const ACCEL: u16 = 1 << 1;
    pub const TILT: u16 = 1 << 2;
    pub const ORIENTATION: u16 = 1 << 3;
    pub const SENSOR_TIMEOUT: u16 = 1 << 4;
    pub const SENSOR_RESET: u16 = 1 << 5;
    pub const SENSOR_ERROR: u16 = 1 << 6;
    pub const TAMPER: u16 = 1 << 7;
    /// Magnetic field changed against the baseline (moved without rotating).
    pub const MAGNETIC: u16 = 1 << 8;
    /// A switch of the switch loop opened, or its wire was cut (PLAN.md C34 #5).
    pub const SWITCH: u16 = 1 << 9;

    const NAMES: [&str; 10] = [
        "gyro",
        "accel",
        "tilt",
        "orientation",
        "sensor-timeout",
        "sensor-reset",
        "sensor-error",
        "tamper",
        "magnetic",
        "switch",
    ];

    pub fn describe(bits: u16) -> String {
        let v: Vec<&str> = (0..NAMES.len()).filter(|i| bits & (1 << i) != 0).map(|i| NAMES[i]).collect();
        if v.is_empty() { "none".into() } else { v.join(",") }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Telemetry {
    pub seq: u32,
    pub uptime_ms: u32,
    pub state: DeviceState,
    pub reasons: u16,
    pub samples: u16,
    pub gyro_max_mrad_s: u32,
    pub accel_max_mm_s2: u32,
    pub tilt_max_mdeg: u32,
    pub orientation_max_mdeg: u32,
    /// Largest magnetic field change against the baseline, 0.01 µT.
    pub mag_delta_max_cut: u32,
    pub gyro_mrad_s: [i32; 3],
    pub accel_mm_s2: [i32; 3],
    pub mag_cut: [i32; 3],
    pub rotation_q14: [i16; 4],
}

impl Telemetry {
    pub const LEN: usize = 80;

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0..4].copy_from_slice(&self.seq.to_le_bytes());
        b[4..8].copy_from_slice(&self.uptime_ms.to_le_bytes());
        b[8] = self.state as u8;
        // 9: padding
        b[10..12].copy_from_slice(&self.reasons.to_le_bytes());
        b[12..14].copy_from_slice(&self.samples.to_le_bytes());
        // 14..16: padding
        b[16..20].copy_from_slice(&self.gyro_max_mrad_s.to_le_bytes());
        b[20..24].copy_from_slice(&self.accel_max_mm_s2.to_le_bytes());
        b[24..28].copy_from_slice(&self.tilt_max_mdeg.to_le_bytes());
        b[28..32].copy_from_slice(&self.orientation_max_mdeg.to_le_bytes());
        b[32..36].copy_from_slice(&self.mag_delta_max_cut.to_le_bytes());
        let vec3 = [self.gyro_mrad_s, self.accel_mm_s2, self.mag_cut];
        for (i, v) in vec3.iter().enumerate() {
            for (j, x) in v.iter().enumerate() {
                let o = 36 + i * 12 + j * 4;
                b[o..o + 4].copy_from_slice(&x.to_le_bytes());
            }
        }
        for (j, x) in self.rotation_q14.iter().enumerate() {
            b[72 + j * 2..74 + j * 2].copy_from_slice(&x.to_le_bytes());
        }
        b
    }

    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        check_len("TELEMETRY", Self::LEN, b)?;
        if b[9] != 0 || rd_u16(b, 14) != 0 {
            return Err(ProtoError::BadValue("TELEMETRY padding"));
        }
        let v3 = |o: usize| [rd_i32(b, o), rd_i32(b, o + 4), rd_i32(b, o + 8)];
        Ok(Self {
            seq: rd_u32(b, 0),
            uptime_ms: rd_u32(b, 4),
            state: DeviceState::try_from(b[8])?,
            reasons: rd_u16(b, 10),
            samples: rd_u16(b, 12),
            gyro_max_mrad_s: rd_u32(b, 16),
            accel_max_mm_s2: rd_u32(b, 20),
            tilt_max_mdeg: rd_u32(b, 24),
            orientation_max_mdeg: rd_u32(b, 28),
            mag_delta_max_cut: rd_u32(b, 32),
            gyro_mrad_s: v3(36),
            accel_mm_s2: v3(48),
            mag_cut: v3(60),
            rotation_q14: [rd_i16(b, 72), rd_i16(b, 74), rd_i16(b, 76), rd_i16(b, 78)],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Telemetry(Telemetry),
    Status(Status),
    Config(Config),
    /// Host -> device while armed: 32 random bytes the epoch key must sign.
    Challenge([u8; 32]),
    /// Device -> host: DER ECDSA P-256 signature over SHA-256(CHALLENGE_DOMAIN ‖ challenge).
    Response(Vec<u8>),
    /// Host -> device, instead of CONFIG: a firmware image follows.
    UpdateBegin { size: u32, secure_version: u32, sha256: [u8; 32] },
    /// Host -> device: `data` (1..=update::CHUNK bytes) at `offset`.
    UpdateData { offset: u32, data: Vec<u8> },
    UpdateEnd,
    /// Device -> host: result of a stage; `offset` = image bytes written so far.
    UpdateAck { stage: u8, status: u8, offset: u32 },
    /// Update mode, host -> device: a bootloader follows (C30c); `version` is the bootloader
    /// version, never below the running one.
    UpdateBeginBootloader { size: u32, version: u32, sha256: [u8; 32] },
    /// Update mode, host -> device: a TEE image follows (C46); `secure_version` never below
    /// the running TEE's.
    UpdateBeginTee { size: u32, secure_version: u32, sha256: [u8; 32] },
    /// Update mode, host -> device: send UPDATE_STATE.
    UpdateQuery,
    /// Update mode, host -> device: keep the running (pending) image.
    UpdateConfirm,
    /// Update mode, device -> host.
    UpdateState(UpdateState),
    /// Session, device -> host: a log line (PLAN.md C31).
    Log(DeviceLog),
    /// Session, host -> device: the attestation bundle for `nonce`, from `offset` (C46).
    AttestRequest { nonce: [u8; attest::NONCE_LEN], offset: u16 },
    /// Session, device -> host: `data` (0..=attest::CHUNK bytes) of a `total`-byte bundle.
    AttestData { status: u8, total: u16, offset: u16, data: Vec<u8> },
}

/// LOG: one line of the device's log, as the device wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLog {
    /// Per boot, from 0: a gap means lines lost on the way (or before this session).
    pub seq: u32,
    /// Lines the device dropped (full buffer) just before this one.
    pub dropped: u16,
    /// 'E', 'W', 'I', 'D', 'V' or '?'.
    pub level: char,
    pub text: String,
}

/// UPDATE_STATE (update mode, frozen since 1.0).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateState {
    pub update_protocol: u32,
    pub version: String,
    pub project: String,
    pub app_secure_version: u32,
    pub efuse_secure_version: u32,
    pub bootloader_version: u32,
    /// Running an updated image not yet confirmed.
    pub pending: bool,
    pub self_check_ok: bool,
    pub flags: u16,
    pub boot_count: u32,
    pub session_count: u32,
    pub tamper_count: u32,
    pub chain: [u8; 32],
}

impl UpdateState {
    fn text(b: &[u8]) -> Result<String, ProtoError> {
        let n = b.iter().position(|&c| c == 0).ok_or(ProtoError::BadValue("UPDATE_STATE text not terminated"))?;
        if b[n..].iter().any(|&c| c != 0) {
            return Err(ProtoError::BadValue("UPDATE_STATE text padding"));
        }
        String::from_utf8(b[..n].to_vec()).map_err(|_| ProtoError::BadValue("UPDATE_STATE text"))
    }

    pub fn decode(b: &[u8]) -> Result<Self, ProtoError> {
        check_len("UPDATE_STATE", update::STATE_LEN, b)?;
        if b[80] > 1 || b[81] > 1 {
            return Err(ProtoError::BadValue("UPDATE_STATE flag byte"));
        }
        Ok(Self {
            update_protocol: rd_u32(b, 0),
            version: Self::text(&b[4..36])?,
            project: Self::text(&b[36..68])?,
            app_secure_version: rd_u32(b, 68),
            efuse_secure_version: rd_u32(b, 72),
            bootloader_version: rd_u32(b, 76),
            pending: b[80] == 1,
            self_check_ok: b[81] == 1,
            flags: u16::from_le_bytes([b[82], b[83]]),
            boot_count: rd_u32(b, 84),
            session_count: rd_u32(b, 88),
            tamper_count: rd_u32(b, 92),
            chain: b[96..128].try_into().expect("32"),
        })
    }

    pub fn encode(&self) -> [u8; update::STATE_LEN] {
        let mut b = [0u8; update::STATE_LEN];
        b[0..4].copy_from_slice(&self.update_protocol.to_le_bytes());
        let v = self.version.as_bytes();
        b[4..4 + v.len().min(31)].copy_from_slice(&v[..v.len().min(31)]);
        let p = self.project.as_bytes();
        b[36..36 + p.len().min(31)].copy_from_slice(&p[..p.len().min(31)]);
        b[68..72].copy_from_slice(&self.app_secure_version.to_le_bytes());
        b[72..76].copy_from_slice(&self.efuse_secure_version.to_le_bytes());
        b[76..80].copy_from_slice(&self.bootloader_version.to_le_bytes());
        b[80] = self.pending as u8;
        b[81] = self.self_check_ok as u8;
        b[82..84].copy_from_slice(&self.flags.to_le_bytes());
        b[84..88].copy_from_slice(&self.boot_count.to_le_bytes());
        b[88..92].copy_from_slice(&self.session_count.to_le_bytes());
        b[92..96].copy_from_slice(&self.tamper_count.to_le_bytes());
        b[96..128].copy_from_slice(&self.chain);
        b
    }
}

/// RESPONSE body: signature length, then the DER signature padded to 72 bytes.
pub const RESPONSE_LEN: usize = 73;

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let (t, body): (u8, Vec<u8>) = match self {
            Self::Telemetry(m) => (TYPE_TELEMETRY, m.encode().to_vec()),
            Self::Status(m) => (TYPE_STATUS, m.encode().to_vec()),
            Self::Config(m) => (TYPE_CONFIG, m.encode().to_vec()),
            Self::Challenge(c) => (TYPE_CHALLENGE, c.to_vec()),
            Self::UpdateBegin { size, secure_version, sha256 } => {
                let mut b = Vec::with_capacity(update::BEGIN_LEN);
                b.extend_from_slice(&size.to_le_bytes());
                b.extend_from_slice(&secure_version.to_le_bytes());
                b.extend_from_slice(sha256);
                (TYPE_UPDATE_BEGIN, b)
            }
            Self::UpdateData { offset, data } => {
                let mut b = vec![0u8; update::DATA_LEN];
                let n = data.len().min(update::CHUNK);
                b[0..4].copy_from_slice(&offset.to_le_bytes());
                b[4..6].copy_from_slice(&(n as u16).to_le_bytes());
                b[8..8 + n].copy_from_slice(&data[..n]);
                (TYPE_UPDATE_DATA, b)
            }
            Self::UpdateEnd => (TYPE_UPDATE_END, vec![0u8; update::END_LEN]),
            Self::UpdateBeginBootloader { size, version, sha256 } => {
                let mut b = Vec::with_capacity(update::BEGIN_LEN);
                b.extend_from_slice(&size.to_le_bytes());
                b.extend_from_slice(&version.to_le_bytes());
                b.extend_from_slice(sha256);
                (TYPE_UPDATE_BEGIN_BOOTLOADER, b)
            }
            Self::UpdateBeginTee { size, secure_version, sha256 } => {
                let mut b = Vec::with_capacity(update::BEGIN_LEN);
                b.extend_from_slice(&size.to_le_bytes());
                b.extend_from_slice(&secure_version.to_le_bytes());
                b.extend_from_slice(sha256);
                (TYPE_UPDATE_BEGIN_TEE, b)
            }
            Self::UpdateQuery => (TYPE_UPDATE_QUERY, vec![0u8; update::QUERY_LEN]),
            Self::UpdateConfirm => (TYPE_UPDATE_CONFIRM, vec![0u8; update::CONFIRM_LEN]),
            Self::UpdateState(s) => (TYPE_UPDATE_STATE, s.encode().to_vec()),
            Self::Log(l) => {
                let t = l.text.as_bytes();
                let n = t.len().min(LOG_TEXT);
                let mut b = vec![0u8; LOG_LEN];
                b[0..4].copy_from_slice(&l.seq.to_le_bytes());
                b[4..6].copy_from_slice(&l.dropped.to_le_bytes());
                b[6] = l.level as u8;
                b[7] = n as u8;
                b[8..8 + n].copy_from_slice(&t[..n]);
                (TYPE_LOG, b)
            }
            Self::AttestRequest { nonce, offset } => {
                let mut b = vec![0u8; attest::REQUEST_LEN];
                b[..attest::NONCE_LEN].copy_from_slice(nonce);
                b[32..34].copy_from_slice(&offset.to_le_bytes());
                (attest::TYPE_REQUEST, b)
            }
            Self::AttestData { status, total, offset, data } => {
                let n = data.len().min(attest::CHUNK);
                let mut b = vec![0u8; attest::DATA_LEN];
                b[0] = *status;
                b[1] = n as u8;
                b[2..4].copy_from_slice(&total.to_le_bytes());
                b[4..6].copy_from_slice(&offset.to_le_bytes());
                b[8..8 + n].copy_from_slice(&data[..n]);
                (attest::TYPE_DATA, b)
            }
            Self::UpdateAck { stage, status, offset } => {
                let mut b = vec![*stage, *status, 0, 0];
                b.extend_from_slice(&offset.to_le_bytes());
                (TYPE_UPDATE_ACK, b)
            }
            Self::Response(sig) => {
                let mut b = vec![0u8; RESPONSE_LEN];
                let n = sig.len().min(RESPONSE_LEN - 1);
                b[0] = n as u8;
                b[1..1 + n].copy_from_slice(&sig[..n]);
                (TYPE_RESPONSE, b)
            }
        };
        let mut out = Vec::with_capacity(2 + body.len());
        out.push(t);
        out.push(body.len() as u8);
        out.extend_from_slice(&body);
        out
    }
}

fn expected_len(t: u8) -> Result<usize, ProtoError> {
    match t {
        TYPE_TELEMETRY => Ok(Telemetry::LEN),
        TYPE_STATUS => Ok(Status::LEN),
        TYPE_CONFIG => Ok(Config::LEN),
        TYPE_CHALLENGE => Ok(32),
        TYPE_RESPONSE => Ok(RESPONSE_LEN),
        TYPE_UPDATE_BEGIN | TYPE_UPDATE_BEGIN_BOOTLOADER | TYPE_UPDATE_BEGIN_TEE => Ok(update::BEGIN_LEN),
        TYPE_UPDATE_DATA => Ok(update::DATA_LEN),
        TYPE_UPDATE_END => Ok(update::END_LEN),
        TYPE_UPDATE_ACK => Ok(update::ACK_LEN),
        TYPE_UPDATE_QUERY => Ok(update::QUERY_LEN),
        TYPE_UPDATE_CONFIRM => Ok(update::CONFIRM_LEN),
        TYPE_UPDATE_STATE => Ok(update::STATE_LEN),
        TYPE_LOG => Ok(LOG_LEN),
        attest::TYPE_REQUEST => Ok(attest::REQUEST_LEN),
        attest::TYPE_DATA => Ok(attest::DATA_LEN),
        other => Err(ProtoError::UnknownType(other)),
    }
}

fn check_len(what: &'static str, expected: usize, b: &[u8]) -> Result<(), ProtoError> {
    if b.len() != expected {
        return Err(ProtoError::BadLength { what, expected, actual: b.len() });
    }
    Ok(())
}

/// Incremental decoder for the plaintext stream inside TLS.
#[derive(Debug, Default)]
pub struct MessageDecoder {
    buf: Vec<u8>,
}

impl MessageDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn next_message(&mut self) -> Result<Option<Message>, ProtoError> {
        if self.buf.is_empty() {
            return Ok(None);
        }
        let t = self.buf[0];
        let expected = expected_len(t)?;
        if self.buf.len() < 2 {
            return Ok(None);
        }
        let len = self.buf[1] as usize;
        if len != expected {
            return Err(ProtoError::BadLength { what: "message", expected, actual: len });
        }
        if self.buf.len() < 2 + len {
            return Ok(None);
        }
        let body: Vec<u8> = self.buf.drain(..2 + len).skip(2).collect();
        Ok(Some(match t {
            TYPE_TELEMETRY => Message::Telemetry(Telemetry::decode(&body)?),
            TYPE_STATUS => Message::Status(Status::decode(&body)?),
            TYPE_CHALLENGE => Message::Challenge(body[..].try_into().expect("32 bytes")),
            TYPE_RESPONSE => {
                let n = body[0] as usize;
                if n == 0 || n > RESPONSE_LEN - 1 {
                    return Err(ProtoError::BadValue("RESPONSE signature length"));
                }
                if body[1 + n..].iter().any(|&x| x != 0) {
                    return Err(ProtoError::BadValue("RESPONSE padding"));
                }
                Message::Response(body[1..1 + n].to_vec())
            }
            TYPE_UPDATE_BEGIN => Message::UpdateBegin {
                size: u32::from_le_bytes(body[0..4].try_into().expect("4")),
                secure_version: u32::from_le_bytes(body[4..8].try_into().expect("4")),
                sha256: body[8..40].try_into().expect("32"),
            },
            TYPE_UPDATE_DATA => {
                let n = u16::from_le_bytes([body[4], body[5]]) as usize;
                if n == 0 || n > update::CHUNK || body[6..8] != [0, 0] || body[8 + n..].iter().any(|&b| b != 0) {
                    return Err(ProtoError::BadValue("UPDATE_DATA length or padding"));
                }
                Message::UpdateData { offset: u32::from_le_bytes(body[0..4].try_into().expect("4")), data: body[8..8 + n].to_vec() }
            }
            TYPE_UPDATE_END => {
                if body != [0; update::END_LEN] {
                    return Err(ProtoError::BadValue("UPDATE_END reserved"));
                }
                Message::UpdateEnd
            }
            TYPE_UPDATE_BEGIN_BOOTLOADER => Message::UpdateBeginBootloader {
                size: u32::from_le_bytes(body[0..4].try_into().expect("4")),
                version: u32::from_le_bytes(body[4..8].try_into().expect("4")),
                sha256: body[8..40].try_into().expect("32"),
            },
            TYPE_UPDATE_BEGIN_TEE => Message::UpdateBeginTee {
                size: u32::from_le_bytes(body[0..4].try_into().expect("4")),
                secure_version: u32::from_le_bytes(body[4..8].try_into().expect("4")),
                sha256: body[8..40].try_into().expect("32"),
            },
            TYPE_UPDATE_QUERY | TYPE_UPDATE_CONFIRM => {
                if body.iter().any(|&b| b != 0) {
                    return Err(ProtoError::BadValue("UPDATE_QUERY/CONFIRM reserved"));
                }
                if t == TYPE_UPDATE_QUERY { Message::UpdateQuery } else { Message::UpdateConfirm }
            }
            TYPE_UPDATE_STATE => Message::UpdateState(UpdateState::decode(&body)?),
            TYPE_LOG => {
                let n = body[7] as usize;
                if n == 0 || n > LOG_TEXT || body[8 + n..].iter().any(|&b| b != 0) || !b"EWIDV?".contains(&body[6]) {
                    return Err(ProtoError::BadValue("LOG length, padding or level"));
                }
                Message::Log(DeviceLog {
                    seq: rd_u32(&body, 0),
                    dropped: u16::from_le_bytes([body[4], body[5]]),
                    level: body[6] as char,
                    // the device's own text: shown, never interpreted; invalid UTF-8 replaced
                    text: String::from_utf8_lossy(&body[8..8 + n]).chars().filter(|c| !c.is_control()).collect(),
                })
            }
            attest::TYPE_REQUEST => {
                if body[34..36] != [0, 0] {
                    return Err(ProtoError::BadValue("ATTEST_REQUEST reserved"));
                }
                Message::AttestRequest {
                    nonce: body[..attest::NONCE_LEN].try_into().expect("32"),
                    offset: u16::from_le_bytes([body[32], body[33]]),
                }
            }
            attest::TYPE_DATA => {
                let n = body[1] as usize;
                if n > attest::CHUNK || body[6..8] != [0, 0] || body[8 + n..].iter().any(|&b| b != 0) {
                    return Err(ProtoError::BadValue("ATTEST_DATA length or padding"));
                }
                Message::AttestData {
                    status: body[0],
                    total: u16::from_le_bytes([body[2], body[3]]),
                    offset: u16::from_le_bytes([body[4], body[5]]),
                    data: body[8..8 + n].to_vec(),
                }
            }
            TYPE_UPDATE_ACK => {
                if body[2..4] != [0, 0] {
                    return Err(ProtoError::BadValue("UPDATE_ACK padding"));
                }
                Message::UpdateAck { stage: body[0], status: body[1], offset: u32::from_le_bytes(body[4..8].try_into().expect("4")) }
            }
            _ => Message::Config(Config::decode(&body)?),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample_config() -> Config {
        Config {
            frame_rate_hz: 50,
            sensor_rate_hz: 100,
            gyro_mrad_s: 150,
            accel_mm_s2: 400,
            tilt_mdeg: 3000,
            orientation_mdeg: 10_000,
            debounce_samples: 3,
            baseline_samples: 50,
            sensor_timeout_ms: 200,
            mag_delta_cut: 1000,
            nonce: [0xA5; 16],
            inputs: 0,
            sensor_label: [0; 16],
        }
    }

    #[test]
    fn config_validation() {
        let c = sample_config();
        assert!(c.validate().is_ok());
        assert!(Config { frame_rate_hz: 0, ..c }.validate().is_err());
        assert!(Config { sensor_rate_hz: 40, ..c }.validate().is_err());
        let none = Config { gyro_mrad_s: 0, accel_mm_s2: 0, tilt_mdeg: 0, orientation_mdeg: 0, mag_delta_cut: 0, ..c };
        assert!(none.validate().is_err());
        assert!(Config { mag_delta_cut: 1, ..none }.validate().is_ok());
        assert!(Config { mag_delta_cut: 50_001, ..c }.validate().is_err());
        assert!(Config { tilt_mdeg: 180_001, ..c }.validate().is_err());
        assert!(Config { sensor_timeout_ms: 5, ..c }.validate().is_err());
    }

    #[test]
    /// C33 L10: padding must be 0 (protocol.md), as the firmware writes it.
    fn decoder_rejects_non_zero_padding() {
        let check = |ty: u8, len: usize, fill: &dyn Fn(&mut [u8]), pad: &[usize], what: &str| {
            let mut ok = vec![0u8; 2 + len];
            ok[0] = ty;
            ok[1] = len as u8;
            fill(&mut ok[2..]);
            let mut d = MessageDecoder::new();
            d.push(&ok);
            assert!(d.next_message().is_ok(), "{what}: the zero-padded message");
            for &at in pad {
                let mut b = ok.clone();
                b[2 + at] = 1;
                let mut d = MessageDecoder::new();
                d.push(&b);
                assert!(d.next_message().is_err(), "{what}: padding byte {at}");
            }
        };
        check(TYPE_TELEMETRY, Telemetry::LEN, &|b| b[8] = DeviceState::Quiet as u8, &[9, 14, 15], "TELEMETRY");
        let st = 4 + Config::LEN + 14;
        check(TYPE_STATUS, Status::LEN, &|_| {}, &[st, st + 1], "STATUS");
        check(TYPE_RESPONSE, RESPONSE_LEN, &|b| {
            b[0] = 70;
            b[1..71].fill(0x30);
        }, &[71, RESPONSE_LEN - 1], "RESPONSE");
    }

    #[test]
    fn decoder_rejects_wrong_length_and_type() {
        let mut d = MessageDecoder::new();
        d.push(&[TYPE_CONFIG, 47]);
        assert!(d.next_message().is_err());
        let mut d = MessageDecoder::new();
        d.push(&[0x7f]);
        assert_eq!(d.next_message(), Err(ProtoError::UnknownType(0x7f)));
    }

    #[test]
    fn decoder_handles_partial_input() {
        let wire = Message::Config(sample_config()).encode();
        let mut d = MessageDecoder::new();
        d.push(&wire[..10]);
        assert_eq!(d.next_message(), Ok(None));
        d.push(&wire[10..]);
        assert_eq!(d.next_message(), Ok(Some(Message::Config(sample_config()))));
    }
}
