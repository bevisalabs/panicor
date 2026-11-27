//! systemd-logind "block" inhibitor locks: suspend (optional) and shutdown (while armed).
//!
//! The lock is held by a `systemd-inhibit ... sleep infinity` child, which dies with the
//! daemon (PR_SET_PDEATHSIG), so the lock can never outlive the armed state.
//! Note: privileged users can still override block inhibitors (e.g. `systemctl suspend -i`).

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

pub struct Inhibitor {
    child: Child,
}

impl Inhibitor {
    /// Suspend, lid and suspend keys.
    pub fn acquire() -> io::Result<Self> {
        Self::acquire_for(
            "sleep:handle-suspend-key:handle-hibernate-key:handle-lid-switch",
            "panicor is armed: suspend would trigger a power off on resume",
            "suspend is blocked while armed (logind inhibitor)",
        )
    }

    /// Reboot and power-off through logind (PLAN.md C21): refused with a pointer to
    /// panicorctl; `power_key`: logind leaves the power button to panicord.
    pub fn acquire_shutdown(power_key: bool) -> io::Result<Self> {
        let what = if power_key { "shutdown:handle-power-key:handle-reboot-key" } else { "shutdown:handle-reboot-key" };
        Self::acquire_for(
            what,
            "panicor is armed: use panicorctl reboot or panicorctl poweroff",
            "reboot and power-off are blocked while armed (logind inhibitor, use panicorctl)",
        )
    }

    fn acquire_for(what: &str, why: &str, ok: &str) -> io::Result<Self> {
        let mut cmd = Command::new("systemd-inhibit");
        cmd.args([&format!("--what={what}"), "--who=panicor", &format!("--why={why}"), "--mode=block", "sleep", "infinity"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
        // SAFETY: prctl is async-signal-safe and only affects the child.
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        // Give it a moment to fail fast (e.g. no logind).
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!("systemd-inhibit exited: {status}")));
        }
        crate::log::info(ok);
        Ok(Self { child })
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
