//! Power-off routes (PLAN.md C18) and their check at set-up.
//!
//! Both routes end in the kernel's `kernel_power_off()` (ACPI S5 on x86: CPU and RAM lose
//! power); neither involves systemd or a reboot:
//! - primary: sysrq `o` through `/proc/sysrq-trigger`, opened at arming. The kernel runs the
//!   power-off from a worker, so a stuck caller does not matter. Writing the file works for
//!   root whatever `kernel.sysrq` says (that only limits the keyboard), and kernel lockdown
//!   does not restrict it.
//! - second: the power-off system call `reboot(LINUX_REBOOT_CMD_POWER_OFF)` (needs
//!   CAP_SYS_BOOT), if the machine still runs `trigger.retry_ms` later.
//!
//! Step markers go to `/dev/kmsg` as well, so a serial or network console on a second machine
//! sees them with kernel timestamps (host/hwtest).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;

use crate::trigger::{PowerOff, Reason};

pub struct RealPowerOff {
    sysrq: Option<File>,
    kmsg: Option<File>,
    drop_caches: Option<File>,
}

/// `init_on_free=1` on the kernel command line: freed pages are zeroed, so emptying the page
/// cache removes the file contents from RAM (PLAN.md C24/C26).
pub fn init_on_free_active() -> bool {
    fs::read_to_string("/proc/cmdline").is_ok_and(|c| c.split_whitespace().any(|w| w == "init_on_free=1"))
}

impl RealPowerOff {
    /// Opens everything now; fails if no route can work.
    pub fn prepare() -> io::Result<Self> {
        let r = Routes::probe();
        if r.sysrq.is_none() && !r.cap_sys_boot {
            return Err(io::Error::other(format!(
                "no power-off route: /proc/sysrq-trigger not writable ({}) and no CAP_SYS_BOOT",
                r.sysrq_error.unwrap_or_default()
            )));
        }
        let kmsg = OpenOptions::new().write(true).open("/dev/kmsg").ok();
        let drop_caches = OpenOptions::new().write(true).open("/proc/sys/vm/drop_caches").ok();
        Ok(Self { sysrq: r.sysrq, kmsg, drop_caches })
    }

    fn raw_write(f: &Option<File>, b: &[u8]) {
        if let Some(f) = f {
            // SAFETY: write(2) of a borrowed buffer to an open fd.
            unsafe { libc::write(f.as_raw_fd(), b.as_ptr().cast(), b.len()) };
        }
    }
}

impl PowerOff for RealPowerOff {
    fn power_off(&self, _reason: Reason) {
        if self.sysrq.is_some() {
            Self::raw_write(&self.sysrq, b"o");
        } else {
            self.retry(_reason);
        }
    }

    fn retry(&self, _reason: Reason) {
        // SAFETY: plain syscall with a constant argument.
        unsafe { libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF) };
    }

    fn sync(&self) {
        // SAFETY: plain syscall.
        unsafe { libc::sync() };
    }

    fn drop_caches(&self) {
        // "1": the page cache only (clean pages; dirty ones cannot be written any more)
        Self::raw_write(&self.drop_caches, b"1");
    }

    fn mark(&self, what: &'static str) {
        // One write per record; no formatting, no allocation. "<3>" (error level) so the
        // console shows it also with `quiet`; stderr gets the line without it.
        let mut buf = [0u8; 80];
        let prefix = b"<3>panicor: ";
        let n = (prefix.len() + what.len()).min(buf.len() - 1);
        buf[..prefix.len()].copy_from_slice(prefix);
        buf[prefix.len()..n].copy_from_slice(&what.as_bytes()[..n - prefix.len()]);
        buf[n] = b'\n';
        Self::raw_write(&self.kmsg, &buf[..=n]);
        // SAFETY: write(2) to stderr.
        unsafe { libc::write(2, buf[3..].as_ptr().cast(), n + 1 - 3) };
    }
}

/// What is available for powering off (for `--check` and arming).
pub struct Routes {
    pub sysrq: Option<File>,
    pub sysrq_error: Option<String>,
    pub cap_sys_boot: bool,
    /// Ok(description) or Err(why the firmware cannot power off).
    pub backend: Result<String, String>,
    /// Kernel lockdown mode, if the LSM is present (`[none] integrity confidentiality`).
    pub lockdown: Option<String>,
}

const CAP_SYS_BOOT: u32 = 22;

fn cap_effective(cap: u32) -> bool {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("CapEff:")).map(|l| l[7..].trim().to_string()))
        .and_then(|h| u64::from_str_radix(&h, 16).ok())
        .is_some_and(|m| m & (1 << cap) != 0)
}

fn backend() -> Result<String, String> {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    if cfg!(target_arch = "x86_64") || cfg!(target_arch = "x86") {
        if cmdline.split_whitespace().any(|w| w == "acpi=off") {
            return Err("acpi=off on the kernel command line: the kernel cannot switch the power off".into());
        }
        if fs::metadata("/sys/firmware/acpi/tables/FACP").is_ok() {
            return Ok("ACPI (S5 soft-off)".into());
        }
        return Err("no ACPI FADT in /sys/firmware/acpi/tables: power-off may only halt".into());
    }
    if fs::metadata("/sys/firmware/devicetree/base/psci").is_ok() || fs::metadata("/sys/firmware/acpi").is_ok() {
        return Ok("PSCI/ACPI".into());
    }
    Err("no PSCI or ACPI found: power-off may only halt".into())
}

impl Routes {
    pub fn probe() -> Self {
        let (sysrq, sysrq_error) = match OpenOptions::new().write(true).open("/proc/sysrq-trigger") {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let lockdown = fs::read_to_string("/sys/kernel/security/lockdown").ok().map(|s| s.trim().to_string());
        Self { sysrq, sysrq_error, cap_sys_boot: cap_effective(CAP_SYS_BOOT), backend: backend(), lockdown }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_runs_unprivileged() {
        let r = Routes::probe();
        assert!(r.sysrq.is_some() || r.sysrq_error.is_some());
    }
}
