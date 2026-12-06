//! Every value of panicor.toml as `panicorctl` shows and edits it (PLAN.md C25, C38;
//! docs/control-concept.md §5–§6): where it lives, its range, the level it belongs to, what it
//! does, what it protects against, what it costs, which direction is safer, and what panicor
//! recommends on this machine. The final word on a new value is the daemon's own
//! `Config::parse` (also the checks between values).

use panicord::config::{Config, DmCrypt, DropCache, Topology, TriggerMode};

use super::machine::{Chassis, Machine};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Int { min: u64, max: u64, unit: &'static str },
    Bool,
    Choice(&'static [&'static str]),
    /// A path, or empty for "not set" (the key is commented out then).
    OptPath,
    /// An absolute path.
    Path,
    /// "all", "none" or a comma-separated list of dm-crypt names.
    DmCrypt,
    /// 64 hex digits, or empty for "not set".
    OptHex64,
}

/// Standard: what an owner decides. Expert: timings, paths, keys (shown only in Expert mode
/// unless changed from the default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Standard,
    Expert,
}

/// Which direction of a value protects more; used to mark changes that weaken protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Safer {
    /// Smaller is safer; 0 means off and is the least safe.
    LowerNotZero,
    /// Smaller is safer (0 is not "off").
    Lower,
    /// Larger is safer; 0 means off.
    HigherNotZero,
    True,
    False,
    /// The choices from the safest to the least safe; "*" = any value not listed.
    Order(&'static [&'static str]),
    /// Set is safer than not set.
    Set,
    /// Neither direction weakens protection.
    Neutral,
}

/// A recommendation for this machine and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rec {
    pub value: String,
    pub why: String,
}

pub struct Setting {
    /// TOML section ("" = top level).
    pub section: &'static str,
    pub key: &'static str,
    pub kind: Kind,
    /// Short human name.
    pub title: &'static str,
    /// Dashboard section it is shown in.
    pub group: &'static str,
    pub level: Level,
    /// What it does.
    pub explain: &'static str,
    /// What it protects against.
    pub protects: &'static str,
    /// What it costs (usability, data, irreversibility).
    pub costs: &'static str,
    pub safer: Safer,
    /// The recommendation on this machine; None: the default, for the reason in `explain`.
    pub recommend: Option<fn(&Machine) -> Rec>,
    pub get: fn(&Config) -> String,
}

impl std::fmt::Debug for Setting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

/// Everything `panicorctl` shows about one setting (docs/control-concept.md §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub title: &'static str,
    pub value: String,
    pub default: String,
    pub recommended: Rec,
    pub level: Level,
    pub range: String,
}

impl Setting {
    pub fn name(&self) -> String {
        if self.section.is_empty() { self.key.to_string() } else { format!("{}.{}", self.section, self.key) }
    }

    /// The TOML literal for a typed-in value (None: remove the key, the default applies), or
    /// why it is not valid for this setting.
    pub fn literal(&self, input: &str) -> Result<Option<String>, String> {
        let v = input.trim();
        let path_ok = |v: &str| v.starts_with('/') && !v.contains('"') && !v.contains('\\') && !v.chars().any(char::is_control);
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
                if !path_ok(v) {
                    return Err("an absolute path".into());
                }
                Ok(Some(format!("\"{v}\"")))
            }
            Kind::Path => {
                if !path_ok(v) {
                    return Err("an absolute path".into());
                }
                Ok(Some(format!("\"{v}\"")))
            }
            Kind::DmCrypt => match v {
                "all" | "none" => Ok(Some(format!("\"{v}\""))),
                _ => {
                    let names: Vec<&str> = v.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
                    let ok = |n: &str| n.len() <= 127 && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
                    if names.is_empty() || !names.iter().all(|n| ok(n)) {
                        return Err("all, none, or dm-crypt names separated by commas".into());
                    }
                    Ok(Some(format!("[{}]", names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", "))))
                }
            },
            Kind::OptHex64 => {
                if v.is_empty() {
                    return Ok(None);
                }
                if v.len() != 64 || !v.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err("64 hex digits, or empty".into());
                }
                Ok(Some(format!("\"{}\"", v.to_ascii_lowercase())))
            }
        }
    }

    pub fn range(&self) -> String {
        match self.kind {
            Kind::Int { min, max, unit } => format!("{min}..{max} {unit}").trim_end().to_string(),
            Kind::Bool => "true / false".into(),
            Kind::Choice(c) => c.join(" / "),
            Kind::OptPath => "a path, or none".into(),
            Kind::Path => "an absolute path".into(),
            Kind::DmCrypt => "all / none / names, comma-separated".into(),
            Kind::OptHex64 => "64 hex digits, or empty".into(),
        }
    }

    /// The value with every key left out.
    pub fn default_value(&self) -> String {
        (self.get)(&defaults())
    }

    pub fn recommendation(&self, m: &Machine) -> Rec {
        match self.recommend {
            Some(r) => r(m),
            None => Rec { value: self.default_value(), why: "the default".into() },
        }
    }

    /// Whether going from `old` to `new` lowers protection.
    pub fn weakens(&self, old: &str, new: &str) -> bool {
        let num = |v: &str| v.trim().parse::<u64>().ok();
        let unq = |v: &str| v.trim().trim_matches('"').to_string();
        match self.safer {
            Safer::Neutral => false,
            Safer::True => old.trim() == "true" && new.trim() == "false",
            Safer::False => old.trim() == "false" && new.trim() == "true",
            Safer::Set => !matches!(unq(old).as_str(), "" | "none") && matches!(unq(new).as_str(), "" | "none"),
            Safer::Order(o) => {
                // "*" stands for any value not listed (e.g. a list of dm-crypt names)
                let pos = |v: &str| {
                    let v = unq(v);
                    o.iter().position(|c| *c == v).or_else(|| o.iter().position(|c| *c == "*")).unwrap_or(o.len())
                };
                pos(new) > pos(old)
            }
            Safer::Lower => matches!((num(old), num(new)), (Some(a), Some(b)) if b > a),
            Safer::LowerNotZero => match (num(old), num(new)) {
                (Some(a), Some(0)) => a != 0,
                (Some(0), Some(_)) => false,
                (Some(a), Some(b)) => b > a,
                _ => false,
            },
            Safer::HigherNotZero => match (num(old), num(new)) {
                (Some(a), Some(0)) => a != 0,
                (Some(0), Some(_)) => false,
                (Some(a), Some(b)) => b < a,
                _ => false,
            },
        }
    }

    pub fn card(&self, c: &Config, m: &Machine) -> Card {
        Card {
            name: self.name(),
            title: self.title,
            value: (self.get)(c),
            default: self.default_value(),
            recommended: self.recommendation(m),
            level: self.level,
            range: self.range(),
        }
    }

    /// The card as text lines (docs/control-concept.md §6).
    pub fn card_text(&self, c: &Config, m: &Machine) -> String {
        let k = self.card(c, m);
        let mut s = String::new();
        s += &format!("{}\n", self.explain);
        if !self.protects.is_empty() {
            s += &format!("Protects: {}\n", self.protects);
        }
        if !self.costs.is_empty() {
            s += &format!("Costs: {}\n", self.costs);
        }
        let mark = if k.value == k.recommended.value { " ✓" } else { "" };
        s += &format!("Recommended: {}{} ({})\n", k.recommended.value, mark, k.recommended.why);
        s += &format!("Default: {} · Range: {} · Applies: at panicord's next start", k.default, k.range);
        if k.level == Level::Expert {
            s += " · Expert";
        }
        s
    }
}

/// The configuration with every key left out.
pub fn defaults() -> Config {
    Config::parse("").expect("the defaults are valid")
}

pub fn find(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.name() == name)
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

fn opt_path(p: &Option<std::path::PathBuf>) -> String {
    p.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "none".into())
}

fn rec(value: &str, why: impl Into<String>) -> Rec {
    Rec { value: value.into(), why: why.into() }
}

const TUNE: &str = "the tuning at the machine's final place proposes it";

/// The fields every entry shares; each entry overrides what it needs.
const BASE: Setting = Setting {
    section: "",
    key: "",
    kind: Kind::Bool,
    title: "",
    group: "Configuration",
    level: Level::Expert,
    explain: "",
    protects: "",
    costs: "",
    safer: Safer::Neutral,
    recommend: None,
    get: |_| String::new(),
};

// every entry ends in ..BASE, also those that set every field (uniform and future-proof)
#[allow(clippy::needless_update)]
pub static SETTINGS: &[Setting] = &[
    // --- Service ---
    Setting { key: "dry_run", kind: Kind::Bool, title: "Dry run", group: "Service", level: Level::Standard,
        explain: "true: a trigger only logs. false: panicor protects for real.",
        protects: "false: the disk keys are wiped and the machine powers off on a trigger.",
        costs: "false: a false trigger (thresholds too sensitive) powers the machine off; unsaved work is lost.",
        safer: Safer::False,
        recommend: Some(|_| rec("false", "after at least 5 minutes of normal use in dry run without a false trigger")),
        get: |c| c.dry_run.to_string(), ..BASE },
    Setting { section: "system", key: "red_mode", kind: Kind::Bool, title: "Red mode", group: "Service", level: Level::Standard,
        explain: "Every failed arming triggers, also a missing dongle at boot. Without it only failures that point to an attack trigger.",
        protects: "Booting the machine with the dongle removed, or any arming failure an attacker could provoke.",
        costs: "No boot without the dongle: recovery needs systemd.mask=panicord.service on the kernel command line.",
        safer: Safer::True,
        recommend: Some(|_| rec("false", "the dongle must then never be away at boot; turn it on when that is guaranteed")),
        get: |c| c.system.red_mode.to_string(), ..BASE },
    Setting { section: "system", key: "shutdown_cap_s", kind: int(10, 3600, "s"), title: "Longest coordinated shutdown", group: "Service",
        explain: "A coordinated reboot or power-off still running after this triggers.",
        protects: "A shutdown held up on purpose (a service that never stops) while the keys stay in RAM.",
        costs: "Too short: a slow but legitimate shutdown ends in a trigger (no data loss beyond the shutdown itself).",
        safer: Safer::Lower, get: |c| c.system.shutdown_cap_s.to_string(), ..BASE },
    // --- Device and link ---
    Setting { key: "device", kind: Kind::Path, title: "Dongle device", group: "Device",
        explain: "Serial device of the dongle. /dev/panicor is the name the udev rule gives it.",
        get: |c| c.device.display().to_string(), ..BASE },
    Setting { section: "pki", key: "device_identity", kind: Kind::OptHex64, title: "Dongle identity", group: "Device",
        explain: "SHA-256 of the dongle's identity key. Empty: the only enrolled dongle (the only device record).",
        costs: "Needed only with several enrolled dongles.",
        get: |c| c.pki.device_identity.clone(), ..BASE },
    Setting { section: "pki", key: "ca_cert", kind: Kind::OptPath, title: "Project CA certificate", group: "Device",
        explain: "With it, the dongle's certificate chain must also lead to this CA; without it the dongle is trusted through its pinned identity alone.",
        protects: "A dongle with a valid pin but a certificate from another CA.",
        safer: Safer::Set, get: |c| opt_path(&c.pki.ca_cert), ..BASE },
    Setting { section: "pki", key: "host_cert", kind: Kind::Path, title: "Host certificate", group: "Device",
        explain: "This host's certificate, presented to the dongle.", get: |c| c.pki.host_cert.display().to_string(), ..BASE },
    Setting { section: "pki", key: "host_key", kind: Kind::Path, title: "Host key", group: "Device",
        explain: "This host's private key (0600, root).", get: |c| c.pki.host_key.display().to_string(), ..BASE },
    Setting { section: "link", key: "timeout_ms", kind: int(2, 10_000, "ms"), title: "Link silence", group: "Device",
        explain: "Longest gap between two valid telemetry frames while armed; silence for longer triggers. At least two frame periods.",
        protects: "Cutting or blocking the link, unplugging the dongle.",
        costs: "Too short: a busy USB bus or host causes false triggers.",
        safer: Safer::Lower, get: |c| c.link.timeout_ms.to_string(), ..BASE },
    Setting { section: "link", key: "handshake_timeout_ms", kind: int(500, 60_000, "ms"), title: "Arming handshake", group: "Device",
        explain: "HELLO, TLS handshake and CONFIG/STATUS must finish within this when arming.",
        get: |c| c.link.handshake_timeout_ms.to_string(), ..BASE },
    Setting { section: "link", key: "challenge_interval_ms", kind: int(500, 600_000, "ms"), title: "Challenge interval", group: "Device",
        explain: "How often the dongle must prove with its epoch key that it is still the enrolled one.",
        protects: "A replaced or relayed dongle: the gap an attacker has is at most this long.",
        costs: "Shorter: more signing work on the dongle (negligible above 1 s).",
        safer: Safer::Lower, get: |c| c.link.challenge_interval_ms.to_string(), ..BASE },
    Setting { section: "link", key: "challenge_timeout_ms", kind: int(500, 60_000, "ms"), title: "Challenge answer time", group: "Device",
        explain: "Time the dongle has to answer a challenge; no or a wrong answer triggers.",
        safer: Safer::Lower, get: |c| c.link.challenge_timeout_ms.to_string(), ..BASE },
    Setting { section: "link", key: "max_lag_ms", kind: int(0, 60_000, "ms"), title: "Relay detection (lag)", group: "Device",
        explain: "Telemetry may lag behind the dongle's own clock by at most this (a relay that buffers frames makes the lag grow); 0 = off.",
        protects: "A relay that records and replays telemetry while the machine is moved.",
        costs: "Too short: false triggers on a heavily loaded host.",
        safer: Safer::LowerNotZero, get: |c| c.link.max_lag_ms.to_string(), ..BASE },
    Setting { section: "link", key: "topology", kind: Kind::Choice(&["off", "warn", "refuse"]), title: "USB path check", group: "Device",
        explain: "The dongle's USB path (port, hubs) against the one pinned at enrolment. warn: log it; refuse: arming fails (with red mode it triggers).",
        protects: "An extender or hub put between the dongle and the machine (relay, tap).",
        costs: "refuse: moving the dongle to another port needs a reconfirm.",
        safer: Safer::Order(&["refuse", "warn", "off"]),
        recommend: Some(|m| match m.chassis {
            Chassis::Server | Chassis::Desktop => rec("refuse", format!("{}: the dongle stays in one port", m.chassis.as_str())),
            _ => rec("warn", "the dongle may move between ports"),
        }),
        get: |c| topo(c.link.topology), ..BASE },
    Setting { section: "link", key: "power_ups", kind: Kind::Choice(&["one", "any"]), title: "Dongle power-ups between sessions", group: "Device",
        explain: "The dongle counts every power-up; the record keeps the count either way. any (default): any number between two sessions is accepted and logged. one (optional check): a single one (a plug-in or a start of the machine); more means the dongle was powered up elsewhere: arming is refused, which triggers.",
        protects: "A dongle taken away and powered up elsewhere in between (fault injection, probing).",
        costs: "one: a machine that powers its USB port twice on a cold start refuses the dongle after every switch-on (reconfirm).",
        safer: Safer::Order(&["one", "any"]),
        get: |c| match c.link.power_ups {
            panicord::config::PowerUps::One => "one".into(),
            panicord::config::PowerUps::Any => "any".into(),
        }, ..BASE },
    // --- Detection ---
    Setting { section: "detection", key: "frame_rate_hz", kind: int(1, 200, "Hz"), title: "Telemetry rate", group: "Detection",
        explain: "Telemetry frames per second.", get: |c| c.detection.frame_rate_hz.to_string(), ..BASE },
    Setting { section: "detection", key: "sensor_rate_hz", kind: int(10, 400, "Hz"), title: "Sensor rate", group: "Detection",
        explain: "Sensor samples per second (at least the frame rate).", get: |c| c.detection.sensor_rate_hz.to_string(), ..BASE },
    Setting { section: "detection", key: "gyro_mrad_s", kind: int(0, 35_000, "mrad/s"), title: "Rotation threshold", group: "Detection",
        explain: "Rotation speed that counts as motion (0 = off).",
        protects: "Lifting, turning or carrying the machine.", costs: "Lower: typing or a bumped desk may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("150", TUNE)), get: |c| c.detection.gyro_mrad_s.to_string(), ..BASE },
    Setting { section: "detection", key: "accel_mm_s2", kind: int(0, 160_000, "mm/s²"), title: "Acceleration threshold", group: "Detection",
        explain: "Linear acceleration (without gravity) that counts as motion (0 = off).",
        protects: "Pushing or sliding the machine.", costs: "Lower: vibration (a fan, a door) may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("400", TUNE)), get: |c| c.detection.accel_mm_s2.to_string(), ..BASE },
    Setting { section: "detection", key: "tilt_mdeg", kind: int(0, 180_000, "mdeg"), title: "Tilt threshold", group: "Detection",
        explain: "Tilt against the gravity direction at arming (0 = off).",
        protects: "Slow lifting that stays below the rotation threshold.", costs: "Lower: opening the lid of a laptop may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("3000", TUNE)), get: |c| c.detection.tilt_mdeg.to_string(), ..BASE },
    Setting { section: "detection", key: "orientation_mdeg", kind: int(0, 180_000, "mdeg"), title: "Orientation threshold", group: "Detection",
        explain: "Change of the magnetometer-referenced orientation against arming (0 = off).",
        protects: "Slow turning on a flat surface (no tilt).", costs: "Lower: magnetic disturbances (a phone, a speaker) may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("10000", TUNE)), get: |c| c.detection.orientation_mdeg.to_string(), ..BASE },
    Setting { section: "detection", key: "mag_delta_cut", kind: int(0, 50_000, "0.01 µT"), title: "Magnetic field change", group: "Detection",
        explain: "Change of the magnetic field vector since arming (0 = off).",
        protects: "Sliding the machine without rotating it.", costs: "Lower: a phone or a closing laptop lid nearby may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("1000", TUNE)), get: |c| c.detection.mag_delta_cut.to_string(), ..BASE },
    Setting { section: "detection", key: "debounce_samples", kind: int(1, 1000, "samples"), title: "Debounce", group: "Detection",
        explain: "Consecutive samples above a threshold before it counts.",
        costs: "Higher: slower reaction (samples / sensor rate); lower: single spikes trigger.",
        safer: Safer::Lower, get: |c| c.detection.debounce_samples.to_string(), ..BASE },
    Setting { section: "detection", key: "baseline_samples", kind: int(1, 1000, "samples"), title: "Baseline at arming", group: "Detection",
        explain: "Samples averaged at arming.", get: |c| c.detection.baseline_samples.to_string(), ..BASE },
    Setting { section: "detection", key: "sensor_timeout_ms", kind: int(10, 10_000, "ms"), title: "Sensor silence", group: "Detection",
        explain: "The dongle reports a sensor fault after this much sensor silence.",
        protects: "A disconnected or jammed sensor.", safer: Safer::Lower, get: |c| c.detection.sensor_timeout_ms.to_string(), ..BASE },
    Setting { section: "detection", key: "mag_min_ut", kind: int(0, 5000, "µT"), title: "Weakest plausible field", group: "Detection",
        explain: "Host check: the magnetic field must be at least this strong at arming and while armed; 0 = off.",
        protects: "A shielded magnetometer (it reads too little).", safer: Safer::HigherNotZero, get: |c| c.detection.mag_min_ut.to_string(), ..BASE },
    Setting { section: "detection", key: "mag_max_ut", kind: int(0, 5000, "µT"), title: "Strongest plausible field", group: "Detection",
        explain: "Host check: the magnetic field may be at most this strong; 0 = off.",
        protects: "A magnet placed before arming that saturates the magnetometer and blinds the magnetic check.",
        safer: Safer::LowerNotZero, get: |c| c.detection.mag_max_ut.to_string(), ..BASE },
    Setting { section: "detection", key: "frozen_ms", kind: int(0, 60_000, "ms"), title: "Frozen sensor", group: "Detection", level: Level::Standard,
        explain: "Host check: magnetometer or acceleration values exactly unchanged this long = frozen sensor (real sensors always show noise); 0 = off.",
        protects: "A replayed or frozen sensor feed.", costs: "Too short: a very quiet place may trigger.",
        safer: Safer::LowerNotZero, recommend: Some(|_| rec("600", "on by default against a replaced or emulated sensor (C48): a real sensor changes its values within at most 120 ms at rest (test machine); the tuning's rest phase measures this place")),
        get: |c| c.detection.frozen_ms.to_string(), ..BASE },
    Setting { section: "detection", key: "switch_loop", kind: Kind::Bool, title: "Switch loop", group: "Detection", level: Level::Standard,
        explain: "Normally-closed switches (case, drawer, door) in series on the dongle's switch input to GND; one opening or the wire cut counts as motion.",
        protects: "Opening the case or a drawer without moving the machine.",
        costs: "Only with a loop wired: an open input triggers at once.",
        safer: Safer::True, recommend: Some(|_| rec("false", "turn it on only with a switch loop wired")),
        get: |c| c.detection.switch_loop.to_string(), ..BASE },
    // --- Trigger ---
    Setting { section: "trigger", key: "dm_crypt", kind: Kind::DmCrypt, title: "Disk keys to wipe", group: "Trigger", level: Level::Standard,
        explain: "all: every dm-crypt volume, also ones opened while armed; none; or a list of names.",
        protects: "Data on encrypted volumes after the power-off.",
        costs: "none or a list: volumes left out keep their keys until the power is gone.",
        safer: Safer::Order(&["all", "*", "none"]), recommend: Some(|_| rec("all", "covers volumes opened later too")),
        get: |c| dm(&c.trigger.dm_crypt), ..BASE },
    Setting { section: "trigger", key: "mode", kind: Kind::Choice(&["protect", "demo"]), title: "Trigger mode", group: "Trigger",
        explain: "protect: every step bounded. demo: sync until done, then wipe and power off.",
        protects: "protect: the keys go within milliseconds even under write load.",
        costs: "demo: no data loss, but NOT protected in time (for demonstrations only).",
        safer: Safer::Order(&["protect", "demo"]), get: |c| tm(c.trigger.mode), ..BASE },
    Setting { section: "trigger", key: "sync_ms", kind: int(0, 5_000, "ms"), title: "Sync before the wipe", group: "Trigger",
        explain: "0: wipe at once, sync after. > 0: sync first, wipe at the latest after this.",
        costs: "> 0: under write load the wipe waits up to this long (measured: seconds).",
        safer: Safer::Lower, get: |c| c.trigger.sync_ms.to_string(), ..BASE },
    Setting { section: "trigger", key: "power_off_ms", kind: int(1, 10_000, "ms"), title: "Latest power-off", group: "Trigger", level: Level::Standard,
        explain: "Latest power-off after the trigger (sysrq o); earlier as soon as the wipe and the page-cache emptying are done.",
        protects: "Keys and decrypted data in RAM: the shorter, the less time for a cold-boot or DMA attack.",
        costs: "Too short: the page cache is not empty yet when the power goes (the Page cache measurement proposes a value).",
        safer: Safer::Lower, get: |c| c.trigger.power_off_ms.to_string(), ..BASE },
    Setting { section: "trigger", key: "retry_ms", kind: int(100, 10_000, "ms"), title: "Power-off fallback", group: "Trigger",
        explain: "If the machine still runs this long after sysrq o: the power-off system call.",
        safer: Safer::Lower, get: |c| c.trigger.retry_ms.to_string(), ..BASE },
    Setting { section: "trigger", key: "rescan_ms", kind: int(100, 60_000, "ms"), title: "Look for new volumes", group: "Trigger",
        explain: "How often to look for dm-crypt volumes opened while armed.",
        safer: Safer::Lower, get: |c| c.trigger.rescan_ms.to_string(), ..BASE },
    Setting { section: "trigger", key: "drop_cache", kind: Kind::Choice(&["auto", "on", "off"]), title: "Empty the page cache", group: "Trigger",
        explain: "Empty the page cache after the wipe (bounded by power_off_ms). auto: only with init_on_free=1, otherwise the freed pages keep their content.",
        protects: "Decrypted file contents in RAM.", costs: "Takes time before the power-off (measured in Page cache).",
        safer: Safer::Order(&["on", "auto", "off"]),
        recommend: Some(|m| if m.init_on_free { rec("auto", "init_on_free=1 is on: emptying the cache really clears it") } else { rec("auto", "turn on init_on_free=1 (Hardening) for it to take effect") }),
        get: |c| dc(c.trigger.drop_cache), ..BASE },
    // --- Physical access ---
    Setting { section: "trigger", key: "on_hotplug", kind: Kind::Bool, title: "New device = trigger", group: "Physical access", level: Level::Standard,
        explain: "A new USB, Thunderbolt or PCI device while armed triggers, and so does unplugging and plugging back any device.",
        protects: "Keystroke-injection sticks and DMA devices on free ports.",
        costs: "Plugging in a mouse or a stick powers the machine off.",
        safer: Safer::True,
        recommend: Some(|m| match m.chassis {
            Chassis::Server => rec("true", "server: nothing gets plugged in while it runs unattended"),
            _ => rec("false", format!("{}: devices get plugged in during use; turn it on if the free ports stay empty", m.chassis.as_str())),
        }),
        get: |c| c.trigger.on_hotplug.to_string(), ..BASE },
    Setting { section: "system", key: "inhibit_suspend", kind: Kind::Bool, title: "Block suspend", group: "Physical access", level: Level::Standard,
        explain: "Suspend is blocked while armed; a suspend that starts anyway triggers.",
        protects: "A sleeping machine keeps the disk keys in RAM (cold boot, DMA) and does not watch motion.",
        costs: "No suspend while armed (closing a laptop's lid keeps it running).",
        safer: Safer::True,
        recommend: Some(|m| rec("true", if m.chassis == Chassis::Laptop { "laptop: the lid would otherwise suspend it" } else { "a suspended machine is unprotected" })),
        get: |c| c.system.inhibit_suspend.to_string(), ..BASE },
    // --- Hardening ---
    Setting { section: "system", key: "watchdog", kind: Kind::OptPath, title: "Hardware watchdog", group: "Hardening", level: Level::Standard,
        explain: "Fed while armed: resets the machine if panicord hangs, and is the third stage when both power-off routes fail.",
        protects: "A frozen or killed panicord, a power-off that does not happen.",
        costs: "A reset is not a key wipe; not usable if systemd already uses the watchdog (RuntimeWatchdogSec=).",
        safer: Safer::Set,
        recommend: Some(|m| match &m.watchdog {
            Some(w) => rec(w, "a hardware watchdog is present"),
            None => rec("none", "no watchdog device on this machine"),
        }),
        get: |c| opt_path(&c.system.watchdog), ..BASE },
    Setting { section: "system", key: "watchdog_timeout_s", kind: int(2, 60, "s"), title: "Watchdog timeout", group: "Hardening",
        explain: "Watchdog timeout; longer than power_off_ms + retry_ms.",
        safer: Safer::Lower, get: |c| c.system.watchdog_timeout_s.to_string(), ..BASE },
    Setting { section: "system", key: "mlock", kind: Kind::Bool, title: "Lock panicord in RAM", group: "Hardening",
        explain: "panicord's memory is locked: never swapped, and the trigger's code never has to be read from disk.",
        protects: "A trigger stalled on a page read from a suspended or slow disk.",
        safer: Safer::True, get: |c| c.system.mlock.to_string(), ..BASE },
    Setting { section: "system", key: "state_dir", kind: Kind::Path, title: "Runtime directory", group: "Hardening",
        explain: "Armed marker and control socket; must be a per-boot tmpfs directory (systemd's RuntimeDirectory).",
        get: |c| c.system.state_dir.display().to_string(), ..BASE },
    Setting { section: "system", key: "record_dir", kind: Kind::Path, title: "Device records", group: "Hardening",
        explain: "Pinned epoch keys and the last accepted counters of the enrolled dongles.",
        get: |c| c.system.record_dir.display().to_string(), ..BASE },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_are_checked() {
        let p = find("trigger.power_off_ms").unwrap();
        assert_eq!(p.literal("900").unwrap().as_deref(), Some("900"));
        assert!(p.literal("0").is_err() && p.literal("x").is_err() && p.literal("10001").is_err());
        let m = find("trigger.mode").unwrap();
        assert_eq!(m.literal("demo").unwrap().as_deref(), Some("\"demo\""));
        assert!(m.literal("fast").is_err());
        let w = find("system.watchdog").unwrap();
        assert_eq!(w.literal("none").unwrap(), None);
        assert!(w.literal("dev/x").is_err() && w.literal("/dev/\"x").is_err());
        let d = find("dry_run").unwrap();
        assert_eq!(d.literal("no").unwrap().as_deref(), Some("false"));
        let dm = find("trigger.dm_crypt").unwrap();
        assert_eq!(dm.literal("all").unwrap().as_deref(), Some("\"all\""));
        assert_eq!(dm.literal("cryptroot, data").unwrap().as_deref(), Some("[\"cryptroot\", \"data\"]"));
        assert!(dm.literal("a\"b").is_err() && dm.literal(",").is_err());
        let id = find("pki.device_identity").unwrap();
        assert_eq!(id.literal("").unwrap(), None);
        assert!(id.literal("abc").is_err());
        assert_eq!(id.literal(&"AB".repeat(32)).unwrap(), Some(format!("\"{}\"", "ab".repeat(32))));
    }

    #[test]
    fn every_key_of_the_template_is_a_setting_and_reads_from_the_defaults() {
        let c = defaults();
        for s in SETTINGS {
            assert!(s.title.len() > 2 && !s.explain.is_empty(), "{}", s.name());
            if s.key != "device_identity" {
                assert!(!(s.get)(&c).is_empty(), "{}", s.name());
            }
        }
        // every key the template mentions (commented out or not) has a setting
        let t = include_str!("../../../../config/panicor.example.toml");
        let mut section = String::new();
        for l in t.lines() {
            let l = l.trim().trim_start_matches("# ").trim();
            if let Some(s) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = s.to_string();
            } else if let Some((k, _)) = l.split_once(" = ") {
                if !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
                    let name = if section.is_empty() { k.to_string() } else { format!("{section}.{k}") };
                    assert!(find(&name).is_some(), "{name} has no setting");
                }
            }
        }
    }

    #[test]
    fn weakening_changes_are_recognised() {
        let w = |n: &str, a: &str, b: &str| find(n).unwrap().weakens(a, b);
        assert!(w("dry_run", "false", "true") && !w("dry_run", "true", "false"));
        assert!(w("detection.gyro_mrad_s", "150", "300") && w("detection.gyro_mrad_s", "150", "0"));
        assert!(!w("detection.gyro_mrad_s", "150", "100") && !w("detection.gyro_mrad_s", "0", "150"));
        assert!(w("detection.mag_min_ut", "15", "10") && w("detection.mag_min_ut", "15", "0") && !w("detection.mag_min_ut", "15", "20"));
        assert!(w("link.topology", "\"refuse\"", "\"warn\"") && !w("link.topology", "warn", "refuse"));
        assert!(w("link.power_ups", "\"one\"", "\"any\"") && !w("link.power_ups", "any", "one"));
        assert!(w("system.watchdog", "/dev/watchdog0", "none") && !w("system.watchdog", "none", "/dev/watchdog0"));
        assert!(w("trigger.dm_crypt", "all", "cryptroot") && !w("trigger.dm_crypt", "cryptroot", "all"));
        assert!(w("trigger.on_hotplug", "true", "false"));
        assert!(!w("detection.frame_rate_hz", "50", "10"));
    }

    #[test]
    fn recommendations_follow_the_machine() {
        let laptop = Machine::plain(Chassis::Laptop);
        let server = Machine { watchdog: Some("/dev/watchdog0".into()), ..Machine::plain(Chassis::Server) };
        let r = |n: &str, m: &Machine| find(n).unwrap().recommendation(m).value;
        assert_eq!(r("trigger.on_hotplug", &laptop), "false");
        assert_eq!(r("trigger.on_hotplug", &server), "true");
        assert_eq!(r("link.topology", &server), "refuse");
        assert_eq!(r("system.watchdog", &laptop), "none");
        assert_eq!(r("system.watchdog", &server), "/dev/watchdog0");
        assert_eq!(r("link.timeout_ms", &laptop), find("link.timeout_ms").unwrap().default_value());
        let text = find("system.inhibit_suspend").unwrap().card_text(&defaults(), &laptop);
        assert!(text.contains("Protects:") && text.contains("Costs:") && text.contains("Recommended: true ✓ (laptop"), "{text}");
    }

    #[test]
    fn standard_holds_the_owner_decisions() {
        let std: Vec<String> = SETTINGS.iter().filter(|s| s.level == Level::Standard).map(|s| s.name()).collect();
        for n in ["dry_run", "system.red_mode", "trigger.dm_crypt", "trigger.on_hotplug", "system.inhibit_suspend", "system.watchdog"] {
            assert!(std.contains(&n.to_string()), "{n}");
        }
        assert!(!std.contains(&"link.challenge_timeout_ms".to_string()));
    }
}
