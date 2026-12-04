//! Firmware update (PLAN.md C29) against the simulated device: the image goes over an
//! authenticated session, the device "reboots", the confirming session accepts exactly that
//! power-up; refusals (older secure version, foreign project, bad image, unexplained boot).

use std::path::{Path, PathBuf};
use std::time::Duration;

use panicor_link::framed::Framed;
use panicor_provision::{confirm_update, image_info, send_update, EnrollOptions, Enrolled};
use panicor_sim::{Event, Quirks, SimHandle, Store};

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The simulator keeps a refused session until it notices the host is gone (as the
/// firmware does), so the tty can stay locked for a few seconds: retry.
fn open(path: &Path) -> Framed<panicor_link::serial::Tty> {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        match panicor_link::serial::open_tty(path) {
            Ok(f) => return Framed::new(f),
            Err(e) if std::time::Instant::now() > end => panic!("{}: {e}", path.display()),
            Err(_) => {}
        }
    }
}

/// A minimal ESP-IDF app image: header, segment header, app description, payload.
fn image(secure_version: u32, project: &str, len: usize) -> Vec<u8> {
    let mut v = vec![0u8; len];
    v[0] = 0xE9;
    v[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    v[36..40].copy_from_slice(&secure_version.to_le_bytes());
    v[48..48 + 5].copy_from_slice(b"1.2.3");
    v[80..80 + project.len()].copy_from_slice(project.as_bytes());
    for (i, b) in v.iter_mut().enumerate().skip(112) {
        *b = (i * 7) as u8;
    }
    v
}

fn setup(name: &str) -> (PathBuf, PathBuf, SimHandle, Enrolled) {
    let dir = tmp(name);
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let sim = panicor_sim::spawn(Store::default(), Quirks::default()).unwrap();
    let e = panicor_provision::enroll(&dir, &rec, || Ok(open(&sim.path)), &EnrollOptions::default()).unwrap();
    (dir, rec, sim, e)
}

#[test]
fn image_header_is_read() {
    let i = image_info(&image(3, "panicor", 4096)).unwrap();
    assert_eq!((i.size, i.secure_version, i.version.as_str(), i.project.as_str()), (4096, 3, "1.2.3", "panicor"));
    assert!(image_info(&[0u8; 200]).is_err());
    let mut no_desc = image(0, "panicor", 200);
    no_desc[32] = 0;
    assert!(image_info(&no_desc).is_err());
}

#[test]
fn update_then_confirm() {
    let (dir, rec, sim, e) = setup("update-ok");
    let id = e.record.identity;
    // 10 000 bytes: 42 chunks, the last one partial, more than the window
    let img = image(1, "panicor", 10_000);
    let mut steps = vec![];
    let info = send_update(&dir, &rec, &id, open(&sim.path), &img, &mut |at, _| steps.push(at)).unwrap();
    assert_eq!(info.secure_version, 1);
    assert_eq!(*steps.last().unwrap(), 10_000);
    assert!(sim.wait_for(Duration::from_secs(5), |ev| *ev == Event::Updated(10_000, 1)).is_some());
    assert_eq!(sim.store.lock().unwrap().updated_image.as_deref(), Some(&img[..]));
    let before = e.record.boot_count;
    let r = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, Some([6; 32])).unwrap();
    assert_eq!(r.attest.app, Some([6; 32]));
    assert_eq!(r.boot_count, before + 1);
    // a second confirmation would need yet another boot: refused, nothing written
    let err = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap_err();
    assert!(err.contains("not explained"), "{err}");
}

#[test]
fn refusals() {
    let (dir, rec, sim, e) = setup("update-refused");
    let id = e.record.identity;
    sim.store.lock().unwrap().secure_version = 2;
    let err = send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 1000), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("older security version"), "{err}");
    let err = send_update(&dir, &rec, &id, open(&sim.path), &image(2, "other", 1000), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("not panicor"), "{err}");
    assert!(sim.store.lock().unwrap().updated_image.is_none(), "nothing accepted");
}

/// An image with the given version string (PLAN.md C44 build numbers).
fn image_v(secure_version: u32, version: &str) -> Vec<u8> {
    let mut v = image(secure_version, "panicor", 2000);
    v[48..80].fill(0);
    v[48..48 + version.len()].copy_from_slice(version.as_bytes());
    v
}

#[test]
fn older_build_is_refused() {
    let (dir, rec, sim, e) = setup("update-build");
    let id = e.record.identity;
    assert_eq!(panicor_provision::fw_build("1.0.0+412.g6123263-dirty"), 412);
    assert_eq!(panicor_provision::fw_build("6123263"), 0);
    sim.store.lock().unwrap().running_version = "1.0.0+50.gaaaaaaa".into();
    // older than the running build: refused before anything is sent
    let err = send_update(&dir, &rec, &id, open(&sim.path), &image_v(1, "1.0.0+40.gbbbbbbb"), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("older than build 50"), "{err}");
    assert!(sim.store.lock().unwrap().updated_image.is_none(), "nothing sent");
    // a newer build goes through; the record keeps the build this host installed
    send_update(&dir, &rec, &id, open(&sim.path), &image_v(1, "1.0.0+60.gccccccc"), &mut |_, _| {}).unwrap();
    let r = confirm_update(&dir, &rec, &id, open(&sim.path), "1.0.0+60.gccccccc", false, None).unwrap();
    assert_eq!(r.firmware_build, 60);
    // even if the dongle claims an older running build, the host's record is the floor
    sim.store.lock().unwrap().running_version = "1.0.0+10.gdddddddd".into();
    let err = send_update(&dir, &rec, &id, open(&sim.path), &image_v(1, "1.0.0+55.geeeeeee"), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("older than build 60"), "{err}");
}

#[test]
fn unexplained_boot_is_refused() {
    let (dir, rec, sim, e) = setup("update-boot-jump");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(0, "panicor", 3000), &mut |_, _| {}).unwrap();
    sim.store.lock().unwrap().counters.boot_count += 1; // powered up somewhere else as well
    let err = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap_err();
    assert!(err.contains("not explained") && err.contains("reconfirm"), "{err}");
}

#[test]
fn rolled_back_update_is_not_confirmed() {
    let (dir, rec, sim, e) = setup("update-rolled-back");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 3000), &mut |_, _| {}).unwrap();
    // the new image failed before it counted its boot; the previous one boots and counts it:
    // boot + 1 exactly as expected, but the device is not running the update
    {
        let mut st = sim.store.lock().unwrap();
        st.pending_verify = false;
        st.running_version = "1.0.0".into(); // the previous image
    }
    let err = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap_err();
    assert!(err.contains("rolled back"), "{err}");
    // the session itself was explained and recorded: the next one is a normal session
    let r = panicor_link::record::Record::load(&rec, &id).unwrap();
    assert_eq!(r.boot_count, e.record.boot_count + 1);
}

/// C30b.6: from 1.0 on an update can always be installed. A dongle whose firmware speaks
/// another main protocol version refuses normal sessions, but the frozen update mode still
/// takes and confirms an image.
#[test]
fn update_mode_works_across_main_protocol_versions() {
    let (dir, rec, sim, e) = setup("update-cross-version");
    let id = e.record.identity;
    for other in [panicor_proto::PROTOCOL_VERSION + 1, panicor_proto::PROTOCOL_VERSION - 1] {
        sim.store.lock().unwrap().protocol_version = other;
        let refused = panicor_provision::reconfirm(&dir, &rec, &id, open(&sim.path), false);
        assert!(refused.is_err(), "a normal session must fail across main versions");
    }
    let img = image(1, "panicor", 5000);
    send_update(&dir, &rec, &id, open(&sim.path), &img, &mut |_, _| {}).unwrap();
    let r = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap();
    assert_eq!(r.boot_count, e.record.boot_count + 1);
    assert!(!sim.store.lock().unwrap().pending_verify, "confirmed on the device");
    // the dongle back on this host's main version: a normal session explains everything
    sim.store.lock().unwrap().protocol_version = 0;
    panicor_provision::reconfirm(&dir, &rec, &id, open(&sim.path), false).unwrap();
}

/// The dongle confirmed, but its answer was lost before the record was stored: the retry
/// finds the update running, nothing pending, the boot explained - that is a success, not a
/// "rolled back".
#[test]
fn a_lost_confirm_answer_is_confirmed_on_retry() {
    let (dir, rec, sim, e) = setup("update-lost-ack");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 3000), &mut |_, _| {}).unwrap();
    let path = panicor_link::record::Record::path(&rec, &id);
    let before = std::fs::read(&path).unwrap();
    let before_again = before.clone();
    confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap();
    std::fs::write(&path, before).unwrap(); // as if the answer never arrived
    // without having sent the confirmation, the same picture is a rollback to the same version
    let err = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap_err();
    assert!(err.contains("rolled back"), "{err}");
    std::fs::write(&path, &before_again).unwrap();
    let r = confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", true, None).unwrap();
    assert_eq!(r.boot_count, e.record.boot_count + 1);
}

/// C33 L9: the other slot holds the last confirmed image; an update over a pending one is
/// refused before anything is sent.
#[test]
fn no_update_over_a_pending_one() {
    let (dir, rec, sim, e) = setup("update-over-pending");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 3000), &mut |_, _| {}).unwrap();
    let err = send_update(&dir, &rec, &id, open(&sim.path), &image(2, "panicor", 3000), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("unconfirmed") && err.contains("confirm it first"), "{err}");
    confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap();
}

#[test]
fn confirm_refuses_another_version() {
    let (dir, rec, sim, e) = setup("update-other-version");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 3000), &mut |_, _| {}).unwrap();
    let err = confirm_update(&dir, &rec, &id, open(&sim.path), "9.9.9", false, None).unwrap_err();
    assert!(err.contains("rolled back") && err.contains("1.2.3"), "{err}");
    assert!(sim.store.lock().unwrap().pending_verify, "not confirmed");
}

/// A bootloader-shaped image (C30c): magic 0xE9, description 0x50 with `version` at 36, then
/// `sigs` Secure Boot v2 signature blocks (magic 0xE7, version 2) in the sector after it.
fn bootloader(version: u32, sigs: usize) -> Vec<u8> {
    let mut v = vec![0u8; 8192];
    v[0] = 0xE9;
    v[32] = 0x50;
    v[36..40].copy_from_slice(&version.to_le_bytes());
    for i in 0..sigs {
        v[4096 + i * 1216] = 0xE7;
        v[4096 + i * 1216 + 1] = 0x02;
    }
    v
}

#[test]
fn bootloader_update_installs_records_and_never_goes_back() {
    use panicor_provision::{bootloader_info, confirm_bootloader, send_bootloader};
    let (dir, rec, sim, e) = setup("bootloader");
    let id = e.record.identity;
    let i = bootloader_info(&bootloader(2, 2)).unwrap();
    assert_eq!((i.version, i.signatures), (2, 2));
    assert!(bootloader_info(&image(1, "panicor", 4096)).is_err(), "an app is not a bootloader");

    // fewer signatures than the dongle trusts keys: refused before anything is sent
    let err = send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(2, 1), 2, &mut |_, _| {}).unwrap_err();
    assert!(err.contains("1 signature"), "{err}");
    assert!(sim.store.lock().unwrap().bootloader_image.is_none());

    send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(2, 2), 2, &mut |_, _| {}).unwrap();
    assert_eq!(sim.store.lock().unwrap().bootloader_image.as_deref(), Some(&bootloader(2, 2)[..]));
    let r = confirm_bootloader(&dir, &rec, &id, open(&sim.path), 2, Some([7; 32])).unwrap();
    assert_eq!(r.attest.bootloader, Some([7; 32]));
    assert_eq!((r.bootloader_version, r.boot_count), (2, e.record.boot_count + 1));

    // older than what this host installed: refused by the host, and by the dongle as well
    let err = send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(1, 2), 2, &mut |_, _| {}).unwrap_err();
    assert!(err.contains("older than the 2 this host installed"), "{err}");
    let mut r = panicor_link::record::Record::load(&rec, &id).unwrap();
    r.bootloader_version = 0; // a host that forgot it: the dongle still refuses
    r.store(&rec).unwrap();
    let err = send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(1, 2), 2, &mut |_, _| {}).unwrap_err();
    assert!(err.contains("runs bootloader 2"), "{err}");
}

#[test]
fn bootloader_update_waits_for_a_confirmed_firmware() {
    use panicor_provision::send_bootloader;
    let (dir, rec, sim, e) = setup("bootloader-pending");
    let id = e.record.identity;
    send_update(&dir, &rec, &id, open(&sim.path), &image(1, "panicor", 3000), &mut |_, _| {}).unwrap();
    // the new firmware is pending: its staging slot would be the rollback target
    let err = send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(2, 1), 1, &mut |_, _| {}).unwrap_err();
    assert!(err.contains("unconfirmed firmware update"), "{err}");
    confirm_update(&dir, &rec, &id, open(&sim.path), "1.2.3", false, None).unwrap();
    send_bootloader(&dir, &rec, &id, open(&sim.path), &bootloader(2, 1), 1, &mut |_, _| {}).unwrap();
}

/// A TEE-shaped image (C46): one segment starting with the app description (project
/// "esp_tee"), then the appended SHA-256 ESP-TEE's attestation reports.
fn tee_image(secure_version: u32, fill: u8) -> Vec<u8> {
    let seg = 4000usize;
    let mut v = vec![0u8; 32 + seg];
    v[0] = 0xE9;
    v[1] = 1;
    v[23] = 1;
    v[28..32].copy_from_slice(&(seg as u32).to_le_bytes());
    v[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    v[36..40].copy_from_slice(&secure_version.to_le_bytes());
    v[48..48 + 12].copy_from_slice(b"1.1.0~v6.1.1");
    v[80..87].copy_from_slice(b"esp_tee");
    for b in v.iter_mut().skip(112) {
        *b = fill;
    }
    let end = (v.len() + 1).div_ceil(16) * 16;
    v.resize(end, 0);
    let d = ring::digest::digest(&ring::digest::SHA256, &v);
    v.extend_from_slice(d.as_ref());
    v
}

fn attesting_setup(name: &str) -> (PathBuf, PathBuf, SimHandle, Enrolled) {
    let dir = tmp(name);
    let rec = dir.join("records");
    panicor_provision::init(&dir, "test", true, "", panicor_link::role::CaRole::Dev).unwrap();
    let store = Store { attesting: true, tee_secure_version: 1, ..Store::default() };
    let sim = panicor_sim::spawn(store, Quirks::default()).unwrap();
    let mut e = panicor_provision::enroll(&dir, &rec, || Ok(open(&sim.path)), &EnrollOptions::default()).unwrap();
    // panicord records this at the first arming
    e.record.attests = true;
    e.record.store(&rec).unwrap();
    (dir, rec, sim, e)
}

#[test]
fn tee_update_installs_attests_and_never_goes_back() {
    use panicor_provision::{confirm_tee_update, send_tee_update, tee_image_info};
    let (dir, rec, sim, e) = attesting_setup("tee");
    let id = e.record.identity;
    assert!(tee_image_info(&image(1, "panicor", 4096)).is_err(), "an app is not a TEE");

    let img = tee_image(2, 0x5A);
    let info = send_tee_update(&dir, &rec, &id, open(&sim.path), &img, &mut |_, _| {}).unwrap();
    let r = confirm_tee_update(&dir, &rec, &id, open(&sim.path), || Ok(open(&sim.path)), &info).unwrap();
    assert_eq!(r.attest.tee, Some(info.digest));
    assert_eq!(r.boot_count, e.record.boot_count + 1);
    assert_eq!(sim.store.lock().unwrap().tee_secure_version, 2);

    // a lower secure version: the dongle refuses
    let err = send_tee_update(&dir, &rec, &id, open(&sim.path), &tee_image(1, 0x11), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("older"), "{err}");

    // ESP-TEE refuses the image at the switch (signature): the host notices the old TEE
    sim.store.lock().unwrap().tee_switch_fails = true;
    let img = tee_image(2, 0x77);
    let info = send_tee_update(&dir, &rec, &id, open(&sim.path), &img, &mut |_, _| {}).unwrap();
    let err = confirm_tee_update(&dir, &rec, &id, open(&sim.path), || Ok(open(&sim.path)), &info).unwrap_err();
    assert!(err.contains("does not run the TEE image"), "{err}");
    let r = panicor_link::record::Record::load(&rec, &id).unwrap();
    assert_ne!(r.attest.tee, Some(info.digest), "the record keeps expecting the running TEE");
}

#[test]
fn tee_update_needs_an_attesting_dongle() {
    use panicor_provision::send_tee_update;
    let (dir, rec, sim, e) = setup("tee-none");
    let err = send_tee_update(&dir, &rec, &e.record.identity, open(&sim.path), &tee_image(1, 1), &mut |_, _| {}).unwrap_err();
    assert!(err.contains("not attested"), "{err}");
}
