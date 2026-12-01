//! Detection tuning (PLAN.md C27) against the simulated device: the driver arms again after a
//! dry-run trigger, and a threshold written through the edit path reaches the device in the
//! next CONFIG. Power-off is the dry-run one; nothing here can affect the test machine.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use panicor_proto::app::DeviceState;
use panicor_sim::testpki::TestPki;
use panicor_sim::{Command, Event as SimEvent, Quirks};
use panicorctl::control::tune::{self, Check, Driver, Msg};

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_config(dir: &Path, pki: &TestPki, device: &Path) -> PathBuf {
    let ca = pki.ca_cert.as_ref().map(|c| format!("ca_cert = \"{}\"\n", c.display())).unwrap_or_default();
    let text = format!(
        r#"# tuning test
device = "{dev}"
dry_run = true
[pki]
{ca}host_cert = "{hc}"
host_key = "{hk}"
device_identity = "{id}"
[link]
timeout_ms = 120
handshake_timeout_ms = 5000
challenge_interval_ms = 600
challenge_timeout_ms = 500
[detection]
frame_rate_hz = 50
sensor_rate_hz = 100
baseline_samples = 10
# the gyro threshold, tuned below
gyro_mrad_s = 150
[trigger]
dm_crypt = "none"
power_off_ms = 50
[system]
mlock = false
state_dir = "{run}"
record_dir = "{rec}"
"#,
        dev = device.display(),
        hc = pki.host_cert.display(),
        hk = pki.host_key.display(),
        id = pki.device_identity,
        run = dir.join("daemon-run").display(),
        rec = pki.record_dir.display(),
    );
    let p = dir.join("panicor.toml");
    std::fs::write(&p, text).unwrap();
    p
}

fn wait_msg(d: &Driver, timeout: Duration, pred: impl Fn(&Msg) -> bool) -> Msg {
    let end = Instant::now() + timeout;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match d.msgs.recv_timeout(left) {
            Ok(m) if pred(&m) => return m,
            Ok(_) => continue,
            Err(_) => panic!("no matching driver message"),
        }
    }
}

fn config_gyro(sim: &panicor_sim::SimHandle) -> u32 {
    match sim.wait_for(Duration::from_secs(10), |e| matches!(e, SimEvent::ConfigReceived(_))) {
        Some(SimEvent::ConfigReceived(c)) => c.gyro_mrad_s,
        other => panic!("no CONFIG: {other:?}"),
    }
}

#[test]
fn driver_rearms_after_a_dry_run_trigger_and_sends_written_thresholds() {
    let dir = tmp("tune-driver");
    let pki = TestPki::generate(&dir);
    let sim = panicor_sim::spawn(pki.device_store(), Quirks::default()).unwrap();
    let cfg = write_config(&dir, &pki, &sim.path);
    let state = dir.join("tune-run");
    std::fs::create_dir_all(&state).unwrap();

    let drv = Driver::start(cfg.clone(), state.clone());
    assert_eq!(config_gyro(&sim), 150);
    wait_msg(&drv, Duration::from_secs(10), |m| *m == Msg::Armed);

    // a dry-run trigger: the triggering frame is delivered, then the driver arms again
    sim.send(Command::Motion);
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let t = drv.frames.recv_timeout(end.saturating_duration_since(Instant::now())).expect("motion frame");
        if t.state == DeviceState::Motion {
            break;
        }
    }
    match wait_msg(&drv, Duration::from_secs(5), |m| matches!(m, Msg::Ended(_))) {
        Msg::Ended(s) => assert!(s.contains("would trigger"), "{s}"),
        m => panic!("{m:?}"),
    }
    assert_eq!(config_gyro(&sim), 150);
    wait_msg(&drv, Duration::from_secs(10), |m| *m == Msg::Armed);

    // adopt a threshold: written (comments kept), the session re-arms and the device gets it
    let line = tune::write_threshold(&cfg, Check::Gyro.key(), 230).unwrap();
    assert_eq!(line.trim(), "gyro_mrad_s = 230");
    let text = std::fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("# the gyro threshold, tuned below") && text.contains("# tuning test"), "{text}");
    drv.rearm();
    assert_eq!(config_gyro(&sim), 230);
    wait_msg(&drv, Duration::from_secs(10), |m| *m == Msg::Armed);

    // the tuning session never touched the daemon's own state directory
    assert!(!dir.join("daemon-run").exists(), "tuning used the daemon's state directory");
    drv.stop();
    // and left no armed marker behind in its own
    let left: Vec<_> = std::fs::read_dir(&state).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(!left.iter().any(|n| n.to_string_lossy().contains("armed")), "{left:?}");
}

#[test]
fn line_mode_records_phases_and_proposes() {
    let dir = tmp("tune-lines");
    let pki = TestPki::generate(&dir);
    let sim = panicor_sim::spawn(pki.device_store(), Quirks::default()).unwrap();
    let cfg = write_config(&dir, &pki, &sim.path);
    let state = dir.join("tune-run");
    std::fs::create_dir_all(&state).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let cmds = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        tx.send("d".to_string()).unwrap();
        // the adopt question comes after the 3 s run: answered well after it (at exactly 3 s
        // the run itself could take the "y" as a command, and the question would wait 600 s)
        std::thread::sleep(Duration::from_millis(3000));
        tx.send("y".to_string()).unwrap();
        tx
    });
    let mut out = Vec::new();
    let r = tune::lines(&cfg, &state, 3, 3.0, true, &rx, &mut out).unwrap();
    let _tx = cmds.join().unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("armed (dry run)"), "{text}");
    assert!(text.contains("allowed"), "{text}");
    // the simulator's quiet gyro is 3 mrad/s: allowed 3 x 1.5 -> floor 50
    assert!(text.contains("gyro_mrad_s           150 -> 50"), "{text}");
    assert!(r.starts_with("written"), "{r}\n{text}");
    let toml = std::fs::read_to_string(&cfg).unwrap();
    assert!(toml.contains("gyro_mrad_s = 50"), "{toml}");
    drop(sim);
}
