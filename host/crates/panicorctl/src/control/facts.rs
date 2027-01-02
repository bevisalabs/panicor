//! What this machine is configured for, read live (PLAN.md C25): the model behind
//! `panicorctl status` and `panicorctl control`. Files are read below `Env::root` (tests use a
//! fake tree); commands and kernel interfaces only when `Env::live`.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::estimate::{self, Estimate};
use super::settings::{self, SETTINGS};
use panicord::checks;
use panicord::config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Bad,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Bad => "bad",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub key: String,
    pub label: String,
    pub level: Level,
    pub value: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub name: &'static str,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default)]
pub struct Header {
    pub version: &'static str,
    /// The build's git commit (build.rs; empty outside a checkout).
    pub commit: &'static str,
    pub host: String,
    pub daemon: String,
    pub secure_boot: String,
    pub lockdown: String,
    /// Read as an ordinary user: root-only facts are missing.
    pub unprivileged: bool,
    /// Configured but not active until the next boot.
    pub reboot_needed: Vec<String>,
}

impl Header {
    /// "0.1.0 · 147e504" (the version alone without a commit).
    pub fn build(&self) -> String {
        if self.commit.is_empty() { self.version.to_string() } else { format!("{} · {}", self.version, self.commit) }
    }
}

#[derive(Debug, Clone)]
pub struct Facts {
    pub header: Header,
    pub sections: Vec<Section>,
    /// Parsed panicor.toml, if valid.
    pub config: Option<Config>,
    pub config_text: Option<String>,
    pub estimate: Option<Estimate>,
    pub sysrq: Option<u32>,
    pub boot: super::edit::Boot,
    /// The dongle's USB chain and link timing as a picture (PLAN.md C34 #8).
    pub link_picture: Vec<String>,
    /// Laptop, desktop or server, watchdog, init_on_free: the basis of the recommendations.
    pub machine: super::machine::Machine,
}

pub struct Env {
    pub root: PathBuf,
    pub config: PathBuf,
    pub live: bool,
}

impl Env {
    pub fn system(config: PathBuf) -> Self {
        Self { root: "/".into(), config, live: true }
    }

    pub fn path(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    /// The dongle's identity as `Config::device_identity`, with the record directory under
    /// this system's root (an empty `pki.device_identity` = the only record there).
    pub fn identity(&self, c: &Config) -> Result<[u8; 32], String> {
        if c.pki.device_identity.is_empty() {
            panicord::config::single_record(&self.path(&c.system.record_dir.display().to_string()))
        } else {
            c.device_identity()
        }
    }

    pub fn read(&self, p: &str) -> Option<String> {
        fs::read_to_string(self.path(p)).ok()
    }

    pub fn cmd(&self, args: &[&str]) -> Option<String> {
        if !self.live {
            return None;
        }
        run_bounded(args, CMD_LIMIT)
    }
}

/// A probe that hangs (D-Bus, a big journal, a stuck block device) must not freeze `control`:
/// its screen is in raw mode, Ctrl+C is only a key there.
const CMD_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// stdout of `args`, None when it cannot run or takes longer than `limit` (then killed).
fn run_bounded(args: &[&str], limit: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut child = Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // read meanwhile: a full pipe would stop the child before it can exit
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });
    let end = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < end => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = reader.join().ok()?;
    Some(String::from_utf8_lossy(&out).trim().to_string())
}

#[cfg(test)]
#[test]
fn a_hanging_probe_is_killed_at_its_limit() {
    let t = std::time::Instant::now();
    assert_eq!(run_bounded(&["sleep", "30"], std::time::Duration::from_millis(200)), None);
    assert!(t.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(run_bounded(&["echo", "hi"], CMD_LIMIT).as_deref(), Some("hi"));
}


fn item(key: &str, label: &str, level: Level, value: impl Into<String>, detail: impl Into<String>) -> Item {
    Item { key: key.into(), label: label.into(), level, value: value.into(), detail: detail.into() }
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname into a sized buffer.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return "?".into();
    }
    String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(0)]).into_owned()
}

/// The header's state while panicord does not run.
pub const DISARMED: &str = "DISARMED";

pub fn gather(env: &Env) -> Facts {
    let config_text = fs::read_to_string(&env.config).ok();
    let parsed = config_text.as_deref().map(Config::parse);
    let config = parsed.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let cmdline = env.read("/proc/cmdline").unwrap_or_default();
    let init_on_free = cmdline.split_whitespace().any(|w| w == "init_on_free=1");
    let sysrq = env.read("/proc/sys/kernel/sysrq").and_then(|v| v.trim().parse().ok());
    let boot = super::edit::boot(&env.root);

    // --- header ---
    // SAFETY: plain syscall.
    let root_user = !env.live || unsafe { libc::geteuid() } == 0;
    let mut h = Header {
        version: env!("CARGO_PKG_VERSION"),
        commit: env!("PANICOR_COMMIT"),
        host: if env.live { hostname() } else { "test".into() },
        unprivileged: !root_user,
        ..Default::default()
    };
    let state_dir = config.as_ref().map(|c| c.system.state_dir.clone()).unwrap_or_else(|| "/run/panicor".into());
    let armed = if env.live { panicord::ctl::request(&state_dir, "status") } else { None };
    let active = env.cmd(&["systemctl", "is-active", "panicord"]).unwrap_or_default();
    h.daemon = match (armed.as_deref(), active.as_str(), config.as_ref().map(|c| c.dry_run)) {
        (Some("armed"), _, Some(true)) => "ARMED (dry run: only logs)".into(),
        (Some("armed"), _, _) => "ARMED".into(),
        // the control socket answers root only: do not guess
        (None, "active" | "activating", _) if h.unprivileged => "running (armed or not: only root can see it, sudo panicorctl status)".into(),
        (Some(_), _, _) | (None, "active" | "activating", _) => "arming, NOT protected yet (or waiting for the dongle)".into(),
        _ => DISARMED.into(),
    };
    h.secure_boot = fs::read(env.path("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c"))
        .ok()
        .and_then(|b| b.last().copied())
        .map(|v| if v == 1 { "on" } else { "off" })
        .unwrap_or(if env.path("/sys/firmware/efi").exists() { "unknown" } else { "no UEFI" })
        .into();
    h.lockdown = env
        .read("/sys/kernel/security/lockdown")
        .and_then(|l| l.split_whitespace().find(|w| w.starts_with('[')).map(|w| w.trim_matches(&['[', ']'][..]).to_string()))
        .unwrap_or_else(|| "n/a".into());
    let boot_text = match &boot {
        super::edit::Boot::KernelCmdline(p) | super::edit::Boot::Grub(p) => fs::read_to_string(p).unwrap_or_default(),
        super::edit::Boot::Unknown => String::new(),
    };
    if boot_text.contains("init_on_free=1") && !init_on_free {
        h.reboot_needed.push("init_on_free=1".into());
    }
    if let (Some(v), Some(file)) = (sysrq, env.read(super::edit::SYSCTL_FILE)) {
        if let Some(want) = file.lines().find_map(|l| l.trim().strip_prefix("kernel.sysrq").map(|r| r.trim_start_matches([' ', '=']).trim().to_string())) {
            if want.parse::<u32>().ok() != Some(v) {
                h.reboot_needed.push(format!("kernel.sysrq = {want} (or: sysctl --system)"));
            }
        }
    }

    let mut sections = vec![];

    // --- device ---
    let mut dev = vec![];
    match &config {
        Some(c) => {
            dev.push(if env.path(&c.device.display().to_string()).exists() {
                item("dongle", "Dongle", Level::Ok, c.device.display().to_string(), "present")
            } else {
                item("dongle", "Dongle", Level::Warn, c.device.display().to_string(), "not plugged in (or the udev rule is missing)")
            });
            match env.identity(c) {
                Ok(id) => match panicor_link::record::Record::load(&env.path(&c.system.record_dir.display().to_string()), &id) {
                    Ok(r) => {
                        dev.push(item(
                            "enrolment",
                            "Enrolment",
                            Level::Ok,
                            format!("identity {}", panicor_link::ids::short_id(&id)),
                            format!("epoch {}, enrolled {}×", panicor_link::ids::short_id(&r.epoch), r.enrol_count),
                        ));
                        dev.push(item(
                            "counters",
                            "Counters",
                            if r.tamper_count > 0 { Level::Bad } else { Level::Ok },
                            format!("boot {} · session {} · tamper {}", r.boot_count, r.session_count, r.tamper_count),
                            if r.pending.is_empty() {
                                "the device's history is fully accounted for".to_string()
                            } else {
                                format!("{} unconfirmed own session(s) (crash-safe nonce chain, C17)", r.pending.len())
                            },
                        ));
                        if r.tamper_marker_accepted {
                            dev.push(item("tamper_marker", "Tamper marker", Level::Warn, "accepted", "this dongle was tampered with once (eFuse marker) and accepted after inspection"));
                        }
                    }
                    Err(e) => dev.push(item("enrolment", "Enrolment", Level::Bad, "no device record", e)),
                },
                Err(e) => dev.push(item("enrolment", "Enrolment", Level::Bad, "no device identity", e)),
            }
        }
        None => dev.push(item("enrolment", "Enrolment", Level::Info, "unknown", "needs a valid panicor.toml")),
    }
    // The host identity panicord actually uses: the paths in panicor.toml ([pki]), /etc/panicor
    // only without a configuration (2026-11-30: status reported "missing" for --config files
    // elsewhere).
    let (host_cert, host_key, ca_key) = match &config {
        Some(c) => (
            c.pki.host_cert.clone(),
            c.pki.host_key.clone(),
            c.pki.ca_cert.as_ref().and_then(|p| p.parent()).map(|d| d.join("ca.key")),
        ),
        None => ("/etc/panicor/host.crt".into(), "/etc/panicor/host.key".into(), Some("/etc/panicor/ca.key".into())),
    };
    let under_root = |p: &std::path::Path| env.path(&p.to_string_lossy());
    dev.push(if under_root(&host_cert).exists() && under_root(&host_key).exists() {
        item("pki", "Host identity", Level::Ok, host_cert.display().to_string(), "host certificate and key present")
    } else if !root_user && host_key.starts_with("/etc") {
        item("pki", "Host identity", Level::Info, host_cert.display().to_string(), "not readable as an ordinary user: run as root to check")
    } else {
        item("pki", "Host identity", Level::Bad, "missing", format!("{} / {}: panicor-provision init creates them", host_cert.display(), host_key.display()))
    });
    if let Some(k) = ca_key.filter(|k| under_root(k).exists()) {
        dev.push(item("ca_key", "CA key", Level::Warn, k.display().to_string(), "the root of trust is on this machine: keep it offline once the dongles are enrolled"));
    }
    dev.push(if env.path("/etc/udev/rules.d/99-panicor.rules").exists() {
        item("udev", "udev rule", Level::Ok, "/etc/udev/rules.d/99-panicor.rules", "the dongle appears as /dev/panicor")
    } else {
        item("udev", "udev rule", Level::Warn, "missing", "the rule printed by enroll gives the dongle /dev/panicor")
    });
    let link_picture = match &config {
        Some(c) => link_items(env, c, armed.as_deref() == Some("armed"), &mut dev),
        None => vec![],
    };
    sections.push(Section { name: "Device", items: dev });

    // --- configuration ---
    let mut cf = vec![];
    match (&config_text, &parsed) {
        (None, _) => cf.push(item("config", "panicor.toml", Level::Bad, env.config.display().to_string(), "missing: create it from the template")),
        (Some(_), Some(Err(e))) => cf.push(item("config", "panicor.toml", Level::Bad, env.config.display().to_string(), format!("not valid: {e}"))),
        (Some(_), _) => cf.push(item("config", "panicor.toml", Level::Ok, env.config.display().to_string(), "valid")),
    }
    if let Some(c) = &config {
        if c.dry_run {
            cf.push(item("dry_run", "Dry run", Level::Warn, "true", "a trigger only logs: the machine is NOT protected"));
        }
        for s in SETTINGS {
            cf.push(item(&s.name(), &s.name(), Level::Info, (s.get)(c), s.explain));
        }
    }
    sections.push(Section { name: "Configuration", items: cf });

    // --- trigger ---
    let mut tr = vec![];
    if let Some(c) = &config {
        let covered = if env.live {
            panicord::dmcrypt::open_control().ok().and_then(|ctl| panicord::dmcrypt::crypt_devices(&ctl).ok())
        } else {
            None
        };
        tr.push(match covered {
            Some(v) if v.is_empty() => item("dm_crypt", "Key wipe", Level::Bad, settings::dm(&c.trigger.dm_crypt), "no dm-crypt volume: the trigger only powers off"),
            Some(v) => item("dm_crypt", "Key wipe", Level::Ok, settings::dm(&c.trigger.dm_crypt), format!("covers now: {}", v.join(", "))),
            None => item("dm_crypt", "Key wipe", Level::Info, settings::dm(&c.trigger.dm_crypt), "volumes: run as root to see them"),
        });
        tr.push(item(
            "sequence",
            "Sequence",
            Level::Info,
            format!("power-off ≤ {} ms, retry +{} ms", c.trigger.power_off_ms, c.trigger.retry_ms),
            format!(
                "wipe {}, then {}power-off (sysrq o); watchdog {}",
                if c.trigger.sync_ms == 0 { "at once".to_string() } else { format!("after a sync of ≤ {} ms", c.trigger.sync_ms) },
                if c.trigger.drop_cache == panicord::config::DropCache::Off { "" } else { "page-cache emptying, " },
                c.system.watchdog.as_ref().map(|w| format!("{} as third stage", w.display())).unwrap_or_else(|| "not set".into())
            ),
        ));
    }
    if env.live {
        let r = panicord::poweroff::Routes::probe();
        tr.push(item(
            "routes",
            "Power-off",
            if r.sysrq.is_some() || r.cap_sys_boot { Level::Ok } else if !root_user { Level::Info } else { Level::Bad },
            format!("sysrq {} · syscall {}", if r.sysrq.is_some() { "yes" } else { "no" }, if r.cap_sys_boot { "yes" } else { "no (root)" }),
            r.backend.unwrap_or_else(|e| e),
        ));
    }
    sections.push(Section { name: "Trigger", items: tr });

    // --- page cache ---
    let mut pc = vec![];
    let mem = estimate::meminfo(&env.read("/proc/meminfo").unwrap_or_default());
    let mut est = None;
    if let Some(c) = &config {
        let rate = estimate::stored(&env.path(&c.system.record_dir.display().to_string()))
            .unwrap_or_else(|| if env.live { estimate::benchmark(init_on_free) } else { estimate::Rate { ms_per_gb: 400.0, measured: false, note: "test".into() } });
        let e = estimate::estimate(mem, rate, c.trigger.power_off_ms.into());
        let drop_on = match c.trigger.drop_cache {
            panicord::config::DropCache::On => true,
            panicord::config::DropCache::Off => false,
            panicord::config::DropCache::Auto => init_on_free,
        };
        pc.push(item(
            "drop_cache",
            "After the wipe",
            if drop_on && init_on_free { Level::Ok } else { Level::Warn },
            if drop_on { "emptied" } else { "kept" },
            match (drop_on, init_on_free) {
                (true, true) => "file contents removed from RAM before the power-off (init_on_free=1 zeroes the pages)",
                (true, false) => "emptied, but without init_on_free=1 the freed pages keep their content",
                (false, false) => "decrypted file contents stay in RAM at the power cut (needs init_on_free=1)",
                (false, true) => "init_on_free=1 is active, but trigger.drop_cache = off",
            },
        ));
        pc.push(item(
            "cache",
            "Page cache now",
            Level::Info,
            format!("{:.1} GB of {:.1} GB RAM", mem.cached_mb as f64 / 1024.0, mem.total_mb as f64 / 1024.0),
            format!("{} MB not yet written (stays in RAM: cannot be dropped, and after the wipe never written)", mem.dirty_mb),
        ));
        pc.push(item(
            "drop_time",
            "Emptying takes",
            if e.covered_pct >= 100 { Level::Ok } else { Level::Warn },
            format!("~{} ms ({:.0} ms/GB)", e.needed_ms, e.rate.ms_per_gb),
            format!(
                "{}; power_off_ms = {} leaves {} ms: covers {} % of the current cache; {} ms would cover it",
                e.rate.note, c.trigger.power_off_ms, e.budget_ms, e.covered_pct, e.suggest_power_off_ms
            ),
        ));
        est = Some(e);
    } else {
        pc.push(item(
            "cache",
            "Page cache now",
            Level::Info,
            format!("{:.1} GB of {:.1} GB RAM", mem.cached_mb as f64 / 1024.0, mem.total_mb as f64 / 1024.0),
            format!("{} MB not yet written; the estimate needs a valid panicor.toml", mem.dirty_mb),
        ));
    }
    sections.push(Section { name: "Page cache", items: pc });

    // --- hardening ---
    let mut hd = vec![];
    if env.live {
        let (inhibit, wd, hotplug) =
            config.as_ref().map(|c| (c.system.inhibit_suspend, c.system.watchdog.clone(), c.trigger.on_hotplug)).unwrap_or((false, None, false));
        for f in checks::run(inhibit, wd.as_deref(), hotplug) {
            // the power-off routes need root: as a user they always "fail"
            let level = if f.level == checks::Level::Ok {
                Level::Ok
            } else if !root_user && f.what.starts_with("power-off") {
                Level::Info
            } else {
                Level::Warn
            };
            hd.push(item(f.what, f.what, level, "", f.detail));
        }
        hd.extend(tpm_without_pin(env));
        let f = checks::power_button_finding();
        hd.push(item(f.what, f.what, if f.level == checks::Level::Ok { Level::Ok } else { Level::Warn }, "", f.detail));
        if let Some(f) = config.as_ref().and_then(|c| checks::power_ups_finding(c.link.power_ups)) {
            hd.push(item(f.what, f.what, Level::Info, "", f.detail));
        }
    } else {
        let f = checks::sysrq_finding(sysrq);
        hd.push(item(f.what, f.what, if f.level == checks::Level::Ok { Level::Ok } else { Level::Warn }, "", f.detail));
    }
    sections.push(Section { name: "Hardening", items: hd });

    // --- service ---
    let mut sv = vec![];
    let unit = env.path("/usr/lib/systemd/system/panicord.service").exists() || env.path("/etc/systemd/system/panicord.service").exists();
    sv.push(if unit { item("unit", "Unit", Level::Ok, "panicord.service", "installed") } else { item("unit", "Unit", Level::Bad, "missing", "install the panicor package") });
    if let Some(en) = env.cmd(&["systemctl", "is-enabled", "panicord"]) {
        sv.push(item("enabled", "Start at boot", if en == "enabled" { Level::Ok } else { Level::Warn }, en.clone(), if en == "enabled" { "armed after every boot" } else { "systemctl enable panicord" }));
    }
    let about = match h.daemon.as_str() {
        DISARMED => {
            // empty before the first stop since the boot
            let since = env.cmd(&["systemctl", "show", "panicord", "-p", "InactiveEnterTimestamp", "--value"]).filter(|t| !t.is_empty());
            let since = since.map(|t| format!("since {t}; ")).unwrap_or_default();
            let at_boot = sv.iter().any(|i| i.key == "enabled" && i.value == "enabled");
            format!("{since}not protected; {}", if at_boot { "arms again at the next boot, or now: panicorctl arm" } else { "stays so after a reboot; arm it: panicorctl arm --permanent" })
        }
        _ => String::new(),
    };
    sv.push(item("state", "State", if h.daemon == "ARMED" { Level::Ok } else { Level::Warn }, h.daemon.clone(), about));
    if let Some(j) = env.cmd(&["journalctl", "-u", "panicord", "--no-pager", "-o", "short-iso", "-g", "triggered:", "-n", "1"]) {
        if let Some(l) = j.lines().last().filter(|l| l.contains("triggered:")) {
            sv.push(item("last_trigger", "Last trigger", Level::Info, l.split_whitespace().next().unwrap_or(""), l.split("triggered:").nth(1).unwrap_or("").trim()));
        }
    }
    sections.push(Section { name: "Service", items: sv });

    Facts { header: h, sections, config, config_text, estimate: est, sysrq, boot, link_picture, machine: super::machine::Machine::detect(env) }
}

/// The `key=value` pairs of the control socket's `link` reply.
fn link_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|kv| kv.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

/// USB path against the pinned one, link timing while armed; returns the picture.
fn link_items(env: &Env, c: &Config, armed: bool, dev: &mut Vec<Item>) -> Vec<String> {
    let record = env.identity(c).ok().and_then(|id| panicor_link::record::Record::load(&env.path(&c.system.record_dir.display().to_string()), &id).ok());
    let pinned = record.as_ref().and_then(|r| r.usb_path.clone());
    let now = if env.live { panicor_link::usbpath::UsbPath::of_tty(&c.device).ok() } else { None };
    let mut pic = vec![];
    match (&now, &pinned) {
        (Some(p), Some(pin)) => {
            let v = p.compare(pin);
            let level = match v {
                panicor_link::usbpath::Verdict::Same => Level::Ok,
                panicor_link::usbpath::Verdict::MoreHops(_) => Level::Bad,
                _ => Level::Warn,
            };
            dev.push(item("usb_path", "USB path", level, format!("{} hub(s)", p.hubs()), v.to_string()));
        }
        (Some(p), None) => dev.push(item("usb_path", "USB path", Level::Warn, format!("{} hub(s)", p.hubs()), "not pinned yet: enrolment, reconfirm or the next arming pins it")),
        (None, Some(_)) => dev.push(item("usb_path", "USB path", Level::Info, "pinned", "the dongle is not plugged in (or not a USB tty)")),
        (None, None) => {}
    }
    if let Some(p) = &now {
        pic.extend(p.diagram());
    }
    if let Some(pin) = &pinned {
        pic.push(format!("pinned: {pin}"));
    }
    let live = if armed && env.live { panicord::ctl::request(&c.system.state_dir, "link") } else { None };
    let rtt_pin = record.as_ref().and_then(|r| r.rtt_ms);
    match live.as_deref() {
        Some(l) => {
            let g = |k| link_value(l, k).unwrap_or("-").to_string();
            let lag: i64 = g("lag").parse().unwrap_or(0);
            let lag_max: i64 = g("lag_max").parse().unwrap_or(0);
            let rtt_max: u32 = g("rtt_max").parse().unwrap_or(0);
            let slow = rtt_pin.is_some_and(|p| rtt_max > p * 2 + 20);
            dev.push(item(
                "link_timing",
                "Link timing",
                if slow || lag_max * 2 > i64::from(c.link.max_lag_ms.max(1)) { Level::Warn } else { Level::Ok },
                format!("round trip {} ms (pinned {})", g("rtt_last"), rtt_pin.map(|r| r.to_string()).unwrap_or("-".into())),
                format!("challenge round trip min {} / max {} ms; telemetry lag now {lag} ms, at most {lag_max} ms (limit {} ms)", g("rtt_min"), g("rtt_max"), c.link.max_lag_ms),
            ));
            pic.push(String::new());
            pic.push(format!("round trip  {} ms  (min {}, max {}, pinned {})", g("rtt_last"), g("rtt_min"), g("rtt_max"), rtt_pin.map(|r| r.to_string()).unwrap_or("-".into())));
            let scale = c.link.max_lag_ms.max(1) as f64;
            pic.push(format!("lag {:>5} ms {}", lag, super::tune::bar(lag.max(0) as f64 / scale * 100.0, 30)));
            pic.push(format!("max {:>5} ms {}  limit {} ms", lag_max, super::tune::bar(lag_max.max(0) as f64 / scale * 100.0, 30), c.link.max_lag_ms));
        }
        None => {
            if let Some(r) = rtt_pin {
                dev.push(item("link_timing", "Link timing", Level::Info, format!("round trip pinned {r} ms"), "live values while panicord is armed"));
            }
        }
    }
    pic
}

/// LUKS volumes that open through the TPM without a PIN: a thief just boots the machine, the
/// TPM unlocks the disk, and the key wipe protected nothing.
fn tpm_without_pin(env: &Env) -> Vec<Item> {
    let Some(list) = env.cmd(&["lsblk", "-nlpo", "NAME,FSTYPE"]) else { return vec![] };
    let mut out = vec![];
    for dev in list.lines().filter(|l| l.ends_with("crypto_LUKS")).filter_map(|l| l.split_whitespace().next()) {
        let Some(dump) = env.cmd(&["cryptsetup", "luksDump", dev]) else { continue };
        let tpm = dump.contains("systemd-tpm2");
        let pin = dump.lines().any(|l| l.contains("tpm2-pin:") && l.contains("true"));
        if tpm {
            out.push(if pin {
                item("tpm_unlock", "TPM unlock", Level::Ok, dev, "TPM + PIN: a reboot does not open the disk by itself")
            } else {
                item("tpm_unlock", "TPM unlock", Level::Bad, dev, "the TPM opens the disk without a PIN: a thief just boots it again; enrol TPM with --tpm2-with-pin=yes or use a passphrase")
            });
        }
    }
    out
}

/// Plain text for `panicorctl status`.
pub fn text(f: &Facts) -> String {
    let h = &f.header;
    let mut s = format!(
        "panicor {} on {} · panicord: {} · Secure Boot {} · lockdown {}\n",
        h.build(), h.host, h.daemon, h.secure_boot, h.lockdown
    );
    if !h.reboot_needed.is_empty() {
        s += &format!("reboot needed for: {}\n", h.reboot_needed.join(", "));
    }
    if h.unprivileged {
        s += "(read as an ordinary user: run as root for the device record, the dm-crypt volumes and the power-off routes)\n";
    }
    for sec in &f.sections {
        s += &format!("\n{}\n", sec.name);
        for i in sec.items.iter().filter(|i| i.level != Level::Info || sec.name != "Configuration") {
            s += &format!("  [{:<4}] {:<16} {}{}\n", i.level.as_str(), i.label, i.value, if i.detail.is_empty() { String::new() } else { format!("  — {}", i.detail) });
        }
    }
    s
}

fn js(v: &str) -> String {
    let mut o = String::from("\"");
    for c in v.chars() {
        match c {
            '"' => o += "\\\"",
            '\\' => o += "\\\\",
            '\n' => o += "\\n",
            c if (c as u32) < 0x20 => o += &format!("\\u{:04x}", c as u32),
            c => o.push(c),
        }
    }
    o + "\""
}

/// JSON for `panicorctl status --json` (no serde_json: a small, fixed shape).
pub fn json(f: &Facts) -> String {
    let h = &f.header;
    let mut s = format!(
        "{{\"version\":{},\"commit\":{},\"host\":{},\"daemon\":{},\"secure_boot\":{},\"lockdown\":{},\"unprivileged\":{},\"reboot_needed\":[{}],\"sections\":[",
        js(h.version),
        js(h.commit),
        js(&h.host),
        js(&h.daemon),
        js(&h.secure_boot),
        js(&h.lockdown),
        h.unprivileged,
        h.reboot_needed.iter().map(|r| js(r)).collect::<Vec<_>>().join(",")
    );
    s += &f
        .sections
        .iter()
        .map(|sec| {
            format!(
                "{{\"name\":{},\"items\":[{}]}}",
                js(sec.name),
                sec.items
                    .iter()
                    .map(|i| format!("{{\"key\":{},\"level\":{},\"value\":{},\"detail\":{}}}", js(&i.key), js(i.level.as_str()), js(&i.value), js(&i.detail)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    s + "]}"
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The host identity is looked up where panicor.toml says, not in /etc/panicor (the
    /// "Host identity missing" of 2026-11-30 with `--config ~/.panicor/panicor.toml`).
    #[test]
    fn host_identity_follows_the_configuration() {
        let (root, env) = fake("pki-paths");
        let host = |f: &Facts| f.sections.iter().flat_map(|s| &s.items).find(|i| i.key == "pki").cloned().unwrap();
        assert_eq!(host(&gather(&env)).level, Level::Bad, "nothing there yet");
        // the identity in another directory, named in the configuration
        fs::create_dir_all(root.join("home/u/.panicor")).unwrap();
        for f in ["host.crt", "host.key", "ca.key"] {
            fs::write(root.join("home/u/.panicor").join(f), "x").unwrap();
        }
        let cfg = fs::read_to_string(&env.config).unwrap().replace("/etc/panicor/", "/home/u/.panicor/");
        fs::write(&env.config, cfg).unwrap();
        let f = gather(&env);
        let h = host(&f);
        assert_eq!(h.level, Level::Ok, "{h:?}");
        assert_eq!(h.value, "/home/u/.panicor/host.crt");
        let ca = f.sections.iter().flat_map(|s| &s.items).find(|i| i.key == "ca_key").expect("CA key next to ca_cert");
        assert_eq!(ca.value, "/home/u/.panicor/ca.key");
        fs::remove_dir_all(&root).unwrap();
    }

    /// A fake system tree with a config and a record.
    pub fn fake(name: &str) -> (PathBuf, Env) {
        let root = std::env::temp_dir().join(format!("panicor-facts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["etc/panicor", "proc/sys/kernel", "var/lib/panicor", "etc/default"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let id = [7u8; 32];
        let cfg = set_identity(include_str!("../../../../config/panicor.example.toml"), &panicor_proto::to_hex(&id));
        fs::write(root.join("etc/panicor/panicor.toml"), cfg).unwrap();
        panicor_link::record::Record::new(id, [8; 32], 1, false).store(&root.join("var/lib/panicor")).unwrap();
        fs::write(root.join("proc/cmdline"), "root=/dev/x quiet\n").unwrap();
        fs::write(root.join("proc/sys/kernel/sysrq"), "438\n").unwrap();
        fs::write(root.join("proc/meminfo"), "MemTotal: 2000000 kB\nCached: 1048576 kB\nDirty: 10240 kB\n").unwrap();
        fs::write(root.join("etc/default/grub"), "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n").unwrap();
        let env = Env { root: root.clone(), config: root.join("etc/panicor/panicor.toml"), live: false };
        (root, env)
    }

    fn set_identity(cfg: &str, hex: &str) -> String {
        // the template shows the PKI defaults commented out; the fake names them explicitly
        cfg.lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(v) if ["ca_cert", "host_cert", "host_key", "device_identity"].iter().any(|k| v.starts_with(k)) => v,
                _ => l,
            })
            .map(|l| if l.trim_start().starts_with("device_identity") { format!("device_identity = \"{hex}\"") } else { l.to_string() })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    #[test]
    fn facts_from_a_fake_system() {
        let (root, env) = fake("basic");
        let f = gather(&env);
        let find = |k: &str| f.sections.iter().flat_map(|s| &s.items).find(|i| i.key == k).cloned();
        assert_eq!(find("config").unwrap().level, Level::Ok, "{:?}", find("config"));
        assert_eq!(find("enrolment").unwrap().level, Level::Ok, "{:?}", find("enrolment"));
        assert_eq!(find("SysRq keyboard").unwrap().level, Level::Warn);
        assert_eq!(find("drop_cache").unwrap().value, "kept"); // no init_on_free
        assert!(find("drop_time").unwrap().value.contains("ms"));
        assert!(text(&f).contains("Page cache"));
        let j = json(&f);
        assert!(j.starts_with("{\"version\":") && j.ends_with("]}") && j.contains("\"key\":\"trigger.power_off_ms\""), "{j}");
        // a configured but inactive kernel parameter is reported
        fs::write(root.join("etc/default/grub"), "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet init_on_free=1\"\n").unwrap();
        assert_eq!(gather(&env).header.reboot_needed, vec!["init_on_free=1".to_string()]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn broken_config_is_reported_with_the_reason() {
        let (root, env) = fake("broken");
        fs::write(&env.config, "dry_run = maybe\n").unwrap();
        let f = gather(&env);
        let c = f.sections.iter().flat_map(|s| &s.items).find(|i| i.key == "config").unwrap();
        assert_eq!(c.level, Level::Bad);
        assert!(c.detail.contains("not valid"), "{}", c.detail);
        fs::remove_dir_all(&root).unwrap();
    }
}
