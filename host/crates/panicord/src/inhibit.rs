//! Optional suspend blocking via a systemd-logind "block" inhibitor lock.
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
    pub fn acquire() -> io::Result<Self> {
        let mut cmd = Command::new("systemd-inhibit");
        cmd.args([
            "--what=sleep:handle-suspend-key:handle-hibernate-key:handle-lid-switch",
            "--who=panicor",
            "--why=panicor is armed: suspend would trigger a power off on resume",
            "--mode=block",
            "sleep",
            "infinity",
        ])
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
        crate::log::info("suspend is blocked while armed (logind inhibitor)");
        Ok(Self { child })
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
