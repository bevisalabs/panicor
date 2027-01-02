//! What `panicorctl control` can do (PLAN.md C25): steps per section, each with its state, an
//! explanation, the plain command it equals, and how it runs. Steps run in plain terminal mode
//! with their own prompts; every file change is shown and confirmed first.

use std::fs;
use std::io::{self, BufRead, Write};
use std::process::Command;

use super::arming::{self, Lasting};
use super::edit::{self, Boot, Change};
use super::estimate;
use super::facts::{Env, Facts, Level};
use super::settings::{self, Setting, SETTINGS};
use panicord::checks::{self, SYSRQ_BITS, SYSRQ_RECOMMENDED};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Done,
    Open,
    /// Waits for something else (the reason).
    Blocked(String),
    /// Changed but not active yet (e.g. reboot needed).
    Dirty,
    /// Nothing to do: reference or an action that is always available.
    Info,
}

#[derive(Debug, Clone)]
pub enum Action {
    Run(Vec<String>),
    /// Stop protecting / protect, checked (arming.rs).
    Disarm(Lasting),
    Arm(Lasting),
    Init,
    SigningKey,
    Prepare,
    UpdateBootloader,
    Enroll,
    Reconfirm,
    CreateConfig,
    Set(&'static Setting),
    SetTo(&'static Setting, String),
    KernelParam(&'static str),
    Sysrq(u32),
    /// logind: a lid close respects the suspend block (and inhibit_suspend = true).
    LidSwitch,
    Calibrate,
    Tune,
    Text,
    /// Send a signed firmware image (panicord stopped meanwhile).
    Update,
    /// The dongle's firmware, bootloader and counters (read-only; panicord stopped meanwhile).
    DeviceState,
    /// The setup wizard (docs/control-concept.md §4).
    Wizard,
    /// Maintenance: move to another machine (kit), remove panicor.
    KitExport,
    KitImport,
    Remove,
}

#[derive(Debug, Clone)]
pub struct Step {
    /// Stable name, also accepted by the line menus (`--lines`).
    pub key: String,
    pub section: &'static str,
    pub title: String,
    pub state: State,
    pub explain: String,
    /// The plain command(s) it equals.
    pub command: String,
    pub action: Action,
    /// Shown before it runs: what it changes irreversibly or what it costs.
    pub danger: Option<String>,
    /// Shown only in Expert mode (docs/control-concept.md §5).
    pub expert: bool,
}

pub const SECTIONS: [&str; 12] = ["Overview", "Device", "Configuration", "Detection", "Trigger", "Page cache", "Physical access", "Hardening", "Service", "Events", "Maintenance", "Reference"];

fn step(key: &str, section: &'static str, title: impl Into<String>, state: State, explain: impl Into<String>, command: impl Into<String>, action: Action) -> Step {
    Step { key: key.into(), section, title: title.into(), state, explain: explain.into(), command: command.into(), action, danger: None, expert: false }
}

/// A new panicor.toml: everything at its default (docs/control-concept.md §3), dry run.
pub const MINIMAL_CONFIG: &str = "# panicord configuration, written by panicorctl. Every value left out has its default;\n# /etc/panicor/panicor.toml.example lists them all. panicorctl shows and changes them.\ndry_run = true\n";

pub fn sysrq_table() -> String {
    let mut s = String::from(
        "kernel.sysrq is a bit mask for the keyboard (Alt+SysRq+key); panicord's power-off through\n/proc/sysrq-trigger works whatever it is.\n\n  bit  function                                  risk at an armed machine's keyboard\n",
    );
    for (bit, f, r) in SYSRQ_BITS {
        s += &format!("  {bit:<4} {f:<41} {r}\n");
    }
    s + &format!(
        "  1    everything (all of the above)             maximum\n\nDebian 438 = 256+128+32+16+4+2 (open), Arch 16. Recommended: {SYSRQ_RECOMMENDED} (sync only);\n0 = keyboard SysRq off, 48 = sync + remount read-only. Never 1, 64 or 128.\n"
    )
}

pub fn build(f: &Facts, env: &Env) -> Vec<Step> {
    let item = |k: &str| f.sections.iter().flat_map(|s| &s.items).find(|i| i.key == k);
    let ok = |k: &str| item(k).is_some_and(|i| i.level == Level::Ok);
    let dir = "/etc/panicor";
    let mut v = vec![];

    // Device
    v.push(step("init", "Device", "Create the host identity", if ok("pki") { State::Done } else { State::Open },
        "The host's TLS identity and, unless --no-ca, a project CA that issues the dongles' identity certificates, named after this host (asked; \"panicor CA <name>\"). A CA that enrols development boards (JTAG or download mode open) must not be trusted by a production host. Keep ca.key offline once the dongles are enrolled.",
        "Device → Create the host identity", Action::Init));
    let enrolled = ok("enrolment");
    let have_key = env.path(&format!("{dir}/secure_boot_key.pem")).exists();
    v.push(Step { expert: true, ..step("signing_key", "Device", "Create the firmware signing keys (Secure Boot)",
        if have_key { State::Done } else if ok("pki") { State::Open } else { State::Blocked("host identity first".into()) },
        "This host's own RSA-3072 key for Secure Boot, plus a backup key on another medium (a USB stick) that is then kept offline. Every dongle this host prepares trusts exactly these two keys: it can only be updated by this host. Lose both and its dongles can never be updated again.",
        "Device → signing keys", Action::SigningKey) });
    let esptool = which(&["esptool", "esptool.py"]);
    v.push(Step {
        expert: true,
        danger: Some("Irreversible: the dongle burns its device key, then the first boot locks the chip down for good (Secure Boot with this host's keys, flash encryption release, JTAG and the ROM download mode off).".into()),
        ..step("prepare", "Device", "Prepare a fresh dongle (flash and lock down)",
            if enrolled { State::Done } else if !have_key { State::Blocked("signing keys first".into()) } else if !esptool { State::Blocked("esptool is not installed".into()) } else { State::Open },
            "A blank ESP32-C5 (revision v1.2 or newer): checks chip, revision and eFuses read-only; burns the side-channel protection eFuses; runs the key stage (the dongle burns its device key while that is still possible); then signs the release image set with this host's keys, flashes it, and reads the security report after the first boot. Needs the esptool package (esptool, espefuse, espsecure) and the backup key's medium.",
            "Device → Prepare", Action::Prepare)
    });
    v.push(Step {
        danger: Some("Enrolment is final: the dongle locks its provisioning (only an NVS erase resets it, which every host then notices). A dongle with the eFuse key backend burns an eFuse block on its first key: irreversible.".into()),
        ..step("enroll", "Device", "Enrol the dongle", if enrolled { State::Done } else if ok("pki") { State::Open } else { State::Blocked("host identity first".into()) },
            "Pins the dongle (identity and epoch), writes the device record and installs the udev rule (/dev/panicor); panicor.toml needs no values from it.\nThe enrolment is the root of trust: do it in a trusted place, with you present, the dongle directly in the machine's own port (no hub, extender or adapter). It also pins the dongle's USB path and link timing: an extender or relay put in later is invisible to TLS (it forwards the encrypted bytes unchanged), only the changed path (link.topology) and a growing delay (link.max_lag_ms) show it.",
            "Device → Enrol", Action::Enroll)
    });
    v.push(Step {
        expert: true,
        danger: Some("A power loss while the dongle copies the new bootloader (about half a second) leaves it unbootable FOR GOOD unless it has a recovery bootloader (release boards prepared since PLAN.md C41). Keep the machine on mains power and the dongle plugged in.".into()),
        ..step("update_bootloader", "Device", "Update the dongle's bootloader (risky)",
            if enrolled && have_key { State::Info } else { State::Blocked("enrolled dongle and signing keys first".into()) },
            "Only when a release fixes the bootloader: signed with this host's key and the backup key (both trusted by the dongle), sent in the update mode, checked as a bootloader by the dongle, then copied over its old one. Never older than the one this host installed.",
            "Device → Update the bootloader", Action::UpdateBootloader)
    });
    let refused = f.config.as_ref().and_then(|c| {
        let id = env.identity(c).ok()?;
        let log = fs::read_to_string(env.path(&format!("{}/{}.log", c.system.record_dir.display(), panicor_link::ids::short_id(&id)))).ok()?;
        log.lines().last().map(|l| l.contains("refused"))
    });
    if !f.link_picture.is_empty() {
        v.push(step("usb_link", "Device", "USB path and link timing (picture)", State::Info,
            format!("{}\n\nThe path is pinned at enrolment (and reconfirm). A hub or extender put in later adds a hop; a relay that buffers frames makes the lag grow. TLS cannot see either: it only proves who talks and that nothing was changed. Passive cables and extenders without a hub stay invisible.", f.link_picture.join("\n")),
            "panicorctl status", Action::Text));
    }
    v.push(step("reconfirm", "Device", "Accept the dongle's current state (reconfirm)",
        match refused { Some(true) => State::Open, _ if enrolled => State::Info, _ => State::Blocked("not enrolled".into()) },
        "After a refusal (powered up elsewhere, a session this host did not start): check the dongle, then accept its counters. A reset dongle needs a new enrolment instead.",
        "Device → Reconfirm", Action::Reconfirm));
    v.push(step("update", "Device", "Update the dongle's firmware (signed image)", if enrolled { State::Info } else { State::Blocked("enrol the dongle first".into()) },
        "Sends a signed firmware image over an authenticated session; the dongle checks the signature, reboots into it and keeps it only after the confirming session that follows (otherwise it rolls back). panicord is stopped meanwhile.",
        "Device → Update", Action::Update));
    v.push(Step {
        expert: true,
        ..step("device_state", "Device", "The dongle's firmware, bootloader and counters", if enrolled { State::Info } else { State::Blocked("enrol the dongle first".into()) },
            "Read-only: firmware and bootloader versions, a pending update, the boot/session/tamper counters and flags. panicord is stopped meanwhile.",
            "Device → state", Action::DeviceState)
    });

    // Configuration
    let have_cfg = f.config_text.is_some();
    v.push(step("create_config", "Configuration", "Create panicor.toml (every value at its default)", if have_cfg { State::Done } else { State::Open },
        "Writes /etc/panicor/panicor.toml (0600) with dry_run = true; every other value keeps its default until you set it (the wizard or the settings below). /etc/panicor/panicor.toml.example lists them all.",
        "printf 'dry_run = true\\n' > /etc/panicor/panicor.toml", Action::CreateConfig));
    if let Some(c) = &f.config {
        if c.dry_run {
            let s = SETTINGS.iter().find(|s| s.key == "dry_run").unwrap();
            v.push(Step {
                danger: Some("From then on movement, link loss, a crash or an unannounced shutdown wipe the disk keys and power the machine off.".into()),
                ..step("arm_for_real", "Configuration", "Protect for real (dry_run = false)", State::Open,
                    "Only after watching a dry run: thresholds that trigger spuriously power the machine off.", "dry_run = false in panicor.toml, then restart panicord", Action::SetTo(s, "false".into()))
            });
        }
        // Every setting in its section, as a card (docs/control-concept.md §6). An Expert
        // value changed from its default stays visible in Standard, marked.
        for s in SETTINGS {
            let value = (s.get)(c);
            let changed = s.level == settings::Level::Expert && value != s.default_value();
            let rec = s.recommendation(&f.machine);
            // only a real recommendation (a rule for this machine) is named; without one it is
            // the default, and "changed (expert)" already says the value differs from it
            let mark = if value == rec.value || s.recommend.is_none() { "" } else { " · recommended: " };
            let title = format!(
                "{}: {}{}{}{}",
                s.title,
                if value.is_empty() { "(default)" } else { &value },
                mark,
                if mark.is_empty() { "" } else { &rec.value },
                if changed { " · changed (expert)" } else { "" }
            );
            v.push(Step {
                expert: s.level == settings::Level::Expert && !changed,
                ..step(&format!("set:{}", s.name()), s.group, title, State::Info, s.card_text(c, &f.machine), format!("{} in panicor.toml", s.name()), Action::Set(s))
            });
        }
    }

    // Detection (PLAN.md C27)
    let tune_state = match &f.config {
        None => State::Blocked("needs a valid panicor.toml".into()),
        Some(c) if env.identity(c).is_err() => State::Blocked("enrol the dongle first".into()),
        Some(_) => State::Info,
    };
    v.push(Step {
        danger: Some(format!("Tuning needs the dongle for itself: if panicord runs, it is stopped meanwhile and started again afterwards, and the machine is NOT protected while you tune. The session is a dry run: moving the machine only shows what would trigger. Thresholds you adopt are written to {}.", env.config.display())),
        ..step("tune", "Detection", "Tune thresholds (live graph, calibration)", tune_state,
            "Shows gyro, accel, tilt, orientation and the magnetic change live next to their thresholds, with a 20 s graph of the selected check. Calibrate in phases: r rest (leave the machine alone), d allowed disturbances (close the heavy door, type, bump the desk: a trigger here is a false alarm), t must trigger (lift gently, slide slowly). a proposes thresholds from what was measured (rest x 3, allowed x 1.5, between allowed and must-trigger), Enter writes the selected ones; +/- change a threshold by hand. Every write re-arms the session with the new values at once.\nEnvironment: the rest and allowed phases also measure the location itself (at least a minute, at the real place of the machine, not a desk you type on): how long the sensor values stay exactly unchanged and how strong the magnetic field is. a then also proposes detection.frozen_ms (longest unchanged x5) and the plausible field range (widened around what was measured).",
            "panicorctl tune --seconds 60 [--margin 3] [--adopt]", Action::Tune)
    });

    // Trigger
    v.push(step("check", "Trigger", "Check the machine (panicord --check)", State::Info,
        "Memory encryption, init_on_free, MOR, swap, suspend, watchdog, power-off routes, shutdown hook, Ctrl-Alt-Del, SysRq.",
        "panicord --config /etc/panicor/panicor.toml --check", Action::Run(vec!["panicord".into(), "--config".into(), env.config.display().to_string(), "--check".into()])));
    if let Some(s) = SETTINGS.iter().find(|s| s.key == "power_off_ms") {
        v.push(step("set:trigger.power_off_ms@trigger", "Trigger", "Latest power-off after the trigger (power_off_ms)", State::Info, s.explain, "trigger.power_off_ms", Action::Set(s)));
    }

    // Page cache
    v.push(Step {
        danger: Some("Empties the page cache once: files are read from disk again afterwards (briefly slower).".into()),
        ..step("calibrate", "Page cache", "Measure the emptying time on this machine",
            if f.estimate.as_ref().is_some_and(|e| e.rate.measured) { State::Done } else { State::Open },
            "One real emptying of the page cache, timed; the rate is stored in the record directory and used for the estimate.",
            "sync; time sh -c 'echo 1 > /proc/sys/vm/drop_caches'", Action::Calibrate)
    });
    if let (Some(e), Some(s)) = (&f.estimate, SETTINGS.iter().find(|s| s.key == "power_off_ms")) {
        if e.covered_pct < 100 {
            v.push(Step {
                danger: Some(format!("The machine stays powered up to {} ms after a trigger (the keys are already wiped by then).", e.suggest_power_off_ms)),
                ..step("cover_cache", "Page cache", format!("Cover the current cache: power_off_ms = {}", e.suggest_power_off_ms), State::Open,
                    format!("Now {} % of the {:.1} GB cache are emptied before the power-off.", e.covered_pct, e.mem.cached_mb as f64 / 1024.0),
                    format!("trigger.power_off_ms = {}", e.suggest_power_off_ms), Action::SetTo(s, e.suggest_power_off_ms.to_string()))
            });
        }
    }
    if let Some(s) = SETTINGS.iter().find(|s| s.key == "drop_cache") {
        v.push(step("set:trigger.drop_cache@cache", "Page cache", "Empty the page cache in the trigger (drop_cache)", State::Info, s.explain, "trigger.drop_cache", Action::Set(s)));
    }

    // Hardening
    let iof_active = env.path("/proc/cmdline").exists() && fs::read_to_string(env.path("/proc/cmdline")).unwrap_or_default().split_whitespace().any(|w| w == "init_on_free=1");
    let iof_state = if iof_active { State::Done } else if f.header.reboot_needed.iter().any(|r| r == "init_on_free=1") { State::Dirty } else { State::Open };
    v.push(step("init_on_free", "Hardening", "Zero freed memory: init_on_free=1", iof_state,
        "Freed memory is zeroed, so emptying the page cache and ending programs really removes their content from RAM (measured: without it ~2000 of 2000 copies stay, with it none). Costs a little performance on free.",
        match &f.boot { Boot::Grub(_) => "GRUB_CMDLINE_LINUX_DEFAULT += init_on_free=1; update-grub", Boot::KernelCmdline(_) => "/etc/kernel/cmdline += init_on_free=1; mkinitcpio -P", Boot::Unknown => "add init_on_free=1 to the kernel command line" },
        Action::KernelParam("init_on_free=1")));
    let sysrq_ok = checks::sysrq_finding(f.sysrq).level == checks::Level::Ok;
    v.push(Step {
        explain: sysrq_table(),
        ..step("sysrq", "Hardening", format!("Keyboard SysRq: kernel.sysrq = {SYSRQ_RECOMMENDED} (now {})", f.sysrq.map(|v| v.to_string()).unwrap_or("?".into())),
            if sysrq_ok { State::Done } else { State::Open }, "", format!("echo 'kernel.sysrq = {SYSRQ_RECOMMENDED}' > /etc/{}; sysctl --system", edit::SYSCTL_FILE.trim_start_matches("etc/")), Action::Sysrq(SYSRQ_RECOMMENDED))
    });
    v.push(step("sysrq_off", "Hardening", "Keyboard SysRq off: kernel.sysrq = 0", State::Info, sysrq_table(), "kernel.sysrq = 0", Action::Sysrq(0)));
    if let Some(c) = &f.config {
        if c.system.watchdog.is_none() && env.path("/dev/watchdog0").exists() {
            let s = SETTINGS.iter().find(|s| s.key == "watchdog").unwrap();
            v.push(step("watchdog", "Hardening", "Hardware watchdog as third stage (/dev/watchdog0)", State::Open,
                "Resets the machine if panicord hangs, or if neither power-off route worked after a trigger.", "system.watchdog = \"/dev/watchdog0\"", Action::SetTo(s, "/dev/watchdog0".into())));
        }
        if !c.system.inhibit_suspend {
            let s = SETTINGS.iter().find(|s| s.key == "inhibit_suspend").unwrap();
            v.push(step("inhibit_suspend", "Hardening", "Block suspend while armed", State::Open,
                "A suspended machine is unprotected, and the resume triggers a power-off.", "system.inhibit_suspend = true", Action::SetTo(s, "true".into())));
        }
        let lid = item("lid switch");
        v.push(step("lid_switch", "Hardening", "Closing the lid respects the suspend block",
            if lid.is_some_and(|i| i.level == Level::Ok) { State::Done } else if lid.is_some() { State::Open } else { State::Info },
            format!("{}\nlogind suspends on a lid close even while a program blocks suspend (LidSwitchIgnoreInhibited=yes is the default). This writes LidSwitchIgnoreInhibited=no and sets system.inhibit_suspend = true; logind reloads its configuration.\nWhile armed, closing the lid usually triggers by itself: the lid's magnets change the magnetic field at the dongle (measured on a ThinkPad, 2026-11-30). Disarm first (panicorctl poweroff / reboot, or systemctl stop panicord).",
                lid.map(|i| i.detail.clone()).unwrap_or_else(|| "Run as root to see the lid switch setting.".into())),
            format!("printf '[Login]\\nLidSwitchIgnoreInhibited=no\\n' > /{}; systemctl kill -s HUP systemd-logind", edit::LOGIND_FILE), Action::LidSwitch));
        let hp = SETTINGS.iter().find(|s| s.key == "on_hotplug").unwrap();
        v.push(Step {
            danger: Some("While armed, plugging in any USB device (also a mouse or a phone to charge) powers the machine off.".into()),
            ..step("on_hotplug", "Hardening", format!("Trigger on a device plugged in while armed (now {})", c.trigger.on_hotplug), State::Info,
                format!("{}\nCovers keystroke-injection sticks and DMA devices on free USB, Thunderbolt and PCIe ports. The IOMMU and Thunderbolt findings above show whether DMA is blocked anyway.", hp.explain),
                "trigger.on_hotplug = true", Action::SetTo(hp, (!c.trigger.on_hotplug).to_string()))
        });
        let red = SETTINGS.iter().find(|s| s.key == "red_mode").unwrap();
        v.push(Step {
            danger: Some(if c.system.red_mode {
                "Turns red mode off: a missing dongle at boot only refuses to arm again.".into()
            } else {
                "RED MODE: from the next start of panicord every failed arming wipes the keys and powers the machine off, also when the dongle is missing at boot. To get the machine back without the dongle: at the boot menu add systemd.mask=panicord.service to the kernel command line.".into()
            }),
            ..step("red_mode", "Hardening", format!("Red mode: every failed arming triggers (now {})", if c.system.red_mode { "on" } else { "off" }), State::Info,
                "Without red mode only failures that point to an attack trigger: a dongle that does not authenticate, a refused record check (powered up elsewhere, sessions not from this host, tamper), a refusal by the dongle, motion or a fault while arming, a link error after the handshake. A missing or unready dongle and configuration errors only refuse. With red mode these trigger too.",
                "system.red_mode = true", Action::SetTo(red, (!c.system.red_mode).to_string()))
        });
    }

    // Service
    let enabled = item("enabled").is_some_and(|i| i.value == "enabled");
    let running = f.header.daemon != super::facts::DISARMED;
    let ready = enrolled && have_cfg;
    if running {
        let how = "Ends panicord cleanly: nothing is wiped, nothing powers off. Afterwards this machine is NOT protected: you can move it and unplug the dongle.";
        let (title, then) = if enabled {
            ("Disarm until the next reboot", "panicor arms again at the next boot, or when you arm it here.")
        } else {
            ("Disarm this machine", "panicor is not set to arm at boot: it stays disarmed until you arm it.")
        };
        v.push(step("disarm", "Service", title, State::Info, format!("{how} {then}"), "panicorctl disarm", Action::Disarm(Lasting::UntilReboot)));
        if enabled {
            v.push(step("disarm_permanent", "Service", "Disarm permanently (also after a reboot)", State::Info,
                format!("{how} It stays disarmed, also after a reboot, until you arm it again."), "panicorctl disarm --permanent", Action::Disarm(Lasting::Permanent)));
        }
        v.push(step("restart", "Service", "Disarm and arm again (reads the configuration)", State::Info,
            "A clean disarm, then arming with the current panicor.toml and a new baseline.", "systemctl restart panicord", Action::Run(vec!["systemctl".into(), "restart".into(), "panicord".into()])));
    } else if ready {
        v.push(step("arm", "Service", "Arm: protect this machine now", State::Info,
            "Starts panicord and waits until it is armed. Keep the machine still meanwhile: movement while arming counts as an alarm.", "panicorctl arm", Action::Arm(Lasting::UntilReboot)));
    }
    v.push(step("enable", "Service", "Arm now and after every boot", if enabled { State::Done } else if ready { State::Open } else { State::Blocked("enrol and configure first".into()) },
        "Arms now, and after every boot as soon as the dongle is there.", "panicorctl arm --permanent", Action::Arm(Lasting::Permanent)));
    v.push(step("reboot", "Service", "Coordinated reboot", State::Info, "Every service stops in order, the shutdown hook wipes the keys at the end; motion meanwhile still triggers.", "panicorctl reboot", Action::Run(vec!["panicorctl".into(), "reboot".into()])));
    v.push(step("poweroff", "Service", "Coordinated power-off", State::Info, "As the reboot, ending in a power-off.", "panicorctl poweroff", Action::Run(vec!["panicorctl".into(), "poweroff".into()])));

    // Reference
    v.push(step("ref_sysrq", "Reference", "kernel.sysrq bits", State::Info, sysrq_table(), "", Action::Text));
    v.push(step("ref_ram", "Reference", "What stays in RAM", State::Info,
        "Measured in the VMs (docs/hardening.md): the trigger and the shutdown hook remove the disk key. Decrypted file contents in the page cache are removed only with init_on_free=1 and page-cache emptying; data written but not yet on disk always stays. Process memory of programs still running at the power cut stays until the RAM decays (seconds to minutes; memory encryption TME/SME makes it useless).",
        "", Action::Text));
    // Events (docs/control-concept.md §6): from panicord's journal, the newest first
    let events = super::events::read(env, 3000);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    if let Some((secs, would)) = super::events::dry_run_status(&events, now) {
        v.push(step("dry_run_status", "Events", format!("Dry run: armed for {} min, {would} would-be trigger(s)", secs / 60),
            if would == 0 && secs >= 300 { State::Done } else { State::Info },
            "Protect for real is recommended after at least 5 minutes of normal use without a would-be trigger. Each would-be trigger is listed below with its reason: a threshold that triggers on normal use needs tuning first.",
            "journalctl -u panicord", Action::Text));
    }
    if events.is_empty() {
        v.push(step("events_none", "Events", "No events yet (panicord has not armed on this machine)", State::Info, "", "journalctl -u panicord", Action::Text));
    }
    for (n, e) in events.iter().rev().take(40).enumerate() {
        v.push(step(&format!("event:{n}"), "Events", format!("{} · {} · {}", e.time, e.kind.label(), e.text), State::Info,
            format!("{}\n{}: {}", e.time, e.kind.label(), e.text), "journalctl -u panicord", Action::Text));
    }

    // Maintenance
    let have_id = ok("pki");
    v.push(Step {
        danger: Some("The kit holds host.key, the private key the dongle trusts: move it over a trusted channel and delete it after the import.".into()),
        ..step("kit_export", "Maintenance", "Move to another machine: export a kit",
            if have_id && f.config.is_some() { State::Info } else { State::Blocked("identity, dongle and panicor.toml first".into()) },
            "Writes one tar (0600) with the host identity (without ca.key and the signing keys), the device records, panicor.toml (dry run, standard paths) and the udev rule, with checksums. Optionally parks the records here, so this machine no longer arms the dongle (two hosts with their own records refuse each other's sessions).",
            "Maintenance → Export", Action::KitExport)
    });
    v.push(step("kit_import", "Maintenance", "Take over from another machine: import a kit", State::Info,
        "Reads a kit from Maintenance → Export: checks its members and checksums, asks before replacing a different identity or record, keeps an existing panicor.toml (the kit's goes to panicor.toml.kit), installs the udev rule.",
        "Maintenance → Import", Action::KitImport));
    v.push(Step {
        danger: Some("panicor stops protecting this machine.".into()),
        ..step("remove", "Maintenance", "Remove panicor (identity and records are kept)",
            if super::maint::remove_command(env).is_some() { State::Info } else { State::Blocked("no pacman or dpkg".into()) },
            "Removes the package: panicord disarms cleanly; Ctrl-Alt-Del, suspend and the power button go back to systemd. /etc/panicor and /var/lib/panicor stay (a reinstall arms again with them).",
            "pacman -R panicor / dpkg -r panicor", Action::Remove)
    });

    // the wizard, from the state of all the other steps
    let open = super::wizard::open_count(f, env, &v);
    v.push(step("wizard", "Configuration", if open == 0 { "Setup wizard (all steps done)".to_string() } else { format!("Setup wizard ({open} of {} steps open)", super::wizard::ALL.len()) },
        if open == 0 { State::Info } else { State::Open },
        "Walks through the setup in twelve steps, with the recommendation for this machine preselected; resumes at the first open step.",
        "panicorctl", Action::Wizard));
    // section order (a stable sort keeps the order inside a section)
    v.sort_by_key(|s| SECTIONS.iter().position(|n| *n == s.section).unwrap_or(SECTIONS.len()));
    v
}

/// The first open or dirty step, in the order of `build` (most important first).
pub fn recommended(steps: &[Step]) -> Option<&Step> {
    // Expert steps (signing keys, prepare, …) are optional: never the recommendation
    steps.iter().find(|s| s.state == State::Open && !s.expert && s.key != "sysrq_off").or_else(|| steps.iter().find(|s| s.state == State::Dirty))
}

// --- running -----------------------------------------------------------------------------

pub struct Io<'a> {
    pub input: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    /// `control --lines`: the line channel `input` reads from, for steps that take commands
    /// while they run (tuning). None in the full-screen UI.
    pub lines: Option<&'a std::sync::mpsc::Receiver<String>>,
}

impl Io<'_> {
    pub fn ask(&mut self, q: &str) -> io::Result<String> {
        write!(self.out, "{q}")?;
        self.out.flush()?;
        let mut l = String::new();
        if self.input.read_line(&mut l)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "end of input"));
        }
        Ok(l.trim().to_string())
    }

    pub fn yes(&mut self, q: &str) -> io::Result<bool> {
        Ok(matches!(self.ask(&format!("{q} [y/N] "))?.as_str(), "y" | "Y" | "yes"))
    }

    pub fn apply(&mut self, c: &Change) -> Result<bool, String> {
        write!(self.out, "{}", c.describe()).map_err(|e| e.to_string())?;
        if !self.yes("Write this?").map_err(|e| e.to_string())? {
            writeln!(self.out, "unchanged").ok();
            return Ok(false);
        }
        c.apply()?;
        writeln!(self.out, "written").ok();
        Ok(true)
    }
}

/// Whether one of `names` is an executable in PATH.
fn which(names: &[&str]) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|d| names.iter().any(|n| d.join(n).is_file()))
}

fn run_cmd(io: &mut Io, args: &[String]) -> Result<String, String> {
    writeln!(io.out, "$ {}", args.join(" ")).ok();
    let st = Command::new(&args[0]).args(&args[1..]).status().map_err(|e| format!("{}: {e}", args[0]))?;
    if st.success() { Ok("done".into()) } else { Err(format!("{} exited with {st}", args[0])) }
}

/// Run a provisioning command in-process (PLAN.md C38 phase 4), with the identity in
/// /etc/panicor and the records in /var/lib/panicor of this system.
fn provision(env: &Env, io: &mut Io, args: &[String]) -> Result<String, String> {
    let mut a: Vec<String> = args.to_vec();
    if a.first().is_some_and(|c| c != "info") {
        a.extend(["--dir".into(), env.path("/etc/panicor").display().to_string()]);
        if !matches!(a[0].as_str(), "init" | "signing-key") {
            a.extend(["--record-dir".into(), env.path("/var/lib/panicor").display().to_string()]);
        }
    }
    writeln!(io.out, "» {}", a.join(" ")).ok();
    panicor_provision::cli::run(&a, &mut *io.input, &mut *io.out).map(|()| "done".into())
}

/// An optional port answer: empty = the default (/dev/panicor or the only Espressif port).
fn port_arg(io: &mut Io, what: &str) -> Result<Vec<String>, String> {
    let p = io.ask(&format!("{what} [automatic: /dev/panicor or the only dongle plugged in]: ")).map_err(|e| e.to_string())?;
    Ok(if p.is_empty() { vec![] } else { vec!["--port".into(), p] })
}

/// The `init` command line, from two questions: a CA at all, and its name
/// (C30: production CAs are named after their host, "panicor CA <name>").
fn init_args(env: &Env, io: &mut Io) -> Result<Vec<String>, String> {
    let no_ca = io.ask("Project CA on this host? [Y/n] ").map_err(|e| e.to_string())?;
    let mut a = vec!["init".to_string()];
    if no_ca.starts_with(['n', 'N']) {
        a.push("--no-ca".into());
        return Ok(a);
    }
    let host = fs::read_to_string(env.path("/proc/sys/kernel/hostname")).unwrap_or_default().trim().to_string();
    let name = io.ask(&format!("CA name [{host}]: ")).map_err(|e| e.to_string())?;
    let name = if name.is_empty() { host } else { name };
    if name.is_empty() {
        return Err("no CA name (and no hostname to default to)".into());
    }
    a.extend(["--ca-name".into(), name]);
    Ok(a)
}

fn live(f: &Facts) -> arming::Live {
    arming::Live { state_dir: f.config.as_ref().map(|c| c.system.state_dir.clone()).unwrap_or_else(|| "/run/panicor".into()) }
}

/// Print the whole message; its first line is the step's result.
fn told(io: &mut Io, m: &str) -> String {
    let (first, rest) = m.split_once('\n').unwrap_or((m, ""));
    writeln!(io.out, "{first}\n{rest}").ok();
    first.to_string()
}

/// Run a step. Returns a one-line result.
pub fn run(s: &Step, env: &Env, f: &Facts, io: &mut Io) -> Result<String, String> {
    if let Some(d) = &s.danger {
        writeln!(io.out, "NOTE: {d}").ok();
    }
    if s.state == State::Done && !matches!(s.action, Action::Text) && !io.yes(&format!("is done: {}. Run it again?", s.title)).map_err(|e| e.to_string())? {
        return Ok("left as it is".into());
    }
    let restart_note = "panicord reads panicor.toml at start: Service → \"Disarm and arm again\" applies it";
    match &s.action {
        Action::Wizard => super::wizard::run(env, io, None),
        Action::KitExport => super::maint::export(env, f, io),
        Action::KitImport => super::maint::import(env, io),
        Action::Remove => super::maint::remove(env, io),
        Action::Text => {
            writeln!(io.out, "{}", s.explain).ok();
            Ok(String::new())
        }
        Action::Run(args) => run_cmd(io, args),
        Action::Disarm(lasting) => {
            let q = if *lasting == Lasting::Permanent { "Disarm permanently, also after a reboot?" } else { "Disarm now?" };
            if !io.yes(&format!("{q} This machine is then NOT protected.")).map_err(|e| e.to_string())? {
                return Ok("still armed, nothing changed".into());
            }
            let m = arming::disarm(&mut live(f), *lasting, &arming::who(), f.config.as_ref().is_some_and(|c| c.system.red_mode))?;
            Ok(told(io, &m))
        }
        Action::Arm(lasting) => {
            writeln!(io.out, "arming, do not move the machine ...").ok();
            // the file, not `f`: the wizard has just written it
            let dry_run = panicord::config::Config::load(&env.config).is_ok_and(|c| c.dry_run);
            let m = arming::arm(&mut live(f), *lasting, &arming::who(), dry_run)?;
            Ok(told(io, &m))
        }
        Action::Init => {
            let a = init_args(env, io)?;
            provision(env, io, &a)
        }
        Action::SigningKey => {
            let backup = io.ask("Backup key file on another medium (e.g. /media/STICK/panicor-backup-key.pem): ").map_err(|e| e.to_string())?;
            if backup.is_empty() {
                return Ok("no keys created".into());
            }
            provision(env, io, &["signing-key".into(), "--backup".into(), backup])
        }
        Action::Prepare => {
            let mut a = vec!["prepare".to_string()];
            a.extend(port_arg(io, "Port of the blank dongle")?);
            let backup = io.ask("Backup key file (its medium plugged in): ").map_err(|e| e.to_string())?;
            let images = io.ask("Release image set [/usr/share/panicor/firmware]: ").map_err(|e| e.to_string())?;
            a.extend(["--backup".into(), backup]);
            if !images.is_empty() {
                a.extend(["--images".into(), images]);
            }
            provision(env, io, &a)
        }
        Action::UpdateBootloader => {
            let mut a = vec!["update-bootloader".to_string()];
            a.extend(port_arg(io, "Dongle port")?);
            let image = io.ask("Bootloader image [/usr/share/panicor/firmware/bootloader.bin]: ").map_err(|e| e.to_string())?;
            let image = if image.is_empty() { "/usr/share/panicor/firmware/bootloader.bin".to_string() } else { image };
            let backup = io.ask("Backup key file (its medium plugged in): ").map_err(|e| e.to_string())?;
            a.extend(["--image".into(), image]);
            if !backup.is_empty() {
                a.extend(["--backup".into(), backup]);
            }
            provision(env, io, &a)
        }
        Action::Enroll => enroll(env, io),
        Action::Reconfirm => {
            let mut a = vec!["reconfirm".to_string()];
            a.extend(port_arg(io, "Dongle port")?);
            provision(env, io, &a)
        }
        Action::Update => {
            let mut a = vec!["update".to_string()];
            a.extend(port_arg(io, "Dongle port")?);
            let image = io.ask("Signed firmware image [/usr/share/panicor/firmware/panicor.bin]: ").map_err(|e| e.to_string())?;
            let image = if image.is_empty() { "/usr/share/panicor/firmware/panicor.bin".to_string() } else { image };
            a.extend(["--image".into(), image]);
            with_panicord_stopped(env, io, |io| provision(env, io, &a))
        }
        Action::DeviceState => {
            let mut a = vec!["state".to_string()];
            a.extend(port_arg(io, "Dongle port")?);
            with_panicord_stopped(env, io, |io| provision(env, io, &a))
        }
        Action::CreateConfig => {
            if env.config.exists() {
                return Err(format!("{} exists already", env.config.display()));
            }
            edit::write_atomic(&env.config, MINIMAL_CONFIG, 0o600)?;
            Ok(format!("created {} (every value at its default)", env.config.display()))
        }
        Action::Set(st) => {
            let cur = f.config.as_ref().map(|c| (st.get)(c)).unwrap_or_default();
            writeln!(io.out, "{}\n{}\nRange: {}", st.name(), st.explain, st.range()).ok();
            let v = io.ask(&format!("new value [{cur}]: ")).map_err(|e| e.to_string())?;
            if v.is_empty() {
                return Ok("unchanged".into());
            }
            set_value(env, io, st, &v).map(|w| if w { restart_note.to_string() } else { "unchanged".into() })
        }
        Action::SetTo(st, v) => set_value(env, io, st, v).map(|w| if w { restart_note.to_string() } else { "unchanged".into() }),
        Action::KernelParam(p) => {
            let Some(c) = edit::kernel_param_change(&f.boot, p)? else { return Ok(format!("{p} is configured already")) };
            if !io.apply(&c)? {
                return Ok("unchanged".into());
            }
            let mut note = String::new();
            if let Some(cmd) = edit::regenerate(&f.boot, &env.root) {
                // mkinitcpio exits 1 on warnings (e.g. missing firmware) and still builds the
                // image: the parameter is written, the user reads the output above
                if let Err(e) = run_cmd(io, &cmd.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
                    note = format!(" ({e}: read its output above; status shows after the reboot whether it is active)");
                }
            }
            Ok(format!("{p} takes effect at the next boot (Service → Coordinated reboot){note}"))
        }
        Action::Sysrq(v) => {
            let c = edit::sysrq_change(&env.root, *v);
            if !io.apply(&c)? {
                return Ok("unchanged".into());
            }
            fs::write(env.path("/proc/sys/kernel/sysrq"), v.to_string()).map_err(|e| format!("applying it now: {e}"))?;
            Ok(format!("kernel.sysrq = {v}, active now and after every boot"))
        }
        Action::LidSwitch => {
            let c = edit::lid_change(&env.root);
            let changed = io.apply(&c)?;
            let mut out = vec![if changed { format!("{} written", c.path.display()) } else { "logind drop-in unchanged".into() }];
            if f.config.as_ref().is_some_and(|c| !c.system.inhibit_suspend) {
                let s = SETTINGS.iter().find(|s| s.key == "inhibit_suspend").unwrap();
                if set_value(env, io, s, "true")? {
                    out.push("system.inhibit_suspend = true (restart panicord)".into());
                }
            }
            if env.live {
                match run_cmd(io, &["systemctl".into(), "kill".into(), "-s".into(), "HUP".into(), "systemd-logind".into()]) {
                    Ok(_) => out.push("logind reloaded".into()),
                    Err(e) => out.push(format!("reload logind yourself or reboot ({e})")),
                }
            }
            Ok(out.join("; "))
        }
        Action::Tune => tune(env, io),
        Action::Calibrate => {
            let c = f.config.as_ref().ok_or("needs a valid panicor.toml (record directory)")?;
            let iof = fs::read_to_string(env.path("/proc/cmdline")).unwrap_or_default().contains("init_on_free=1");
            let r = estimate::calibrate(&env.root, &env.path(&c.system.record_dir.display().to_string()), iof)?;
            Ok(format!("{:.0} ms per GB ({})", r.ms_per_gb, r.note))
        }
    }
}

/// Where tuning sessions keep their armed marker and control socket: never panicord's own, so a
/// tuning run can neither leave a marker that makes the real daemon trigger nor answer its
/// socket.
pub const TUNE_STATE_DIR: &str = "/run/panicor-tune";

/// Stop panicord while tuning (it holds the dongle), start it again afterwards.
/// Set while the tuning step has panicord stopped: a panic (release builds abort) must not
/// leave the machine silently unprotected; the hook in `ui::control` starts it again.
pub static PANICORD_STOPPED_FOR_TUNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Run `f` with panicord stopped (it holds the dongle), then start it again. Asks first: the
/// machine is not protected meanwhile.
fn with_panicord_stopped(env: &Env, io: &mut Io, f: impl FnOnce(&mut Io) -> Result<String, String>) -> Result<String, String> {
    let state = env.cmd(&["systemctl", "is-active", "panicord"]).unwrap_or_default();
    let active = !matches!(state.as_str(), "" | "inactive" | "failed" | "unknown");
    if active {
        if !io.yes("panicor is armed and uses the dongle. Disarm meanwhile (the machine is NOT protected until it is armed again)?").map_err(|e| e.to_string())? {
            return Ok("not started".into());
        }
        run_cmd(io, &["systemctl".into(), "stop".into(), "panicord".into()])?;
        PANICORD_STOPPED_FOR_TUNING.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let r = f(io);
    if active {
        let again = run_cmd(io, &["systemctl".into(), "start".into(), "panicord".into()]);
        PANICORD_STOPPED_FOR_TUNING.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Err(e) = again {
            return Err(format!("{}; starting panicord again failed: {e} — the machine is NOT protected", r.unwrap_or_else(|e| e)));
        }
        return r.map(|s| format!("{s}; panicord started again"));
    }
    r
}

fn tune(env: &Env, io: &mut Io) -> Result<String, String> {
    tune_with_rail(env, io, &[])
}

/// The tuning, from the setup wizard: with its progress rail on the screen.
pub fn tune_with_rail(env: &Env, io: &mut Io, rail: &[super::frame::RailItem]) -> Result<String, String> {
    // Anything but stopped: "activating" is the restart back-off after a missing dongle, and
    // systemd would start panicord in the middle of the tuning run.
    let state = env.cmd(&["systemctl", "is-active", "panicord"]).unwrap_or_default();
    let active = !matches!(state.as_str(), "" | "inactive" | "failed" | "unknown");
    if active {
        if !io.yes("panicor is armed and uses the dongle. Disarm while tuning (the machine is NOT protected meanwhile)?").map_err(|e| e.to_string())? {
            return Ok("not started".into());
        }
        run_cmd(io, &["systemctl".into(), "stop".into(), "panicord".into()])?;
        PANICORD_STOPPED_FOR_TUNING.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let dir = env.path(TUNE_STATE_DIR);
    let r = fs::create_dir_all(&dir)
        .and_then(|()| fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)))
        .map_err(|e| format!("{}: {e}", dir.display()))
        .and_then(|()| {
            match io.lines {
                // --lines: the commands come over the menu's own line channel
                Some(rx) => super::tune::lines(&env.config, &dir, 60, super::tune::DEFAULT_MARGIN, true, rx, io.out),
                None => super::tune::screen(&env.config, &dir, super::tune::DEFAULT_MARGIN, rail),
            }
        });
    if active {
        let again = run_cmd(io, &["systemctl".into(), "start".into(), "panicord".into()]);
        PANICORD_STOPPED_FOR_TUNING.store(false, std::sync::atomic::Ordering::SeqCst);
        if let Err(e) = again {
            return Err(format!("{}; starting panicord again failed: {e} — the machine is NOT protected", r.unwrap_or_else(|e| e)));
        }
        return r.map(|s| format!("{s}; panicord started again with the new values"));
    }
    r.map(|s| if s.starts_with("written") { format!("{s}; panicord applies them at its next start") } else { s })
}

fn set_value(env: &Env, io: &mut Io, st: &Setting, v: &str) -> Result<bool, String> {
    let lit = st.literal(v)?;
    // Security is never lowered silently (docs/control-concept.md §8).
    let cur = panicord::config::Config::load(&env.config).map(|c| (st.get)(&c)).unwrap_or_else(|_| st.default_value());
    let new = lit.as_deref().unwrap_or("none");
    if st.weakens(&cur, new) {
        writeln!(io.out, "WARNING: {} → {} lowers the protection.\n{}", cur, new.trim_matches('"'), st.protects).ok();
        if io.ask("Type yes to lower it: ").map_err(|e| e.to_string())? != "yes" {
            return Ok(false);
        }
    }
    let c = edit::config_change(&env.config, st.section, st.key, lit.as_deref())?;
    io.apply(&c)
}

/// Enrol, then install the udev rule (/dev/panicor). panicor.toml needs no values from the
/// enrolment: the device and the identity have their defaults (docs/control-concept.md §3).
fn enroll(env: &Env, io: &mut Io) -> Result<String, String> {
    let port = port_arg(io, "Dongle port")?;
    // what the dongle is: its key backend decides whether enrolment burns an eFuse block
    let mut info = Vec::new();
    let mut a = vec!["info".to_string()];
    a.extend(port.iter().cloned());
    panicor_provision::cli::run(&a, &mut &b""[..], &mut info)?;
    let info = String::from_utf8_lossy(&info).to_string();
    write!(io.out, "{info}").ok();
    let mut args = vec!["enroll".to_string()];
    args.extend(port);
    if info.contains("EfuseEcdsa") && info.contains("Empty") {
        writeln!(io.out, "This dongle creates its identity key in an eFuse block: IRREVERSIBLE.").ok();
        if io.ask("Type burn to continue: ").map_err(|e| e.to_string())? != "burn" {
            return Ok("not enrolled".into());
        }
        args.push("--burn-ecdsa-key".into());
    }
    // the output is shown and kept: the udev rule is in it
    let mut text = Vec::new();
    let r = provision(env, &mut Io { input: &mut *io.input, out: &mut text, lines: io.lines }, &args);
    let text = String::from_utf8_lossy(&text).to_string();
    write!(io.out, "{text}").ok();
    r?;
    if !env.config.exists() {
        edit::write_atomic(&env.config, MINIMAL_CONFIG, 0o600)?;
    }
    if let Some(c) = udev_rule_change(env, &text) {
        if io.apply(&c)? {
            udev_reload(env);
        }
    }
    Ok("enrolled; the dongle is /dev/panicor from now on".into())
}

/// The udev rule an enrolment printed (`# udev rule` and the line after it), as a change of
/// /etc/udev/rules.d/99-panicor.rules.
pub fn udev_rule_change(env: &Env, enroll_output: &str) -> Option<Change> {
    let rule = enroll_output.lines().skip_while(|l| !l.starts_with("# udev rule")).nth(1).filter(|r| r.starts_with("SUBSYSTEM"))?;
    let path = env.path("/etc/udev/rules.d/99-panicor.rules");
    Some(Change { path: path.clone(), before: fs::read_to_string(&path).ok(), after: format!("{rule}\n"), old_line: None, new_line: Some(rule.to_string()) })
}

/// Make udev apply the rule now (the dongle appears as /dev/panicor).
pub fn udev_reload(env: &Env) {
    if env.live {
        let _ = Command::new("udevadm").args(["control", "--reload"]).status();
        let _ = Command::new("udevadm").args(["trigger", "--subsystem-match=tty", "--action=add"]).status();
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::{gather, tests::fake};
    use super::*;

    #[test]
    fn steps_and_recommendation_on_a_fake_system() {
        let (root, env) = fake("steps");
        let f = gather(&env);
        let st = build(&f, &env);
        let get = |k: &str| st.iter().find(|s| s.key == k).unwrap_or_else(|| panic!("no step {k}"));
        assert_eq!(get("create_config").state, State::Done);
        assert_eq!(get("enroll").state, State::Done); // the fake tree has a device record
        assert_eq!(get("init").state, State::Open); // but no host key
        assert_eq!(get("sysrq").state, State::Open); // 438
        assert_eq!(get("init_on_free").state, State::Open);
        assert!(get("sysrq").explain.contains("immediate reboot"));
        assert_eq!(recommended(&st).unwrap().key, "init"); // host identity first
        assert!(SECTIONS.iter().all(|s| *s == "Overview" || st.iter().any(|x| x.section == *s)));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn init_asks_for_the_ca_name_with_the_hostname_as_default() {
        let (root, env) = fake("init-args");
        fs::create_dir_all(env.path("/proc/sys/kernel")).unwrap();
        fs::write(env.path("/proc/sys/kernel/hostname"), "fortress\n").unwrap();
        let run = |answers: &str| {
            let mut input = io::Cursor::new(answers.as_bytes().to_vec());
            let mut out = Vec::new();
            let r = init_args(&env, &mut Io { input: &mut input, out: &mut out, lines: None });
            (r, String::from_utf8(out).unwrap())
        };
        let (r, out) = run("\n\n");
        assert!(out.contains("CA name [fortress]"), "{out}");
        assert_eq!(r.unwrap()[1..], ["--ca-name".to_string(), "fortress".into()]);
        assert_eq!(run("y\nlab-ca\n").0.unwrap()[1..], ["--ca-name".to_string(), "lab-ca".into()]);
        let (r, out) = run("n\n");
        assert_eq!(r.unwrap()[1..], ["--no-ca".to_string()]);
        assert!(!out.contains("CA name"), "{out}");
        fs::remove_dir_all(&root).unwrap();
    }

    /// PLAN.md C38 phase 4: the provisioning commands run in-process (no panicor-provision
    /// binary), in this system's /etc/panicor.
    #[test]
    fn the_identity_is_created_in_process() {
        let (root, env) = fake("init-inproc");
        let f = gather(&env);
        let st = build(&f, &env);
        let s = st.iter().find(|s| s.key == "init").unwrap();
        let mut out = Vec::new();
        let mut input: &[u8] = b"y\nlab\n";
        let r = run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None });
        let text = String::from_utf8(out).unwrap();
        assert_eq!(r.as_deref(), Ok("done"), "{text}");
        assert!(text.contains("» init --ca-name lab --dir") && text.contains("panicor CA lab"), "{text}");
        for f in ["host.crt", "host.key", "ca.crt", "ca.key"] {
            assert!(root.join("etc/panicor").join(f).exists(), "{f}");
        }
        assert!(gather(&env).sections.iter().flat_map(|s| &s.items).any(|i| i.key == "pki" && i.level == Level::Ok));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn setting_a_value_shows_validates_and_writes() {
        let (root, env) = fake("set");
        let f = gather(&env);
        let st = build(&f, &env);
        let s = st.iter().find(|s| s.key == "set:trigger.power_off_ms").unwrap();
        let mut out = Vec::new();
        let mut input: &[u8] = b"20000\n";
        assert!(run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap_err().contains("outside"));
        // later power-off = less protection: only with a typed yes
        let mut input: &[u8] = b"900\nno\n";
        assert_eq!(run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap(), "unchanged");
        let mut input: &[u8] = b"900\nyes\ny\n";
        run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap();
        assert!(fs::read_to_string(&env.config).unwrap().contains("power_off_ms = 900"));
        // a value the daemon rejects in combination: sync_ms >= power_off_ms
        let s = st.iter().find(|s| s.key == "set:trigger.sync_ms").unwrap();
        let mut input: &[u8] = b"950\nyes\ny\n";
        assert!(run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap_err().contains("not accepted by panicord"));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("+ power_off_ms = 900"), "{text}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sysrq_step_writes_the_drop_in() {
        let (root, env) = fake("sysrq");
        fs::create_dir_all(root.join("etc/sysctl.d")).unwrap();
        let f = gather(&env);
        let st = build(&f, &env);
        let s = st.iter().find(|s| s.key == "sysrq").unwrap();
        let mut out = Vec::new();
        let mut input: &[u8] = b"y\n";
        run(s, &env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap();
        assert_eq!(fs::read_to_string(root.join("proc/sys/kernel/sysrq")).unwrap(), "16");
        assert!(fs::read_to_string(root.join(edit::SYSCTL_FILE)).unwrap().contains("kernel.sysrq = 16"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn arming_and_disarming_are_labelled_as_such() {
        let (root, env) = fake("arming-steps");
        let mut f = gather(&env);
        let enabled = |f: &mut Facts, v: &str| {
            let sv = f.sections.iter_mut().find(|s| s.name == "Service").unwrap();
            sv.items.retain(|i| i.key != "enabled");
            sv.items.push(super::super::facts::Item { key: "enabled".into(), label: "".into(), level: Level::Ok, value: v.into(), detail: "".into() });
        };
        let title = |f: &Facts, k: &str| build(f, &env).iter().find(|s| s.key == k).map(|s| s.title.clone());

        assert_eq!(f.header.daemon, "DISARMED");
        assert_eq!(title(&f, "arm").unwrap(), "Arm: protect this machine now");
        assert!(title(&f, "disarm").is_none() && title(&f, "restart").is_none());

        f.header.daemon = "ARMED".into();
        enabled(&mut f, "enabled");
        assert_eq!(title(&f, "disarm").unwrap(), "Disarm until the next reboot");
        assert!(title(&f, "disarm_permanent").unwrap().contains("also after a reboot") && title(&f, "arm").is_none());
        // not set to arm at boot: no promise about the next one
        enabled(&mut f, "disabled");
        assert_eq!(title(&f, "disarm").unwrap(), "Disarm this machine");
        assert!(title(&f, "disarm_permanent").is_none());
        // no label calls it starting or stopping a service
        for s in build(&f, &env).iter().filter(|s| s.section == "Service") {
            assert!(!s.title.contains("panicord"), "{}", s.title);
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
