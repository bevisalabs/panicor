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

use panicor_link::role::CaRole;
use panicor_link::challenge;
use panicor_link::framed::Framed;
use panicor_link::record::{new_nonce, Record};
use panicor_link::session::Session;
use panicor_link::tls::{client_config, EpochPin, Identity};
use panicor_link::LinkError;
use panicor_proto::app::{reason, state_flag, status_result, DeviceState, Message, Telemetry};

use crate::config::Config;
use crate::guard::{ArmedMarker, HwWatchdog, Watchdog};
use crate::config::TriggerMode;
use crate::trigger::{PowerOff, Reason, Timing, Trigger, WipeStage};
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
    /// Every accepted telemetry frame (also the one that fires), for live tuning
    /// (`panicorctl control`, PLAN.md C27).
    pub frames: Option<Sender<Telemetry>>,
    /// Which shutdown systemd has queued (coordinated reboot/power-off, PLAN.md C20).
    pub queued: crate::ctl::QueuedProbe,
    /// Who may announce a shutdown on the control socket (0 = root; tests: their own uid).
    pub ctl_uid: u32,
    /// Take over the power button while armed (PLAN.md C21).
    pub power_key: bool,
    /// A failed arming fires the trigger when it shows evidence (or always in red mode,
    /// PLAN.md C34). The service sets it; tuning and tests that expect a refusal do not.
    pub arm_failure_triggers: bool,
}

/// Token generation hashes all images in the TEE; the whole fetch must end within this.
const ATTEST_TIMEOUT: Duration = Duration::from_secs(10);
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

/// Whether a failed arming points to an attack rather than to a missing or unready dongle
/// (PLAN.md C34, Q13): authentication, the record checks, the dongle's refusals, motion or a
/// fault in the baseline, a link error after the TLS handshake. "No dongle", no answer and
/// configuration or disk errors do not.
pub fn is_evidence(e: &ArmError, answered: bool) -> bool {
    match e {
        ArmError::Setup(_) => false,
        ArmError::Device(_) => true,
        ArmError::Link(LinkError::Tls(_)) => true,
        ArmError::Link(_) => answered,
    }
}

pub fn run(cfg: &Config, deps: Deps) -> Result<Outcome, ArmError> {
    let triggers = deps.arm_failure_triggers;
    let mut trigger = None;
    let mut answered = false;
    match run_inner(cfg, deps, &mut trigger, &mut answered) {
        Err(e) if triggers && (cfg.system.red_mode || is_evidence(&e, answered)) => match trigger {
            Some(t) => {
                let why = if is_evidence(&e, answered) { "" } else { " (red mode)" };
                log::warn(&format!("arming failed{why}: {e}: triggering"));
                t.fire(Reason::ArmFailed);
                Ok(Outcome::Triggered(t.fired().unwrap_or(Reason::ArmFailed)))
            }
            None => Err(e),
        },
        r => r,
    }
}

fn run_inner(
    cfg: &Config,
    mut deps: Deps,
    trigger_out: &mut Option<Arc<Trigger>>,
    answered: &mut bool,
) -> Result<Outcome, ArmError> {
    // --- prepare everything the trigger needs before touching the device ---
    let device = cfg.device_identity().map_err(ArmError::Setup)?;
    // PLAN.md C30b: a release CA arms only a locked-down dongle (checked on its STATUS).
    let role = panicor_link::role::of_ca_cert(cfg.pki.ca_cert.as_deref()).map_err(ArmError::Setup)?;
    let mut record = Record::load(&cfg.system.record_dir, &device).map_err(ArmError::Setup)?;
    // The reason of the trigger that powered the machine off last (C49).
    if deps.power_key {
        if let Some((reason, secs)) = crate::note::take() {
            let line = format!("the last trigger (unix time {secs}) was: {}", reason.as_str());
            log::warn(&line);
            record.log(&cfg.system.record_dir, &format!("TRIGGER (at unix time {secs}): {}", reason.as_str()));
        }
    }
    let identity = Identity::load(cfg.pki.ca_cert.as_deref(), &cfg.pki.host_cert, &cfg.pki.host_key)
        .map_err(ArmError::Setup)?;
    let tls = client_config(&identity, device, EpochPin::Expect(record.epoch))
        .map_err(|e| ArmError::Setup(e.to_string()))?;
    let wipe = WipeStage::prepare(&cfg.trigger.dm_crypt, cfg.dry_run)
        .map_err(|e| ArmError::Setup(format!("dm-crypt: {e}")))?;
    let t = &cfg.trigger;
    let drop = match t.drop_cache {
        crate::config::DropCache::On => true,
        crate::config::DropCache::Off => false,
        crate::config::DropCache::Auto => crate::poweroff::init_on_free_active(),
    };
    let timing = match t.mode {
        TriggerMode::Protect => Timing::bounded(t.sync_ms, t.power_off_ms, t.retry_ms),
        TriggerMode::Demo => {
            log::warn("trigger.mode = demo: sync until done before the wipe, NOT protected in time");
            Timing::demo(t.retry_ms)
        }
    }
    .with_drop_cache(drop);
    log::info(&format!(
        "page cache after the wipe: {}",
        if drop { "emptied (bounded by power_off_ms)" } else { "kept (trigger.drop_cache; auto needs init_on_free=1)" }
    ));
    // The service keeps the trigger's reason across the power-off (C49); a tuning session not.
    let note = if deps.power_key { crate::note::Note::efi() } else { None };
    let trigger = Arc::new(
        Trigger::prepare_with_note(
            std::mem::replace(&mut deps.power, Box::new(crate::trigger::DryRunPowerOff)),
            wipe,
            timing,
            !cfg.dry_run,
            Some(Duration::from_millis(t.rescan_ms.into())),
            note,
        )
        .map_err(|e| ArmError::Setup(format!("trigger: {e}")))?,
    );
    log::info(&format!("key wipe stage: {}", trigger.describe_wipe()));
    *trigger_out = Some(trigger.clone());
    let coord = crate::ctl::Coordination::new(std::mem::replace(&mut deps.queued, Box::new(|| None)));
    let armed = Arc::new(AtomicBool::new(false));
    let _ctl = match crate::ctl::Server::start(&cfg.system.state_dir, coord.clone(), armed.clone(), deps.ctl_uid) {
        Ok(s) => Some(s),
        Err(e) => {
            log::warn(&format!("control socket in {}: {e} (panicorctl unavailable)", cfg.system.state_dir.display()));
            None
        }
    };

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
    *answered = true;
    // The device's log, over the authenticated session only (PLAN.md C31).
    session.set_log_sink(|l| {
        let lost = if l.dropped > 0 { format!(" ({} earlier line(s) lost on the device)", l.dropped) } else { String::new() };
        let line = format!("device: {}{lost}", l.text);
        if matches!(l.level, 'E' | 'W') {
            log::warn(&line)
        } else {
            log::info(&line)
        }
    });
    log::info(&format!(
        "device authenticated (TLS 1.3, identity and epoch pinned{})",
        if cfg.pki.ca_cert.is_some() { ", project CA chain" } else { "" }
    ));

    let ek = session.peer_point().ok_or_else(|| ArmError::Device("device presented no P-256 epoch key".into()))?;

    // The USB path against the pinned one (PLAN.md C34 #8): TLS cannot see an extender.
    let mut link = LinkInfo::default();
    match panicor_link::usbpath::UsbPath::of_tty(&cfg.device) {
        Ok(p) => {
            link.hubs = p.hubs();
            match record.usb_path.clone() {
                None => {
                    log::info(&format!("USB path pinned now (none in the record): {}", p.pinned()));
                    record.usb_path = Some(p.pinned());
                    link.usb = "pinned now".into();
                }
                Some(pin) => {
                    let v = p.compare(&pin);
                    link.usb = v.to_string();
                    if v != panicor_link::usbpath::Verdict::Same && cfg.link.topology != crate::config::Topology::Off {
                        let msg = format!("USB path: {v} (now {}, pinned {pin})", p.pinned());
                        if cfg.link.topology == crate::config::Topology::Refuse {
                            session.close();
                            return Err(ArmError::Device(msg));
                        }
                        log::warn(&msg);
                    }
                }
            }
        }
        Err(e) => {
            link.usb = format!("unknown ({e})");
            log::info(&format!("USB path not checked: {e}"));
        }
    }

    // --- attestation (PLAN.md C46): which bootloader, TEE and app the device runs. Before
    // CONFIG: the session is not counted yet and the device's sensor is not running.
    if let Err(e) = attest_device(&mut session, &mut record, cfg) {
        record.log(&cfg.system.record_dir, &format!("refused: {e}"));
        session.close();
        return Err(e);
    }

    // The nonce is durable before the device can count this session (PLAN.md C17): after a
    // crash at any later point, this host can still show that the session was its own.
    let nonce = new_nonce();
    if let Err(r) = record.begin(nonce) {
        record.log(&cfg.system.record_dir, &format!("refused: {r}"));
        session.close();
        return Err(ArmError::Device(r.to_string()));
    }
    if let Err(e) = record.store(&cfg.system.record_dir) {
        session.close();
        return Err(ArmError::Setup(e));
    }
    // The sensor label (PLAN.md C34 #3): requested only while none is pinned.
    let label_req = if record.sensor_label.is_none() { panicor_link::record::new_label() } else { [0; 16] };
    let device_cfg = cfg.device_config_labelled(nonce, label_req);
    session.send(&Message::Config(device_cfg))?;
    // Refusals end the session with a TLS close, so the device sees an orderly end.
    // Writing the sensor label resets the sensor once more (about 2 s, PLAN.md C34 #3).
    let status_deadline = if label_req == [0; 16] { deadline } else { deadline + Duration::from_secs(5) };
    let status = session.recv(status_deadline)?;
    if let Err(e) = check_status(cfg, role, &mut record, status, &device_cfg, &nonce, label_req) {
        session.close();
        return Err(e);
    }

    let mut csv = deps.telemetry_out.take();
    if let Some(out) = csv.as_mut() {
        let _ = writeln!(out, "{CSV_HEADER}");
    }
    let frames = deps.frames.take();
    let mut log_frame = |t: &Telemetry| {
        if let Some(out) = csv.as_mut() {
            let _ = writeln!(out, "{}", csv_line(t));
        }
        if let Some(f) = &frames {
            let _ = f.send(*t);
        }
        if let Some(ev) = &deps.events {
            let _ = ev.send(Event::Telemetry(t.seq));
        }
    };

    // --- baseline ---
    let mut tracker = Tracker { next_seq: 0, last_uptime: None };
    let mut checks = crate::plaus::Checks::new(crate::plaus::Limits::from_config(cfg));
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
            DeviceState::Quiet => {
                checks.baseline_field(&t).map_err(ArmError::Device)?;
                break;
            }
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

    // --- first epoch key challenge, before arming ---
    let c = challenge::new_challenge();
    let c_sent = Instant::now();
    session.send(&Message::Challenge(c))?;
    let c_deadline = Instant::now() + cfg.challenge_timeout();
    loop {
        match session.recv((Instant::now() + cfg.timeout()).min(c_deadline)) {
            Ok(Message::Telemetry(t)) => {
                tracker.check(&t).map_err(|r| ArmError::Device(r.as_str().into()))?;
                if t.state != DeviceState::Quiet {
                    return Err(ArmError::Device(format!("device reported {:?} before arming", t.state)));
                }
                log_frame(&t);
            }
            Ok(Message::Response(sig)) if challenge::verify(&ek, &c, &sig) => {
                let rtt = c_sent.elapsed().as_millis() as u32;
                link.rtt(rtt);
                match record.rtt_ms {
                    None => {
                        record.rtt_ms = Some(rtt);
                        log::info(&format!("challenge round trip {rtt} ms pinned now"));
                        if let Err(e) = record.store_bounded(&cfg.system.record_dir, RECORD_SYNC_LIMIT) {
                            log::warn(&format!("device record: {e}"));
                        }
                    }
                    Some(pin) if rtt > rtt_limit(pin) => log::warn(&format!(
                        "challenge round trip {rtt} ms, pinned {pin} ms: a relay or extender in between?"
                    )),
                    Some(_) => {}
                }
                link.rtt_pinned = record.rtt_ms;
                break;
            }
            Ok(_) => return Err(ArmError::Device("wrong answer to the epoch key challenge".into())),
            Err(LinkError::Interrupted) => continue,
            Err(LinkError::Timeout) if Instant::now() >= c_deadline => {
                return Err(ArmError::Device("epoch key challenge not answered in time".into()));
            }
            Err(e) => return Err(e.into()),
        }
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
    // Armed for real (the service; a tuning session has no power button): no SysRq reboot
    // past the trigger (scan F7); restored at a clean disarm.
    let sysrq = if cfg.dry_run || !deps.power_key {
        None
    } else {
        match crate::sysrq::Guard::arm() {
            Ok(g) => {
                if let Some(old) = g.changed_from() {
                    log::info(&format!("SysRq: reboot, signal, SAK and dump keys off while armed (kernel.sysrq {old} -> {})", crate::sysrq::without_risky(old)));
                }
                Some(g)
            }
            Err(e) => {
                log::warn(&format!("SysRq: kernel.sysrq could not be restricted ({e}): Alt+SysRq+B still reboots past the trigger"));
                None
            }
        }
    };
    // Coordinated reboot/power-off: the button and panicorctl announce, systemd confirms.
    let power_key = deps.power_key
        && match crate::powerkey::watch({
            let (armed, trigger) = (armed.clone(), trigger.clone());
            move || {
                // Every press while armed (C37): a tap and a hold look the same on ACPI
                // buttons, and a hold cuts the power with the keys in RAM. The coordinated
                // power-off is panicorctl's.
                if armed.load(Ordering::SeqCst) {
                    log::warn("power button pressed while armed: triggering");
                    trigger.fire(Reason::PowerKey);
                }
            }
        }) {
            Ok(0) => {
                log::warn("power button: no input device sends KEY_POWER here: a press is left to logind, a hold cuts the power without a trigger");
                false
            }
            Ok(_) => true,
            Err(e) => {
                log::warn(&format!("power button: {e} (left to logind)"));
                false
            }
        };
    // Armed for real: reboot/power-off go through panicorctl. A dry run keeps the block too
    // while it watches the power button (else logind would act on a test press), but a tuning
    // session (no power button) must not tell logind "panicor is armed".
    let _shutdown_inhibitor = if !cfg.dry_run || deps.power_key {
        match inhibit::Inhibitor::acquire_shutdown(power_key) {
            Ok(i) => Some(i),
            Err(e) => {
                log::warn(&format!("could not block reboot/power-off through logind: {e}"));
                None
            }
        }
    } else {
        None
    };
    armed.store(true, Ordering::SeqCst);
    let cap = Duration::from_secs(cfg.system.shutdown_cap_s.into());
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
    let hotplug = cfg.trigger.on_hotplug.then(|| crate::hotplug::Watch::start(std::path::Path::new("/")));
    let mut next_hotplug = Instant::now();
    // Epoch key challenge: at most one outstanding, a new one `challenge_interval` after the
    // last correct answer.
    let mut open_challenge: Option<([u8; 32], Instant)> = None;
    let mut challenge_sent = Instant::now();
    let mut next_publish = Instant::now();
    coord.set_link(link.line());
    let mut next_challenge = Instant::now() + cfg.challenge_interval();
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
            // started without root, and a reboot keeps the keys in RAM. Only a shutdown root
            // announced (panicorctl) and systemd then queued disarms; the shutdown hook wipes
            // the keys at its end.
            let shutting_down = match (deps.shutdown)() {
                Ok(s) => s,
                Err(e) => {
                    log::warn(&format!("cannot rule out a system shutdown ({e})"));
                    true
                }
            };
            if shutting_down {
                match coord.confirmed() {
                    Some((k, _)) => log::warn(&format!("coordinated {}: disarmed (announced by root)", k.as_str())),
                    None => {
                        log::warn("stop signal is part of an unannounced system shutdown or reboot: not a disarm");
                        return fire(Reason::Shutdown);
                    }
                }
            }
            log::info("stop requested: disarmed");
            session.close();
            return Ok(Outcome::Stopped);
        }
        if coord.confirmed().is_some_and(|(_, since)| since.elapsed() > cap) {
            log::warn("coordinated shutdown takes too long (system.shutdown_cap_s)");
            return fire(Reason::ShutdownTimeout);
        }
        if let Some(p) = coord.physical() {
            let reason = match p {
                crate::ctl::Physical::Suspend => Reason::Suspend,
                crate::ctl::Physical::CtrlAltDel => Reason::CtrlAltDel,
            };
            log::warn(&format!("{}: triggering", reason.as_str()));
            return fire(reason);
        }
        if let Some(r) = trigger.fired() {
            // The monitor thread fired (timeout): wait for the power-off like any caller (for
            // real it never returns), then end the dry run.
            return fire(r);
        }
        let now = Instant::now();
        if let Some(w) = hotplug.as_ref().filter(|_| now >= next_hotplug) {
            next_hotplug = now + HOTPLUG_POLL;
            let new = w.new_devices();
            if !new.is_empty() {
                log::warn(&format!("device plugged in while armed: {}", new.join(", ")));
                return fire(Reason::Hotplug);
            }
        }
        match open_challenge {
            Some((_, until)) if now >= until => {
                log::warn("epoch key challenge not answered in time");
                return fire(Reason::Challenge);
            }
            None if now >= next_challenge => {
                let c = challenge::new_challenge();
                if let Err(e) = session.send(&Message::Challenge(c)) {
                    log::warn(&format!("link: {e}"));
                    return fire(link_reason(&e));
                }
                open_challenge = Some((c, now + cfg.challenge_timeout()));
                challenge_sent = now;
            }
            _ => {}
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
            Message::Response(sig) => match open_challenge.take() {
                Some((c, _)) if challenge::verify(&ek, &c, &sig) => {
                    let rtt = challenge_sent.elapsed().as_millis() as u32;
                    link.rtt(rtt);
                    if link.rtt_pinned.is_some_and(|p| rtt > rtt_limit(p)) {
                        log::warn(&format!("challenge round trip {rtt} ms, pinned {} ms", link.rtt_pinned.unwrap_or(0)));
                    }
                    next_challenge = Instant::now() + cfg.challenge_interval();
                    continue;
                }
                _ => {
                    log::warn("wrong or unexpected answer to the epoch key challenge");
                    return fire(Reason::Challenge);
                }
            },
            _ => return fire(Reason::Protocol),
        };
        if let Err(r) = tracker.check(&t) {
            return fire(r);
        }
        // Before the state check: the frame that fires is in the CSV too.
        log_frame(&t);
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
        let now = Instant::now();
        if let Err(r) = checks.frame(&t, now) {
            log::warn(&format!("{}: {}", r.as_str(), host_detail(r, &t)));
            return fire(r);
        }
        link.lag(checks.current_lag_ms(&t, now));
        if now >= next_publish {
            next_publish = now + Duration::from_secs(1);
            coord.set_link(link.line());
        }
        last_ok = Instant::now();
        monitor.feed();
    } };
    let outcome = armed_loop();
    std::mem::drop(armed_loop);
    if cfg.dry_run && matches!(outcome, Ok(Outcome::Triggered(_))) {
        // Dry run only (for real the machine is off by now): end the session in order, so the
        // device stops at once and is ready for the next HELLO (tuning re-arms right away).
        session.close();
    }
    armed.store(false, Ordering::SeqCst);
    // never after a trigger: the time until the power-off stays without SysRq reboot
    if let (Some(g), false) = (&sysrq, matches!(outcome, Ok(Outcome::Triggered(_)))) {
        if let Err(e) = g.restore() {
            log::warn(&format!("SysRq: earlier kernel.sysrq not restored: {e}"));
        }
    }
    monitor.stop();
    if let Some(w) = &watchdog {
        w.close();
    }
    if let Err(e) = marker.clear() {
        log::warn(&format!("removing the armed marker: {e} (the next start will trigger)"));
    }
    outcome
}

fn host_detail(r: Reason, t: &Telemetry) -> String {
    match r {
        Reason::MagRange => format!("{:.0} µT", crate::plaus::field_ut(t)),
        Reason::HostMotion => format!(
            "frame maxima gyro {} accel {} tilt {} orientation {} magnetic {} above the host's thresholds",
            t.gyro_max_mrad_s, t.accel_max_mm_s2, t.tilt_max_mdeg, t.orientation_max_mdeg, t.mag_delta_max_cut
        ),
        _ => format!("seq {} uptime {} ms", t.seq, t.uptime_ms),
    }
}

/// A challenge round trip above twice the pinned one plus 20 ms is reported.
fn rtt_limit(pinned: u32) -> u32 {
    pinned.saturating_mul(2).saturating_add(20)
}

/// The link as `panicorctl control` shows it (control socket `link`).
#[derive(Default)]
struct LinkInfo {
    usb: String,
    hubs: usize,
    rtt_last: Option<u32>,
    rtt_min: Option<u32>,
    rtt_max: Option<u32>,
    rtt_pinned: Option<u32>,
    lag: i64,
    lag_max: i64,
}

impl LinkInfo {
    fn rtt(&mut self, ms: u32) {
        self.rtt_last = Some(ms);
        self.rtt_min = Some(self.rtt_min.map_or(ms, |m| m.min(ms)));
        self.rtt_max = Some(self.rtt_max.map_or(ms, |m| m.max(ms)));
    }

    fn lag(&mut self, ms: i64) {
        self.lag = ms;
        self.lag_max = self.lag_max.max(ms);
    }

    fn line(&self) -> String {
        let o = |v: Option<u32>| v.map(|x| x.to_string()).unwrap_or_else(|| "-".into());
        format!(
            "hubs={} rtt_last={} rtt_min={} rtt_max={} rtt_pinned={} lag={} lag_max={} usb={}",
            self.hubs,
            o(self.rtt_last),
            o(self.rtt_min),
            o(self.rtt_max),
            o(self.rtt_pinned),
            self.lag,
            self.lag_max,
            self.usb.replace(' ', "_")
        )
    }
}

const HOTPLUG_POLL: Duration = Duration::from_millis(250);

const RECORD_SYNC_LIMIT: Duration = Duration::from_secs(2);

/// Attestation before arming (PLAN.md C46, docs/protocol.md "Attestation"): fetches the
/// bundle for a fresh nonce, verifies it against the device key the TLS session pinned and
/// checks the firmware digests against the record (pinned at the first good attestation,
/// replaced by this host's updates). A device that attested once must keep doing so.
fn attest_device<F: std::io::Read + std::io::Write + std::os::fd::AsRawFd>(
    session: &mut Session<F>,
    record: &mut Record,
    cfg: &Config,
) -> Result<(), ArmError> {
    let ik = session
        .peer_ik_point()
        .ok_or_else(|| ArmError::Device("attestation: no device key in the session chain".into()))?;
    let nonce = challenge::new_challenge();
    use panicor_link::attest::FetchError;
    let fetched = panicor_link::attest::fetch(session, &nonce, Instant::now() + ATTEST_TIMEOUT).map_err(|e| match e {
        FetchError::Link(e) => ArmError::Link(e),
        FetchError::Device(s) => ArmError::Device(s),
    });
    let bundle = match fetched? {
        Some(b) => b,
        None if !record.attests => {
            log::info("attestation: the device firmware has no ESP-TEE (not attested)");
            return Ok(());
        }
        None => {
            return Err(ArmError::Device(format!(
                "attestation: {} (this device attested before)",
                panicor_proto::app::attest::describe(panicor_proto::app::attest::UNSUPPORTED)
            )))
        }
    };
    let claims = panicor_link::attest::verify(&bundle, &ik, &nonce).map_err(ArmError::Device)?;
    let pinned = panicor_link::attest::check(&claims, &record.attest).map_err(ArmError::Device)?;
    if pinned != record.attest || !record.attests {
        log::info(&format!(
            "attestation: firmware digests pinned now (bootloader {}, TEE {} {}, app {} {})",
            short(&claims.bootloader.digest),
            claims.tee.version,
            short(&claims.tee.digest),
            claims.app.version,
            short(&claims.app.digest)
        ));
        record.attest = pinned;
        record.attests = true;
        record.store(&cfg.system.record_dir).map_err(ArmError::Setup)?;
    } else {
        log::info(&format!("attestation ok (app {}, TEE {})", claims.app.version, claims.tee.version));
    }
    Ok(())
}

fn short(d: &[u8; 32]) -> String {
    d[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// STATUS: device result, configuration echo, then the device state against the record
/// (PLAN.md C14). An accepted state is written to the record.
fn check_status(
    cfg: &Config,
    role: CaRole,
    record: &mut Record,
    status: Message,
    device_cfg: &panicor_proto::app::Config,
    nonce: &[u8; 16],
    label_req: [u8; 16],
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
            let missing = state_flag::release_missing(s.state.flags);
            match (role, missing.is_empty()) {
                (CaRole::Release, false) => {
                    let r = format!(
                        "the dongle is not in the release state (missing: {}); this host's CA is a release CA and \
                         arms only locked-down dongles",
                        missing.join(", ")
                    );
                    record.log(&cfg.system.record_dir, &format!("refused: {r}"));
                    return Err(ArmError::Device(r));
                }
                (CaRole::Dev, false) => log::warn(&format!(
                    "development dongle (missing for release: {}): trusted only because this host's CA is a dev CA",
                    missing.join(", ")
                )),
                _ => {}
            }
            let chain = match record.check_with(&s, nonce, cfg.link.power_ups.policy()) {
                Ok(c) => {
                    if let Some((last, now)) = c.tolerated {
                        let w = format!(
                            "dongle powered up {} time(s) outside this host's sessions (boot count {now} after {last}): \
                             counted, not refused (link.power_ups = \"any\")",
                            now - last - 1
                        );
                        log::info(&w);
                        record.log(&cfg.system.record_dir, &w);
                    }
                    c.chain
                }
                Err(r) => {
                    record.log(&cfg.system.record_dir, &format!("refused: {r}"));
                    return Err(ArmError::Device(r.to_string()));
                }
            };
            // The motion sensor's label (PLAN.md C34 #3): another BNO085 or an emulator that
            // did not copy it shows up here.
            use panicor_link::record::LabelCheck;
            match panicor_link::record::check_label(record.sensor_label, label_req, s.sensor_label) {
                LabelCheck::Match => {}
                c @ LabelCheck::Mismatch { .. } => {
                    record.log(&cfg.system.record_dir, &format!("refused: {c}"));
                    return Err(ArmError::Device(c.to_string()));
                }
                c @ LabelCheck::NotWritten => log::warn(&c.to_string()),
                c @ (LabelCheck::PinNew(l) | LabelCheck::AdoptExisting(l)) => {
                    log::info(&c.to_string());
                    record.sensor_label = Some(l);
                }
            }
            record.accept(&s.state, chain);
            // Bounded (PLAN.md C17): a hanging disk must not block arming; if the write is
            // lost, the pending nonce on disk still explains this session next time.
            match record.store_bounded(&cfg.system.record_dir, RECORD_SYNC_LIMIT) {
                Ok(true) => {}
                Ok(false) => log::warn("device record not yet on disk after 2 s (the write goes on)"),
                Err(e) => return Err(ArmError::Setup(e)),
            }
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
