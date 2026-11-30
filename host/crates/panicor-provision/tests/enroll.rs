//! End to end: init the host identity (with or without a project CA), enrol a blank simulated
//! device, arm the daemon against it; reset, re-enrolment and reconfirm (PLAN.md C14).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use panicor_link::framed::Framed;
use panicor_provision::{EnrollOptions, Enrolled};
use panicor_sim::{Quirks, SimHandle, Store};
use panicord::config::Config;
use panicord::daemon::{self, ArmError, Deps, Event, Outcome};

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn open(path: &Path) -> Result<Framed<panicor_link::serial::Tty>, String> {
    // The simulator clears the pty's exclusive flag when it notices the client has left (its
    // own slave fd keeps the tty alive): a quick reopen can still find it set. Busy only.
    let end = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        match panicor_link::serial::open_tty(path) {
            Ok(f) => return Ok(Framed::new(f)),
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && std::time::Instant::now() < end => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn enroll(dir: &Path, rec: &Path, sim: &SimHandle, opts: &EnrollOptions) -> Result<Enrolled, String> {
    panicor_provision::enroll(dir, rec, || open(&sim.path), opts)
}

/// Run panicord once against the simulator: armed (then stopped) or the arming error.
fn arm(dir: &Path, rec: &Path, e: &Enrolled, sim: &SimHandle) -> Result<(), String> {
    std::thread::sleep(Duration::from_millis(150));
    let snippet = panicor_provision::config_snippet(dir, rec, e, &sim.path);
    let cfg = Config::parse(&format!(
        "dry_run = true\n{snippet}mlock = false\nstate_dir = \"{}\"\n[trigger]\ndm_crypt = \"none\"\n",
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
        frames: None,
        queued: Box::new(|| None),
        ctl_uid: 0,
        power_key: false,
        arm_failure_triggers: false,
    };
    let h = std::thread::spawn(move || daemon::run(&cfg, deps));
    loop {
        match erx.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::Armed) => break,
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    match h.join().unwrap() {
        Ok(Outcome::Stopped) => Ok(()),
        Ok(o) => Err(format!("unexpected outcome {o:?}")),
        Err(e @ ArmError::Setup(_) | e @ ArmError::Link(_) | e @ ArmError::Device(_)) => Err(e.to_string()),
    }
}

fn enroll_then_arm(name: &str, with_ca: bool, ca_name: &str) {
    let dir = tmp(name);
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", with_ca, ca_name, panicor_link::role::CaRole::Dev).unwrap();
    assert!(panicor_provision::init(&dir, "test", with_ca, ca_name, panicor_link::role::CaRole::Dev).is_err(), "init must not overwrite");
    assert_eq!(dir.join("ca.key").exists(), with_ca);
    if with_ca {
        let cn = panicor_provision::ca_name(&dir).unwrap();
        assert_eq!(cn, panicor_pki::ca_cn(ca_name));
        let pem = std::fs::read_to_string(dir.join("ca.crt")).unwrap();
        assert!(!pem.is_empty() && dir.join("ca.name").exists());
    }

    let sim = panicor_sim::spawn(Store::default(), Quirks::default()).unwrap();
    let e = enroll(&dir, &rec, &sim, &EnrollOptions::default()).unwrap();
    assert!(!e.re_enrolment);
    assert_eq!(e.record.enrol_count, 1);
    assert_eq!(e.record.session_count, 1, "the enrolment session");
    let rule = panicor_provision::udev_rule(&e);
    assert!(rule.contains(r#"ATTRS{serial}=="5A:11:00:00:00:01""#), "{rule}");
    {
        let s = sim.store.lock().unwrap();
        assert!(s.committed);
        assert_eq!(s.ca.is_some(), with_ca, "the device gets the CA only if there is one");
    }

    // A committed device refuses further provisioning.
    let mut c = panicor_provision::Client::connect(open(&sim.path).unwrap()).map(Some).unwrap_or(None);
    assert!(c.is_none() || c.as_mut().unwrap().commit().is_err());
    drop(c);

    arm(&dir, &rec, &e, &sim).expect("armed against the freshly enrolled device");
}

#[test]
fn enroll_then_arm_with_project_ca() {
    enroll_then_arm("enroll", true, "");
}

#[test]
fn enroll_then_arm_with_a_ca_named_after_the_host() {
    // the issuer name of every certificate must be the named CA's subject, or the chain breaks
    enroll_then_arm("enroll-named", true, "testhost");
}

#[test]
fn enroll_then_arm_without_project_ca() {
    enroll_then_arm("enroll-no-ca", false, "");
}

#[test]
fn reset_needs_re_enrolment() {
    let dir = tmp("enroll-reset");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let opts = EnrollOptions { burn_confirmed: true, ..Default::default() };
    // eFuse backend: the identity key survives the NVS erase.
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    let first = enroll(&dir, &rec, &sim, &opts).unwrap();

    // Someone erases NVS and provisions the device again (here with the same, public, host
    // certificate and their own record): the device makes a new epoch key.
    sim.store.lock().unwrap().erase_nvs();
    let other_rec = dir.join("someone-else");
    // ESP32-H2 semantics (PLAN.md C32 option B): the erased dongle lost the public key of its
    // eFuse key; a host without a record of it cannot enrol it, unless it is handed the key
    // (public: the IK certificate carries it).
    let err = enroll(&dir, &other_rec, &sim, &opts).unwrap_err();
    assert!(err.contains("public key was lost") && err.contains("--ik-public"), "{err}");
    let wrong = EnrollOptions { ik_public: Some(panicor_pki::generate_software_key().unwrap().public_raw), ..opts.clone() };
    assert!(enroll(&dir, &other_rec, &sim, &wrong).is_err(), "a foreign public key is refused");
    let ik = first.record.ik_public.clone().expect("the record keeps the IK public key");
    enroll(&dir, &other_rec, &sim, &EnrollOptions { ik_public: Some(ik), ..opts.clone() }).unwrap();
    let err = arm(&dir, &rec, &first, &sim).unwrap_err();
    assert!(err.contains("reset since enrolment"), "{err}");

    // The admin erases and re-enrols it: same identity, enrol count 2, arms again.
    sim.store.lock().unwrap().erase_nvs();
    let again = enroll(&dir, &rec, &sim, &opts).unwrap();
    assert!(again.re_enrolment);
    assert_eq!(again.identity, first.identity);
    assert_eq!(again.record.enrol_count, 2);
    assert_ne!(again.record.epoch, first.record.epoch);
    arm(&dir, &rec, &again, &sim).expect("armed after re-enrolment");
}

#[test]
fn reconfirm_accepts_a_checked_boot_jump() {
    let dir = tmp("enroll-reconfirm");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", false, "", panicor_link::role::CaRole::Dev).unwrap();
    let sim = panicor_sim::spawn(Store::default(), Quirks::default()).unwrap();
    let e = enroll(&dir, &rec, &sim, &EnrollOptions::default()).unwrap();

    sim.store.lock().unwrap().counters.boot_count += 2; // powered up elsewhere
    let err = arm(&dir, &rec, &e, &sim).unwrap_err();
    assert!(err.contains("powered up outside this host"), "{err}");

    let id = panicor_provision::single_identity(&rec).unwrap();
    let r = panicor_provision::reconfirm(&dir, &rec, &id, open(&sim.path).unwrap(), false).unwrap();
    assert_eq!(r.boot_count, 2);
    arm(&dir, &rec, &e, &sim).expect("armed after reconfirm");

    // Tamper events are not accepted by a plain reconfirm.
    sim.store.lock().unwrap().counters.tamper_count = 1;
    let err = panicor_provision::reconfirm(&dir, &rec, &id, open(&sim.path).unwrap(), false).unwrap_err();
    assert!(err.contains("tamper"), "{err}");
}

#[test]
fn tamper_marker_needs_acceptance() {
    let dir = tmp("enroll-marker");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let store = Store { tamper_marker: true, ..Store::default() };
    let sim = panicor_sim::spawn(store, Quirks::default()).unwrap();
    let err = enroll(&dir, &rec, &sim, &EnrollOptions::default()).unwrap_err();
    assert!(err.contains("--accept-tampered"), "{err}");

    sim.store.lock().unwrap().erase_nvs();
    let opts = EnrollOptions { accept_tampered: true, ..Default::default() };
    let e = enroll(&dir, &rec, &sim, &opts).unwrap();
    assert!(e.record.tamper_marker_accepted);
    arm(&dir, &rec, &e, &sim).expect("armed: marker accepted at enrolment");
}

#[test]
fn efuse_device_needs_burn_confirmation() {
    let dir = tmp("enroll-efuse");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();

    // Host side refuses before anything is written to the device.
    let err = enroll(&dir, &rec, &sim, &EnrollOptions::default()).unwrap_err();
    assert_eq!(err, panicor_provision::BURN_REFUSED);
    assert!(sim.store.lock().unwrap().ik.is_none(), "no key burnt without confirmation");

    // The device enforces it too, independent of the host's check.
    let mut c = panicor_provision::Client::connect(open(&sim.path).unwrap()).unwrap();
    let err = c.genkey(false).unwrap_err();
    assert!(err.contains(panicor_proto::prov::status::describe(panicor_proto::prov::status::CONFIRM_REQUIRED)), "{err}");
    assert!(sim.store.lock().unwrap().ik.is_none());

    // Confirmed: the key is created once; a later GENKEY returns the same key, even unconfirmed.
    let first = c.genkey(true).unwrap();
    assert_eq!(c.genkey(false).unwrap(), first, "an existing eFuse key is reused, never replaced");
    drop(c);

    enroll(&dir, &rec, &sim, &EnrollOptions::default()).expect("device with a key needs no confirmation");
    let s = sim.store.lock().unwrap();
    assert!(s.committed);
    assert_eq!(s.ik.as_ref().unwrap().public_raw, first);
}

/// PLAN.md C30b: a release CA enrols and arms only locked-down dongles; a dev CA anything.
#[test]
fn a_release_ca_enrols_and_arms_only_locked_down_dongles() {
    use panicor_link::role::CaRole;
    let dir = tmp("enroll-release-ca");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "fortress", CaRole::Release).unwrap();
    assert_eq!(panicor_link::role::read(&dir), Ok(CaRole::Release));
    let opts = EnrollOptions { burn_confirmed: true, ..Default::default() };

    // a development board (no Secure Boot, JTAG and download mode open) is refused
    let dev = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    let err = enroll(&dir, &rec, &dev, &opts).unwrap_err();
    assert!(err.contains("release CA") && err.contains("ROM download mode disabled") && err.contains("Secure Boot"), "{err}");
    assert!(!dev.store.lock().unwrap().committed, "nothing provisioned");
    drop(dev);

    // a locked-down one is enrolled and armed
    let sim = panicor_sim::spawn(Store { release: true, ..Store::blank_efuse() }, Quirks::default()).unwrap();
    let e = enroll(&dir, &rec, &sim, &opts).unwrap();
    arm(&dir, &rec, &e, &sim).expect("release dongle arms with a release CA");

    // the same dongle reporting a development state later: panicord refuses to arm
    sim.store.lock().unwrap().release = false;
    let err = arm(&dir, &rec, &e, &sim).unwrap_err();
    assert!(err.contains("not in the release state") && err.contains("secure-boot"), "{err}");
}

#[test]
fn a_dev_ca_arms_a_development_board() {
    use panicor_link::role::CaRole;
    let dir = tmp("enroll-dev-ca");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "lab", CaRole::Dev).unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    let e = enroll(&dir, &rec, &sim, &EnrollOptions { burn_confirmed: true, ..Default::default() }).unwrap();
    arm(&dir, &rec, &e, &sim).expect("dev CA arms a development board (with a warning)");
}

/// C33 L7: the first session after COMMIT fails (port busy, unplugged): the dongle is
/// committed but has no record. The next `enroll` finishes the enrolment from the marker
/// written before COMMIT, instead of needing an erase.
#[test]
fn an_interrupted_enrolment_is_finished_by_the_next_one() {
    let dir = tmp("enroll-interrupted");
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let sim = panicor_sim::spawn(Store::default(), Quirks::default()).unwrap();
    let mut calls = 0;
    // the provisioning connection works, every first-session attempt fails
    let flaky = || {
        calls += 1;
        if calls == 1 { open(&sim.path) } else { Err("port went away".to_string()) }
    };
    let err = panicor_provision::enroll(&dir, &rec, flaky, &EnrollOptions::default()).unwrap_err();
    assert!(err.contains("enroll` again"), "{err}");
    assert!(panicor_provision::single_identity(&rec).is_err(), "no record yet");
    let e = enroll(&dir, &rec, &sim, &EnrollOptions::default()).unwrap();
    assert_eq!(panicor_provision::single_identity(&rec).unwrap(), e.record.identity);
    assert!(!std::fs::read_dir(&rec).unwrap().flatten().any(|f| f.path().extension().is_some_and(|x| x == "enrolling")), "marker removed");
    // and it is a working enrolment: a normal session explains everything
    panicor_provision::reconfirm(&dir, &rec, &e.record.identity, open(&sim.path).unwrap(), false).unwrap();
}
