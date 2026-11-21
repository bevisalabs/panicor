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

pub fn run(inhibit_suspend: bool) -> Vec<Finding> {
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

    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn cmdline_matching_is_exact() {
        assert!(super::cmdline_has("quiet init_on_free=1 rw", "init_on_free=1"));
        assert!(!super::cmdline_has("init_on_free=10", "init_on_free=1"));
    }
}
