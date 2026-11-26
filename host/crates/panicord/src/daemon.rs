//! Arming and the armed loop.
//!
//! ```text
//! start ── ARMING (open, HELLO, TLS, CONFIG/STATUS, BASELINE) ──► ARMED ──► TRIGGERED
//!            │ any failure: exit, no trigger                        │ SIGTERM/SIGINT: disarm
//!                                                                   │ (trigger if part of a shutdown)
//! ```

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use panicor_link::framed::Framed;
use panicor_link::session::Session;
use panicor_link::record::Record;
use panicor_link::tls::{client_config, EpochPin, Identity};
use panicor_link::LinkError;
use panicor_proto::app::{reason, state_flag, status_result, DeviceState, Message, Telemetry};

use crate::config::Config;
use crate::guard::{ArmedMarker, HwWatchdog, Watchdog};
use crate::trigger::{PowerOff, Reason, Trigger, WipeStage};
use crate::{clock, inhibit, log, shutdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Disarmed by a stop request.
    Stopped,
    /// Trigger fired (only returns in dry run / tests; for real the machine is off).
    Triggered(Reason),
}

#[derive(Debug)]
pub enum ArmError {
    Setup(String),
    Link(LinkError),
    Device(String),
}

impl std::fmt::Display for ArmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Setup(s) => write!(f, "setup: {s}"),
            Self::Link(e) => write!(f, "link: {e}"),
            Self::Device(s) => write!(f, "device: {s}"),
        }
    }
}

impl From<LinkError> for ArmError {
    fn from(e: LinkError) -> Self {
        Self::Link(e)
    }
}

/// Notifications for tests and tooling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Armed,
    Telemetry(u32),
}

pub struct Deps {
    pub power: Box<dyn PowerOff>,
    pub stop: Arc<AtomicBool>,
    /// Asked when a stop arrives while armed; only a stop outside a system shutdown disarms.
    pub shutdown: shutdown::Probe,
    pub events: Option<Sender<Event>>,
    /// CSV telemetry log for threshold tuning.
    pub telemetry_out: Option<Box<dyn Write + Send>>,
}

const CSV_HEADER: &str = "seq,uptime_ms,state,reasons,samples,gyro_max_mrad_s,accel_max_mm_s2,tilt_max_mdeg,\
orientation_max_mdeg,mag_delta_max_cut,gx,gy,gz,ax,ay,az,mx,my,mz,qi,qj,qk,qr";

fn csv_line(t: &Telemetry) -> String {
    let g = t.gyro_mrad_s;
    let a = t.accel_mm_s2;
    let m = t.mag_cut;
    let q = t.rotation_q14;
    format!(
        "{},{},{:?},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        t.seq, t.uptime_ms, t.state, reason::describe(t.reasons).replace(',', "|"), t.samples,
        t.gyro_max_mrad_s, t.accel_max_mm_s2, t.tilt_max_mdeg, t.orientation_max_mdeg, t.mag_delta_max_cut,
        g[0], g[1], g[2], a[0], a[1], a[2], m[0], m[1], m[2], q[0], q[1], q[2], q[3]
    )
}

/// Per-frame validation shared by the baseline phase and the armed loop.
struct Tracker {
    next_seq: u32,
    last_uptime: Option<u32>,
}

impl Tracker {
    fn check(&mut self, t: &Telemetry) -> Result<(), Reason> {
        if t.seq != self.next_seq {
            return Err(Reason::Sequence);
        }
        if self.last_uptime.is_some_and(|u| t.uptime_ms < u) {
            return Err(Reason::Clock);
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        self.last_uptime = Some(t.uptime_ms);
        Ok(())
    }
}

fn link_reason(e: &LinkError) -> Reason {
    match e {
        LinkError::Timeout => Reason::Timeout,
        LinkError::Eof | LinkError::Io(_) | LinkError::Interrupted => Reason::LinkLost,
        LinkError::Tls(_) => Reason::Tls,
        LinkError::PeerClosed => Reason::PeerClosed,
        LinkError::Proto(_) | LinkError::Unexpected(_) | LinkError::Refused(_) => Reason::Protocol,
    }
}

pub fn run(cfg: &Config, mut deps: Deps) -> Result<Outcome, ArmError> {
    // --- prepare everything the trigger needs before touching the device ---
    let device = cfg.device_identity().map_err(ArmError::Setup)?;
    let mut record = Record::load(&cfg.system.record_dir, &device).map_err(ArmError::Setup)?;
    let identity = Identity::load(cfg.pki.ca_cert.as_deref(), &cfg.pki.host_cert, &cfg.pki.host_key)
        .map_err(ArmError::Setup)?;
    let tls = client_config(&identity, device, EpochPin::Expect(record.epoch))
        .map_err(|e| ArmError::Setup(e.to_string()))?;
    let wipe = WipeStage::prepare(&cfg.trigger.dm_crypt, cfg.dry_run)
        .map_err(|e| ArmError::Setup(format!("dm-crypt: {e}")))?;
    let trigger = Arc::new(
        Trigger::prepare(
            std::mem::replace(&mut deps.power, Box::new(crate::trigger::DryRunPowerOff)),
            wipe,
            Duration::from_millis(cfg.trigger.deadline_ms.into()),
            !cfg.dry_run,
        )
        .map_err(|e| ArmError::Setup(format!("trigger: {e}")))?,
    );
    log::info(&format!("key wipe stage: {}", trigger.describe_wipe()));

    // A marker left behind means the previous instance died while armed: the machine may
    // have been moved meanwhile, so do not arm again with a new baseline.
    let state_dir = &cfg.system.state_dir;
    if ArmedMarker::left_behind(state_dir) {
        log::warn("previous panicord ended while armed (crash, kill or OOM): triggering");
        trigger.fire(Reason::DaemonDied);
        // Only reached in a dry run: clear it, so the next dry run arms again.
        let _ = ArmedMarker::clear_left_behind(state_dir);
        return Ok(Outcome::Triggered(trigger.fired().unwrap_or(Reason::DaemonDied)));
    }

    // --- connect ---
    let port = panicor_link::serial::open_tty(&cfg.device)
        .map_err(|e| ArmError::Setup(format!("{}: {e}", cfg.device.display())))?;
    let deadline = Instant::now() + cfg.handshake_timeout();
    let mut session = Session::connect(Framed::new(port), tls, deadline)?;
    log::info(&format!(
        "device authenticated (TLS 1.3, identity and epoch pinned{})",
        if cfg.pki.ca_cert.is_some() { ", project CA chain" } else { "" }
    ));

    let device_cfg = cfg.device_config();
    session.send(&Message::Config(device_cfg))?;
    // Refusals end the session with a TLS close, so the device sees an orderly end.
    let status = session.recv(deadline)?;
    if let Err(e) = check_status(cfg, &mut record, status, &device_cfg) {
        session.close();
        return Err(e);
    }

    let mut csv = deps.telemetry_out.take();
    if let Some(out) = csv.as_mut() {
        let _ = writeln!(out, "{CSV_HEADER}");
    }
    let mut log_frame = |t: &Telemetry| {
        if let Some(out) = csv.as_mut() {
            let _ = writeln!(out, "{}", csv_line(t));
        }
        if let Some(ev) = &deps.events {
            let _ = ev.send(Event::Telemetry(t.seq));
        }
    };

    // --- baseline ---
    let mut tracker = Tracker { next_seq: 0, last_uptime: None };
    let baseline_end = Instant::now() + cfg.baseline_timeout();
    loop {
        if deps.stop.load(Ordering::SeqCst) {
            session.close();
            return Ok(Outcome::Stopped);
        }
        let d = (Instant::now() + cfg.timeout()).min(baseline_end);
        let t = match session.recv(d) {
            Ok(Message::Telemetry(t)) => t,
            Ok(_) => return Err(ArmError::Device("unexpected message during baseline".into())),
            Err(LinkError::Timeout) if Instant::now() >= baseline_end => {
                return Err(ArmError::Device("baseline did not complete in time".into()));
            }
            Err(LinkError::Interrupted) => continue,
            Err(e) => return Err(e.into()),
        };
        tracker.check(&t).map_err(|r| ArmError::Device(r.as_str().into()))?;
        log_frame(&t);
        match t.state {
            DeviceState::Baseline => continue,
            DeviceState::Quiet => break,
            other => {
                return Err(ArmError::Device(format!(
                    "device reported {other:?} ({}) during baseline",
                    reason::describe(t.reasons)
                )))
            }
        }
    }
    if deps.stop.load(Ordering::SeqCst) {
        session.close();
        return Ok(Outcome::Stopped);
    }

    // --- armed ---
    // Watchdog before the marker: if it cannot be opened, nothing is left behind.
    let watchdog: Option<Arc<dyn Watchdog>> = match &cfg.system.watchdog {
        Some(path) => Some(Arc::new(
            HwWatchdog::open(path, cfg.system.watchdog_timeout_s)
                .map_err(|e| ArmError::Setup(format!("watchdog {}: {e}", path.display())))?,
        )),
        None => None,
    };
    let marker = match ArmedMarker::set(state_dir) {
        Ok(m) => m,
        Err(e) => {
            if let Some(w) = &watchdog {
                w.close();
            }
            return Err(ArmError::Setup(format!("armed marker in {}: {e}", state_dir.display())));
        }
    };
    let monitor = Monitor::start(trigger.clone(), cfg.timeout(), watchdog.clone());
    let _inhibitor = if cfg.system.inhibit_suspend {
        match inhibit::Inhibitor::acquire() {
            Ok(i) => Some(i),
            Err(e) => {
                log::warn(&format!("could not block suspend: {e}"));
                None
            }
        }
    } else {
        None
    };
    log::warn(if cfg.dry_run { "ARMED (dry run: trigger only logs)" } else { "ARMED" });
    if let Some(ev) = &deps.events {
        let _ = ev.send(Event::Armed);
    }

    let mut last_ok = Instant::now();
    let fire = |r: Reason| {
        monitor.stop();
        trigger.fire(r);
        Ok(Outcome::Triggered(trigger.fired().unwrap_or(r)))
    };
    // Every return from here is an orderly end (a real trigger never gets back here).
    let mut armed_loop = || -> Result<Outcome, ArmError> { loop {
        if deps.stop.load(Ordering::SeqCst) {
            monitor.stop();
            // systemd sends this same SIGTERM for every reboot and power off, including ones
            // started without root, and a reboot keeps the keys in RAM.
            match (deps.shutdown)() {
                Ok(false) => {}
                Ok(true) => {
                    log::warn("stop signal is part of a system shutdown or reboot: not a disarm");
                    return fire(Reason::Shutdown);
                }
                Err(e) => {
                    log::warn(&format!("cannot rule out a system shutdown ({e}): not a disarm"));
                    return fire(Reason::Shutdown);
                }
            }
            log::info("stop requested: disarmed");
            session.close();
            return Ok(Outcome::Stopped);
        }
        if let Some(r) = trigger.fired() {
            // The monitor thread fired (timeout); in a dry run we end here.
            monitor.stop();
            return Ok(Outcome::Triggered(r));
        }
        let msg = match session.recv(last_ok + cfg.timeout()) {
            Ok(m) => m,
            Err(LinkError::Interrupted) => continue,
            Err(e) => {
                log::warn(&format!("link: {e}"));
                return fire(link_reason(&e));
            }
        };
        let t = match msg {
            Message::Telemetry(t) => t,
            _ => return fire(Reason::Protocol),
        };
        if let Err(r) = tracker.check(&t) {
            return fire(r);
        }
        match t.state {
            DeviceState::Quiet => {}
            DeviceState::Motion => {
                log::warn(&format!("motion: {}", reason::describe(t.reasons)));
                return fire(Reason::Motion);
            }
            DeviceState::SensorFault => {
                log::warn(&format!("sensor fault: {}", reason::describe(t.reasons)));
                return fire(Reason::SensorFault);
            }
            DeviceState::Baseline => return fire(Reason::UnexpectedBaseline),
        }
        last_ok = Instant::now();
        monitor.feed();
        log_frame(&t);
    } };
    let outcome = armed_loop();
    monitor.stop();
    if let Some(w) = &watchdog {
        w.close();
    }
    if let Err(e) = marker.clear() {
        log::warn(&format!("removing the armed marker: {e} (the next start will trigger)"));
    }
    outcome
}

/// STATUS: device result, configuration echo, then the device state against the record
/// (PLAN.md C14). An accepted state is written to the record.
fn check_status(
    cfg: &Config,
    record: &mut Record,
    status: Message,
    device_cfg: &panicor_proto::app::Config,
) -> Result<(), ArmError> {
    match status {
        Message::Status(s) if s.result != status_result::OK => {
            return Err(ArmError::Device(status_result::describe(s.result).into()));
        }
        Message::Status(s) if s.config_echo != device_cfg.encode() => {
            return Err(ArmError::Device("device applied a different configuration than requested".into()));
        }
        Message::Status(s) => {
            log::info(&format!(
                "device firmware {}.{}.{} accepted the configuration; boot {} session {} tamper {} flags {}",
                s.firmware[0],
                s.firmware[1],
                s.firmware[2],
                s.state.boot_count,
                s.state.session_count,
                s.state.tamper_count,
                state_flag::describe(s.state.flags)
            ));
            if let Err(r) = record.check(&s.state) {
                record.log(&cfg.system.record_dir, &format!("refused: {r}"));
                return Err(ArmError::Device(r.to_string()));
            }
            record.accept(&s.state);
            record.store(&cfg.system.record_dir).map_err(ArmError::Setup)?;
        }
        _ => return Err(ArmError::Device("expected STATUS".into())),
    }
    Ok(())
}

/// Independent liveness check on CLOCK_BOOTTIME: fires even if the main thread is stuck
/// in a write, and fires immediately after a resume from suspend.
struct Monitor {
    state: Arc<MonitorState>,
}

struct MonitorState {
    last_ok_ns: AtomicU64,
    stop: AtomicBool,
}

impl Monitor {
    fn start(trigger: Arc<Trigger>, timeout: Duration, watchdog: Option<Arc<dyn Watchdog>>) -> Self {
        let state = Arc::new(MonitorState { last_ok_ns: AtomicU64::new(clock::boottime_ns()), stop: AtomicBool::new(false) });
        let s = state.clone();
        let tick = (timeout / 10).clamp(Duration::from_millis(2), Duration::from_millis(20));
        let limit = (timeout + tick).as_nanos() as u64;
        let _ = thread::Builder::new().name("panicor-monitor".into()).spawn(move || {
            let mut suspend_ref = clock::suspended_ns();
            let mut fed = Instant::now();
            while !s.stop.load(Ordering::SeqCst) {
                thread::sleep(tick);
                // Fed from this thread: a frozen or killed process stops feeding.
                if let Some(w) = &watchdog {
                    if fed.elapsed() >= Duration::from_millis(500) {
                        w.feed();
                        fed = Instant::now();
                    }
                }
                let slept = clock::suspended_ns();
                if slept > suspend_ref + 500_000_000 {
                    log::warn("system was suspended while armed");
                    suspend_ref = slept;
                }
                let age = clock::boottime_ns().saturating_sub(s.last_ok_ns.load(Ordering::SeqCst));
                if age > limit && !s.stop.load(Ordering::SeqCst) {
                    trigger.fire(Reason::Timeout);
                    return;
                }
            }
        });
        Self { state }
    }

    fn feed(&self) {
        self.state.last_ok_ns.store(clock::boottime_ns(), Ordering::SeqCst);
    }

    fn stop(&self) {
        self.state.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop();
    }
}
