//! Startup checks of the machine setup that makes "power off" actually clear secrets.
//! They only report; none of them blocks arming (a missing power-off route does, in
//! `RealPowerOff::prepare`).

use std::fs;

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

pub fn run(inhibit_suspend: bool, watchdog: Option<&std::path::Path>) -> Vec<Finding> {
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

