//! Tells an operator's stop apart from a system shutdown.
//!
//! systemd stops every service with the same SIGTERM when the system reboots, powers off,
//! halts, kexecs or soft-reboots, and several of those need no root: Ctrl-Alt-Del on a text
//! console, the logind reboot key, "Restart" in a greeter. A reboot keeps the RAM powered, so
//! while armed such a stop must fire the trigger instead of disarming.
//!
//! PID 1 reports the system state `stopping` exactly when `shutdown.target` is active or has a
//! queued job, which holds for the whole time it stops services on the way down.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Answers "is the system shutting down?" when a stop signal arrives while armed:
/// `Ok(true)` yes, `Ok(false)` no, `Err` unknown.
pub type Probe = Box<dyn Fn() -> io::Result<bool> + Send>;

/// Well below the unit's `TimeoutStopSec`, after which systemd would SIGKILL the daemon.
const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// Ask systemd (PID 1) whether a shutdown or reboot is in progress.
///
/// The query runs right after our SIGTERM. With `KillMode=control-group` systemd sends that
/// SIGTERM to every process of the unit and rescans for new ones meanwhile, so the query itself
/// can be killed (no output). The unit uses `KillMode=mixed`; in addition a query that died from
/// a signal or answered nothing is repeated until `QUERY_TIMEOUT`. Still unknown: Err.
pub fn systemd() -> io::Result<bool> {
    // sd_booted(): without systemd as init there is no systemd shutdown to detect.
    if !Path::new("/run/systemd/system").is_dir() {
        return Ok(false);
    }
    let deadline = Instant::now() + QUERY_TIMEOUT;
    let mut last = io::Error::other("no answer");
    while Instant::now() < deadline {
        match query(deadline) {
            Ok(Answer::State(s)) => return parse_state(&s),
            Ok(Answer::Killed) => last = io::Error::other("systemctl is-system-running was killed by a signal"),
            Err(e) => return Err(e),
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err(last)
}

enum Answer {
    State(String),
    /// Ended by a signal or without output: ask again.
    Killed,
}

fn query(deadline: Instant) -> io::Result<Answer> {
    use std::os::unix::process::ExitStatusExt;
    let mut child = Command::new("systemctl")
        .arg("is-system-running")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::TimedOut, "systemctl is-system-running timed out"));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(e);
            }
        }
    };
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        s.read_to_string(&mut out)?;
    }
    let out = out.trim();
    if status.signal().is_some() || out.is_empty() {
        return Ok(Answer::Killed);
    }
    Ok(Answer::State(out.to_string()))
}

/// `systemctl is-system-running` output to "shutting down?". Anything unexpected is unknown.
fn parse_state(state: &str) -> io::Result<bool> {
    match state {
        "stopping" => Ok(true),
        "initializing" | "starting" | "running" | "degraded" | "maintenance" => Ok(false),
        other => Err(io::Error::other(format!("systemd reports system state {other:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stopping_is_a_shutdown() {
        assert!(parse_state("stopping").unwrap());
        for s in ["initializing", "starting", "running", "degraded", "maintenance"] {
            assert!(!parse_state(s).unwrap(), "{s}");
        }
    }

    #[test]
    fn unknown_states_are_errors() {
        for s in ["offline", "unknown", "", "Stopping"] {
            assert!(parse_state(s).is_err(), "{s:?}");
        }
    }
}
