//! The trigger: wipe disk-encryption keys, then power off, under a hard deadline.
//!
//! All resources are prepared by [`Trigger::prepare`] at arming time. [`Trigger::fire`] is
//! idempotent and safe to call from any thread; the first call wins. It wakes a pre-spawned
//! deadline thread that powers off unconditionally after `deadline`, then runs the wipe stage
//! and powers off itself. A hanging wipe can therefore never prevent the power off.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::dmcrypt::{self, PreparedWipe};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    Motion = 1,
    SensorFault = 2,
    Timeout = 3,
    Sequence = 4,
    Protocol = 5,
    Tls = 6,
    LinkLost = 7,
    UnexpectedBaseline = 8,
    Clock = 9,
    PeerClosed = 10,
    Shutdown = 11,
    DaemonDied = 12,
    Challenge = 13,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Motion => "motion threshold exceeded",
            Self::SensorFault => "sensor fault reported by device",
            Self::Timeout => "no valid telemetry within timeout",
            Self::Sequence => "telemetry sequence gap or repeat",
            Self::Protocol => "protocol error",
            Self::Tls => "TLS error",
            Self::LinkLost => "device disconnected or I/O error",
            Self::UnexpectedBaseline => "device re-entered baseline while armed",
            Self::Clock => "device uptime went backwards",
            Self::PeerClosed => "device closed the session",
            Self::Shutdown => "stop signal during a system shutdown or reboot (or not ruled out)",
            Self::DaemonDied => "previous panicord ended while armed (crash, kill or OOM)",
            Self::Challenge => "epoch key challenge not answered correctly in time",
        }
    }

    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Motion,
            2 => Self::SensorFault,
            3 => Self::Timeout,
            4 => Self::Sequence,
            5 => Self::Protocol,
            6 => Self::Tls,
            7 => Self::LinkLost,
            8 => Self::UnexpectedBaseline,
            9 => Self::Clock,
            10 => Self::PeerClosed,
            11 => Self::Shutdown,
            12 => Self::DaemonDied,
            13 => Self::Challenge,
            _ => return None,
        })
    }
}

/// What "power off" means: the real syscall, a log line, or a test probe.
pub trait PowerOff: Send + Sync {
    /// Must not allocate or block on anything but the action itself.
    fn power_off(&self, reason: Reason);
}

/// `reboot(LINUX_REBOOT_CMD_POWER_OFF)`, falling back to sysrq `o`. Never returns on success.
pub struct RealPowerOff {
    sysrq: Option<File>,
}

impl RealPowerOff {
    /// Opens `/proc/sysrq-trigger` now so the fallback needs no path lookup later.
    pub fn prepare() -> Self {
        let sysrq = std::fs::OpenOptions::new().write(true).open("/proc/sysrq-trigger").ok();
        Self { sysrq }
    }
}

impl PowerOff for RealPowerOff {
    fn power_off(&self, _reason: Reason) {
        // SAFETY: plain syscalls with constant arguments / a pre-opened fd.
        unsafe {
            libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF);
            if let Some(f) = &self.sysrq {
                libc::write(f.as_raw_fd(), b"o".as_ptr().cast(), 1);
            }
            loop {
                libc::pause();
            }
        }
    }
}

/// Dry run: report what would happen.
pub struct DryRunPowerOff;

impl PowerOff for DryRunPowerOff {
    fn power_off(&self, reason: Reason) {
        crate::log::warn(&format!("DRY RUN: would power off now ({})", reason.as_str()));
    }
}

/// Key-wipe stage.
pub enum WipeStage {
    None,
    /// Only log the device names (dry run).
    DryRun(Vec<String>),
    Real { ctl: File, wipes: Vec<PreparedWipe> },
}

impl WipeStage {
    /// Resolve the configured device selection into prepared ioctls.
    pub fn prepare(selection: &crate::config::DmCrypt, dry_run: bool) -> io::Result<Self> {
        use crate::config::DmCrypt;
        let ctl = match selection {
            DmCrypt::None => return Ok(Self::None),
            _ => dmcrypt::open_control(),
        };
        let ctl = match (ctl, dry_run) {
            (Ok(c), _) => Some(c),
            (Err(e), true) => {
                crate::log::warn(&format!("dm-crypt: cannot open /dev/mapper/control ({e}); dry run continues"));
                None
            }
            (Err(e), false) => return Err(e),
        };
        let names = match (selection, &ctl) {
            (DmCrypt::List(v), _) => v.clone(),
            (DmCrypt::All, Some(c)) => dmcrypt::crypt_devices(c)?,
            (DmCrypt::All, None) => vec![],
            (DmCrypt::None, _) => unreachable!(),
        };
        if let (Some(c), DmCrypt::List(v)) = (&ctl, selection) {
            let present = dmcrypt::crypt_devices(c)?;
            if let Some(missing) = v.iter().find(|n| !present.contains(n)) {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("configured dm-crypt device '{missing}' not found"),
                ));
            }
        }
        if names.is_empty() {
            crate::log::warn("dm-crypt: no encrypted devices found, key wipe stage is empty");
        }
        if dry_run {
            return Ok(Self::DryRun(names));
        }
        let wipes = names.iter().map(|n| PreparedWipe::new(n)).collect::<io::Result<Vec<_>>>()?;
        Ok(Self::Real { ctl: ctl.expect("checked above"), wipes })
    }

    fn execute(&mut self) {
        match self {
            Self::None => {}
            Self::DryRun(names) => {
                for n in names.iter() {
                    crate::log::warn(&format!("DRY RUN: would wipe dm-crypt key of '{n}'"));
                }
            }
            Self::Real { ctl, wipes } => {
                let fd = ctl.as_raw_fd();
                for w in wipes.iter_mut() {
                    // Failures are ignored on purpose: power off follows regardless.
                    let _ = w.execute(fd);
                }
            }
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::None => "disabled".into(),
            Self::DryRun(n) => format!("dry run: {}", if n.is_empty() { "-".into() } else { n.join(", ") }),
            Self::Real { wipes, .. } => wipes.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", "),
        }
    }
}

struct Shared {
    fired: AtomicBool,
    reason: AtomicU8,
    powered: AtomicBool,
    power: Box<dyn PowerOff>,
    stop: AtomicBool,
}

impl Shared {
    fn power_off_once(&self) {
        if !self.powered.swap(true, Ordering::SeqCst) {
            let r = Reason::from_u8(self.reason.load(Ordering::SeqCst)).unwrap_or(Reason::Timeout);
            self.power.power_off(r);
        }
    }
}

pub struct Trigger {
    shared: Arc<Shared>,
    wipe: Mutex<WipeStage>,
    deadline_thread: Option<JoinHandle<()>>,
    real: bool,
}

impl Trigger {
    pub fn prepare(power: Box<dyn PowerOff>, wipe: WipeStage, deadline: Duration, real: bool) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            fired: AtomicBool::new(false),
            reason: AtomicU8::new(0),
            powered: AtomicBool::new(false),
            power,
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let deadline_thread = thread::Builder::new().name("panicor-deadline".into()).spawn(move || loop {
            thread::park();
            if s.stop.load(Ordering::SeqCst) {
                return;
            }
            if s.fired.load(Ordering::SeqCst) {
                thread::sleep(deadline);
                s.power_off_once();
                return;
            }
        })?;
        Ok(Self { shared, wipe: Mutex::new(wipe), deadline_thread: Some(deadline_thread), real })
    }

    /// Fire the trigger. Returns false if it had already fired.
    pub fn fire(&self, reason: Reason) -> bool {
        if self.shared.fired.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.shared.reason.store(reason as u8, Ordering::SeqCst);
        if let Some(t) = &self.deadline_thread {
            t.thread().unpark();
        }
        if self.real {
            // No formatting or allocation on the real path.
            let msg = b"panicor: TRIGGER\n";
            // SAFETY: write(2) of a static buffer to stderr.
            unsafe { libc::write(2, msg.as_ptr().cast(), msg.len()) };
        } else {
            crate::log::warn(&format!("TRIGGER: {}", reason.as_str()));
        }
        // If another thread holds the lock (impossible in practice), skip the wipe stage
        // rather than wait: the deadline thread covers the power off.
        if let Ok(mut w) = self.wipe.try_lock() {
            w.execute();
        }
        self.shared.power_off_once();
        true
    }

    pub fn fired(&self) -> Option<Reason> {
        self.shared.fired.load(Ordering::SeqCst).then(|| Reason::from_u8(self.shared.reason.load(Ordering::SeqCst)))?
    }

    pub fn describe_wipe(&self) -> String {
        self.wipe.lock().map(|w| w.describe()).unwrap_or_default()
    }
}

impl Drop for Trigger {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.deadline_thread.take() {
            t.thread().unpark();
            // Only join if it is not sleeping towards a power off.
            if !self.shared.fired.load(Ordering::SeqCst) {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Probe(Arc<AtomicUsize>);
    impl PowerOff for Probe {
        fn power_off(&self, _: Reason) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn fires_once_and_powers_off_once() {
        let n = Arc::new(AtomicUsize::new(0));
        let t = Trigger::prepare(Box::new(Probe(n.clone())), WipeStage::None, Duration::from_millis(20), false).unwrap();
        assert!(t.fire(Reason::Motion));
        assert!(!t.fire(Reason::Timeout));
        thread::sleep(Duration::from_millis(60));
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert_eq!(t.fired(), Some(Reason::Motion));
    }

    #[test]
    fn deadline_thread_powers_off_when_main_path_is_stuck() {
        let n = Arc::new(AtomicUsize::new(0));
        let t = Trigger::prepare(Box::new(Probe(n.clone())), WipeStage::None, Duration::from_millis(10), false).unwrap();
        // Simulate a stuck wipe stage: hold the wipe lock, and mark power as not yet done.
        let guard = t.wipe.lock().unwrap();
        t.shared.fired.store(true, Ordering::SeqCst);
        t.deadline_thread.as_ref().unwrap().thread().unpark();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(guard);
    }
}
