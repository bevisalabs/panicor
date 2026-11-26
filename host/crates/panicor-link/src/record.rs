//! The host's record of an enrolled device (PLAN.md C14): pinned epoch and the last accepted
//! counters. `<record_dir>/<id16>.rec`, written by `panicor-provision` (enrol, reconfirm) and
//! by `panicord` after every accepted session; history in `<id16>.log`.
//!
//! The record is what makes a reset visible: a device that lost its epoch key no longer
//! matches `epoch`, and a device used elsewhere no longer matches the counters.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use panicor_proto::app::{state_flag, DeviceCounters};

use crate::ids::short_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub identity: [u8; 32],
    pub epoch: [u8; 32],
    pub boot_count: u32,
    pub session_count: u32,
    pub tamper_count: u32,
    /// The admin accepted the eFuse tamper marker of this die (`--accept-tampered`).
    pub tamper_marker_accepted: bool,
    /// Enrolments of this identity on this host: 1 + the number of resets that were followed
    /// by a re-enrolment.
    pub enrol_count: u32,
}

/// Why a reported device state is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Rollback,
    BootJump { last: u32, now: u32 },
    UnknownSession { expected: u32, now: u32 },
    Tampered { accepted: u32, now: u32 },
    TamperMarker,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rollback => f.write_str("device counters went backwards (rollback or a different state)"),
            Self::BootJump { last, now } => write!(
                f,
                "device was powered up outside this host (boot count {now}, last seen {last}); \
                 check it, then `panicor-provision reconfirm`"
            ),
            Self::UnknownSession { expected, now } => write!(
                f,
                "device had a session this host does not know (session {now}, expected {expected}); \
                 check it, then `panicor-provision reconfirm`"
            ),
            Self::Tampered { accepted, now } => {
                write!(f, "device reports tamper events (count {now}, accepted {accepted}); do not trust it")
            }
            Self::TamperMarker => f.write_str(
                "device carries the eFuse tamper marker and it was not accepted at enrolment; do not trust it",
            ),
        }
    }
}

impl Record {
    pub fn path(dir: &Path, identity: &[u8; 32]) -> PathBuf {
        dir.join(format!("{}.rec", short_id(identity)))
    }

    fn log_path(dir: &Path, identity: &[u8; 32]) -> PathBuf {
        dir.join(format!("{}.log", short_id(identity)))
    }

    pub fn load(dir: &Path, identity: &[u8; 32]) -> Result<Self, String> {
        let p = Self::path(dir, identity);
        let text = fs::read_to_string(&p).map_err(|e| {
            format!("{}: {e} (enrol the device with `panicor-provision enroll`)", p.display())
        })?;
        let r = Self::parse(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        if &r.identity != identity {
            return Err(format!("{}: record is for another identity", p.display()));
        }
        Ok(r)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut r = Self {
            identity: [0; 32],
            epoch: [0; 32],
            boot_count: 0,
            session_count: 0,
            tamper_count: 0,
            tamper_marker_accepted: false,
            enrol_count: 0,
        };
        let mut seen = 0u8;
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (k, v) = line.split_once('=').ok_or("expected key = value")?;
            let (k, v) = (k.trim(), v.trim());
            let num = || v.parse::<u32>().map_err(|_| format!("{k}: not a number"));
            let hex = || crate::parse_fingerprint(v).ok_or(format!("{k}: expected 64 hex digits"));
            match k {
                "identity" => r.identity = hex()?,
                "epoch" => r.epoch = hex()?,
                "boot_count" => r.boot_count = num()?,
                "session_count" => r.session_count = num()?,
                "tamper_count" => r.tamper_count = num()?,
                "enrol_count" => r.enrol_count = num()?,
                "tamper_marker_accepted" => r.tamper_marker_accepted = v == "true",
                other => return Err(format!("unknown key {other}")),
            }
            seen |= match k {
                "identity" => 1,
                "epoch" => 2,
                _ => 0,
            };
        }
        if seen != 3 {
            return Err("identity and epoch are required".into());
        }
        Ok(r)
    }

    /// Write atomically (temporary file + rename), readable by root only.
    pub fn store(&self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = Self::path(dir, &self.identity);
        let tmp = path.with_extension("rec.tmp");
        let text = format!(
            "# panicor device record: written by panicor-provision and panicord, do not edit\n\
             identity = {}\nepoch = {}\nboot_count = {}\nsession_count = {}\ntamper_count = {}\n\
             tamper_marker_accepted = {}\nenrol_count = {}\n",
            panicor_proto::to_hex(&self.identity),
            panicor_proto::to_hex(&self.epoch),
            self.boot_count,
            self.session_count,
            self.tamper_count,
            self.tamper_marker_accepted,
            self.enrol_count,
        );
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Append a line to the device's history.
    pub fn log(&self, dir: &Path, event: &str) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut f) = OpenOptions::new().append(true).create(true).mode(0o600).open(Self::log_path(dir, &self.identity)) {
            let _ = writeln!(f, "{secs} enrol={} epoch={} {event}", self.enrol_count, short_id(&self.epoch));
        }
    }

    /// Check a reported state against this record. The device counts power-ups and sessions
    /// since COMMIT; this host expects to have seen every session, and at most one power-up
    /// since the last one (unplug/replug, host reboot).
    pub fn check(&self, s: &DeviceCounters) -> Result<(), Refusal> {
        if s.flags & state_flag::TAMPER_MARKER != 0 && !self.tamper_marker_accepted {
            return Err(Refusal::TamperMarker);
        }
        if s.tamper_count != self.tamper_count {
            return Err(Refusal::Tampered { accepted: self.tamper_count, now: s.tamper_count });
        }
        if s.boot_count < self.boot_count || s.session_count <= self.session_count {
            return Err(Refusal::Rollback);
        }
        if s.boot_count > self.boot_count + 1 {
            return Err(Refusal::BootJump { last: self.boot_count, now: s.boot_count });
        }
        if s.session_count != self.session_count + 1 {
            return Err(Refusal::UnknownSession { expected: self.session_count + 1, now: s.session_count });
        }
        Ok(())
    }

    /// Take over the counters of an accepted state.
    pub fn accept(&mut self, s: &DeviceCounters) {
        self.boot_count = s.boot_count;
        self.session_count = s.session_count;
        self.tamper_count = s.tamper_count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> Record {
        Record {
            identity: [1; 32],
            epoch: [2; 32],
            boot_count: 3,
            session_count: 10,
            tamper_count: 0,
            tamper_marker_accepted: false,
            enrol_count: 1,
        }
    }

    fn st(boot: u32, session: u32, tamper: u32, flags: u16) -> DeviceCounters {
        DeviceCounters { boot_count: boot, session_count: session, tamper_count: tamper, flags }
    }

    #[test]
    fn counter_rules() {
        let r = rec();
        assert_eq!(r.check(&st(3, 11, 0, 0)), Ok(()), "same power-up, next session");
        assert_eq!(r.check(&st(4, 11, 0, 0)), Ok(()), "replugged once");
        assert_eq!(r.check(&st(5, 11, 0, 0)), Err(Refusal::BootJump { last: 3, now: 5 }));
        assert_eq!(r.check(&st(3, 12, 0, 0)), Err(Refusal::UnknownSession { expected: 11, now: 12 }));
        assert_eq!(r.check(&st(2, 11, 0, 0)), Err(Refusal::Rollback));
        assert_eq!(r.check(&st(3, 10, 0, 0)), Err(Refusal::Rollback));
        assert_eq!(r.check(&st(3, 11, 1, 0)), Err(Refusal::Tampered { accepted: 0, now: 1 }));
        assert_eq!(r.check(&st(3, 11, 0, state_flag::TAMPER_MARKER)), Err(Refusal::TamperMarker));
        let ok = Record { tamper_marker_accepted: true, ..rec() };
        assert_eq!(ok.check(&st(3, 11, 0, state_flag::TAMPER_MARKER)), Ok(()));
    }

    #[test]
    fn store_and_load() {
        let dir = std::env::temp_dir().join(format!("panicor-record-{}", std::process::id()));
        let r = rec();
        r.store(&dir).unwrap();
        assert_eq!(Record::load(&dir, &r.identity).unwrap(), r);
        assert!(Record::load(&dir, &[9; 32]).is_err());
        r.log(&dir, "test");
        fs::remove_dir_all(&dir).unwrap();
    }
}
