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
    let enrolled = panicor_provision::enroll(&dir, io, false).unwrap();
    assert!(sim.store.lock().unwrap().committed);
    let rule = panicor_provision::udev_rule(&enrolled);
    assert!(rule.contains(r#"ATTRS{serial}=="5A:11:00:00:00:01""#), "{rule}");
    assert!(rule.contains(r#"ATTRS{idVendor}=="303a", ATTRS{idProduct}=="1001""#), "{rule}");

    // A committed device refuses further provisioning. (The simulator clears the pty's
    // exclusive flag within 50 ms of a client leaving.)
    std::thread::sleep(Duration::from_millis(150));
    let io = Framed::new(panicor_link::serial::open_tty(&sim.path).unwrap());
    assert!(panicor_provision::enroll(&dir, io, false).unwrap_err().contains("locked"));

    std::thread::sleep(Duration::from_millis(150));
    let snippet = panicor_provision::config_snippet(&dir, &enrolled, &sim.path);
    let cfg = Config::parse(&format!(
        "dry_run = true\n{snippet}\n[trigger]\ndm_crypt = \"none\"\n[system]\nmlock = false\nstate_dir = \"{}\"\n",
        dir.join("run").display()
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

fn open(path: &Path) -> Framed<std::fs::File> {
    // The simulator clears the pty's exclusive flag within 50 ms of a client leaving.
    std::thread::sleep(Duration::from_millis(150));
    Framed::new(panicor_link::serial::open_tty(path).unwrap())
}

#[test]
fn efuse_device_needs_burn_confirmation() {
    let dir = tmp("enroll-efuse");
    panicor_provision::init(&dir, "test").unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();

    // Host side refuses before anything is written to the device.
    let err = panicor_provision::enroll(&dir, open(&sim.path), false).unwrap_err();
    assert_eq!(err, panicor_provision::BURN_REFUSED);
    assert!(sim.store.lock().unwrap().key.is_none(), "no key burnt without confirmation");

    // The device enforces it too, independent of the host's check.
    let mut c = panicor_provision::Client::connect(open(&sim.path)).unwrap();
    let err = c.genkey(false).unwrap_err();
    assert!(err.contains(panicor_proto::prov::status::describe(panicor_proto::prov::status::CONFIRM_REQUIRED)), "{err}");
    assert!(sim.store.lock().unwrap().key.is_none());

    // Confirmed: the key is created once; a later GENKEY returns the same key, even unconfirmed.
    let first = c.genkey(true).unwrap();
    assert_eq!(c.genkey(false).unwrap(), first, "an existing eFuse key is reused, never replaced");
    drop(c);

    panicor_provision::enroll(&dir, open(&sim.path), false).expect("device with a key needs no confirmation");
    let s = sim.store.lock().unwrap();
    assert!(s.committed);
    assert_eq!(s.key.as_ref().unwrap().public_raw, first);
}

#[test]
fn efuse_device_enrolls_with_confirmation() {
    let dir = tmp("enroll-efuse-burn");
    panicor_provision::init(&dir, "test").unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    panicor_provision::enroll(&dir, open(&sim.path), true).unwrap();
    assert!(sim.store.lock().unwrap().committed);
}
