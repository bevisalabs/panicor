//! The host's record of an enrolled device (PLAN.md C14, C17): pinned epoch, last accepted
//! counters, session chain and the nonces of sessions this host started but has not yet
//! recorded as accepted. `<record_dir>/<id16>.rec`, written by `panicor-provision` (enrol,
//! reconfirm) and by `panicord`; history in `<id16>.log`.
//!
//! What it catches, without trusting the record to be complete after a crash:
//! - a reset of the device (new epoch key: refused in the TLS handshake);
//! - a session this host did not start (e.g. with a copied host key): the device folds every
//!   session's nonce into its chain, `chain = SHA-256(chain ‖ nonce ‖ boot_count)`, and only
//!   nonces this host wrote durably *before* connecting can explain the reported chain;
//! - a power-up elsewhere: the boot count may rise by at most 1 from one session to the next,
//!   checked along the chain, so also across sessions whose record write was lost.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use panicor_proto::app::{state_flag, DeviceCounters, Status, RECENT_BOOTS};

use crate::ids::short_id;

/// Unconfirmed own attempts the record keeps (and the device's recent boot list covers).
pub const MAX_PENDING: usize = RECENT_BOOTS;

/// Record writes one at a time (a bounded write may still be running in the background).
static STORE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub identity: [u8; 32],
    pub epoch: [u8; 32],
    pub boot_count: u32,
    pub session_count: u32,
    pub tamper_count: u32,
    /// The admin accepted the eFuse tamper marker of this die (`--accept-tampered`).
    pub tamper_marker_accepted: bool,
    /// Enrolments of this identity on this host: 1 + the number of re-enrolments after a reset.
    pub enrol_count: u32,
    /// Device session chain after the last accepted session.
    pub chain: [u8; 32],
    /// Nonces of sessions started since then, oldest first (written before each HELLO).
    pub pending: Vec<[u8; 16]>,
    /// The bootloader version this host installed last (0: none); never installs an older one.
    pub bootloader_version: u32,
    /// The firmware build number this host installed last (PLAN.md C44, 0: none); never installs
    /// an older one.
    pub firmware_build: u32,
    /// The IK public key (65 bytes) the device was enrolled with (for audits; the ESP32-C5
    /// reads its own back). None in records from before.
    pub ik_public: Option<Vec<u8>>,
    /// The dongle's USB path at enrolment (`usbpath::UsbPath::pinned`, PLAN.md C34 #8), and
    /// the epoch key challenge round trip then, ms. None: pinned at the next arming.
    pub usb_path: Option<String>,
    pub rtt_ms: Option<u32>,
    /// The random label written into the motion sensor's user record (PLAN.md C34 #3).
    pub sensor_label: Option<[u8; 16]>,
    /// The device answered an attestation once (PLAN.md C46): from then on it must always
    /// (a device without ESP-TEE answers "unsupported"; going back to that is refused).
    pub attests: bool,
    /// Expected firmware digests (attestation): pinned from the first good attestation after
    /// enrolment, replaced by this host's own updates.
    pub attest: crate::attest::Expected,
}

/// How many device power-ups between two accepted sessions are accepted (PLAN.md C47).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerUps {
    /// At most one per session gap (a plug-in or a start of the machine); more means the
    /// dongle was powered up elsewhere: refused.
    #[default]
    One,
    /// Any number (the boot count must still never fall). Switches off the detection of a
    /// dongle powered up elsewhere; the session chain, tamper and rollback checks stay.
    Any,
}

/// An accepted device state: the chain after this session, and the power-ups `PowerUps::Any`
/// let through (the last accepted boot count and the reported one), if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub chain: [u8; 32],
    pub tolerated: Option<(u32, u32)>,
}

/// Why a reported device state is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Rollback,
    BootJump { last: u32, now: u32 },
    ForeignSession { sessions: u32 },
    Tampered { accepted: u32, now: u32 },
    TamperMarker,
    TooManyAttempts,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rollback => f.write_str("device counters went backwards (rollback or a different state)"),
            Self::BootJump { last, now } => write!(
                f,
                "device was powered up outside this host (boot count {now} after {last}); \
                 check it, then `panicor-provision reconfirm`"
            ),
            Self::ForeignSession { sessions } => write!(
                f,
                "device had a session this host did not start ({sessions} unexplained since the last \
                 accepted one; a copied host key?); check it, then `panicor-provision reconfirm`"
            ),
            Self::Tampered { accepted, now } => {
                write!(f, "device reports tamper events (count {now}, accepted {accepted}); do not trust it")
            }
            Self::TamperMarker => f.write_str(
                "device carries the eFuse tamper marker and it was not accepted at enrolment; do not trust it",
            ),
            Self::TooManyAttempts => write!(
                f,
                "{MAX_PENDING} connection attempts without an accepted session; check the device, then \
                 `panicor-provision reconfirm`"
            ),
        }
    }
}

/// One step of the device's session chain.
pub fn chain_step(chain: &[u8; 32], nonce: &[u8; 16], boot_count: u32) -> [u8; 32] {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(chain);
    ctx.update(nonce);
    ctx.update(&boot_count.to_le_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.finish().as_ref());
    out
}

/// A new random session nonce.
pub fn new_nonce() -> [u8; 16] {
    let mut n = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut n).expect("system RNG");
    n
}

/// A random label for the sensor's user record (PLAN.md C34 #3), never all zero.
pub fn new_label() -> [u8; 16] {
    loop {
        let l = new_nonce();
        if l != [0; 16] {
            return l;
        }
    }
}

/// The sensor label the device reported against the pinned one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelCheck {
    /// As pinned.
    Match,
    /// Nothing pinned; the sensor took the requested label: pin it.
    PinNew([u8; 16]),
    /// Nothing pinned; the sensor already carried a label (written before): pin that one.
    AdoptExisting([u8; 16]),
    /// Nothing pinned and the sensor reports none (the write failed): try again next time.
    NotWritten,
    /// Another label, or none, than pinned: the sensor was replaced or reprogrammed.
    Mismatch { pinned: [u8; 16], reported: [u8; 16] },
}

pub fn check_label(pinned: Option<[u8; 16]>, requested: [u8; 16], reported: [u8; 16]) -> LabelCheck {
    match pinned {
        Some(p) if p == reported => LabelCheck::Match,
        Some(p) => LabelCheck::Mismatch { pinned: p, reported },
        None if reported == [0; 16] => LabelCheck::NotWritten,
        None if reported == requested => LabelCheck::PinNew(reported),
        None => LabelCheck::AdoptExisting(reported),
    }
}

impl std::fmt::Display for LabelCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Match => f.write_str("sensor label as pinned"),
            Self::PinNew(l) => write!(f, "sensor label {}... written and pinned", panicor_proto::to_hex(&l[..4])),
            Self::AdoptExisting(l) => write!(f, "the sensor already carried label {}: pinned", panicor_proto::to_hex(l)),
            Self::NotWritten => f.write_str("the sensor label could not be written (empty user record): pinned next time"),
            Self::Mismatch { pinned, reported } => write!(
                f,
                "sensor label {} instead of the pinned {}: the motion sensor was replaced or reprogrammed",
                if *reported == [0; 16] { "none".to_string() } else { panicor_proto::to_hex(reported) },
                panicor_proto::to_hex(pinned)
            ),
        }
    }
}

fn hex16(s: &str) -> Option<[u8; 16]> {
    panicor_proto::parse_hex(s)?.try_into().ok()
}

impl Record {
    /// A record for a freshly enrolled device, before its first session.
    pub fn new(identity: [u8; 32], epoch: [u8; 32], enrol_count: u32, tamper_marker_accepted: bool) -> Self {
        Self {
            identity,
            epoch,
            boot_count: 0,
            session_count: 0,
            tamper_count: 0,
            tamper_marker_accepted,
            enrol_count,
            chain: [0; 32],
            pending: vec![],
            bootloader_version: 0,
            firmware_build: 0,
            ik_public: None,
            usb_path: None,
            rtt_ms: None,
            sensor_label: None,
            attests: false,
            attest: crate::attest::Expected::default(),
        }
    }

    pub fn path(dir: &Path, identity: &[u8; 32]) -> PathBuf {
        dir.join(format!("{}.rec", short_id(identity)))
    }

    fn log_path(dir: &Path, identity: &[u8; 32]) -> PathBuf {
        dir.join(format!("{}.log", short_id(identity)))
    }

    pub fn load(dir: &Path, identity: &[u8; 32]) -> Result<Self, String> {
        let p = Self::path(dir, identity);
        let text = fs::read_to_string(&p)
            .map_err(|e| format!("{}: {e} (enrol the device with `panicor-provision enroll`)", p.display()))?;
        let r = Self::parse(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        if &r.identity != identity {
            return Err(format!("{}: record is for another identity", p.display()));
        }
        Ok(r)
    }

    /// Every record in `dir` (`*.rec`), each parsed or with its error.
    pub fn load_all(dir: &Path) -> Result<Vec<Result<Self, String>>, String> {
        let rd = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = vec![];
        for e in rd {
            let p = e.map_err(|e| e.to_string())?.path();
            if p.extension().is_some_and(|x| x == "rec") {
                out.push(fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| Self::parse(&t)).map_err(|e| format!("{}: {e}", p.display())));
            }
        }
        Ok(out)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut r = Self::new([0; 32], [0; 32], 0, false);
        let mut seen = 0u8;
        let mut keys = std::collections::HashSet::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (k, v) = line.split_once('=').ok_or("expected key = value")?;
            let (k, v) = (k.trim(), v.trim());
            if !keys.insert(k) {
                return Err(format!("{k}: given twice"));
            }
            let num = || v.parse::<u32>().map_err(|_| format!("{k}: not a number"));
            let hex = || crate::parse_fingerprint(v).ok_or(format!("{k}: expected 64 hex digits"));
            match k {
                "identity" => r.identity = hex()?,
                "epoch" => r.epoch = hex()?,
                "boot_count" => r.boot_count = num()?,
                "session_count" => r.session_count = num()?,
                "tamper_count" => r.tamper_count = num()?,
                "enrol_count" => r.enrol_count = num()?,
                "bootloader_version" => r.bootloader_version = num()?,
                "firmware_build" => r.firmware_build = num()?,
                "ik_public" => {
                    let b = panicor_proto::parse_hex(v).ok_or("ik_public: bad hex")?;
                    if b.len() != 65 || b[0] != 0x04 {
                        return Err("ik_public: expected a 65-byte uncompressed point".into());
                    }
                    r.ik_public = Some(b);
                }
                "usb_path" => {
                    if v.is_empty() || v.len() > 512 || !v.chars().all(|c| c.is_ascii_graphic()) {
                        return Err("usb_path: printable ASCII without spaces".into());
                    }
                    r.usb_path = Some(v.to_string());
                }
                "rtt_ms" => r.rtt_ms = Some(num()?),
                "sensor_label" => r.sensor_label = Some(hex16(v).ok_or("sensor_label: expected 32 hex digits")?),
                "attests" => {
                    r.attests = match v {
                        "true" => true,
                        "false" => false,
                        _ => return Err("attests: true or false".into()),
                    }
                }
                "attest_bootloader" => r.attest.bootloader = Some(hex()?),
                "attest_tee" => r.attest.tee = Some(hex()?),
                "attest_app" => r.attest.app = Some(hex()?),
                "tamper_marker_accepted" => {
                    r.tamper_marker_accepted = match v {
                        "true" => true,
                        "false" => false,
                        _ => return Err("tamper_marker_accepted: true or false".into()),
                    }
                }
                "chain" => r.chain = hex()?,
                "pending" => {
                    r.pending = v
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| hex16(s).ok_or(format!("pending: bad nonce {s}")))
                        .collect::<Result<_, _>>()?;
                    if r.pending.len() > MAX_PENDING {
                        return Err("pending: too many nonces".into());
                    }
                }
                other => return Err(format!("unknown key {other}")),
            }
            seen |= match k {
                "identity" => 1,
                "epoch" => 2,
                "chain" => 4,
                _ => 0,
            };
        }
        if seen != 7 {
            return Err("identity, epoch and chain are required".into());
        }
        Ok(r)
    }

    fn text(&self) -> String {
        let pending: Vec<String> = self.pending.iter().map(|n| panicor_proto::to_hex(n)).collect();
        format!(
            "# panicor device record: written by panicor-provision and panicord, do not edit\n\
             identity = {}\nepoch = {}\nboot_count = {}\nsession_count = {}\ntamper_count = {}\n\
             tamper_marker_accepted = {}\nenrol_count = {}\nchain = {}\npending = {}\nbootloader_version = {}\nfirmware_build = {}\n{}{}{}{}{}{}",
            panicor_proto::to_hex(&self.identity),
            panicor_proto::to_hex(&self.epoch),
            self.boot_count,
            self.session_count,
            self.tamper_count,
            self.tamper_marker_accepted,
            self.enrol_count,
            panicor_proto::to_hex(&self.chain),
            pending.join(","),
            self.bootloader_version,
            self.firmware_build,
            self.ik_public.as_ref().map(|k| format!("ik_public = {}\n", panicor_proto::to_hex(k))).unwrap_or_default(),
            self.usb_path.as_ref().map(|p| format!("usb_path = {p}\n")).unwrap_or_default(),
            self.rtt_ms.map(|r| format!("rtt_ms = {r}\n")).unwrap_or_default(),
            self.sensor_label.map(|l| format!("sensor_label = {}\n", panicor_proto::to_hex(&l))).unwrap_or_default(),
            if self.attests { "attests = true\n" } else { "" },
            [("attest_bootloader", self.attest.bootloader), ("attest_tee", self.attest.tee), ("attest_app", self.attest.app)]
                .iter()
                .filter_map(|(k, d)| d.map(|d| format!("{k} = {}\n", panicor_proto::to_hex(&d))))
                .collect::<String>(),
        )
    }

    /// Write durably: temporary file, fsync, rename, fsync of the directory (without the last
    /// step a crash can undo the rename, PLAN.md C17).
    pub fn store(&self, dir: &Path) -> Result<(), String> {
        let _one_at_a_time = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = Self::path(dir, &self.identity);
        crate::fsutil::write_atomic(&path, self.text().as_bytes(), 0o600).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// `store` with a time limit: Ok(true) when durable in time, Ok(false) when the write is
    /// still going on in the background after `limit` (a hanging disk must not block arming;
    /// a lost write later only causes a refusal, never an acceptance).
    pub fn store_bounded(&self, dir: &Path, limit: Duration) -> Result<bool, String> {
        let (tx, rx) = mpsc::channel();
        let (rec, dir) = (self.clone(), dir.to_path_buf());
        std::thread::Builder::new()
            .name("panicor-record".into())
            .spawn(move || {
                let _ = tx.send(rec.store(&dir));
            })
            .map_err(|e| e.to_string())?;
        match rx.recv_timeout(limit) {
            Ok(r) => r.map(|()| true),
            Err(_) => Ok(false),
        }
    }

    /// Append a line to the device's history.
    pub fn log(&self, dir: &Path, event: &str) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut f) = crate::fsutil::open_append(&Self::log_path(dir, &self.identity), 0o600) {
            let _ = writeln!(f, "{secs} enrol={} epoch={} {event}", self.enrol_count, short_id(&self.epoch));
            let _ = f.sync_all();
        }
    }

    /// Before HELLO: note the nonce of the session about to start (store it durably next).
    pub fn begin(&mut self, nonce: [u8; 16]) -> Result<(), Refusal> {
        if self.pending.len() >= MAX_PENDING {
            return Err(Refusal::TooManyAttempts);
        }
        self.pending.push(nonce);
        Ok(())
    }

    /// Check the device's STATUS of the session with `nonce` (the last pending one). Returns
    /// the chain after this session.
    ///
    /// The sessions between the last accepted one and this one must all be own, unrecorded
    /// sessions: an in-order subsequence of `pending` (without `nonce`) whose nonces, together
    /// with the device's recent boot counts, fold the recorded chain into the reported
    /// `chain_before`. Along that path, and up to this session, the boot count may only stay or
    /// rise by one per session.
    pub fn check(&self, st: &Status, nonce: &[u8; 16]) -> Result<[u8; 32], Refusal> {
        self.check_with(st, nonce, PowerUps::One).map(|c| c.chain)
    }

    /// `check` with a power-up policy: with `PowerUps::Any` a boot step larger than one is
    /// tolerated (and reported in `Checked::tolerated`); everything else is checked as before.
    pub fn check_with(&self, st: &Status, nonce: &[u8; 16], power_ups: PowerUps) -> Result<Checked, Refusal> {
        let s = &st.state;
        if s.flags & state_flag::TAMPER_MARKER != 0 && !self.tamper_marker_accepted {
            return Err(Refusal::TamperMarker);
        }
        if s.tamper_count != self.tamper_count {
            return Err(Refusal::Tampered { accepted: self.tamper_count, now: s.tamper_count });
        }
        if s.session_count <= self.session_count || s.boot_count < self.boot_count {
            return Err(Refusal::Rollback);
        }
        let own: &[[u8; 16]] = match self.pending.split_last() {
            Some((last, rest)) if last == nonce => rest,
            _ => return Err(Refusal::ForeignSession { sessions: 0 }),
        };
        let between = (s.session_count - self.session_count - 1) as usize;
        if between > own.len() {
            return Err(Refusal::ForeignSession { sessions: between as u32 });
        }
        let boots = &st.recent_boots[RECENT_BOOTS - between..];
        let mut boot_jump = None;
        for subset in subsequences(own.len(), between) {
            let mut chain = self.chain;
            let mut prev = self.boot_count;
            let mut path_ok = true;
            let mut jumped = false;
            for (j, &i) in subset.iter().enumerate() {
                let b = boots[j];
                if b < prev {
                    path_ok = false;
                }
                if b > prev.saturating_add(1) {
                    jumped = true;
                }
                chain = chain_step(&chain, &own[i], b);
                prev = b;
            }
            if chain != st.chain_before {
                continue;
            }
            // the device's own history matches: now the boot steps decide
            jumped |= s.boot_count > prev.saturating_add(1);
            if !path_ok || (jumped && power_ups == PowerUps::One) {
                boot_jump = Some(Refusal::BootJump { last: prev, now: s.boot_count });
                continue;
            }
            if s.boot_count < prev {
                return Err(Refusal::Rollback);
            }
            return Ok(Checked {
                chain: chain_step(&st.chain_before, nonce, s.boot_count),
                tolerated: jumped.then_some((self.boot_count, s.boot_count)),
            });
        }
        Err(boot_jump.unwrap_or(Refusal::ForeignSession { sessions: between as u32 + 1 }))
    }

    /// Take over the state of an accepted session.
    pub fn accept(&mut self, s: &DeviceCounters, chain_after: [u8; 32]) {
        self.boot_count = s.boot_count;
        self.session_count = s.session_count;
        self.tamper_count = s.tamper_count;
        self.chain = chain_after;
        self.pending.clear();
    }
}

/// All in-order choices of `k` indices out of `n` (n ≤ MAX_PENDING).
fn subsequences(n: usize, k: usize) -> Vec<Vec<usize>> {
    (0u32..(1 << n))
        .filter(|m| m.count_ones() as usize == k)
        .map(|m| (0..n).filter(|i| m & (1 << i) != 0).collect())
        .collect()
}

/// The identity of the only device record in `dir`.
pub fn single_identity(dir: &Path) -> Result<[u8; 32], String> {
    let ids = Record::load_all(dir)?
        .into_iter()
        .map(|r| r.map(|r| r.identity))
        .collect::<Result<Vec<_>, _>>()?;
    match ids.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("no dongle enrolled (no device record in {}): run panicorctl", dir.display())),
        _ => Err(format!(
            "{} dongles enrolled in {} ({}): set pki.device_identity",
            ids.len(),
            dir.display(),
            ids.iter().map(crate::ids::short_id).collect::<Vec<_>>().join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C33 L15: a record is read strictly, a hand-edited or damaged one is refused.
    #[test]
    fn records_are_parsed_strictly() {
        let good = Record::new([1; 32], [2; 32], 0, false).text();
        assert!(Record::parse(&good).is_ok());
        let twice = format!("{good}boot_count = 9\n");
        assert!(Record::parse(&twice).unwrap_err().contains("twice"));
        let yes = good.replace("tamper_marker_accepted = false", "tamper_marker_accepted = yes");
        assert_ne!(yes, good, "the record writes the flag");
        assert!(Record::parse(&yes).is_err());
    }

    #[test]
    fn the_usb_path_and_round_trip_survive_a_write() {
        let mut r = Record::new([1; 32], [2; 32], 1, false);
        r.usb_path = Some("0000:00:14.0/usb1[1d6b:0002]/1-6[303a:1001]".into());
        r.rtt_ms = Some(23);
        r.sensor_label = Some([0x5A; 16]);
        let back = Record::parse(&r.text()).unwrap();
        assert_eq!((back.usb_path, back.rtt_ms, back.sensor_label), (r.usb_path.clone(), Some(23), Some([0x5A; 16])));
        // attestation expectations (C46)
        let mut a = r.clone();
        a.attests = true;
        a.attest = crate::attest::Expected { bootloader: Some([1; 32]), tee: None, app: Some([3; 32]) };
        let back = Record::parse(&a.text()).unwrap();
        assert!(back.attests);
        assert_eq!(back.attest, a.attest);
        assert!(!Record::parse(&r.text()).unwrap().attests);
        let spaced = r.text().replace("1-6[303a:1001]", "1-6 [303a:1001]");
        assert!(Record::parse(&spaced).is_err());
    }
    use panicor_proto::app::Config;

    #[test]
    fn sensor_label_outcomes() {
        let (a, b, z) = ([1; 16], [2; 16], [0; 16]);
        assert_eq!(check_label(Some(a), z, a), LabelCheck::Match);
        assert_eq!(check_label(Some(a), z, b), LabelCheck::Mismatch { pinned: a, reported: b });
        assert_eq!(check_label(Some(a), z, z), LabelCheck::Mismatch { pinned: a, reported: z }, "a fresh sensor");
        assert_eq!(check_label(None, a, a), LabelCheck::PinNew(a));
        assert_eq!(check_label(None, a, b), LabelCheck::AdoptExisting(b));
        assert_eq!(check_label(None, a, z), LabelCheck::NotWritten);
        assert_ne!(new_label(), [0; 16]);
    }

    /// A device as the firmware behaves: counts at CONFIG, chain, recent boots.
    struct Dev {
        chain: [u8; 32],
        session: u32,
        boot: u32,
        boots: Vec<u32>,
    }

    impl Dev {
        fn new() -> Self {
            Self { chain: [0; 32], session: 0, boot: 0, boots: vec![] }
        }
        fn session(&mut self, nonce: &[u8; 16]) -> Status {
            let mut recent = [0u32; RECENT_BOOTS];
            let tail: Vec<u32> = self.boots.iter().rev().take(RECENT_BOOTS).rev().copied().collect();
            recent[RECENT_BOOTS - tail.len()..].copy_from_slice(&tail);
            let before = self.chain;
            self.session += 1;
            self.chain = chain_step(&self.chain, nonce, self.boot);
            self.boots.push(self.boot);
            Status {
                result: 0,
                firmware: [0; 3],
                config_echo: [0; Config::LEN],
                state: DeviceCounters { boot_count: self.boot, session_count: self.session, ..Default::default() },
                chain_before: before,
                recent_boots: recent,
                sensor_label: [0; 16],
            }
        }
    }

    fn arm(r: &mut Record, d: &mut Dev) -> Result<(), Refusal> {
        let n = new_nonce();
        r.begin(n)?;
        let st = d.session(&n);
        let after = r.check(&st, &n)?;
        r.accept(&st.state, after);
        Ok(())
    }

    /// PLAN.md C47: with `PowerUps::Any` jumps pass (and are reported); foreign sessions,
    /// tamper events and a falling boot count are still refused.
    #[test]
    fn any_power_ups_are_tolerated_and_reported() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        let arm_any = |r: &mut Record, d: &mut Dev| -> Result<Checked, Refusal> {
            let n = new_nonce();
            r.begin(n)?;
            let st = d.session(&n);
            let c = r.check_with(&st, &n, PowerUps::Any)?;
            r.accept(&st.state, c.chain);
            Ok(c)
        };
        assert_eq!(arm_any(&mut r, &mut d).unwrap().tolerated, None);
        d.boot += 1;
        assert_eq!(arm_any(&mut r, &mut d).unwrap().tolerated, None, "one power-up is normal");
        let before = r.boot_count;
        d.boot += 5;
        assert_eq!(arm_any(&mut r, &mut d).unwrap().tolerated, Some((before, before + 5)));
        // the strict policy still refuses the same jump
        d.boot += 2;
        assert!(matches!(arm(&mut r, &mut d), Err(Refusal::BootJump { .. })));
        // a jump inside unrecorded own sessions (lost writes) passes too
        let n1 = new_nonce();
        r.begin(n1).unwrap();
        d.session(&n1); // the device counted it, the host never accepted it
        d.boot += 3;
        assert!(arm_any(&mut r, &mut d).unwrap().tolerated.is_some());
        // tamper events are never tolerated (the device reports another tamper count)
        r.tamper_count += 1;
        assert!(matches!(arm_any(&mut r, &mut d), Err(Refusal::Tampered { .. })));
    }

    #[test]
    fn normal_sessions_and_one_power_up() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        arm(&mut r, &mut d).unwrap();
        arm(&mut r, &mut d).unwrap();
        d.boot += 1; // unplug/replug
        arm(&mut r, &mut d).unwrap();
        assert_eq!((r.session_count, r.boot_count), (3, 1));
        d.boot += 2; // powered up elsewhere
        assert_eq!(arm(&mut r, &mut d), Err(Refusal::BootJump { last: 1, now: 3 }));
    }

    #[test]
    fn lost_record_writes_are_recovered_from_own_nonces() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        arm(&mut r, &mut d).unwrap();
        // two sessions whose accept write was lost (crash, watchdog reset, power loss), one
        // of them after a legitimate power-up; plus one attempt that never reached the device
        let durable = r.clone();
        let mut r2 = durable.clone();
        for boot_step in [0, 1] {
            d.boot += boot_step;
            let n = new_nonce();
            r2.begin(n).unwrap();
            d.session(&n);
        }
        r2.begin(new_nonce()).unwrap(); // dongle absent: no session
        let mut r3 = r2.clone(); // what is on disk: the pending nonces, not the accepts
        arm(&mut r3, &mut d).unwrap();
        assert_eq!(r3.session_count, 4);
        assert!(r3.pending.is_empty());
    }

    #[test]
    fn a_foreign_session_is_never_explained() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        arm(&mut r, &mut d).unwrap();
        // own attempt that did not reach the device, then a session with a copied host key
        r.begin(new_nonce()).unwrap();
        d.session(&new_nonce());
        assert!(matches!(arm(&mut r, &mut d), Err(Refusal::ForeignSession { .. })));
    }

    #[test]
    fn a_power_up_elsewhere_is_seen_across_lost_writes() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        arm(&mut r, &mut d).unwrap();
        // own session, accept write lost; the device was powered up twice in between
        d.boot += 2;
        let n = new_nonce();
        r.begin(n).unwrap();
        d.session(&n);
        assert!(matches!(arm(&mut r, &mut d), Err(Refusal::BootJump { .. })));
    }

    #[test]
    fn attempts_are_bounded() {
        let mut r = Record::new([1; 32], [2; 32], 1, false);
        for _ in 0..MAX_PENDING {
            r.begin(new_nonce()).unwrap();
        }
        assert_eq!(r.begin(new_nonce()), Err(Refusal::TooManyAttempts));
    }

    #[test]
    fn tamper_rules() {
        let (mut r, mut d) = (Record::new([1; 32], [2; 32], 1, false), Dev::new());
        let n = new_nonce();
        r.begin(n).unwrap();
        let mut st = d.session(&n);
        st.state.tamper_count = 1;
        assert_eq!(r.check(&st, &n), Err(Refusal::Tampered { accepted: 0, now: 1 }));
        st.state.tamper_count = 0;
        st.state.flags = state_flag::TAMPER_MARKER;
        assert_eq!(r.check(&st, &n), Err(Refusal::TamperMarker));
    }

    #[test]
    fn store_and_load_durably() {
        let dir = std::env::temp_dir().join(format!("panicor-record-{}", std::process::id()));
        let mut r = Record::new([1; 32], [2; 32], 1, false);
        r.begin([7; 16]).unwrap();
        assert_eq!(r.store_bounded(&dir, Duration::from_secs(5)), Ok(true));
        assert_eq!(Record::load(&dir, &r.identity).unwrap(), r);
        assert!(Record::load(&dir, &[9; 32]).is_err());
        r.log(&dir, "test");
        fs::remove_dir_all(&dir).unwrap();
    }
}
