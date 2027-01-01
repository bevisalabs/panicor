//! Startup checks of the machine setup that makes "power off" actually clear secrets.
//! They only report; none of them blocks arming (a missing power-off route does, in
//! `RealPowerOff::prepare`).

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub level: Level,
    pub what: &'static str,
    pub detail: String,
}

const MOR_VAR: &str = "/sys/firmware/efi/efivars/MemoryOverwriteRequestControl-e20939be-32d4-41be-a150-897f85d49829";

fn cmdline_has(cmdline: &str, opt: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == opt)
}

pub fn run(inhibit_suspend: bool, watchdog: Option<&std::path::Path>, on_hotplug: bool) -> Vec<Finding> {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let flags: Vec<&str> = cpuinfo
        .lines()
        .find(|l| l.starts_with("flags"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, f)| f.split_whitespace().collect())
        .unwrap_or_default();
    let mut out = Vec::new();

    // Memory encryption: RAM contents are useless once the CPU-held key is gone.
    let me = if cmdline_has(&cmdline, "mem_encrypt=on") && flags.contains(&"sme") {
        Finding { level: Level::Ok, what: "memory encryption", detail: "AMD SME requested (mem_encrypt=on)".into() }
    } else if flags.contains(&"tme") {
        Finding {
            level: Level::Ok,
            what: "memory encryption",
            detail: "CPU reports Intel TME; confirm it is enabled in firmware (dmesg: x86/tme)".into(),
        }
    } else if flags.contains(&"sme") {
        Finding {
            level: Level::Warn,
            what: "memory encryption",
            detail: "CPU supports AMD SME but mem_encrypt=on is not on the kernel command line".into(),
        }
    } else {
        Finding { level: Level::Warn, what: "memory encryption", detail: "not available or not detected".into() }
    };
    out.push(me);

    out.push(if cmdline_has(&cmdline, "init_on_free=1") {
        Finding { level: Level::Ok, what: "init_on_free", detail: "freed memory is zeroed".into() }
    } else {
        Finding {
            level: Level::Warn,
            what: "init_on_free",
            detail: "init_on_free=1 not on the kernel command line (may still be the kernel default)".into(),
        }
    });

    out.push(match fs::read(MOR_VAR) {
        // 4 bytes attributes, then the value; bit 0 = clear memory on next boot.
        Ok(v) if v.len() >= 5 && v[4] & 1 == 1 => {
            Finding { level: Level::Ok, what: "UEFI MOR", detail: "memory overwrite on next boot requested".into() }
        }
        Ok(_) => Finding {
            level: Level::Warn,
            what: "UEFI MOR",
            detail: "MemoryOverwriteRequestControl present but not set".into(),
        },
        Err(_) => Finding { level: Level::Warn, what: "UEFI MOR", detail: "MemoryOverwriteRequestControl not available".into() },
    });

    let swaps = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let active: Vec<&str> = swaps.lines().skip(1).filter_map(|l| l.split_whitespace().next()).collect();
    out.push(if active.is_empty() {
        Finding { level: Level::Ok, what: "swap", detail: "no active swap".into() }
    } else {
        Finding {
            level: Level::Warn,
            what: "swap",
            detail: format!("active swap ({}): make sure it is encrypted", active.join(", ")),
        }
    });

    out.push(if inhibit_suspend {
        Finding { level: Level::Ok, what: "suspend", detail: "blocked while armed (system.inhibit_suspend)".into() }
    } else {
        Finding {
            level: Level::Warn,
            what: "suspend",
            detail: "while suspended the machine is unprotected, and resume will trigger a power off; \
                     set system.inhibit_suspend = true to block suspend while armed"
                .into(),
        }
    });

    out.push(lid_finding(Path::new("/"), inhibit_suspend));
    out.extend(dma_findings(Path::new("/")));
    out.push(hotplug_finding(on_hotplug));
    out.push(watchdog_finding(watchdog));
    out.extend(power_off_findings(&crate::poweroff::Routes::probe()));
    out.extend(shutdown_path_findings());
    out
}

/// Coordinated shutdown and the paths around it (PLAN.md C20/C21).
fn shutdown_path_findings() -> Vec<Finding> {
    let mut out = vec![];
    let hook = ["/usr/lib/systemd/system-shutdown/panicor", "/etc/systemd/system-shutdown/panicor"]
        .iter()
        .any(|p| fs::metadata(p).is_ok());
    out.push(if hook {
        Finding { level: Level::Ok, what: "shutdown hook", detail: "keys are wiped at the end of every systemd shutdown".into() }
    } else {
        Finding {
            level: Level::Warn,
            what: "shutdown hook",
            detail: "not installed: an orderly reboot/power-off leaves the root key in RAM (install the package)".into(),
        }
    });
    let cad = fs::read_to_string("/etc/systemd/system/ctrl-alt-del.target").is_ok_and(|t| t.contains("panicor"));
    out.push(if cad {
        Finding { level: Level::Ok, what: "Ctrl-Alt-Del", detail: "goes through panicorctl".into() }
    } else {
        Finding { level: Level::Warn, what: "Ctrl-Alt-Del", detail: "plain reboot: while armed it triggers instead".into() }
    });
    // Alt+SysRq+B on a keyboard reboots inside the kernel: nothing can catch it, the keys stay
    // in RAM. /proc/sysrq-trigger (panicord's power-off) is not affected by this setting.
    out.push(sysrq_finding(fs::read_to_string("/proc/sys/kernel/sysrq").ok().and_then(|v| v.trim().parse::<u32>().ok())));
    out
}

/// The last value of `key` in logind's configuration under `root` (main file, then the
/// drop-ins in name order, /etc after /usr/lib and /run as systemd reads them).
fn logind_value(root: &Path, key: &str) -> Option<String> {
    let mut files = vec![root.join("etc/systemd/logind.conf")];
    let mut drop_ins: Vec<std::path::PathBuf> = ["usr/lib/systemd/logind.conf.d", "run/systemd/logind.conf.d", "etc/systemd/logind.conf.d"]
        .iter()
        .filter_map(|d| fs::read_dir(root.join(d)).ok())
        .flat_map(|r| r.filter_map(|e| e.ok().map(|e| e.path())))
        .filter(|p| p.extension().is_some_and(|x| x == "conf"))
        .collect();
    drop_ins.sort_by_key(|p| p.file_name().map(|n| n.to_owned()));
    files.extend(drop_ins);
    let mut v = None;
    for f in files {
        for l in fs::read_to_string(f).unwrap_or_default().lines() {
            if let Some((k, val)) = l.trim().split_once('=') {
                if k.trim() == key {
                    v = Some(val.trim().to_string());
                }
            }
        }
    }
    v
}

/// Suspend on a lid close (PLAN.md C34 #2): logind ignores inhibitors for the lid switch by
/// default (LidSwitchIgnoreInhibited=yes), so inhibit_suspend alone does not stop it.
pub fn lid_finding(root: &Path, inhibit_suspend: bool) -> Finding {
    let what = "lid switch";
    if fs::symlink_metadata(root.join("etc/systemd/system/sleep.target")).is_ok_and(|m| m.file_type().is_symlink())
        && fs::read_link(root.join("etc/systemd/system/sleep.target")).is_ok_and(|t| t == Path::new("/dev/null"))
    {
        return Finding { level: Level::Ok, what, detail: "sleep.target is masked: no suspend at all".into() };
    }
    let action = logind_value(root, "HandleLidSwitch").unwrap_or_else(|| "suspend".into());
    let ignores = logind_value(root, "LidSwitchIgnoreInhibited").unwrap_or_else(|| "yes".into());
    let sleeps = matches!(action.as_str(), "suspend" | "hibernate" | "hybrid-sleep" | "suspend-then-hibernate");
    if !sleeps {
        return Finding { level: Level::Ok, what, detail: format!("HandleLidSwitch={action}: closing the lid does not suspend") };
    }
    if ignores == "no" && inhibit_suspend {
        return Finding { level: Level::Ok, what, detail: "closing the lid respects panicord's suspend block (LidSwitchIgnoreInhibited=no)".into() };
    }
    Finding {
        level: Level::Warn,
        what,
        detail: format!(
            "closing the lid suspends (HandleLidSwitch={action}){}: the machine is unprotected while suspended; \
             set inhibit_suspend = true and LidSwitchIgnoreInhibited=no (control does both)",
            if ignores == "no" { "" } else { " even while panicord blocks suspend (LidSwitchIgnoreInhibited=yes, the default)" }
        ),
    }
}

/// DMA from Thunderbolt/USB4 and PCIe devices (PLAN.md C34 #6): without an IOMMU a device
/// plugged into a free port can read the RAM, keys included, while the machine runs.
pub fn dma_findings(root: &Path) -> Vec<Finding> {
    let mut out = vec![];
    let units = fs::read_dir(root.join("sys/class/iommu")).map(|r| r.count()).unwrap_or(0);
    out.push(if units > 0 {
        Finding { level: Level::Ok, what: "IOMMU", detail: format!("active ({units} unit(s)): devices see only memory mapped for them") }
    } else {
        Finding {
            level: Level::Warn,
            what: "IOMMU",
            detail: "not active: a PCIe/Thunderbolt device can read all RAM (DMA); enable VT-d / AMD-Vi in the firmware \
                     (and intel_iommu=on on older kernels)"
                .into(),
        }
    });
    let domains: Vec<std::path::PathBuf> = fs::read_dir(root.join("sys/bus/thunderbolt/devices"))
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("domain"))).collect())
        .unwrap_or_default();
    if domains.is_empty() {
        out.push(Finding { level: Level::Ok, what: "Thunderbolt", detail: "no Thunderbolt/USB4 controller".into() });
    }
    for d in domains {
        let read = |f: &str| fs::read_to_string(d.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (sec, prot) = (read("security"), read("iommu_dma_protection"));
        out.push(if prot == "1" {
            Finding { level: Level::Ok, what: "Thunderbolt", detail: format!("{name}: kernel DMA protection on (security {sec})") }
        } else if matches!(sec.as_str(), "secure" | "user" | "dponly" | "usbonly" | "nopcie") {
            Finding { level: Level::Warn, what: "Thunderbolt", detail: format!("{name}: no DMA protection, but security level {sec}: new PCIe tunnels need approval") }
        } else {
            Finding { level: Level::Warn, what: "Thunderbolt", detail: format!("{name}: no DMA protection and security level {sec:?}: any device gets DMA") }
        });
    }
    out
}

/// The power button (C37, scan F6): the devices panicord would watch while armed.
pub fn power_button_finding() -> Finding {
    let n = crate::powerkey::find().len();
    if n > 0 {
        Finding { level: Level::Ok, what: "power button", detail: format!("{n} input device(s) send KEY_POWER: a press while armed triggers") }
    } else {
        Finding {
            level: Level::Warn,
            what: "power button",
            detail: "no input device sends KEY_POWER: a press while armed does not trigger, a hold cuts the power with the keys in RAM".into(),
        }
    }
}

/// `link.power_ups` (PLAN.md C47): the optional power-up check, as information.
pub fn power_ups_finding(p: crate::config::PowerUps) -> Option<Finding> {
    Some(match p {
        crate::config::PowerUps::Any => Finding {
            level: Level::Ok,
            what: "power-up check",
            detail: "optional, off: power-ups between sessions are counted and logged, not refused \
                     (link.power_ups = \"one\" refuses a dongle powered up elsewhere)"
                .into(),
        },
        crate::config::PowerUps::One => Finding {
            level: Level::Ok,
            what: "power-up check",
            detail: "on: a dongle powered up elsewhere in between is refused (triggers)".into(),
        },
    })
}

pub fn hotplug_finding(on: bool) -> Finding {
    if on {
        Finding { level: Level::Ok, what: "hotplug", detail: "a new USB/Thunderbolt/PCI device while armed triggers".into() }
    } else {
        Finding {
            level: Level::Warn,
            what: "hotplug",
            detail: "devices plugged in while armed are not noticed (trigger.on_hotplug = true: keystroke injection and DMA \
                     devices trigger, so does a mouse)"
                .into(),
        }
    }
}

/// The power-off routes the trigger uses (PLAN.md C18). Arming fails without any.
fn power_off_findings(r: &crate::poweroff::Routes) -> Vec<Finding> {
    let mut out = vec![];
    out.push(match (&r.sysrq, &r.sysrq_error) {
        (Some(_), _) => Finding { level: Level::Ok, what: "power-off: sysrq", detail: "/proc/sysrq-trigger writable (sysrq o)".into() },
        (None, e) => Finding {
            level: Level::Warn,
            what: "power-off: sysrq",
            detail: format!(
                "/proc/sysrq-trigger not writable ({}): kernel without CONFIG_MAGIC_SYSRQ, not root, or read-only in this namespace",
                e.as_deref().unwrap_or("?")
            ),
        },
    });
    out.push(if r.cap_sys_boot {
        Finding { level: Level::Ok, what: "power-off: syscall", detail: "CAP_SYS_BOOT effective".into() }
    } else {
        Finding { level: Level::Warn, what: "power-off: syscall", detail: "no CAP_SYS_BOOT (run as root)".into() }
    });
    if r.sysrq.is_none() && !r.cap_sys_boot {
        out.push(Finding {
            level: Level::Warn,
            what: "power-off",
            detail: "NO power-off route: arming for real will fail".into(),
        });
    }
    out.push(match &r.backend {
        Ok(b) => Finding { level: Level::Ok, what: "power-off: firmware", detail: b.clone() },
        Err(e) => Finding { level: Level::Warn, what: "power-off: firmware", detail: e.clone() },
    });
    if let Some(l) = &r.lockdown {
        out.push(Finding {
            level: Level::Ok,
            what: "kernel lockdown",
            detail: format!("{l} (does not restrict sysrq o or the power-off syscall)"),
        });
    }
    out
}

/// Hardware watchdog (TODO-SEC 5): configured, usable, and what a disarm does with it.
fn watchdog_finding(configured: Option<&std::path::Path>) -> Finding {
    let what = "watchdog";
    let Some(dev) = configured else {
        let present = fs::metadata("/dev/watchdog0").is_ok();
        return Finding {
            level: Level::Warn,
            what,
            detail: if present {
                "not used: /dev/watchdog0 exists; system.watchdog = \"/dev/watchdog0\" resets the machine if \
                 panicord dies or freezes while armed"
                    .into()
            } else {
                "none configured: a killed or frozen panicord is only noticed when it restarts".into()
            },
        };
    };
    let name = dev.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let sys = std::path::Path::new("/sys/class/watchdog").join(name);
    if fs::metadata(dev).is_err() {
        return Finding { level: Level::Warn, what, detail: format!("{} does not exist: arming will fail", dev.display()) };
    }
    let read = |f: &str| fs::read_to_string(sys.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut notes = vec![format!("{} ({})", dev.display(), read("identity"))];
    let mut level = Level::Ok;
    if read("state") == "active" {
        level = Level::Warn;
        notes.push("already active: another user (systemd RuntimeWatchdogSec?) holds it, arming will fail".into());
    }
    if read("nowayout") == "1" {
        level = Level::Warn;
        notes.push("nowayout: every disarm or clean stop ends in a reset after the timeout".into());
    }
    Finding { level, what, detail: notes.join("; ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str, files: &[(&str, &str)], links: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("panicord-checks-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (p, c) in files {
            let f = root.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, c).unwrap();
        }
        for (p, t) in links {
            let f = root.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(t, f).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn the_lid_ignores_the_inhibitor_by_default() {
        let r = tree("lid-default", &[], &[]);
        let f = lid_finding(&r, true);
        assert_eq!(f.level, Level::Warn);
        assert!(f.detail.contains("LidSwitchIgnoreInhibited=yes"), "{}", f.detail);
        let r = tree("lid-fixed", &[("etc/systemd/logind.conf.d/panicor.conf", "[Login]\nLidSwitchIgnoreInhibited=no\n")], &[]);
        assert_eq!(lid_finding(&r, true).level, Level::Ok);
        assert_eq!(lid_finding(&r, false).level, Level::Warn, "no inhibitor to respect");
        let r = tree("lid-ignore", &[("etc/systemd/logind.conf", "[Login]\nHandleLidSwitch=ignore\n")], &[]);
        assert_eq!(lid_finding(&r, false).level, Level::Ok);
        let r = tree("lid-masked", &[], &[("etc/systemd/system/sleep.target", "/dev/null")]);
        assert!(lid_finding(&r, false).detail.contains("masked"));
    }

    #[test]
    fn dma_protection_is_reported() {
        let r = tree("dma-none", &[], &[]);
        let f = dma_findings(&r);
        assert_eq!(f[0].level, Level::Warn, "no IOMMU");
        assert_eq!(f[1].detail, "no Thunderbolt/USB4 controller");
        let r = tree(
            "dma-tb",
            &[
                ("sys/class/iommu/dmar0/x", ""),
                ("sys/bus/thunderbolt/devices/domain0/security", "none\n"),
                ("sys/bus/thunderbolt/devices/domain0/iommu_dma_protection", "0\n"),
                ("sys/bus/thunderbolt/devices/domain1/security", "user\n"),
                ("sys/bus/thunderbolt/devices/domain1/iommu_dma_protection", "1\n"),
            ],
            &[],
        );
        let f = dma_findings(&r);
        assert_eq!(f[0].level, Level::Ok);
        let tb: Vec<&Finding> = f.iter().filter(|x| x.what == "Thunderbolt").collect();
        assert_eq!(tb.len(), 2);
        assert!(tb.iter().any(|x| x.level == Level::Warn && x.detail.contains("any device gets DMA")));
        assert!(tb.iter().any(|x| x.level == Level::Ok && x.detail.contains("domain1")));
    }

    #[test]
    fn cmdline_matching_is_exact() {
        assert!(super::cmdline_has("quiet init_on_free=1 rw", "init_on_free=1"));
        assert!(!super::cmdline_has("init_on_free=10", "init_on_free=1"));
    }
}

/// `kernel.sysrq` bits (keyboard only; /proc/sysrq-trigger is not affected) and what they give
/// someone at the keyboard of an armed machine (docs/hardening.md has the table).
pub const SYSRQ_BITS: [(u32, &str, &str); 8] = [
    (2, "console log level (0-9)", "none"),
    (4, "SAK / raw keyboard off (K, R)", "can kill the screen locker or display server"),
    (8, "debug dumps to the console (P, T, M, W)", "shows system state on the screen"),
    (16, "sync (S)", "none"),
    (32, "remount read-only (U)", "disruption only"),
    (64, "signal all processes (E, I, F)", "kills panicord: a gap until its restart triggers"),
    (128, "immediate reboot / power-off (B, O)", "warm reboot with the keys in RAM, not catchable"),
    (256, "renice real-time tasks (N)", "none"),
];
/// Recommended: sync only, as Arch does it.
pub const SYSRQ_RECOMMENDED: u32 = 16;

pub fn sysrq_finding(v: Option<u32>) -> Finding {
    let what = "SysRq keyboard";
    let Some(v) = v else { return Finding { level: Level::Ok, what, detail: "not available".into() } };
    let all = v == 1;
    let risky: Vec<&str> = SYSRQ_BITS
        .iter()
        .filter(|(bit, _, _)| (all || v & bit != 0) && [4, 8, 64, 128].contains(bit))
        .map(|(_, name, _)| *name)
        .collect();
    if risky.is_empty() {
        Finding { level: Level::Ok, what, detail: format!("kernel.sysrq = {v}: nothing an attacker at the keyboard can use") }
    } else {
        Finding {
            level: Level::Warn,
            what,
            detail: format!(
                "kernel.sysrq = {v} allows {}; set kernel.sysrq = {SYSRQ_RECOMMENDED} (sync only)",
                risky.join(", ")
            ),
        }
    }
}

#[cfg(test)]
mod sysrq_tests {
    use super::*;

    #[test]
    fn debian_default_warns_arch_default_does_not() {
        let d = sysrq_finding(Some(438));
        assert_eq!(d.level, Level::Warn);
        assert!(d.detail.contains("immediate reboot") && d.detail.contains("SAK"), "{}", d.detail);
        assert_eq!(sysrq_finding(Some(16)).level, Level::Ok);
        assert_eq!(sysrq_finding(Some(0)).level, Level::Ok);
        assert_eq!(sysrq_finding(Some(48)).level, Level::Ok);
        assert_eq!(sysrq_finding(Some(1)).level, Level::Warn);
        assert!(sysrq_finding(Some(64)).detail.contains("signal all"));
    }
}

