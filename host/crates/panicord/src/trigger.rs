//! The trigger (PLAN.md C18): sync, key wipe and power-off, each step with a maximum time.
//!
//! Three threads are spawned at arming and woken together by [`Trigger::fire`]; nothing is
//! allocated on the way. Each step starts as soon as the previous one reports done, at the
//! latest at its deadline (T = fire). Default (`sync_ms = 0`):
//! - wipe thread: key wipe of every covered dm-crypt device at once;
//! - power-off thread: after "wipe done", at the latest T + `power_off_ms`: sysrq `o`; if the
//!   machine still runs `retry_ms` later, the power-off system call;
//! - sync thread: `sync()` after the wipe (unencrypted filesystems only; the power-off does not
//!   wait for it).
//!
//! Measured in the VMs (PLAN.md C18): a sync before or alongside the wipe floods dm-crypt with
//! writes that the suspend needed for the wipe must wait for, up to seconds. `sync_ms > 0`
//! still syncs first and wipes when the sync is done, at the latest T + `sync_ms`.
//!
//! A hanging sync never delays the wipe beyond `sync_ms`, a hanging wipe never delays the
//! power-off beyond `power_off_ms`. Demo mode waits for each step without a limit.
//! [`Trigger::fire`] is idempotent and safe from any thread; for real it never returns.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

pub use crate::wipe::WipeStage;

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
    ShutdownTimeout = 14,
    /// Arming failed after the dongle answered, or any failure in red mode (PLAN.md C34).
    ArmFailed = 15,
    /// The host's own check of the per-frame maxima (the dongle did not latch).
    HostMotion = 16,
    /// Magnetic field strength outside the plausible range (saturated or blinded).
    MagRange = 17,
    /// Sensor values unchanged for too long (a frozen or replaced sensor).
    Frozen = 18,
    /// Telemetry arrives later and later against the device clock (a buffering relay).
    Lag = 19,
    /// A USB, Thunderbolt or PCI device appeared while armed.
    Hotplug = 20,
    /// A suspend started while armed despite the inhibitor (PLAN.md C36).
    Suspend = 21,
    /// The power button pressed while armed (C37: every press, a hold cannot be told apart).
    PowerKey = 22,
    /// Ctrl-Alt-Del while armed (C37: a keyboard is physical access too).
    CtrlAltDel = 23,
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
            Self::ShutdownTimeout => "coordinated shutdown took longer than system.shutdown_cap_s",
            Self::ArmFailed => "arming failed",
            Self::HostMotion => "motion seen by the host's own check of the telemetry",
            Self::MagRange => "magnetic field outside the plausible range",
            Self::Frozen => "sensor values frozen",
            Self::Lag => "telemetry lags behind the device clock",
            Self::Hotplug => "device plugged in while armed",
            Self::Suspend => "suspend started while armed",
            Self::PowerKey => "power button pressed while armed",
            Self::CtrlAltDel => "Ctrl-Alt-Del pressed while armed",
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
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
            14 => Self::ShutdownTimeout,
            15 => Self::ArmFailed,
            16 => Self::HostMotion,
            17 => Self::MagRange,
            18 => Self::Frozen,
            19 => Self::Lag,
            20 => Self::Hotplug,
            21 => Self::Suspend,
            22 => Self::PowerKey,
            23 => Self::CtrlAltDel,
            _ => return None,
        })
    }
}


/// What "power off" means: the real routes, a log line, or a test probe.
pub trait PowerOff: Send + Sync {
    /// Primary route; returns (the kernel powers off asynchronously). Must not allocate.
    fn power_off(&self, reason: Reason);
    /// Second route, if the machine still runs `retry_ms` after the first.
    fn retry(&self, _reason: Reason) {}
    /// Write out dirty data.
    fn sync(&self) {}
    /// Empty the page cache (with init_on_free=1 the freed pages are zeroed, PLAN.md C26).
    fn drop_caches(&self) {}
    /// Step marker (kernel log on real hardware).
    fn mark(&self, _what: &'static str) {}
}

/// Dry run: report what would happen.
pub struct DryRunPowerOff;

impl PowerOff for DryRunPowerOff {
    fn power_off(&self, reason: Reason) {
        crate::log::warn(&format!("DRY RUN: would power off now ({})", reason.as_str()));
    }
    fn mark(&self, what: &'static str) {
        crate::log::info(&format!("trigger step: {what}"));
    }
}

/// Step deadlines after the trigger; `None` = wait until the previous step is done (demo).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Sync before the wipe (`sync_ms > 0`, demo); otherwise after it.
    pub sync_first: bool,
    pub sync_max: Option<Duration>,
    /// Empty the page cache after the wipe; the power-off waits for it (bounded).
    pub drop_cache: bool,
    pub power_off_max: Option<Duration>,
    pub retry_after: Duration,
}

impl Timing {
    pub fn bounded(sync_ms: u32, power_off_ms: u32, retry_ms: u32) -> Self {
        Self {
            drop_cache: false,
            sync_first: sync_ms > 0,
            sync_max: Some(Duration::from_millis(sync_ms.into())),
            power_off_max: Some(Duration::from_millis(power_off_ms.into())),
            retry_after: Duration::from_millis(retry_ms.into()),
        }
    }

    pub fn demo(retry_ms: u32) -> Self {
        Self {
            drop_cache: false,
            sync_first: true,
            sync_max: None,
            power_off_max: None,
            retry_after: Duration::from_millis(retry_ms.into()),
        }
    }

    pub fn with_drop_cache(mut self, on: bool) -> Self {
        self.drop_cache = on;
        self
    }
}

struct Shared {
    fired: AtomicBool,
    reason: AtomicU8,
    stop: AtomicBool,
    t0: OnceLock<Instant>,
    sync_done: AtomicBool,
    wipe_done: AtomicBool,
    /// Wipe and (if enabled) page-cache emptying done: the power-off may follow.
    clean_done: AtomicBool,
    /// The primary power-off was issued (dry run / tests: `fire` returns then).
    issued: Mutex<bool>,
    issued_cv: Condvar,
    power: Box<dyn PowerOff>,
    wipe: WipeStage,
    timing: Timing,
    /// sync, wipe, power-off, note thread.
    threads: OnceLock<[Thread; 4]>,
    /// The trigger's reason, kept across the power-off (note.rs); None: not kept.
    note: Mutex<Option<crate::note::Note>>,
}

impl Shared {
    fn reason(&self) -> Reason {
        Reason::from_u8(self.reason.load(Ordering::SeqCst)).unwrap_or(Reason::Timeout)
    }

    /// Park until fired (true) or stopped (false).
    fn wait_fired(&self) -> bool {
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            if self.fired.load(Ordering::SeqCst) {
                return true;
            }
            thread::park();
        }
    }

    /// Wait for `flag` or `max` after the trigger, whichever is first. True if `flag`.
    fn wait_step(&self, flag: &AtomicBool, max: Option<Duration>) -> bool {
        let deadline = max.map(|m| *self.t0.get_or_init(Instant::now) + m);
        loop {
            if flag.load(Ordering::SeqCst) {
                return true;
            }
            match deadline {
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return false;
                    }
                    thread::park_timeout(d - now);
                }
                None => thread::park(),
            }
        }
    }

    fn wake(&self, i: usize) {
        if let Some(t) = self.threads.get() {
            t[i].unpark();
        }
    }

    fn sync_step(&self) {
        if !self.timing.sync_first {
            self.wait_step(&self.wipe_done, None);
        }
        self.power.mark("sync");
        self.power.sync();
        self.sync_done.store(true, Ordering::SeqCst);
        self.power.mark("sync done");
        self.wake(1);
    }

    fn wipe_step(&self) {
        if self.timing.sync_first && !self.wait_step(&self.sync_done, self.timing.sync_max) {
            self.power.mark("sync not done in time, wiping");
        }
        self.wipe.execute();
        self.wipe_done.store(true, Ordering::SeqCst);
        self.power.mark("wipe done");
        self.wake(0);
        if self.timing.drop_cache {
            self.power.drop_caches();
            self.power.mark("page cache dropped");
        }
        self.clean_done.store(true, Ordering::SeqCst);
        self.wake(2);
    }

    /// Write the reason where it survives the power-off; nothing waits for this.
    fn note_step(&self) {
        let r = self.reason();
        if let Some(n) = self.note.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            n.write(r);
            self.power.mark("reason noted");
        }
    }

    fn power_step(&self) {
        if !self.wait_step(&self.clean_done, self.timing.power_off_max) {
            self.power.mark(if self.wipe_done.load(Ordering::SeqCst) {
                "page cache not emptied in time, powering off"
            } else {
                "wipe not done in time, powering off"
            });
        }
        let r = self.reason();
        self.power.mark("power off");
        self.power.power_off(r);
        *self.issued.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.issued_cv.notify_all();
        thread::sleep(self.timing.retry_after);
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        self.power.mark("still running, power-off syscall");
        self.power.retry(r);
    }
}

pub struct Trigger {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    real: bool,
}

impl Trigger {
    /// `rescan`: interval for covering dm-crypt devices opened while armed (None = off).
    pub fn prepare(
        power: Box<dyn PowerOff>,
        wipe: WipeStage,
        timing: Timing,
        real: bool,
        rescan: Option<Duration>,
    ) -> std::io::Result<Self> {
        Self::prepare_with_note(power, wipe, timing, real, rescan, None)
    }

    /// `prepare`, and the trigger's reason is written to `note` (in parallel with the wipe).
    pub fn prepare_with_note(
        power: Box<dyn PowerOff>,
        wipe: WipeStage,
        timing: Timing,
        real: bool,
        rescan: Option<Duration>,
        note: Option<crate::note::Note>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            fired: AtomicBool::new(false),
            reason: AtomicU8::new(0),
            stop: AtomicBool::new(false),
            t0: OnceLock::new(),
            sync_done: AtomicBool::new(false),
            wipe_done: AtomicBool::new(false),
            clean_done: AtomicBool::new(false),
            issued: Mutex::new(false),
            issued_cv: Condvar::new(),
            power,
            wipe,
            timing,
            threads: OnceLock::new(),
            note: Mutex::new(note),
        });
        let spawn = |name: &str, step: fn(&Shared)| {
            let s = shared.clone();
            thread::Builder::new().name(name.into()).spawn(move || {
                if s.wait_fired() {
                    step(&s);
                }
            })
        };
        let threads = vec![
            spawn("panicor-sync", Shared::sync_step)?,
            spawn("panicor-wipe", Shared::wipe_step)?,
            spawn("panicor-poweroff", Shared::power_step)?,
            spawn("panicor-note", Shared::note_step)?,
        ];
        let _ = shared.threads.set([
            threads[0].thread().clone(),
            threads[1].thread().clone(),
            threads[2].thread().clone(),
            threads[3].thread().clone(),
        ]);
        let mut t = Self { shared, threads, real };
        if let (Some(every), true) = (rescan, t.shared.wipe.follows_new_devices()) {
            let s = t.shared.clone();
            t.threads.push(thread::Builder::new().name("panicor-rescan".into()).spawn(move || {
                let mut warned = false;
                loop {
                    thread::park_timeout(every);
                    if s.stop.load(Ordering::SeqCst) || s.fired.load(Ordering::SeqCst) {
                        return;
                    }
                    match s.wipe.rescan() {
                        Ok(new) => {
                            for n in new {
                                crate::log::warn(&format!(
                                    "dm-crypt device '{n}' appeared while armed: its key is wiped on trigger too"
                                ));
                            }
                        }
                        Err(e) if !warned => {
                            warned = true;
                            crate::log::warn(&format!("dm-crypt rescan failed: {e}"));
                        }
                        Err(_) => {}
                    }
                }
            })?);
        }
        Ok(t)
    }

    /// Fire the trigger. Every caller - also one that comes after another thread fired -
    /// waits until the power-off was issued; for real none of them returns (2026-11-30: a
    /// second caller returned at once, and the process could end, watchdog closed and marker
    /// cleared, before the power-off threads were done). Returns true for the caller that
    /// fired it (dry run).
    pub fn fire(&self, reason: Reason) -> bool {
        // The first reason wins, and it is in place before `fired` is, like the start time: a
        // step thread that is just starting sees `fired` without being woken.
        let _ = self.shared.t0.set(Instant::now());
        let _ = self.shared.reason.compare_exchange(0, reason as u8, Ordering::SeqCst, Ordering::SeqCst);
        let first = !self.shared.fired.swap(true, Ordering::SeqCst);
        if first {
            self.start(reason);
        }
        let mut issued = self.shared.issued.lock().unwrap_or_else(|e| e.into_inner());
        while !*issued {
            issued = self.shared.issued_cv.wait(issued).unwrap_or_else(|e| e.into_inner());
        }
        drop(issued);
        if self.real {
            loop {
                // SAFETY: plain syscall; the power-off threads end this process.
                unsafe { libc::pause() };
            }
        }
        first
    }

    fn start(&self, reason: Reason) {
        for i in 0..4 {
            self.shared.wake(i);
        }
        self.shared.power.mark("TRIGGER");
        self.shared.power.mark(reason.as_str());
        if !self.real {
            crate::log::warn(&format!("TRIGGER: {}", reason.as_str()));
        }
    }

    pub fn fired(&self) -> Option<Reason> {
        self.shared.fired.load(Ordering::SeqCst).then(|| self.shared.reason())
    }

    pub fn describe_wipe(&self) -> String {
        self.shared.wipe.describe()
    }
}

impl Drop for Trigger {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        for t in &self.threads {
            t.thread().unpark();
        }
        // Not fired: every thread ends now. Fired: the power-off thread may still be waiting
        // for its retry, do not wait for it.
        if !self.shared.fired.load(Ordering::SeqCst) {
            for t in self.threads.drain(..) {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DmCrypt;
    use crate::wipe::tests::fake;
    use std::sync::atomic::AtomicUsize;

    /// Records the order of steps; sync can be made to hang.
    struct Probe {
        log: Arc<Mutex<Vec<(&'static str, Duration)>>>,
        start: Instant,
        sync_hangs: bool,
        offs: Arc<AtomicUsize>,
    }

    impl PowerOff for Probe {
        fn power_off(&self, _: Reason) {
            self.offs.fetch_add(1, Ordering::SeqCst);
            self.log.lock().unwrap().push(("off", self.start.elapsed()));
        }
        fn retry(&self, _: Reason) {
            self.log.lock().unwrap().push(("retry", self.start.elapsed()));
        }
        fn sync(&self) {
            if self.sync_hangs {
                thread::sleep(Duration::from_secs(3600));
            }
            self.log.lock().unwrap().push(("synced", self.start.elapsed()));
        }
        fn drop_caches(&self) {
            thread::sleep(Duration::from_millis(150));
            self.log.lock().unwrap().push(("dropped", self.start.elapsed()));
        }
    }

    /// A second caller (the main loop after the monitor thread fired) must not get past the
    /// trigger before the power-off was issued, and the first reason is the one reported.
    #[test]
    fn a_second_caller_waits_for_the_power_off_too() {
        let (p, log, _) = probe(true);
        // the sync hangs: the power-off is issued only at the end of its 200 ms bound
        let t = Arc::new(Trigger::prepare(p, WipeStage::none(), Timing::bounded(200, 1000, 5000), false, None).unwrap());
        let t1 = t.clone();
        let first = thread::spawn(move || t1.fire(Reason::Timeout));
        thread::sleep(Duration::from_millis(30));
        let start = Instant::now();
        assert!(!t.fire(Reason::Motion), "the second caller did not fire it");
        assert!(steps(&log).contains(&"off"), "returned before the power-off: {:?}", steps(&log));
        assert!(start.elapsed() > Duration::from_millis(100), "{:?}", start.elapsed());
        assert!(first.join().unwrap());
        assert_eq!(t.fired(), Some(Reason::Timeout));
    }

    #[test]
    fn page_cache_is_emptied_before_the_power_off_within_the_bound() {
        let (p, log, _) = probe(true);
        let t = Trigger::prepare(p, WipeStage::none(), Timing::bounded(0, 800, 5000).with_drop_cache(true), false, None)
            .unwrap();
        t.fire(Reason::Motion);
        assert_eq!(steps(&log), vec!["dropped", "off"]);
        // and the bound holds when emptying takes longer than power_off_ms
        let (p, log, _) = probe(true);
        let t = Trigger::prepare(p, WipeStage::none(), Timing::bounded(0, 100, 5000).with_drop_cache(true), false, None)
            .unwrap();
        let start = Instant::now();
        t.fire(Reason::Motion);
        assert!(start.elapsed() < Duration::from_millis(140), "{:?}", start.elapsed());
        thread::sleep(Duration::from_millis(100));
        assert_eq!(steps(&log), vec!["off", "dropped"]);
    }

    type Log = Arc<Mutex<Vec<(&'static str, Duration)>>>;

    fn probe(sync_hangs: bool) -> (Box<Probe>, Log, Arc<AtomicUsize>) {
        let log = Arc::new(Mutex::new(vec![]));
        let offs = Arc::new(AtomicUsize::new(0));
        (Box::new(Probe { log: log.clone(), start: Instant::now(), sync_hangs, offs: offs.clone() }), log, offs)
    }

    fn steps(log: &Log) -> Vec<&'static str> {
        log.lock().unwrap().iter().map(|(s, _)| *s).collect()
    }

    #[test]
    fn default_wipes_first_and_syncs_after() {
        let (p, log, _) = probe(true); // a sync that never finishes must not matter
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        let t = Trigger::prepare(p, w, Timing::bounded(0, 800, 5000), false, None).unwrap();
        let start = Instant::now();
        t.fire(Reason::Motion);
        assert!(start.elapsed() < Duration::from_millis(100), "{:?}", start.elapsed());
        assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot"]);
        assert_eq!(steps(&log), vec!["off"]);
    }

    #[test]
    fn steps_continue_early_when_done() {
        let (p, log, offs) = probe(false);
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        let t = Trigger::prepare(p, w, Timing::bounded(500, 800, 50), false, None).unwrap();
        let start = Instant::now();
        assert!(t.fire(Reason::Motion));
        assert!(start.elapsed() < Duration::from_millis(200), "did not wait for the maxima");
        assert!(!t.fire(Reason::Timeout));
        assert_eq!(t.fired(), Some(Reason::Motion));
        assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot"]);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(steps(&log), vec!["synced", "off", "retry"]);
        assert_eq!(offs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_hanging_sync_delays_the_wipe_only_until_sync_ms() {
        let (p, log, _) = probe(true);
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        let t = Trigger::prepare(p, w, Timing::bounded(100, 300, 5000), false, None).unwrap();
        let start = Instant::now();
        thread::scope(|sc| {
            sc.spawn(|| t.fire(Reason::Motion));
            thread::sleep(Duration::from_millis(60));
            assert!(f.wiped.lock().unwrap().is_empty(), "wiped before sync_ms");
            thread::sleep(Duration::from_millis(80));
            assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot"], "not wiped at sync_ms");
        });
        // the wipe was done, so the power-off followed right away, not at power_off_ms
        let off = log.lock().unwrap().iter().find(|(s, _)| *s == "off").map(|(_, d)| *d).unwrap();
        assert!(off >= Duration::from_millis(100) && off < Duration::from_millis(250), "{off:?}");
        assert!(start.elapsed() < Duration::from_millis(300));
    }

    /// A wipe that hangs (e.g. a suspend that waits on a dead disk).
    struct HangingDm;
    impl crate::wipe::DmBackend for HangingDm {
        fn crypt_devices(&self) -> std::io::Result<Vec<String>> {
            Ok(vec!["cryptroot".into()])
        }
        fn prepare(&self, _: &str) -> std::io::Result<Option<crate::dmcrypt::PreparedWipe>> {
            Ok(None)
        }
        fn wipe(&self, _: &str, _: &mut Option<crate::dmcrypt::PreparedWipe>) {
            thread::sleep(Duration::from_secs(3600));
        }
    }

    /// C49: the reason is noted (in parallel with the wipe) and can be read back afterwards.
    #[test]
    fn the_reason_is_noted_for_the_next_start() {
        let d = std::env::temp_dir().join(format!("panicor-trigger-note-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let note = crate::note::Note::at(&d);
        let t = Trigger::prepare_with_note(Box::new(DryRunPowerOff), WipeStage::none(), Timing::bounded(0, 200, 100), false, None, note)
            .unwrap();
        t.fire(Reason::Hotplug);
        // take_at removes what it reads: wait until the note is written, not only created
        let written = || std::fs::read_dir(&d).unwrap().any(|e| e.unwrap().metadata().is_ok_and(|m| m.len() > 0));
        let end = Instant::now() + Duration::from_secs(5);
        while !written() {
            assert!(Instant::now() < end, "no note written");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(crate::note::take_at(&d).map(|(r, _)| r), Some(Reason::Hotplug));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Fired right after `prepare` (as after "previous panicord ended while armed"), the step
    /// threads are just starting: whatever they see first, the power-off is issued.
    #[test]
    fn fired_while_the_threads_start_still_powers_off() {
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for _ in 0..5000 {
                let t = Trigger::prepare(Box::new(DryRunPowerOff), WipeStage::none(), Timing::bounded(0, 200, 0), false, None).unwrap();
                t.fire(Reason::DaemonDied);
            }
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_secs(30)).is_ok(), "a trigger did not power off");
    }

    #[test]
    fn a_hanging_wipe_delays_the_power_off_only_until_power_off_ms() {
        let (p, log, offs) = probe(false);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(HangingDm)).unwrap();
        let t = Trigger::prepare(p, w, Timing::bounded(50, 200, 100), false, None).unwrap();
        let start = Instant::now();
        t.fire(Reason::Motion);
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(200) && took < Duration::from_millis(350), "{took:?}");
        assert_eq!(offs.load(Ordering::SeqCst), 1);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(steps(&log), vec!["synced", "off", "retry"]);
    }

    #[test]
    fn demo_waits_for_the_sync() {
        let (p, log, _) = probe(false);
        struct SlowSync(Box<Probe>);
        impl PowerOff for SlowSync {
            fn power_off(&self, r: Reason) {
                self.0.power_off(r)
            }
            fn sync(&self) {
                thread::sleep(Duration::from_millis(300));
                self.0.sync()
            }
        }
        let t = Trigger::prepare(Box::new(SlowSync(p)), WipeStage::none(), Timing::demo(10_000), false, None).unwrap();
        let start = Instant::now();
        t.fire(Reason::Motion);
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert_eq!(steps(&log), vec!["synced", "off"]);
    }

    #[test]
    fn rescan_covers_a_device_opened_while_armed() {
        let (p, _, _) = probe(false);
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        let t = Trigger::prepare(p, w, Timing::bounded(0, 100, 1000), false, Some(Duration::from_millis(20))).unwrap();
        f.devices.lock().unwrap().push("cryptdata".into());
        thread::sleep(Duration::from_millis(80));
        assert!(t.describe_wipe().contains("cryptdata"), "{}", t.describe_wipe());
        t.fire(Reason::Motion);
        // the wipes run in parallel (C48 F5): any order
        let mut got = f.wiped.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["cryptdata", "cryptroot"]);
    }

    #[test]
    fn not_fired_drops_cleanly() {
        let (p, log, _) = probe(false);
        drop(Trigger::prepare(p, WipeStage::none(), Timing::bounded(500, 800, 700), false, Some(Duration::from_millis(10))).unwrap());
        assert!(steps(&log).is_empty());
    }
}
