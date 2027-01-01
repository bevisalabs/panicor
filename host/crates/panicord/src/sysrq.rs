//! The SysRq keyboard while armed (security scan 2026-12-05, F7): Alt+SysRq+B reboots at once
//! inside the kernel, before any user-space code runs, so neither the trigger nor the shutdown
//! hook wipes the keys. While armed for real panicord clears the risky functions (SAK and raw
//! keyboard 4, debug dumps 8, signalling 64, reboot and power-off 128) in
//! `/proc/sys/kernel/sysrq`; a clean disarm restores the earlier value. After a crash the
//! value stays cleared (the safe side). `/proc/sysrq-trigger`, panicord's own power-off, is
//! not affected by this setting.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The functions an attacker at the keyboard can use.
pub const RISKY: u32 = 4 | 8 | 64 | 128;
/// All functions (what `1` enables).
const ALL: u32 = 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256;

/// The value without the risky functions (`1` = all of them).
pub fn without_risky(v: u32) -> u32 {
    let bits = if v == 1 { ALL } else { v };
    bits & !RISKY
}

/// Restores the earlier value when dropped through `restore`.
pub struct Guard {
    path: PathBuf,
    old: Option<u32>,
}

impl Guard {
    /// Clear the risky functions now. Returns the guard (with nothing to restore when they
    /// were already off).
    pub fn arm() -> io::Result<Self> {
        Self::arm_at(Path::new("/proc/sys/kernel/sysrq"))
    }

    pub fn arm_at(path: &Path) -> io::Result<Self> {
        let v: u32 = fs::read_to_string(path)?
            .trim()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "kernel.sysrq: not a number"))?;
        let new = without_risky(v);
        if new == v && v != 1 {
            return Ok(Self { path: path.into(), old: None });
        }
        fs::write(path, format!("{new}\n"))?;
        Ok(Self { path: path.into(), old: Some(v) })
    }

    /// The value it was set from, if it changed anything.
    pub fn changed_from(&self) -> Option<u32> {
        self.old
    }

    /// Clean disarm: the earlier value again.
    pub fn restore(&self) -> io::Result<()> {
        match self.old {
            Some(v) => fs::write(&self.path, format!("{v}\n")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_only_the_risky_functions() {
        assert_eq!(without_risky(438), 438 & !RISKY); // Debian
        assert_eq!(without_risky(438) & 128, 0);
        assert_eq!(without_risky(176), 48); // Ubuntu: sync, remount
        assert_eq!(without_risky(16), 16);
        assert_eq!(without_risky(0), 0);
        assert_eq!(without_risky(1), 2 | 16 | 32 | 256); // "all"
    }

    #[test]
    fn arms_and_restores() {
        let d = std::env::temp_dir().join(format!("panicor-sysrq-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let p = d.join("sysrq");
        fs::write(&p, "438\n").unwrap();
        let g = Guard::arm_at(&p).unwrap();
        assert_eq!(g.changed_from(), Some(438));
        assert_eq!(fs::read_to_string(&p).unwrap().trim(), (438 & !RISKY).to_string());
        g.restore().unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap().trim(), "438");
        fs::write(&p, "16\n").unwrap();
        let g = Guard::arm_at(&p).unwrap();
        assert_eq!(g.changed_from(), None);
        g.restore().unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap().trim(), "16");
        fs::remove_dir_all(&d).unwrap();
    }
}
