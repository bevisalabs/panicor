//! Arming and disarming on purpose: `panicorctl arm`, `panicorctl disarm` and the same steps in
//! the application. Disarming is a stop of panicord.service (a clean disarm, daemon.rs); what
//! this adds is a check that it really happened, and a plain statement of what it means.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

const UNIT: &str = "panicord";
/// Handshake, attestation and baseline take about 2 s.
const ARM_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(250);

/// What arming and disarming need from the system (tests: a fake).
pub trait System {
    /// `systemctl ARGS`: success, and what it printed.
    fn systemctl(&mut self, args: &[&str]) -> (bool, String);
    /// The answer of panicord's control socket to "status", None: nobody answers.
    fn daemon(&mut self) -> Option<String>;
    /// A line for the journal.
    fn journal(&mut self, line: &str);
    /// Why panicord did not arm, from its journal.
    fn last_failure(&mut self) -> Option<String>;
    fn sleep(&mut self, d: Duration);
}

/// How long a disarm or an arming is meant to last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lasting {
    /// Until the next reboot: whether panicor arms at boot is left as it is.
    UntilReboot,
    /// Also after a reboot.
    Permanent,
}

fn state(s: &mut dyn System) -> String {
    s.systemctl(&["is-active", UNIT]).1
}

fn running(state: &str) -> bool {
    !matches!(state, "" | "inactive" | "failed" | "unknown")
}

fn arms_at_boot(s: &mut dyn System) -> bool {
    s.systemctl(&["is-enabled", UNIT]).1 == "enabled"
}

/// Disarm and say until when. `who` goes to the journal; `red_mode`: a boot without the dongle
/// triggers.
pub fn disarm(s: &mut dyn System, lasting: Lasting, who: &str, red_mode: bool) -> Result<String, String> {
    let before = state(s);
    let was_running = running(&before);
    if was_running {
        let until = if lasting == Lasting::Permanent { "permanently" } else { "until the next reboot" };
        s.journal(&format!("disarming requested by {who} ({until})"));
    }
    let args: &[&str] = match lasting {
        Lasting::UntilReboot => &["stop", UNIT],
        Lasting::Permanent => &["disable", "--now", UNIT],
    };
    let (ok, text) = s.systemctl(args);
    // believed only when nothing runs any more: "disarmed" must never be said of an armed machine
    if running(&state(s)) || s.daemon().is_some_and(|d| d == "armed") {
        return Err(format!("NOT disarmed: panicord still runs{}", reason(&text)));
    }
    if !ok {
        return Err(format!("DISARMED now, but systemctl {} failed{}", args[0], reason(&text)));
    }
    let now = if was_running { "DISARMED" } else { "DISARMED already" };
    // a dry run ends with its first alarm; whoever disarms should hear of it
    let ended = if before == "failed" { "\nNote: panicor had ended by itself before, after an alarm in dry run or an error: journalctl -u panicord" } else { "" };
    Ok(if arms_at_boot(s) {
        let red = if red_mode { "\nRed mode is on: a boot without the dongle plugged in powers the machine off." } else { "" };
        format!("{now} until the next reboot: this machine is not protected, you can move it.\nIt arms again at the next boot, or now with: sudo panicorctl arm{red}{ended}")
    } else {
        format!("{now}, also after a reboot: this machine is not protected, you can move it.\nArm it again, now and after every boot, with: sudo panicorctl arm --permanent{ended}")
    })
}

/// Arm and wait until the machine is really protected.
pub fn arm(s: &mut dyn System, lasting: Lasting, who: &str, dry_run: bool) -> Result<String, String> {
    let armed_before = s.daemon().is_some_and(|d| d == "armed");
    if !armed_before {
        s.journal(&format!("arming requested by {who}"));
    }
    let args: &[&str] = match lasting {
        Lasting::UntilReboot => &["start", UNIT],
        Lasting::Permanent => &["enable", "--now", UNIT],
    };
    let (ok, text) = s.systemctl(args);
    if !ok {
        return Err(format!("systemctl {} failed{}", args[0], reason(&text)));
    }
    let mut waited = Duration::ZERO;
    while !s.daemon().is_some_and(|d| d == "armed") {
        let gone = !running(&state(s));
        if gone || waited >= ARM_WAIT {
            let why = s.last_failure().map(|f| format!("\nLast message: {f}")).unwrap_or_default();
            let next = if gone { "panicord has ended." } else { "panicord keeps trying, for example until the dongle is plugged in." };
            return Err(format!("NOT armed: this machine is not protected. {next}{why}\nDetails: journalctl -u panicord"));
        }
        s.sleep(POLL);
        waited += POLL;
    }
    let now = if armed_before { "ARMED already" } else { "ARMED" };
    let what = if dry_run { "dry run: alarms are only logged, this machine is NOT protected" } else { "this machine is protected" };
    let boot = if arms_at_boot(s) {
        "It arms again after every boot."
    } else {
        "It does not arm by itself after a reboot; for that: sudo panicorctl arm --permanent"
    };
    Ok(format!("{now}: {what}.\n{boot}"))
}

fn reason(text: &str) -> String {
    if text.is_empty() { String::new() } else { format!(": {text}") }
}

/// Who asks: the user behind sudo, otherwise root.
pub fn who() -> String {
    let u = std::env::var("SUDO_USER").unwrap_or_default();
    let u: String = u.chars().filter(|c| c.is_ascii_graphic()).take(32).collect();
    if u.is_empty() || u == "root" { "root".into() } else { format!("{u} (sudo)") }
}

/// The running system. `state_dir`: where panicord's control socket is.
pub struct Live {
    pub state_dir: std::path::PathBuf,
}

impl System for Live {
    fn systemctl(&mut self, args: &[&str]) -> (bool, String) {
        match Command::new("systemctl").args(args).stdin(Stdio::null()).output() {
            Ok(o) => {
                let text = if o.stdout.is_empty() { &o.stderr } else { &o.stdout };
                (o.status.success(), String::from_utf8_lossy(text).trim().to_string())
            }
            Err(e) => (false, e.to_string()),
        }
    }

    fn daemon(&mut self) -> Option<String> {
        panicord::ctl::request(&self.state_dir, "status")
    }

    fn journal(&mut self, line: &str) {
        let c = Command::new("systemd-cat").args(["-t", "panicorctl", "-p", "notice"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        // only a note: a system without it still arms and disarms
        if let Ok(mut c) = c {
            if let Some(mut i) = c.stdin.take() {
                let _ = writeln!(i, "{line}");
            }
            let _ = c.wait();
        }
    }

    fn last_failure(&mut self) -> Option<String> {
        let o = Command::new("journalctl").args(["-u", UNIT, "-o", "cat", "--no-pager", "--since", "-1min", "-g", "arming failed|configuration|triggered:", "-n", "1"]).output().ok()?;
        String::from_utf8_lossy(&o.stdout).lines().last().map(str::to_string).filter(|l| !l.is_empty() && !l.starts_with("-- "))
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// systemd and panicord, as far as arming needs them.
    #[derive(Default)]
    struct Fake {
        active: bool,
        /// Ended by itself (systemd: "failed").
        failed: bool,
        enabled: bool,
        armed: bool,
        /// Polls until a started panicord is armed; None: never.
        arms_after: Option<u32>,
        /// panicord ends instead of arming.
        dies: bool,
        /// A stop has no effect.
        stuck: bool,
        log: Vec<String>,
        calls: Vec<String>,
        slept: Duration,
    }

    impl System for Fake {
        fn systemctl(&mut self, a: &[&str]) -> (bool, String) {
            let word = |b: bool, y: &str, n: &str| (b, if b { y } else { n }.to_string());
            match a[0] {
                "is-active" => return word(self.active, "active", if self.failed { "failed" } else { "inactive" }),
                "is-enabled" => return word(self.enabled, "enabled", "disabled"),
                _ => {}
            }
            self.calls.push(a.join(" "));
            match a[0] {
                "disable" => self.enabled = false,
                "enable" => self.enabled = true,
                _ => {}
            }
            match a[0] {
                "stop" | "disable" if !self.stuck => (self.active, self.armed) = (false, false),
                "start" | "enable" if !self.active => self.active = !self.dies,
                _ => {}
            }
            (!self.stuck, if self.stuck { "timed out".into() } else { String::new() })
        }
        fn daemon(&mut self) -> Option<String> {
            if let (true, false, Some(n)) = (self.active, self.armed, self.arms_after) {
                self.armed = n == 0;
                self.arms_after = Some(n.saturating_sub(1));
            }
            self.active.then(|| if self.armed { "armed" } else { "disarmed" }.into())
        }
        fn journal(&mut self, l: &str) {
            self.log.push(l.into());
        }
        fn last_failure(&mut self) -> Option<String> {
            Some("arming failed: no dongle".into())
        }
        fn sleep(&mut self, d: Duration) {
            self.slept += d;
        }
    }

    fn armed(enabled: bool) -> Fake {
        Fake { active: true, armed: true, enabled, ..Default::default() }
    }

    #[test]
    fn disarm_until_the_next_reboot_keeps_arming_at_boot() {
        let mut f = armed(true);
        let m = disarm(&mut f, Lasting::UntilReboot, "anna (sudo)", false).unwrap();
        assert!(m.starts_with("DISARMED until the next reboot") && m.contains("sudo panicorctl arm"), "{m}");
        assert_eq!((f.active, f.enabled), (false, true));
        assert_eq!(f.calls, ["stop panicord"]);
        assert_eq!(f.log, ["disarming requested by anna (sudo) (until the next reboot)"]);
        // again: nothing to do, and it says so
        assert!(disarm(&mut f, Lasting::UntilReboot, "root", false).unwrap().starts_with("DISARMED already"));
        assert_eq!(f.log.len(), 1);
    }

    #[test]
    fn disarm_never_promises_a_reboot_arms_when_it_does_not() {
        for (f, lasting) in [(armed(true), Lasting::Permanent), (armed(false), Lasting::UntilReboot)] {
            let mut f = f;
            let m = disarm(&mut f, lasting, "root", true).unwrap();
            assert!(m.contains("also after a reboot") && m.contains("arm --permanent") && !m.contains("Red mode"), "{m}");
            assert!(!f.enabled && !f.active);
        }
    }

    #[test]
    fn disarm_tells_when_panicor_had_ended_by_itself() {
        let m = disarm(&mut Fake { failed: true, enabled: true, ..Default::default() }, Lasting::UntilReboot, "root", false).unwrap();
        assert!(m.starts_with("DISARMED already") && m.contains("ended by itself"), "{m}");
        assert!(!disarm(&mut armed(true), Lasting::UntilReboot, "root", false).unwrap().contains("by itself"));
    }

    #[test]
    fn disarm_warns_of_red_mode_at_the_next_boot() {
        assert!(disarm(&mut armed(true), Lasting::UntilReboot, "root", true).unwrap().contains("Red mode is on"));
    }

    #[test]
    fn a_disarm_that_did_not_work_is_an_error() {
        let mut f = Fake { stuck: true, ..armed(true) };
        let e = disarm(&mut f, Lasting::UntilReboot, "root", false).unwrap_err();
        assert!(e.starts_with("NOT disarmed") && e.contains("timed out"), "{e}");
    }

    #[test]
    fn arm_waits_until_the_machine_is_protected() {
        let mut f = Fake { enabled: true, arms_after: Some(6), ..Default::default() };
        let m = arm(&mut f, Lasting::UntilReboot, "root", false).unwrap();
        assert!(m.starts_with("ARMED: this machine is protected") && m.contains("after every boot"), "{m}");
        assert!(f.slept > Duration::from_secs(1) && f.calls == ["start panicord"]);
        assert!(arm(&mut f, Lasting::UntilReboot, "root", false).unwrap().starts_with("ARMED already"));
    }

    #[test]
    fn arm_says_dry_run_and_what_happens_at_boot() {
        let mut f = Fake { arms_after: Some(0), ..Default::default() };
        let m = arm(&mut f, Lasting::UntilReboot, "root", true).unwrap();
        assert!(m.contains("NOT protected") && m.contains("does not arm by itself"), "{m}");
        let m = arm(&mut f, Lasting::Permanent, "root", true).unwrap();
        assert!(f.enabled && m.contains("after every boot"), "{m}");
    }

    #[test]
    fn arming_that_fails_is_an_error_with_the_reason() {
        let e = arm(&mut Fake::default(), Lasting::UntilReboot, "root", false).unwrap_err();
        assert!(e.starts_with("NOT armed") && e.contains("keeps trying") && e.contains("no dongle"), "{e}");
        let mut f = Fake { dies: true, ..Default::default() };
        let e = arm(&mut f, Lasting::UntilReboot, "root", false).unwrap_err();
        assert!(e.contains("panicord has ended") && f.slept == Duration::ZERO, "{e}");
    }
}
