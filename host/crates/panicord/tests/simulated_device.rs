//! Integration tests: the real daemon logic against the simulated device over a pty.
//! Power-off is a probe; dm-crypt is disabled; nothing here can affect the test machine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use panicor_sim::testpki::TestPki;
use panicor_sim::{Command, Quirks, SimHandle, Store};
use panicord::config::Config;
use panicord::daemon::{self, ArmError, Deps, Event, Outcome};
use panicord::trigger::{PowerOff, Reason};

struct Probe(Arc<AtomicUsize>);
impl PowerOff for Probe {
    fn power_off(&self, _: Reason) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Per-test directory for the armed marker (inside the test's tmp dir, not wiped again).
fn state_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).join("run")
}

fn config(pki: &TestPki, device: &Path, pin: &str, state: &Path, extra: &str) -> Config {
    let text = format!(
        r#"
device = "{dev}"
dry_run = true
[pki]
ca_cert = "{ca}"
host_cert = "{hc}"
host_key = "{hk}"
device_fingerprint = "{pin}"
[link]
timeout_ms = 120
handshake_timeout_ms = 5000
[detection]
frame_rate_hz = 50
sensor_rate_hz = 100
baseline_samples = 10
[trigger]
dm_crypt = "none"
deadline_ms = 50
[system]
mlock = false
state_dir = "{state}"
{extra}
"#,
        state = state.display(),
        dev = device.display(),
        ca = pki.ca_cert.display(),
        hc = pki.host_cert.display(),
        hk = pki.host_key.display(),
    );
    Config::parse(&text).expect("valid test config")
}

struct Run {
    sim: SimHandle,
    daemon: JoinHandle<Result<Outcome, ArmError>>,
    events: mpsc::Receiver<Event>,
    stop: Arc<AtomicBool>,
    /// What the shutdown probe answers: NOT_SHUTTING_DOWN, SHUTTING_DOWN or UNKNOWN.
    shutdown: Arc<AtomicU8>,
    power_offs: Arc<AtomicUsize>,
}

const NOT_SHUTTING_DOWN: u8 = 0;
const SHUTTING_DOWN: u8 = 1;
const UNKNOWN: u8 = 2;

fn start(name: &str, store: impl FnOnce(&TestPki) -> Store, quirks: Quirks, pin: Option<&str>) -> Run {
    start_with(name, store, quirks, pin, "")
}

/// `extra`: additional lines for the [system] section.
fn start_with(
    name: &str,
    store: impl FnOnce(&TestPki) -> Store,
    quirks: Quirks,
    pin: Option<&str>,
    extra: &str,
) -> Run {
    let pki = TestPki::generate(&tmp(name));
    let sim = panicor_sim::spawn(store(&pki), quirks).unwrap();
    let cfg = config(&pki, &sim.path, pin.unwrap_or(&pki.device_fingerprint), &state_dir(name), extra);
    let (etx, erx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let power_offs = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(AtomicU8::new(NOT_SHUTTING_DOWN));
    let answer = shutdown.clone();
    let deps = Deps {
        power: Box::new(Probe(power_offs.clone())),
        stop: stop.clone(),
        shutdown: Box::new(move || match answer.load(Ordering::SeqCst) {
            NOT_SHUTTING_DOWN => Ok(false),
            SHUTTING_DOWN => Ok(true),
            _ => Err(std::io::Error::other("test: state unknown")),
        }),
        events: Some(etx),
        telemetry_out: None,
    };
    let daemon = thread::spawn(move || daemon::run(&cfg, deps));
    Run { sim, daemon, events: erx, stop, shutdown, power_offs }
}

fn armed(name: &str) -> Run {
    let r = start(name, TestPki::device_store, Quirks::default(), None);
    wait_armed(&r);
    r
}

fn wait_armed(r: &Run) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match r.events.recv_timeout(left) {
            Ok(Event::Armed) => return,
            Ok(_) => continue,
            Err(_) => panic!("daemon did not arm"),
        }
    }
}

/// Let a few quiet frames pass while armed.
fn settle(r: &Run) {
    let mut n = 0;
    while n < 5 {
        if let Ok(Event::Telemetry(_)) = r.events.recv_timeout(Duration::from_secs(2)) {
            n += 1;
        } else {
            panic!("no telemetry while armed");
        }
    }
}

fn outcome(r: Run) -> (Result<Outcome, ArmError>, usize) {
    let res = r.daemon.join().expect("daemon thread");
    // The deadline thread may power off slightly later.
    thread::sleep(Duration::from_millis(100));
    let n = r.power_offs.load(Ordering::SeqCst);
    drop(r.sim);
    (res, n)
}

fn expect_trigger(name: &str, cmd: Command, reason: Reason) {
    let r = armed(name);
    settle(&r);
    r.sim.send(cmd);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(reason), "{name}");
    assert_eq!(n, 1, "{name}: exactly one power off");
}

#[test]
fn arms_and_disarms_cleanly() {
    let r = armed("disarm");
    settle(&r);
    r.stop.store(true, Ordering::SeqCst);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Stopped);
    assert_eq!(n, 0, "a clean stop must not power off");
}

fn stop_while(name: &str, state: u8) {
    let r = armed(name);
    settle(&r);
    r.shutdown.store(state, Ordering::SeqCst);
    r.stop.store(true, Ordering::SeqCst);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::Shutdown), "{name}");
    assert_eq!(n, 1, "{name}: exactly one power off");
}

#[test]
fn stop_during_system_shutdown_triggers() {
    stop_while("stop-in-shutdown", SHUTTING_DOWN);
}

#[test]
fn stop_with_unknown_shutdown_state_triggers() {
    stop_while("stop-state-unknown", UNKNOWN);
}

#[test]
fn motion_triggers() {
    expect_trigger("motion", Command::Motion, Reason::Motion);
}

#[test]
fn sensor_fault_triggers() {
    expect_trigger("sensor-fault", Command::SensorFault, Reason::SensorFault);
}

#[test]
fn magnetic_change_while_armed_triggers() {
    expect_trigger("magnetic", Command::Magnetic, Reason::Motion);
}

#[test]
fn tamper_while_armed_triggers() {
    expect_trigger("tamper", Command::Tamper, Reason::SensorFault);
}

#[test]
fn silence_triggers_timeout() {
    expect_trigger("stall", Command::Stall, Reason::Timeout);
}

#[test]
fn sequence_gap_triggers() {
    expect_trigger("seq-gap", Command::SkipSeq, Reason::Sequence);
}

#[test]
fn repeated_sequence_triggers() {
    expect_trigger("seq-repeat", Command::RepeatSeq, Reason::Sequence);
}

#[test]
fn baseline_while_armed_triggers() {
    expect_trigger("rebaseline", Command::Baseline, Reason::UnexpectedBaseline);
}

#[test]
fn unplugging_triggers() {
    expect_trigger("unplug", Command::Disconnect, Reason::LinkLost);
}

#[test]
fn tls_close_triggers() {
    expect_trigger("close", Command::CloseTls, Reason::PeerClosed);
}

#[test]
fn garbage_on_the_link_triggers() {
    let r = armed("garbage");
    settle(&r);
    r.sim.send(Command::Garbage);
    let (res, n) = outcome(r);
    assert!(matches!(res.unwrap(), Outcome::Triggered(Reason::Protocol | Reason::Tls)));
    assert_eq!(n, 1);
}

fn expect_arm_failure(name: &str, store: impl FnOnce(&TestPki) -> Store, quirks: Quirks, pin: Option<&str>) -> String {
    let r = start(name, store, quirks, pin);
    let (res, n) = outcome(r);
    assert_eq!(n, 0, "{name}: arming failures must never power off");
    match res {
        Err(e) => e.to_string(),
        Ok(o) => panic!("{name}: expected arming failure, got {o:?}"),
    }
}

#[test]
fn wrong_pin_refuses_to_arm() {
    let e = expect_arm_failure("wrong-pin", TestPki::device_store, Quirks::default(), Some(&"ab".repeat(32)));
    assert!(e.contains("TLS"), "{e}");
}

#[test]
fn impostor_with_same_ca_refuses_to_arm() {
    let e = expect_arm_failure("impostor", TestPki::impostor_store, Quirks::default(), None);
    assert!(e.contains("TLS"), "{e}");
}

#[test]
fn device_that_does_not_trust_this_host_refuses() {
    let e = expect_arm_failure(
        "host-not-pinned",
        |p| {
            let mut s = p.device_store();
            s.host_pin = Some([7u8; 32]);
            s
        },
        Quirks::default(),
        None,
    );
    assert!(e.contains("link"), "{e}");
}

#[test]
fn unprovisioned_device_refuses() {
    let e = expect_arm_failure("unprovisioned", |_| Store::default(), Quirks::default(), None);
    assert!(e.contains("not provisioned"), "{e}");
}

#[test]
fn config_echo_mismatch_refuses() {
    let e = expect_arm_failure("bad-echo", TestPki::device_store, Quirks { bad_echo: true, ..Default::default() }, None);
    assert!(e.contains("different configuration"), "{e}");
}

#[test]
fn tampered_device_refuses() {
    let e = expect_arm_failure("tampered", TestPki::device_store, Quirks { tampered: true, ..Default::default() }, None);
    assert!(e.contains("tampering"), "{e}");
}

#[test]
fn rejected_config_refuses() {
    let e =
        expect_arm_failure("reject", TestPki::device_store, Quirks { reject_config: true, ..Default::default() }, None);
    assert!(e.contains("rejected"), "{e}");
}

#[test]
fn endless_baseline_refuses() {
    let e = expect_arm_failure(
        "stuck-baseline",
        TestPki::device_store,
        Quirks { stuck_in_baseline: true, ..Default::default() },
        None,
    );
    assert!(e.contains("baseline"), "{e}");
}

// --- daemon death while armed (TODO-SEC.md item 5) ---

#[test]
fn marker_exists_while_armed_and_is_removed_on_disarm() {
    let r = armed("marker-disarm");
    settle(&r);
    assert!(state_dir("marker-disarm").join("armed").exists(), "marker while armed");
    r.stop.store(true, Ordering::SeqCst);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Stopped);
    assert_eq!(n, 0);
    assert!(!state_dir("marker-disarm").join("armed").exists(), "marker removed on disarm");
}

#[test]
fn marker_left_behind_triggers_instead_of_arming() {
    let name = "marker-left";
    let dir = state_dir(name);
    // A marker as a killed instance leaves it (start_with() would wipe the test dir).
    let _ = std::fs::remove_dir_all(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("armed"), b"4242\n").unwrap();
    let r = start_with_kept(name, &dir);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::DaemonDied));
    assert_eq!(n, 1, "exactly one power off");
    assert!(!dir.join("armed").exists(), "dry run clears the marker after acting on it");
}

/// Like start(), but keeps an existing state dir (the marker planted by the test).
fn start_with_kept(name: &str, state: &Path) -> Run {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).join("pki");
    std::fs::create_dir_all(&base).unwrap();
    let pki = TestPki::generate(&base);
    let sim = panicor_sim::spawn(TestPki::device_store(&pki), Quirks::default()).unwrap();
    let cfg = config(&pki, &sim.path, &pki.device_fingerprint, state, "");
    let (etx, erx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let power_offs = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(AtomicU8::new(NOT_SHUTTING_DOWN));
    let deps = Deps {
        power: Box::new(Probe(power_offs.clone())),
        stop: stop.clone(),
        shutdown: Box::new(|| Ok(false)),
        events: Some(etx),
        telemetry_out: None,
    };
    let daemon = thread::spawn(move || daemon::run(&cfg, deps));
    Run { sim, daemon, events: erx, stop, shutdown, power_offs }
}

#[test]
fn configured_watchdog_that_cannot_be_opened_refuses() {
    let name = "watchdog-missing";
    let r = start_with(name, TestPki::device_store, Quirks::default(), None, "watchdog = \"/nonexistent/watchdog0\"");
    let (res, n) = outcome(r);
    assert_eq!(n, 0, "arming failures must never power off");
    let e = res.expect_err("arming must fail").to_string();
    assert!(e.contains("watchdog"), "{e}");
    assert!(!state_dir(name).join("armed").exists(), "no marker after a failed arming");
}
