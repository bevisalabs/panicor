//! The Events section (docs/control-concept.md §6): what panicord did, from its journal —
//! armings, triggers (also the would-be triggers of a dry run), failed armings, refusals,
//! disarms. Read-only; nothing is stored besides the journal.

use super::facts::Env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Armed,
    ArmedDryRun,
    /// A trigger while protecting for real (the machine powered off).
    Trigger,
    /// A trigger in a dry run: only logged.
    WouldTrigger,
    ArmingFailed,
    Refused,
    Disarmed,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Armed => "armed",
            Kind::ArmedDryRun => "armed (dry run)",
            Kind::Trigger => "TRIGGER",
            Kind::WouldTrigger => "would trigger (dry run)",
            Kind::ArmingFailed => "arming failed",
            Kind::Refused => "refused",
            Kind::Disarmed => "disarmed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// As journalctl prints it (`-o short-iso`), e.g. 2026-11-30T19:52:31+01:00.
    pub time: String,
    /// Seconds since the epoch (`-o short-unix` parsing), for the dry-run time.
    pub unix: Option<f64>,
    pub kind: Kind,
    pub text: String,
}

/// Classify panicord's journal lines (`journalctl -o short-unix -u panicord`): "TIME HOST
/// panicord[PID]: MESSAGE". A trigger counts as a would-be trigger when the last arming before
/// it was a dry run.
pub fn parse(journal: &str) -> Vec<Event> {
    let mut v = Vec::new();
    let mut dry = false;
    for l in journal.lines() {
        let Some((head, msg)) = l.split_once("]: ") else { continue };
        if !head.contains("panicord[") {
            continue;
        }
        let ts = head.split_whitespace().next().unwrap_or("");
        let unix = ts.parse::<f64>().ok();
        let msg = msg.trim();
        let kind = if msg.starts_with("ARMED (dry run") {
            dry = true;
            Kind::ArmedDryRun
        } else if msg.starts_with("ARMED") {
            dry = false;
            Kind::Armed
        } else if let Some(r) = msg.strip_prefix("TRIGGER: ") {
            let k = if dry { Kind::WouldTrigger } else { Kind::Trigger };
            v.push(Event { time: iso(unix, ts), unix, kind: k, text: r.to_string() });
            continue;
        } else if msg.starts_with("arming failed") {
            Kind::ArmingFailed
        } else if msg.contains("refus") && !msg.contains("logind") && !msg.contains("control socket") {
            Kind::Refused
        } else if msg.contains("disarmed") {
            Kind::Disarmed
        } else {
            continue;
        };
        v.push(Event { time: iso(unix, ts), unix, kind, text: msg.to_string() });
    }
    v
}

/// "2026-11-30 19:52:31" (UTC) from the journal's unix time, or the raw field.
fn iso(unix: Option<f64>, raw: &str) -> String {
    let Some(t) = unix else { return raw.to_string() };
    let secs = t as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// panicord's events of this and earlier boots (the newest last), at most `n` journal lines.
pub fn read(env: &Env, n: usize) -> Vec<Event> {
    if !env.live {
        return env.read("/var/log/panicord.journal").map(|j| parse(&j)).unwrap_or_default();
    }
    let n = n.to_string();
    env.cmd(&["journalctl", "-u", "panicord", "--no-pager", "-o", "short-unix", "-n", &n]).map(|j| parse(&j)).unwrap_or_default()
}

/// The current dry run: since when it is armed (seconds) and how many would-be triggers it had,
/// if the last arming was a dry run.
pub fn dry_run_status(events: &[Event], now: f64) -> Option<(u64, usize)> {
    let start = events.iter().rposition(|e| matches!(e.kind, Kind::Armed | Kind::ArmedDryRun))?;
    if events[start].kind != Kind::ArmedDryRun {
        return None;
    }
    // the dry run counts from its first arming in a row of dry-run armings
    let first = events[..=start].iter().rposition(|e| e.kind == Kind::Armed).map_or(0, |i| i + 1);
    let since = events[first..=start].iter().find(|e| e.kind == Kind::ArmedDryRun)?.unix?;
    let would = events[first..].iter().filter(|e| e.kind == Kind::WouldTrigger).count();
    Some(((now - since).max(0.0) as u64, would))
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: &str = "\
1796060000.100000 host panicord[10]: DRY RUN: the trigger will only be logged
1796060000.200000 host panicord[10]: ARMED (dry run: trigger only logs)
1796060100.000000 host panicord[10]: TRIGGER: motion threshold exceeded
1796060100.100000 host panicord[10]: DRY RUN: would power off now (motion threshold exceeded)
1796060200.000000 host panicord[11]: ARMED (dry run: trigger only logs)
1796060300.000000 host systemd[1]: Started panicord.
1796060400.000000 host panicord[12]: stop requested: disarmed
1796060500.000000 host panicord[13]: arming failed: link: no such device: triggering
1796060600.000000 host panicord[14]: ARMED
1796060700.000000 host panicord[14]: TRIGGER: power button pressed while armed
";

    #[test]
    fn the_journal_becomes_events() {
        let e = parse(J);
        let kinds: Vec<Kind> = e.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [Kind::ArmedDryRun, Kind::WouldTrigger, Kind::ArmedDryRun, Kind::Disarmed, Kind::ArmingFailed, Kind::Armed, Kind::Trigger]
        );
        assert_eq!(e[1].text, "motion threshold exceeded");
        assert_eq!(e[6].text, "power button pressed while armed");
        assert_eq!(e[0].time, "2026-11-30 17:33:20 UTC");
    }

    #[test]
    fn the_dry_run_counts_its_time_and_would_be_triggers() {
        let e = parse(J);
        // up to the second dry-run arming: running since the first one, one would-be trigger
        let upto = &e[..3];
        assert_eq!(dry_run_status(upto, 1796060500.2), Some((500, 1)));
        // after arming for real: no dry run
        assert_eq!(dry_run_status(&e, 1796060800.0), None);
    }
}
