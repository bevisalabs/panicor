//! Integration tests: the real daemon logic against the simulated device over a pty.
//! Power-off is a probe; dm-crypt is disabled; nothing here can affect the test machine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use panicor_link::record::{chain_step, Record};
use panicor_sim::testpki::TestPki;
use panicor_sim::{Command, Quirks, SimHandle, Store};
use panicord::config::Config;
use panicord::ctl::{self, Kind};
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

fn config(pki: &TestPki, device: &Path, identity: &str, state: &Path, extra: &str) -> Config {
    let ca = pki.ca_cert.as_ref().map(|c| format!("ca_cert = \"{}\"\n", c.display())).unwrap_or_default();
    let text = format!(
        r#"
device = "{dev}"
dry_run = true
[pki]
{ca}host_cert = "{hc}"
host_key = "{hk}"
device_identity = "{identity}"
[link]
power_ups = "one"
timeout_ms = 120
handshake_timeout_ms = 5000
challenge_interval_ms = 600
challenge_timeout_ms = 500
[detection]
frame_rate_hz = 50
sensor_rate_hz = 100
baseline_samples = 10
[trigger]
dm_crypt = "none"
sync_ms = 0
power_off_ms = 50
[system]
mlock = false
state_dir = "{state}"
record_dir = "{rec}"
{extra}
"#,
        dev = device.display(),
        hc = pki.host_cert.display(),
        hk = pki.host_key.display(),
        state = state.display(),
        rec = pki.record_dir.display(),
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
    /// What systemd has queued: 0 nothing, 1 reboot.target, 2 poweroff.target.
    queued: Arc<AtomicU8>,
    power_offs: Arc<AtomicUsize>,
}

const NOT_SHUTTING_DOWN: u8 = 0;
const SHUTTING_DOWN: u8 = 1;
const UNKNOWN: u8 = 2;

fn start(name: &str, store: impl FnOnce(&TestPki) -> Store, quirks: Quirks, identity: Option<&str>) -> Run {
    start_with(name, store, quirks, identity, "")
}

/// `extra`: additional lines for the [system] section.
fn start_with(
    name: &str,
    store: impl FnOnce(&TestPki) -> Store,
    quirks: Quirks,
    identity: Option<&str>,
    extra: &str,
) -> Run {
    let pki = TestPki::generate(&tmp(name));
    launch(name, &pki, store(&pki), quirks, identity, extra, None)
}

/// Like start(), without a project CA.
fn start_no_ca(name: &str, store: impl FnOnce(&TestPki) -> Store) -> Run {
    let pki = TestPki::generate_no_ca(&tmp(name));
    launch(name, &pki, store(&pki), Quirks::default(), None, "", None)
}

fn launch(
    name: &str,
    pki: &TestPki,
    store: Store,
    quirks: Quirks,
    identity: Option<&str>,
    extra: &str,
    telemetry_out: Option<Box<dyn std::io::Write + Send>>,
) -> Run {
    launch_opts(name, pki, store, quirks, identity, extra, telemetry_out, false, None)
}

/// `arm_triggers`: as the service (a failed arming may fire); `device`: another port path.
#[allow(clippy::too_many_arguments)]
fn launch_opts(
    name: &str,
    pki: &TestPki,
    store: Store,
    quirks: Quirks,
    identity: Option<&str>,
    extra: &str,
    telemetry_out: Option<Box<dyn std::io::Write + Send>>,
    arm_triggers: bool,
    device: Option<&Path>,
) -> Run {
    launch_adjusted(name, pki, store, quirks, identity, extra, telemetry_out, arm_triggers, device, &|_| {})
}

/// `launch_opts` with a change to the parsed configuration (settings outside [system]).
#[allow(clippy::too_many_arguments)]
fn launch_adjusted(
    name: &str,
    pki: &TestPki,
    store: Store,
    quirks: Quirks,
    identity: Option<&str>,
    extra: &str,
    telemetry_out: Option<Box<dyn std::io::Write + Send>>,
    arm_triggers: bool,
    device: Option<&Path>,
    adjust: &dyn Fn(&mut Config),
) -> Run {
    let sim = panicor_sim::spawn(store, quirks).unwrap();
    let mut cfg = config(pki, device.unwrap_or(&sim.path), identity.unwrap_or(&pki.device_identity), &state_dir(name), extra);
    adjust(&mut cfg);
    let (etx, erx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let power_offs = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(AtomicU8::new(NOT_SHUTTING_DOWN));
    let queued = Arc::new(AtomicU8::new(0));
    let q = queued.clone();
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
        telemetry_out,
        frames: None,
        queued: Box::new(move || match q.load(Ordering::SeqCst) {
            1 => Some(Kind::Reboot),
            2 => Some(Kind::Poweroff),
            _ => None,
        }),
        ctl_uid: unsafe { libc::geteuid() },
        power_key: false,
        arm_failure_triggers: arm_triggers,
    };
    let daemon = thread::spawn(move || daemon::run(&cfg, deps));
    Run { sim, daemon, events: erx, stop, shutdown, queued, power_offs }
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

/// Announce like panicorctl, then let "systemd" queue `queued` (1 reboot, 2 poweroff).
fn announce(name: &str, r: &Run, kind: &str, queued: u8) {
    assert_eq!(ctl::request(&state_dir(name), &format!("announce {kind}")).as_deref(), Some("ok"));
    r.queued.store(queued, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(300)); // confirmation poll
}

#[test]
fn coordinated_reboot_disarms_on_stop() {
    let r = armed("coord-reboot");
    settle(&r);
    announce("coord-reboot", &r, "reboot", 1);
    r.shutdown.store(SHUTTING_DOWN, Ordering::SeqCst);
    r.stop.store(true, Ordering::SeqCst);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Stopped);
    assert_eq!(n, 0, "no power off");
}

/// PLAN.md C36: the systemd-sleep hook reports a suspend while armed; panicord triggers, and the
/// hook's request is answered only after that (the suspend must not go ahead first).
#[test]
fn a_suspend_while_armed_triggers_before_the_hook_returns() {
    let name = "suspend-hook";
    let r = armed(name);
    settle(&r);
    let reply = ctl::request_within(&state_dir(name), "suspend", Duration::from_secs(8));
    assert_eq!(reply.as_deref(), Some("triggered"));
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::Suspend));
    assert_eq!(n, 1);
}

/// PLAN.md C37: Ctrl-Alt-Del while armed triggers like the power button, answered after it ran.
#[test]
fn ctrl_alt_del_while_armed_triggers() {
    let name = "ctrl-alt-del";
    let r = armed(name);
    settle(&r);
    let reply = ctl::request_within(&state_dir(name), "ctrl-alt-del", Duration::from_secs(8));
    assert_eq!(reply.as_deref(), Some("triggered"));
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::CtrlAltDel));
    assert_eq!(n, 1);
}

#[test]
fn a_suspend_while_disarmed_goes_ahead() {
    let name = "suspend-disarmed";
    let r = armed(name);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
    // the socket is gone with the daemon: the hook gets no answer and lets the suspend run
    assert_eq!(ctl::request_within(&state_dir(name), "suspend", Duration::from_secs(1)), None);
}

#[test]
fn announced_reboot_but_a_power_off_runs_triggers() {
    let r = armed("coord-mismatch");
    settle(&r);
    announce("coord-mismatch", &r, "reboot", 2);
    r.shutdown.store(SHUTTING_DOWN, Ordering::SeqCst);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Triggered(Reason::Shutdown));
}

#[test]
fn motion_during_a_coordinated_shutdown_triggers() {
    let r = armed("coord-motion");
    settle(&r);
    announce("coord-motion", &r, "poweroff", 2);
    r.sim.send(Command::Motion);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Triggered(Reason::Motion));
}

#[test]
fn a_coordinated_shutdown_beyond_the_cap_triggers() {
    let pki = TestPki::generate(&tmp("coord-cap"));
    let r = launch("coord-cap", &pki, pki.device_store(), Quirks::default(), None, "shutdown_cap_s = 10", None);
    wait_armed(&r);
    announce("coord-cap", &r, "reboot", 1);
    let start = std::time::Instant::now();
    assert_eq!(outcome(r).0.unwrap(), Outcome::Triggered(Reason::ShutdownTimeout));
    assert!(start.elapsed() >= Duration::from_secs(9), "{:?}", start.elapsed());
}

#[test]
fn stop_during_system_shutdown_triggers() {
    stop_while("stop-in-shutdown", SHUTTING_DOWN);
}

#[test]
fn stop_with_unknown_shutdown_state_triggers() {
    stop_while("stop-state-unknown", UNKNOWN);
}

/// CSV sink shared with the test.
#[derive(Clone, Default)]
struct SharedBuf(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn telemetry_csv_ends_with_the_triggering_frame() {
    let name = "csv-trigger";
    let pki = TestPki::generate(&tmp(name));
    let buf = SharedBuf::default();
    let r = launch(name, &pki, pki.device_store(), Quirks::default(), None, "", Some(Box::new(buf.clone())));
    wait_armed(&r);
    settle(&r);
    r.sim.send(Command::Motion);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Triggered(Reason::Motion));
    let csv = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let last = csv.lines().last().expect("csv rows");
    let state = last.split(',').nth(2).expect("state column");
    assert_eq!(state, "Motion", "last row: {last}");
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

fn expect_arm_failure(name: &str, store: impl FnOnce(&TestPki) -> Store, quirks: Quirks, identity: Option<&str>) -> String {
    failure_of(name, start(name, store, quirks, identity))
}

fn failure_of(name: &str, r: Run) -> String {
    let (res, n) = outcome(r);
    assert_eq!(n, 0, "{name}: arming failures must never power off");
    match res {
        Err(e) => e.to_string(),
        Ok(o) => panic!("{name}: expected arming failure, got {o:?}"),
    }
}

#[test]
fn unknown_identity_refuses_to_arm() {
    let e = expect_arm_failure("wrong-identity", TestPki::device_store, Quirks::default(), Some(&"ab".repeat(32)));
    assert!(e.contains("enrol"), "no record for that identity: {e}");
}

#[test]
fn impostor_with_same_ca_refuses_to_arm() {
    let e = expect_arm_failure("impostor", TestPki::impostor_store, Quirks::default(), None);
    assert!(e.contains("identity key is not the pinned one"), "{e}");
}

// --- a failed arming as the service sees it (PLAN.md C34, Q13) ---

fn service_run(name: &str, store: impl FnOnce(&TestPki) -> Store, extra: &str, device: Option<&Path>) -> (Result<Outcome, ArmError>, usize) {
    let pki = TestPki::generate(&tmp(name));
    outcome(launch_opts(name, &pki, store(&pki), Quirks::default(), None, extra, None, true, device))
}

#[test]
fn an_impostor_at_arming_triggers_for_the_service() {
    let (res, n) = service_run("q13-impostor", TestPki::impostor_store, "", None);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::ArmFailed));
    assert_eq!(n, 1);
}

#[test]
fn a_tampered_dongle_at_arming_triggers_for_the_service() {
    let name = "q13-tampered";
    let pki = TestPki::generate(&tmp(name));
    let quirks = Quirks { tampered: true, ..Default::default() };
    let (res, n) = outcome(launch_opts(name, &pki, TestPki::device_store(&pki), quirks, None, "", None, true, None));
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::ArmFailed));
    assert_eq!(n, 1);
}

#[test]
fn no_dongle_only_refuses_unless_red_mode() {
    let missing = Path::new("/nonexistent/panicor-dongle");
    let (res, n) = service_run("q13-no-dongle", TestPki::device_store, "", Some(missing));
    assert!(matches!(res, Err(ArmError::Setup(_))), "{res:?}");
    assert_eq!(n, 0);
    let (res, n) = service_run("q13-red", TestPki::device_store, "red_mode = true\n", Some(missing));
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::ArmFailed));
    assert_eq!(n, 1);
}

#[test]
fn evidence_rules() {
    use panicor_link::LinkError;
    assert!(!daemon::is_evidence(&ArmError::Setup("no dongle".into()), false));
    assert!(!daemon::is_evidence(&ArmError::Link(LinkError::Timeout), false), "a dongle that does not answer yet");
    assert!(daemon::is_evidence(&ArmError::Link(LinkError::Timeout), true));
    assert!(daemon::is_evidence(&ArmError::Device("boot jump".into()), true));
}

// --- the motion sensor's label (PLAN.md C34 #3) ---

#[test]
fn the_sensor_label_is_written_once_and_pinned() {
    let name = "label-pin";
    let pki = TestPki::generate(&tmp(name));
    let r = launch(name, &pki, pki.device_store(), Quirks::default(), None, "", None);
    wait_armed(&r);
    let written = r.sim.store.lock().unwrap().sensor_label;
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
    assert_ne!(written, [0; 16], "the sensor got a label");
    let id = panicor_link::parse_fingerprint(&pki.device_identity).unwrap();
    let rec = panicor_link::record::Record::load(&pki.record_dir, &id).unwrap();
    assert_eq!(rec.sensor_label, Some(written));
}

#[test]
fn another_sensor_refuses_and_triggers_for_the_service() {
    let name = "label-swap";
    let pki = TestPki::generate(&tmp(name));
    let id = panicor_link::parse_fingerprint(&pki.device_identity).unwrap();
    let mut rec = panicor_link::record::Record::load(&pki.record_dir, &id).unwrap();
    rec.sensor_label = Some([0x42; 16]);
    rec.store(&pki.record_dir).unwrap();
    // the simulated dongle carries a fresh sensor: empty user record
    let e = failure_of(name, launch(name, &pki, pki.device_store(), Quirks::default(), None, "", None));
    assert!(e.contains("motion sensor was replaced"), "{e}");
    // as the service: evidence, the trigger fires
    let name = "label-swap-service";
    let pki = TestPki::generate(&tmp(name));
    let id = panicor_link::parse_fingerprint(&pki.device_identity).unwrap();
    let mut rec = panicor_link::record::Record::load(&pki.record_dir, &id).unwrap();
    rec.sensor_label = Some([0x42; 16]);
    rec.store(&pki.record_dir).unwrap();
    let (res, n) = outcome(launch_opts(name, &pki, pki.device_store(), Quirks::default(), None, "", None, true, None));
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::ArmFailed));
    assert_eq!(n, 1);
}

// --- trust epoch and device state (PLAN.md C14) ---

#[test]
fn reset_device_refuses_until_re_enrolled() {
    // Same die, NVS erased and re-provisioned with the public certificates: new epoch key.
    let e = expect_arm_failure("reset", TestPki::reset_store, Quirks::default(), None);
    assert!(e.contains("reset since enrolment"), "{e}");

    // After a re-enrolment pinned the new epoch, it arms again.
    let pki = TestPki::generate(&tmp("reset-reenrolled"));
    let store = pki.reset_store();
    pki.pin_epoch_of(&store);
    let r = launch("reset-reenrolled", &pki, store, Quirks::default(), None, "", None);
    wait_armed(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
}

#[test]
fn epoch_certificate_outside_the_name_constraint_refuses() {
    let e = expect_arm_failure("out-of-name", TestPki::out_of_name_store, Quirks::default(), None);
    assert!(e.contains("TLS"), "{e}");
}

#[test]
fn without_project_ca_arms_and_disarms() {
    let r = start_no_ca("no-ca", TestPki::device_store);
    wait_armed(&r);
    settle(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
}

#[test]
fn without_project_ca_reset_refuses() {
    let e = failure_of("no-ca-reset", start_no_ca("no-ca-reset", TestPki::reset_store));
    assert!(e.contains("reset since enrolment"), "{e}");
}

#[test]
fn boot_jump_refuses() {
    // Powered up twice outside this host since the last session.
    let e = expect_arm_failure(
        "boot-jump",
        |p| {
            let mut s = p.device_store();
            s.counters.boot_count = 1; // + this power-up = 2, record says 0
            s
        },
        Quirks::default(),
        None,
    );
    assert!(e.contains("powered up outside this host"), "{e}");
}

/// PLAN.md C47: with link.power_ups = "any" the same jump arms, with a warning in the record
/// log; with the default it is refused and, as the service, triggers.
#[test]
fn any_power_ups_arm_with_a_warning() {
    let jumped = |p: &TestPki| {
        let mut s = p.device_store();
        s.counters.boot_count = 4; // + this power-up = 5, record says 0
        s
    };
    let pki = TestPki::generate(&tmp("power-ups-one"));
    let r = launch_adjusted("power-ups-one", &pki, jumped(&pki), Quirks::default(), None, "", None, true, None, &|_| {});
    assert!(matches!(outcome(r).0, Ok(Outcome::Triggered(_))), "\"one\" (the tests' setting) refuses and triggers");

    let pki = TestPki::generate(&tmp("power-ups-any"));
    let r = launch_adjusted("power-ups-any", &pki, jumped(&pki), Quirks::default(), None, "", None, true, None, &|c| {
        c.link.power_ups = panicord::config::PowerUps::Any
    });
    wait_armed(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
    let id = panicor_link::parse_fingerprint(&pki.device_identity).unwrap();
    let log = std::fs::read_to_string(pki.record_dir.join(format!("{}.log", panicor_link::ids::short_id(&id)))).unwrap();
    assert!(log.contains("powered up 4 time(s) outside") && log.contains("counted, not refused"), "{log}");
}

#[test]
fn unknown_session_refuses() {
    let e = expect_arm_failure(
        "unknown-session",
        |p| {
            let mut s = p.device_store();
            s.counters.session_count = 1; // a session the host never saw
            s
        },
        Quirks::default(),
        None,
    );
    assert!(e.contains("session this host did not start"), "{e}");
}

/// The record as a crash left it: the nonce of the previous own session is on disk, its
/// accept was lost. `chain_nonce`: the nonce the device folded in (own or foreign);
/// `prev_boot`: the device's boot count in that session.
fn lost_write_store(p: &TestPki, chain_nonce: Option<[u8; 16]>, prev_boot: u32) -> Store {
    let own = [0x5A; 16];
    let id = panicor_link::parse_fingerprint(&p.device_identity).unwrap();
    let mut r = Record::load(&p.record_dir, &id).unwrap();
    r.begin(own).unwrap();
    r.store(&p.record_dir).unwrap();
    let mut s = p.device_store();
    s.counters.session_count = 1;
    s.counters.boot_count = prev_boot; // + this power-up
    s.chain = chain_step(&[0; 32], &chain_nonce.unwrap_or(own), prev_boot);
    s.session_boots = vec![prev_boot];
    s
}

#[test]
fn lost_record_write_is_explained_by_the_own_nonce() {
    let r = start("lost-write", |p| lost_write_store(p, None, 1), Quirks::default(), None);
    wait_armed(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
}

#[test]
fn foreign_session_after_own_attempt_refuses() {
    // An own attempt is pending, but the device's session carries a nonce this host never
    // wrote (a session with a copied host key).
    let e = expect_arm_failure("foreign-after-own", |p| lost_write_store(p, Some([0x77; 16]), 1), Quirks::default(), None);
    assert!(e.contains("session this host did not start"), "{e}");
}

#[test]
fn power_up_elsewhere_is_seen_across_a_lost_write() {
    // The own session's accept was lost and the device had been powered up twice before it.
    let e = expect_arm_failure("boot-across-lost", |p| lost_write_store(p, None, 2), Quirks::default(), None);
    assert!(e.contains("powered up outside this host"), "{e}");
}

#[test]
fn unanswered_epoch_challenge_refuses_to_arm() {
    let q = Quirks { ignore_challenge: true, ..Quirks::default() };
    let e = expect_arm_failure("challenge-ignored", TestPki::device_store, q, None);
    assert!(e.contains("not answered in time"), "{e}");
}

#[test]
fn challenge_signed_by_another_key_refuses_to_arm() {
    let q = Quirks { wrong_challenge_key: true, ..Quirks::default() };
    let e = expect_arm_failure("challenge-wrong-key", TestPki::device_store, q, None);
    assert!(e.contains("wrong answer"), "{e}");
}

#[test]
fn epoch_challenge_unanswered_while_armed_triggers() {
    let q = Quirks { answer_challenges: 2, ..Quirks::default() };
    let r = start("challenge-armed", TestPki::device_store, q, None);
    wait_armed(&r);
    let (res, n) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Triggered(Reason::Challenge));
    assert_eq!(n, 1);
}

#[test]
fn tamper_marker_refuses() {
    let e = expect_arm_failure(
        "tamper-marker",
        |p| {
            let mut s = p.device_store();
            s.tamper_marker = true;
            s
        },
        Quirks::default(),
        None,
    );
    assert!(e.contains("eFuse tamper marker"), "{e}");
}

#[test]
fn accepted_session_updates_the_record() {
    let name = "record-update";
    let pki = TestPki::generate(&tmp(name));
    let r = launch(name, &pki, pki.device_store(), Quirks::default(), None, "", None);
    wait_armed(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
    let id = panicor_link::parse_fingerprint(&pki.device_identity).unwrap();
    let rec = panicor_link::record::Record::load(&pki.record_dir, &id).unwrap();
    assert_eq!((rec.boot_count, rec.session_count), (1, 1));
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
fn truncated_frame_before_hello_ack_is_survived() {
    // The device's previous session ended in an aborted send: the host must not let that
    // frame swallow the HELLO_ACK (HELLO retry with a fresh decoder).
    let r = start("truncated", TestPki::device_store, Quirks { truncated_frame_before_ack: true, ..Default::default() }, None);
    wait_armed(&r);
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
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
    let store = pki.device_store();
    let sim = panicor_sim::spawn(store, Quirks::default()).unwrap();
    let cfg = config(&pki, &sim.path, &pki.device_identity, state, "");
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
        frames: None,
        queued: Box::new(|| None),
        ctl_uid: unsafe { libc::geteuid() },
        power_key: false,
        arm_failure_triggers: false,
    };
    let daemon = thread::spawn(move || daemon::run(&cfg, deps));
    Run { sim, daemon, events: erx, stop, shutdown, queued: Arc::new(AtomicU8::new(0)), power_offs }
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

/// PLAN.md C31: the device's log lines reach panicord's log over the session, marked as the
/// device's, one per telemetry frame.
#[test]
fn device_log_lines_reach_the_host_log() {
    let name = "device-log";
    let pki = TestPki::generate(&tmp(name));
    let (tx, rx) = mpsc::channel();
    panicord::log::capture(Some(tx));
    let mut store = pki.device_store();
    store.pending_logs.push_back(('W', "W (1234) session: something worth knowing".into()));
    store.pending_logs.push_back(('I', "I (1240) sensor: BNO08x sw 3.2.13".into()));
    let r = launch(name, &pki, store, Quirks::default(), None, "", None);
    wait_armed(&r);
    settle(&r);
    r.stop.store(true, Ordering::SeqCst);
    let (res, _) = outcome(r);
    assert_eq!(res.unwrap(), Outcome::Stopped);
    panicord::log::capture(None);
    let lines: Vec<String> = rx.try_iter().collect();
    let got = |s: &str| lines.iter().any(|l| l.contains("device: ") && l.contains(s));
    assert!(got("something worth knowing") && got("BNO08x sw 3.2.13"), "{lines:#?}");
}

/// Attestation (PLAN.md C46): the first arming pins the firmware digests, the next one checks
/// them; another app, or a device that stopped attesting, is refused before arming.
#[test]
fn attestation_pins_then_checks_the_firmware() {
    const DIGESTS: [[u8; 32]; 3] = [[1; 32], [2; 32], [3; 32]];
    let pki = TestPki::generate(&tmp("attest"));
    let id = panicor_proto::parse_hex(&pki.device_identity).unwrap().try_into().unwrap();
    // One device across the runs: its state (counters, chain) is carried over.
    let run = |name: &str, store: Store| -> (Result<Outcome, ArmError>, Store) {
        let r = launch(name, &pki, store, Quirks::default(), None, "", None);
        let res = r.daemon.join().expect("daemon thread");
        let st = { let mut g = r.sim.store.lock().unwrap(); std::mem::take(&mut *g) };
        (res, st)
    };
    let stop_when_armed = |name: &str, store: Store| -> Store {
        let r = launch(name, &pki, store, Quirks::default(), None, "", None);
        wait_armed(&r);
        r.stop.store(true, Ordering::SeqCst);
        assert_eq!(r.daemon.join().expect("daemon thread").unwrap(), Outcome::Stopped);
        let st = { let mut g = r.sim.store.lock().unwrap(); std::mem::take(&mut *g) };
        st
    };

    let st = stop_when_armed("attest-1", pki.attesting_store(DIGESTS));
    let rec = panicor_link::record::Record::load(&pki.record_dir, &id).unwrap();
    assert!(rec.attests);
    assert_eq!(rec.attest, panicor_link::attest::Expected { bootloader: Some([1; 32]), tee: Some([2; 32]), app: Some([3; 32]) });

    let mut st = stop_when_armed("attest-2", st);

    // another app image
    st.att_digests = [[1; 32], [2; 32], [9; 32]];
    let (res, mut st) = run("attest-3", st);
    let err = res.unwrap_err().to_string();
    assert!(err.contains("another app"), "{err}");

    // a firmware without the TEE on a device that attested before
    st.attesting = false;
    let (res, _) = run("attest-4", st);
    let err = res.unwrap_err().to_string();
    assert!(err.contains("not supported"), "{err}");
}

/// A device without TEE firmware that never attested arms as before.
#[test]
fn a_device_without_tee_arms_unattested() {
    let r = armed("attest-none");
    r.stop.store(true, Ordering::SeqCst);
    assert_eq!(outcome(r).0.unwrap(), Outcome::Stopped);
}
