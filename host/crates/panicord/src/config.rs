//! Daemon configuration (TOML). See `host/config/panicor.example.toml`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Serial device of the dongle. Default `/dev/panicor`, the name the udev rule gives it.
    #[serde(default = "default_device")]
    pub device: PathBuf,
    /// Log instead of wiping keys and powering off. Defaults to true; must be set to false
    /// explicitly to arm for real.
    #[serde(default = "yes")]
    pub dry_run: bool,
    #[serde(default)]
    pub pki: Pki,
    #[serde(default)]
    pub link: Link,
    #[serde(default)]
    pub detection: Detection,
    #[serde(default)]
    pub trigger: Trigger,
    #[serde(default)]
    pub system: System,
}

fn yes() -> bool {
    true
}

/// Where panicor keeps its configuration and host identity (docs/control-concept.md §3).
pub const ETC_DIR: &str = "/etc/panicor";
/// The configuration file every tool uses unless told otherwise.
pub const CONFIG_PATH: &str = "/etc/panicor/panicor.toml";

fn default_device() -> PathBuf {
    "/dev/panicor".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pki {
    /// Project CA. Optional: without it the device is trusted through its pinned identity
    /// alone (PLAN.md C14); with it the device chain must also lead to this CA.
    /// Default: `/etc/panicor/ca.crt` if that file exists (an identity created without a CA
    /// has none).
    #[serde(default = "default_ca_cert")]
    pub ca_cert: Option<PathBuf>,
    #[serde(default = "default_host_cert")]
    pub host_cert: PathBuf,
    #[serde(default = "default_host_key")]
    pub host_key: PathBuf,
    /// Device identity: SHA-256 of its identity key (IK), hex. The epoch key is pinned in
    /// the device record (`system.record_dir`), which enrolment writes. Empty (default): the
    /// only device record in `system.record_dir`.
    #[serde(default)]
    pub device_identity: String,
}

/// The identity of the only device record in `dir`.
pub fn single_record(dir: &Path) -> Result<[u8; 32], String> {
    panicor_link::record::single_identity(dir)
}

impl Default for Pki {
    fn default() -> Self {
        Self { ca_cert: default_ca_cert(), host_cert: default_host_cert(), host_key: default_host_key(), device_identity: String::new() }
    }
}

fn default_ca_cert() -> Option<PathBuf> {
    let p = PathBuf::from(ETC_DIR).join("ca.crt");
    p.exists().then_some(p)
}

fn default_host_cert() -> PathBuf {
    PathBuf::from(ETC_DIR).join("host.crt")
}

fn default_host_key() -> PathBuf {
    PathBuf::from(ETC_DIR).join("host.key")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Link {
    /// Maximum gap between two valid TELEMETRY frames while armed.
    pub timeout_ms: u32,
    /// HELLO + TLS handshake + CONFIG/STATUS.
    pub handshake_timeout_ms: u32,
    /// Epoch key challenge while armed (PLAN.md C17): interval and answer time.
    pub challenge_interval_ms: u32,
    pub challenge_timeout_ms: u32,
    /// Telemetry may lag behind the device clock by at most this (0 = off, PLAN.md C34): a
    /// relay that buffers frames makes the lag grow.
    pub max_lag_ms: u32,
    /// The USB path of the dongle against the one pinned at enrolment: off, warn or refuse.
    pub topology: Topology,
    /// Dongle power-ups between two sessions (PLAN.md C47): "any" (default: accepted; the
    /// dongle still counts them, the record keeps the count and logs each jump) or "one"
    /// (optional: more than one means it was powered up elsewhere: refused, which triggers).
    pub power_ups: PowerUps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PowerUps {
    One,
    #[default]
    Any,
}

impl PowerUps {
    pub fn policy(self) -> panicor_link::record::PowerUps {
        match self {
            Self::One => panicor_link::record::PowerUps::One,
            Self::Any => panicor_link::record::PowerUps::Any,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Topology {
    Off,
    Warn,
    Refuse,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            timeout_ms: 300,
            handshake_timeout_ms: 5000,
            challenge_interval_ms: 5000,
            challenge_timeout_ms: 2000,
            max_lag_ms: 1000,
            topology: Topology::Warn,
            power_ups: PowerUps::Any,
        }
    }
}

/// Mirrors `panicor_proto::app::Config`; see docs/protocol.md for the semantics.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Detection {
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
    /// Host only (PLAN.md C34): plausible magnetic field strength in µT, checked at the end
    /// of the baseline and while armed (0 = that bound off). Earth: about 25..65 µT.
    pub mag_min_ut: u32,
    pub mag_max_ut: u32,
    /// Host only: magnetometer or linear acceleration unchanged this long = frozen sensor
    /// (0 = off; the tuning's rest phase measures the location and proposes a value).
    pub frozen_ms: u32,
    /// Normally-closed switches in series on the dongle's switch input (PLAN.md C34 #5): an
    /// open switch or a cut wire counts as motion. Only with a loop wired (else it triggers).
    pub switch_loop: bool,
}

impl Default for Detection {
    fn default() -> Self {
        Self {
            frame_rate_hz: 50,
            sensor_rate_hz: 100,
            gyro_mrad_s: 150,
            accel_mm_s2: 400,
            tilt_mdeg: 3_000,
            orientation_mdeg: 10_000,
            debounce_samples: 3,
            baseline_samples: 50,
            sensor_timeout_ms: 200,
            mag_delta_cut: 1000,
            mag_min_ut: 15,
            mag_max_ut: 150,
            frozen_ms: 600,
            switch_loop: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DmCrypt {
    None,
    All,
    List(Vec<String>),
}

impl<'de> Deserialize<'de> for DmCrypt {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Word(String),
            List(Vec<String>),
        }
        match Raw::deserialize(d)? {
            Raw::Word(w) if w == "all" => Ok(Self::All),
            Raw::Word(w) if w == "none" => Ok(Self::None),
            Raw::Word(w) => Err(serde::de::Error::custom(format!(
                "dm_crypt must be \"all\", \"none\" or a list of device names, got \"{w}\""
            ))),
            Raw::List(v) => Ok(Self::List(v)),
        }
    }
}

/// Empty the page cache after the key wipe (PLAN.md C26).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DropCache {
    /// Only with init_on_free=1 (otherwise freed pages keep their content).
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerMode {
    /// Every step bounded by its maximum time.
    Protect,
    /// Sync until done, then wipe, then power off: no data loss, not protected in time.
    Demo,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Trigger {
    pub dm_crypt: DmCrypt,
    pub mode: TriggerMode,
    /// 0 (default): wipe at once, sync after it. > 0: sync first, wipe when it is done, at the
    /// latest after this (measured: a sync before the wipe can delay it by seconds).
    pub sync_ms: u32,
    /// Maximum time from the trigger to the power-off (sysrq `o`).
    pub power_off_ms: u32,
    /// Second power-off route (system call) if the machine still runs after this.
    pub retry_ms: u32,
    /// Look for dm-crypt devices opened while armed (`dm_crypt = "all"`).
    pub rescan_ms: u32,
    /// Empty the page cache after the wipe, before the power-off (bounded by power_off_ms).
    pub drop_cache: DropCache,
    /// A new USB, Thunderbolt or PCI device while armed triggers (PLAN.md C34; off by
    /// default: plugging in a mouse powers the machine off).
    pub on_hotplug: bool,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            dm_crypt: DmCrypt::All,
            mode: TriggerMode::Protect,
            sync_ms: 0,
            power_off_ms: 800,
            retry_ms: 700,
            rescan_ms: 1000,
            drop_cache: DropCache::Auto,
            on_hotplug: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct System {
    /// Hold a systemd-logind block inhibitor for sleep while armed (default on, PLAN.md C36: a
    /// sleeping machine keeps the keys in RAM).
    pub inhibit_suspend: bool,
    /// Red mode (PLAN.md C34): every failed arming triggers, also "no dongle" at boot.
    /// Recovery: boot with `systemd.mask=panicord.service`.
    pub red_mode: bool,
    /// mlockall(); failing to lock is fatal unless dry_run.
    pub mlock: bool,
    /// Per-boot directory for the armed marker (guard.rs).
    pub state_dir: PathBuf,
    /// Hardware watchdog device, e.g. "/dev/watchdog0". Optional; if set and it cannot be
    /// opened, arming fails.
    pub watchdog: Option<PathBuf>,
    pub watchdog_timeout_s: u32,
    /// Device records (pinned epoch, last accepted counters), shared with panicor-provision.
    pub record_dir: PathBuf,
    /// Coordinated reboot/power-off (panicorctl): still running this long after the shutdown
    /// began, panicord triggers (key wipe + power-off).
    pub shutdown_cap_s: u32,
}

impl Default for System {
    fn default() -> Self {
        Self {
            inhibit_suspend: true,
            red_mode: false,
            mlock: true,
            state_dir: "/run/panicor".into(),
            watchdog: None,
            watchdog_timeout_s: 5,
            record_dir: "/var/lib/panicor".into(),
            shutdown_cap_s: 120,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        c.validate()?;
        Ok(c)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.device_config([0; 16]).validate().map_err(|e| e.to_string())?;
        if !(10..=3600).contains(&self.system.shutdown_cap_s) {
            return Err("system.shutdown_cap_s must be 10..=3600".into());
        }
        if !(2..=60).contains(&self.system.watchdog_timeout_s) {
            return Err("system.watchdog_timeout_s must be 2..=60".into());
        }
        // The watchdog is no longer fed once the trigger fires; it must not reset the machine
        // (a reset is not a power loss) before both power-off routes had their chance.
        if self.system.watchdog.is_some()
            && u64::from(self.system.watchdog_timeout_s) * 1000
                <= u64::from(self.trigger.power_off_ms) + u64::from(self.trigger.retry_ms)
        {
            return Err("system.watchdog_timeout_s must be longer than trigger.power_off_ms + trigger.retry_ms".into());
        }
        if !self.pki.device_identity.is_empty() {
            self.device_identity()?;
        }
        let period_ms = 1000 / u32::from(self.detection.frame_rate_hz);
        if self.link.timeout_ms < 2 * period_ms.max(5) || self.link.timeout_ms > 10_000 {
            return Err(format!(
                "link.timeout_ms must be between two frame periods ({} ms) and 10000",
                2 * period_ms.max(5)
            ));
        }
        let d = &self.detection;
        if (d.mag_max_ut > 0 && d.mag_min_ut >= d.mag_max_ut) || d.mag_max_ut > 5000 {
            return Err("detection.mag_min_ut must be below detection.mag_max_ut (at most 5000 µT)".into());
        }
        if d.frozen_ms > 0 && (d.frozen_ms < 4 * period_ms.max(5) || d.frozen_ms > 60_000) {
            return Err(format!("detection.frozen_ms must be 0 or between four frame periods ({} ms) and 60000", 4 * period_ms.max(5)));
        }
        if self.link.max_lag_ms > 0 && (self.link.max_lag_ms < self.link.timeout_ms || self.link.max_lag_ms > 60_000) {
            return Err("link.max_lag_ms must be 0 or between link.timeout_ms and 60000".into());
        }
        if !(500..=60_000).contains(&self.link.handshake_timeout_ms) {
            return Err("link.handshake_timeout_ms must be 500..=60000".into());
        }
        if !(500..=60_000).contains(&self.link.challenge_timeout_ms) {
            return Err("link.challenge_timeout_ms must be 500..=60000".into());
        }
        if self.link.challenge_interval_ms < self.link.challenge_timeout_ms || self.link.challenge_interval_ms > 600_000 {
            return Err("link.challenge_interval_ms must be between link.challenge_timeout_ms and 600000".into());
        }
        let t = &self.trigger;
        if t.sync_ms > 5_000 {
            return Err("trigger.sync_ms must be 0..=5000".into());
        }
        if t.power_off_ms <= t.sync_ms || t.power_off_ms > 10_000 {
            return Err("trigger.power_off_ms must be greater than trigger.sync_ms and at most 10000".into());
        }
        if !(100..=10_000).contains(&t.retry_ms) {
            return Err("trigger.retry_ms must be 100..=10000".into());
        }
        if !(100..=60_000).contains(&t.rescan_ms) {
            return Err("trigger.rescan_ms must be 100..=60000".into());
        }
        if let DmCrypt::List(v) = &self.trigger.dm_crypt {
            if v.is_empty() {
                return Err("trigger.dm_crypt list is empty; use \"none\" to disable".into());
            }
        }
        Ok(())
    }

    /// The dongle's identity: `pki.device_identity`, or when that is empty the only device
    /// record in `system.record_dir`.
    pub fn device_identity(&self) -> Result<[u8; 32], String> {
        if self.pki.device_identity.is_empty() {
            return single_record(&self.system.record_dir);
        }
        panicor_link::parse_fingerprint(&self.pki.device_identity)
            .ok_or_else(|| "pki.device_identity must be 64 hex digits (SHA-256)".to_string())
    }

    /// The device configuration for one session (`nonce`: PLAN.md C17).
    pub fn device_config(&self, nonce: [u8; 16]) -> panicor_proto::app::Config {
        self.device_config_labelled(nonce, [0; 16])
    }

    /// With a label for the sensor's empty user record (PLAN.md C34 #3).
    pub fn device_config_labelled(&self, nonce: [u8; 16], sensor_label: [u8; 16]) -> panicor_proto::app::Config {
        let d = &self.detection;
        panicor_proto::app::Config {
            frame_rate_hz: d.frame_rate_hz,
            sensor_rate_hz: d.sensor_rate_hz,
            gyro_mrad_s: d.gyro_mrad_s,
            accel_mm_s2: d.accel_mm_s2,
            tilt_mdeg: d.tilt_mdeg,
            orientation_mdeg: d.orientation_mdeg,
            debounce_samples: d.debounce_samples,
            baseline_samples: d.baseline_samples,
            sensor_timeout_ms: d.sensor_timeout_ms,
            mag_delta_cut: d.mag_delta_cut,
            nonce,
            inputs: if d.switch_loop { panicor_proto::app::input::SWITCH } else { 0 },
            sensor_label,
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.link.timeout_ms.into())
    }

    pub fn challenge_interval(&self) -> Duration {
        Duration::from_millis(self.link.challenge_interval_ms.into())
    }

    pub fn challenge_timeout(&self) -> Duration {
        Duration::from_millis(self.link.challenge_timeout_ms.into())
    }

    pub fn handshake_timeout(&self) -> Duration {
        Duration::from_millis(self.link.handshake_timeout_ms.into())
    }

    /// Generous bound for the BASELINE phase.
    pub fn baseline_timeout(&self) -> Duration {
        let d = &self.detection;
        let ms = 1000 * u64::from(d.baseline_samples) / u64::from(d.sensor_rate_hz);
        Duration::from_millis(ms + 2_000)
    }
}

#[cfg(test)]
mod tests {

    /// PLAN.md C47: the power-up check is optional (default "any"), "one" turns it on.
    #[test]
    fn power_ups_default_any_and_one_is_optional() {
        assert_eq!(Link::default().power_ups, PowerUps::Any);
        assert_eq!(super::PowerUps::default(), PowerUps::Any);
        let one: Link = toml::from_str("power_ups = \"one\"").unwrap();
        assert_eq!(one.power_ups, PowerUps::One);
        assert!(toml::from_str::<Link>("power_ups = \"two\"").is_err());
    }

    use super::*;

    const MINIMAL: &str = r#"
        device = "/dev/ttyACM0"
        [pki]
        host_cert = "host.crt"
        host_key = "host.key"
        device_identity = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
    "#;

    #[test]
    fn a_minimal_file_uses_the_standard_locations() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.device, PathBuf::from("/dev/panicor"));
        assert_eq!(c.pki.host_cert, PathBuf::from("/etc/panicor/host.crt"));
        assert_eq!(c.pki.host_key, PathBuf::from("/etc/panicor/host.key"));
        assert!(c.dry_run);
        assert_eq!(c.system.record_dir, PathBuf::from("/var/lib/panicor"));
    }

    #[test]
    fn an_empty_identity_is_the_only_record() {
        let dir = std::env::temp_dir().join(format!("panicor-cfg-single-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Config::parse("").unwrap();
        c.system.record_dir = dir.clone();
        assert!(c.device_identity().unwrap_err().contains("no dongle enrolled"));
        let rec = |id: u8| panicor_link::record::Record::new([id; 32], [7; 32], 1, false);
        rec(1).store(&dir).unwrap();
        assert_eq!(c.device_identity().unwrap(), [1; 32]);
        rec(2).store(&dir).unwrap();
        assert!(c.device_identity().unwrap_err().contains("2 dongles enrolled"));
        c.pki.device_identity = "02".repeat(32);
        assert_eq!(c.device_identity().unwrap(), [2; 32]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn defaults_are_safe() {
        let c = Config::parse(MINIMAL).unwrap();
        assert!(c.dry_run, "dry_run must default to true");
        assert_eq!(c.trigger.dm_crypt, DmCrypt::All);
        assert!(c.system.inhibit_suspend, "a sleeping machine keeps the keys in RAM (C36)");
    }

    #[test]
    fn dm_crypt_forms() {
        let c = Config::parse(&format!("{MINIMAL}\n[trigger]\ndm_crypt = [\"cryptroot\"]\n")).unwrap();
        assert_eq!(c.trigger.dm_crypt, DmCrypt::List(vec!["cryptroot".into()]));
        let c = Config::parse(&format!("{MINIMAL}\n[trigger]\ndm_crypt = \"none\"\n")).unwrap();
        assert_eq!(c.trigger.dm_crypt, DmCrypt::None);
        assert!(Config::parse(&format!("{MINIMAL}\n[trigger]\ndm_crypt = \"some\"\n")).is_err());
        assert!(Config::parse(&format!("{MINIMAL}\n[trigger]\ndm_crypt = []\n")).is_err());
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Config::parse(&MINIMAL.replace("ff00112233", "ff0011")).is_err());
        assert!(Config::parse(&format!("{MINIMAL}\n[link]\ntimeout_ms = 10\n")).is_err());
        assert!(Config::parse(&format!("{MINIMAL}\n[detection]\nframe_rate_hz = 0\n")).is_err());
        assert!(Config::parse(&format!("{MINIMAL}\nunknown_key = 1\n")).is_err());
    }
}
