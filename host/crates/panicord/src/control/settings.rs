//! The configuration values `panicorctl control` shows and edits (PLAN.md C25): where they
//! live in panicor.toml, their range and what they do. The final word on a new value is the
//! daemon's own `Config::parse` (also the checks between values).

use crate::config::{Config, DmCrypt, DropCache, Topology, TriggerMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Int { min: u64, max: u64, unit: &'static str },
    Bool,
    Choice(&'static [&'static str]),
    /// A path, or empty for "not set" (the key is commented out then).
    OptPath,
}

pub struct Setting {
    /// TOML section ("" = top level).
    pub section: &'static str,
    pub key: &'static str,
    pub kind: Kind,
    pub explain: &'static str,
    pub get: fn(&Config) -> String,
}

impl std::fmt::Debug for Setting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

impl Setting {
    pub fn name(&self) -> String {
        if self.section.is_empty() { self.key.to_string() } else { format!("{}.{}", self.section, self.key) }
    }

    /// The TOML literal for a typed-in value, or why it is not valid for this setting.
    pub fn literal(&self, input: &str) -> Result<Option<String>, String> {
        let v = input.trim();
        match self.kind {
            Kind::Int { min, max, unit } => {
                let n: u64 = v.parse().map_err(|_| format!("{v:?} is not a whole number"))?;
                if n < min || n > max {
                    return Err(format!("{n} is outside {min}..={max} {unit}"));
                }
                Ok(Some(n.to_string()))
            }
            Kind::Bool => match v {
                "true" | "yes" | "on" | "1" => Ok(Some("true".into())),
                "false" | "no" | "off" | "0" => Ok(Some("false".into())),
                _ => Err("answer true or false".into()),
            },
            Kind::Choice(c) => {
                if c.contains(&v) { Ok(Some(format!("\"{v}\""))) } else { Err(format!("one of: {}", c.join(", "))) }
            }
            Kind::OptPath => {
                if v.is_empty() || v == "none" {
                    return Ok(None);
                }
                if !v.starts_with('/') || v.contains('"') || v.chars().any(char::is_control) {
                    return Err("an absolute path".into());
                }
                Ok(Some(format!("\"{v}\"")))
            }
        }
    }

    pub fn range(&self) -> String {
        match self.kind {
            Kind::Int { min, max, unit } => format!("{min}..{max} {unit}").trim_end().to_string(),
            Kind::Bool => "true / false".into(),
            Kind::Choice(c) => c.join(" / "),
            Kind::OptPath => "a path, or none".into(),
        }
    }
}

const fn int(min: u64, max: u64, unit: &'static str) -> Kind {
    Kind::Int { min, max, unit }
}

fn tm(m: TriggerMode) -> String {
    match m {
        TriggerMode::Protect => "protect",
        TriggerMode::Demo => "demo",
    }
    .into()
}

fn dc(d: DropCache) -> String {
    match d {
        DropCache::Auto => "auto",
        DropCache::On => "on",
        DropCache::Off => "off",
    }
    .into()
}

fn topo(t: Topology) -> String {
    match t {
        Topology::Off => "off",
        Topology::Warn => "warn",
        Topology::Refuse => "refuse",
    }
    .into()
}

pub fn dm(d: &DmCrypt) -> String {
    match d {
        DmCrypt::None => "none".into(),
        DmCrypt::All => "all".into(),
        DmCrypt::List(v) => v.join(", "),
    }
}

pub static SETTINGS: &[Setting] = &[
    Setting { section: "", key: "dry_run", kind: Kind::Bool, explain: "true: a trigger only logs. Set false to protect for real, after watching a dry run.", get: |c| c.dry_run.to_string() },
    Setting { section: "link", key: "timeout_ms", kind: int(2, 10_000, "ms"), explain: "Longest gap between two valid telemetry frames while armed; silence for longer triggers. At least two frame periods.", get: |c| c.link.timeout_ms.to_string() },
    Setting { section: "link", key: "handshake_timeout_ms", kind: int(500, 60_000, "ms"), explain: "HELLO, TLS handshake and CONFIG/STATUS must finish within this when arming.", get: |c| c.link.handshake_timeout_ms.to_string() },
    Setting { section: "link", key: "challenge_interval_ms", kind: int(500, 600_000, "ms"), explain: "How often the dongle must prove with its epoch key that it is still the enrolled one.", get: |c| c.link.challenge_interval_ms.to_string() },
    Setting { section: "link", key: "challenge_timeout_ms", kind: int(500, 60_000, "ms"), explain: "Time the dongle has to answer a challenge; no or a wrong answer triggers.", get: |c| c.link.challenge_timeout_ms.to_string() },
    Setting { section: "link", key: "max_lag_ms", kind: int(0, 60_000, "ms"), explain: "Telemetry may lag behind the dongle's own clock by at most this (a relay that buffers frames makes the lag grow); 0 = off.", get: |c| c.link.max_lag_ms.to_string() },
    Setting { section: "link", key: "topology", kind: Kind::Choice(&["off", "warn", "refuse"]), explain: "The dongle's USB path (port, hubs) against the one pinned at enrolment. warn: log it; refuse: arming fails (with red mode or as evidence it triggers).", get: |c| topo(c.link.topology) },
    Setting { section: "detection", key: "frame_rate_hz", kind: int(1, 200, "Hz"), explain: "Telemetry frames per second.", get: |c| c.detection.frame_rate_hz.to_string() },
    Setting { section: "detection", key: "sensor_rate_hz", kind: int(10, 400, "Hz"), explain: "Sensor samples per second (at least the frame rate).", get: |c| c.detection.sensor_rate_hz.to_string() },
    Setting { section: "detection", key: "gyro_mrad_s", kind: int(0, 35_000, "mrad/s"), explain: "Rotation speed that counts as motion (0 = off).", get: |c| c.detection.gyro_mrad_s.to_string() },
    Setting { section: "detection", key: "accel_mm_s2", kind: int(0, 160_000, "mm/s²"), explain: "Linear acceleration that counts as motion (0 = off).", get: |c| c.detection.accel_mm_s2.to_string() },
    Setting { section: "detection", key: "tilt_mdeg", kind: int(0, 180_000, "mdeg"), explain: "Tilt against the gravity at arming (0 = off).", get: |c| c.detection.tilt_mdeg.to_string() },
    Setting { section: "detection", key: "orientation_mdeg", kind: int(0, 180_000, "mdeg"), explain: "Change of orientation against arming (0 = off).", get: |c| c.detection.orientation_mdeg.to_string() },
    Setting { section: "detection", key: "debounce_samples", kind: int(1, 1000, "samples"), explain: "Consecutive samples above a threshold before it counts.", get: |c| c.detection.debounce_samples.to_string() },
    Setting { section: "detection", key: "baseline_samples", kind: int(1, 1000, "samples"), explain: "Samples averaged at arming.", get: |c| c.detection.baseline_samples.to_string() },
    Setting { section: "detection", key: "sensor_timeout_ms", kind: int(10, 10_000, "ms"), explain: "The dongle reports a sensor fault after this much sensor silence.", get: |c| c.detection.sensor_timeout_ms.to_string() },
    Setting { section: "detection", key: "mag_delta_cut", kind: int(0, 50_000, "0.01 µT"), explain: "Change of the magnetic field since arming (catches sliding without rotating; 0 = off).", get: |c| c.detection.mag_delta_cut.to_string() },
    Setting { section: "detection", key: "mag_min_ut", kind: int(0, 5000, "µT"), explain: "Host check: the magnetic field must be at least this strong at arming and while armed (a shielded magnetometer reads too little); 0 = off.", get: |c| c.detection.mag_min_ut.to_string() },
    Setting { section: "detection", key: "mag_max_ut", kind: int(0, 5000, "µT"), explain: "Host check: at most this strong (a magnet placed before arming saturates the magnetometer and blinds the magnetic check); 0 = off.", get: |c| c.detection.mag_max_ut.to_string() },
    Setting { section: "detection", key: "frozen_ms", kind: int(0, 60_000, "ms"), explain: "Host check: magnetometer or acceleration values exactly unchanged this long = frozen sensor (real sensors always show noise); 0 = off. The tuning's rest phase measures the location and proposes a value.", get: |c| c.detection.frozen_ms.to_string() },
    Setting { section: "detection", key: "switch_loop", kind: Kind::Bool, explain: "Switch loop on the dongle's switch input: normally-closed switches (case, drawer, door) in series to GND; one opening or the wire cut counts as motion. Only with a loop wired: an open input triggers at once.", get: |c| c.detection.switch_loop.to_string() },
    Setting { section: "trigger", key: "mode", kind: Kind::Choice(&["protect", "demo"]), explain: "protect: every step bounded. demo: sync until done, then wipe and power off (no data loss, NOT protected in time).", get: |c| tm(c.trigger.mode) },
    Setting { section: "trigger", key: "sync_ms", kind: int(0, 5_000, "ms"), explain: "0: wipe at once, sync after. > 0: sync first, wipe at the latest after this (measured: under write load a sync first delays the wipe by seconds).", get: |c| c.trigger.sync_ms.to_string() },
    Setting { section: "trigger", key: "power_off_ms", kind: int(1, 10_000, "ms"), explain: "Latest power-off after the trigger (sysrq o); earlier as soon as the wipe and the page-cache emptying are done.", get: |c| c.trigger.power_off_ms.to_string() },
    Setting { section: "trigger", key: "retry_ms", kind: int(100, 10_000, "ms"), explain: "If the machine still runs this long after sysrq o: the power-off system call.", get: |c| c.trigger.retry_ms.to_string() },
    Setting { section: "trigger", key: "rescan_ms", kind: int(100, 60_000, "ms"), explain: "How often to look for dm-crypt volumes opened while armed.", get: |c| c.trigger.rescan_ms.to_string() },
    Setting { section: "trigger", key: "drop_cache", kind: Kind::Choice(&["auto", "on", "off"]), explain: "Empty the page cache after the wipe (bounded by power_off_ms). auto: only with init_on_free=1, otherwise the freed pages keep their content.", get: |c| dc(c.trigger.drop_cache) },
    Setting { section: "trigger", key: "on_hotplug", kind: Kind::Bool, explain: "A new USB, Thunderbolt or PCI device while armed triggers (DMA, keystroke injection). Plugging in a mouse then powers the machine off.", get: |c| c.trigger.on_hotplug.to_string() },
    Setting { section: "system", key: "red_mode", kind: Kind::Bool, explain: "Red mode: every failed arming triggers, also a missing dongle at boot. Without it only failures that point to an attack trigger. Recovery: boot with systemd.mask=panicord.service.", get: |c| c.system.red_mode.to_string() },
    Setting { section: "system", key: "inhibit_suspend", kind: Kind::Bool, explain: "Block suspend while armed (a suspended machine is unprotected).", get: |c| c.system.inhibit_suspend.to_string() },
    Setting { section: "system", key: "watchdog", kind: Kind::OptPath, explain: "Hardware watchdog, e.g. /dev/watchdog0: resets the machine if panicord hangs or a trigger's power-off fails.", get: |c| c.system.watchdog.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "none".into()) },
    Setting { section: "system", key: "watchdog_timeout_s", kind: int(2, 60, "s"), explain: "Watchdog timeout; longer than power_off_ms + retry_ms.", get: |c| c.system.watchdog_timeout_s.to_string() },
    Setting { section: "system", key: "shutdown_cap_s", kind: int(10, 3600, "s"), explain: "A coordinated reboot/power-off still running after this triggers.", get: |c| c.system.shutdown_cap_s.to_string() },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_are_checked() {
        let p = SETTINGS.iter().find(|s| s.key == "power_off_ms").unwrap();
        assert_eq!(p.literal("900").unwrap().as_deref(), Some("900"));
        assert!(p.literal("0").is_err() && p.literal("x").is_err() && p.literal("10001").is_err());
        let m = SETTINGS.iter().find(|s| s.key == "mode").unwrap();
        assert_eq!(m.literal("demo").unwrap().as_deref(), Some("\"demo\""));
        assert!(m.literal("fast").is_err());
        let w = SETTINGS.iter().find(|s| s.key == "watchdog").unwrap();
        assert_eq!(w.literal("none").unwrap(), None);
        assert!(w.literal("dev/x").is_err() && w.literal("/dev/\"x").is_err());
        let d = SETTINGS.iter().find(|s| s.key == "dry_run").unwrap();
        assert_eq!(d.literal("no").unwrap().as_deref(), Some("false"));
    }

    #[test]
    fn every_setting_reads_from_the_default_config() {
        let c = Config::parse(include_str!("../../../../config/panicor.example.toml")).unwrap();
        for s in SETTINGS {
            assert!(!(s.get)(&c).is_empty(), "{}", s.name());
        }
    }
}
