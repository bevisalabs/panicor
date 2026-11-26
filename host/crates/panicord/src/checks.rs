//! Startup checks of the machine setup that makes "power off" actually clear secrets.
//! They only report; none of them blocks arming.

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
