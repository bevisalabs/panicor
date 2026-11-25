//! End to end: init PKI, enrol a blank simulated device, arm the daemon against it.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use panicor_link::framed::Framed;
use panicor_sim::{Quirks, Store};
use panicord::config::Config;
use panicord::daemon::{self, Deps, Event, Outcome};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn enroll_then_arm() {
    let dir = tmp("enroll");
    panicor_provision::init(&dir, "test").unwrap();
    assert!(panicor_provision::init(&dir, "test").is_err(), "init must not overwrite");

    let sim = panicor_sim::spawn(Store::default(), Quirks::default()).unwrap();
    let io = Framed::new(panicor_link::serial::open_tty(&sim.path).unwrap());
    let enrolled = panicor_provision::enroll(&dir, io).unwrap();
    assert!(sim.store.lock().unwrap().committed);

    // A committed device refuses further provisioning. (The simulator clears the pty's
    // exclusive flag within 50 ms of a client leaving.)
    std::thread::sleep(Duration::from_millis(150));
    let io = Framed::new(panicor_link::serial::open_tty(&sim.path).unwrap());
    assert!(panicor_provision::enroll(&dir, io).unwrap_err().contains("locked"));

    std::thread::sleep(Duration::from_millis(150));
    let snippet = panicor_provision::config_snippet(&dir, &enrolled, &sim.path);
    let cfg = Config::parse(&format!(
        "dry_run = true\n{snippet}\n[trigger]\ndm_crypt = \"none\"\n[system]\nmlock = false\n"
    ))
    .unwrap();
    let (etx, erx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let deps = Deps {
        power: Box::new(panicord::trigger::DryRunPowerOff),
        stop: stop.clone(),
        shutdown: Box::new(|| Ok(false)),
        events: Some(etx),
        telemetry_out: None,
    };
    let h = std::thread::spawn(move || daemon::run(&cfg, deps));
    let armed = (0..500).any(|_| matches!(erx.recv_timeout(Duration::from_secs(10)), Ok(Event::Armed)));
    assert!(armed, "daemon armed against the freshly enrolled device");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(h.join().unwrap().unwrap(), Outcome::Stopped);
}
