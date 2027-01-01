//! What kind of machine this is, for the recommendations (docs/control-concept.md §4 step 3):
//! the DMI chassis type, a battery, a hardware watchdog, init_on_free.

use super::facts::Env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chassis {
    Laptop,
    Desktop,
    Server,
    Unknown,
}

impl Chassis {
    /// SMBIOS chassis type (DMI `chassis_type`, SMBIOS 3.x table 17).
    pub fn from_dmi(t: u32) -> Self {
        match t {
            8 | 9 | 10 | 11 | 14 | 30 | 31 | 32 => Self::Laptop,
            3 | 4 | 5 | 6 | 7 | 13 | 15 | 16 | 34 | 35 | 36 => Self::Desktop,
            17 | 23 | 24 | 25 | 28 | 29 => Self::Server,
            _ => Self::Unknown,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "laptop" => Some(Self::Laptop),
            "desktop" => Some(Self::Desktop),
            "server" => Some(Self::Server),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Laptop => "laptop",
            Self::Desktop => "desktop",
            Self::Server => "server",
            Self::Unknown => "unknown machine type",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// The profile the recommendations use: the detected one, or the owner's correction.
    pub chassis: Chassis,
    /// What the hardware says.
    pub detected: Chassis,
    /// The raw DMI chassis type, for the "why" texts.
    pub chassis_type: Option<u32>,
    pub battery: bool,
    /// The first hardware watchdog device, e.g. `/dev/watchdog0`.
    pub watchdog: Option<String>,
    pub init_on_free: bool,
}

impl Machine {
    pub fn detect(env: &Env) -> Self {
        let chassis_type = env.read("/sys/class/dmi/id/chassis_type").and_then(|t| t.trim().parse().ok());
        let mut chassis = chassis_type.map_or(Chassis::Unknown, Chassis::from_dmi);
        let battery = std::fs::read_dir(env.path("/sys/class/power_supply"))
            .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("BAT")))
            .unwrap_or(false);
        if chassis == Chassis::Unknown && battery {
            chassis = Chassis::Laptop;
        }
        let detected = chassis;
        // the owner's correction (wizard step "Machine profile")
        if let Some(p) = super::prefs::get(env, "profile").and_then(|p| Chassis::parse(&p)) {
            chassis = p;
        }
        let watchdog = (0..4).map(|i| format!("/dev/watchdog{i}")).find(|p| env.path(p).exists());
        let init_on_free = env.read("/proc/cmdline").is_some_and(|c| c.split_whitespace().any(|w| w == "init_on_free=1"));
        Self { chassis, detected, chassis_type, battery, watchdog, init_on_free }
    }

    /// A machine for tests and for rendering without a system.
    pub fn plain(chassis: Chassis) -> Self {
        Self { chassis, detected: chassis, chassis_type: None, battery: chassis == Chassis::Laptop, watchdog: None, init_on_free: false }
    }

    /// "laptop (DMI chassis type 10)".
    pub fn describe(&self) -> String {
        if self.chassis != self.detected {
            return format!("{} (set by you; detected: {})", self.chassis.as_str(), self.detected.as_str());
        }
        match self.chassis_type {
            Some(t) => format!("{} (DMI chassis type {t})", self.chassis.as_str()),
            None if self.battery => format!("{} (battery present)", self.chassis.as_str()),
            None => self.chassis.as_str().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn detects_the_machine_from_sysfs() {
        let root = std::env::temp_dir().join(format!("panicor-machine-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["sys/class/dmi/id", "sys/class/power_supply/BAT0", "dev", "proc"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("sys/class/dmi/id/chassis_type"), "10\n").unwrap();
        fs::write(root.join("dev/watchdog0"), "").unwrap();
        fs::write(root.join("proc/cmdline"), "quiet init_on_free=1\n").unwrap();
        let env = Env { root: root.clone(), config: root.join("x.toml"), live: false };
        let m = Machine::detect(&env);
        assert_eq!(m.chassis, Chassis::Laptop);
        assert!(m.battery && m.init_on_free);
        assert_eq!(m.watchdog.as_deref(), Some("/dev/watchdog0"));
        assert_eq!(m.describe(), "laptop (DMI chassis type 10)");
        fs::write(root.join("sys/class/dmi/id/chassis_type"), "23\n").unwrap();
        assert_eq!(Machine::detect(&env).chassis, Chassis::Server);
        assert!(Path::new(&root).exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
