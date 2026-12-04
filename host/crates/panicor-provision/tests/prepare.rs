//! Preparing a fresh dongle (PLAN.md C30b) with stand-ins for esptool's tools: they record
//! their calls, the simulator plays the dongle after its first boot. One test function, because
//! the tools are chosen through process-wide environment variables.

use std::fs;
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use panicor_link::framed::Framed;
use panicor_provision::prepare::{self, Prepare};
use panicor_provision::{probe, Probe};
use panicor_sim::{Quirks, Store};

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\necho \"{name} $*\" >> \"{}\"\n{body}", dir.join("calls.log").display())).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Value of `--name` in "$@" (shell).
const ARG: &str = r#"arg() { want=$1; shift; while [ $# -gt 0 ]; do [ "$1" = "$want" ] && { echo "$2"; return; }; shift; done; }"#;

fn app_image() -> Vec<u8> {
    let mut v = vec![0u8; 4096];
    v[0] = 0xE9;
    v[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    v[36..40].copy_from_slice(&1u32.to_le_bytes());
    v[48..53].copy_from_slice(b"1.0.0");
    v[80..87].copy_from_slice(b"panicor");
    v
}

fn info_of(path: &Path) -> Result<panicor_proto::prov::Info, String> {
    std::thread::sleep(Duration::from_millis(150));
    let io = Framed::new(panicor_link::serial::open_tty(path).map_err(|e| e.to_string())?);
    match probe(io)? {
        Probe::Open(i) => Ok(i),
        Probe::Committed => Err("committed".into()),
    }
}

/// The first 24 bytes of an ESP image header for `chip_id` with a minimum revision.
fn bootloader_image(chip_id: u16, min_rev: u16) -> Vec<u8> {
    let mut v = vec![0u8; 64];
    v[0] = 0xE9;
    v[12..14].copy_from_slice(&chip_id.to_le_bytes());
    v[15..17].copy_from_slice(&min_rev.to_le_bytes());
    v[17..19].copy_from_slice(&199u16.to_le_bytes());
    v
}

/// A release image set and its key stage for a chip (`boot`: the bootloader offset).
fn image_set(root: &Path, chip_id: u16, min_rev: u16, boot: &str) -> PathBuf {
    let images = root.join(format!("images-{chip_id:x}"));
    for (d, min) in [(images.clone(), min_rev), (images.join(prepare::KEY_STAGE), min_rev)] {
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("bootloader.bin"), bootloader_image(chip_id, min)).unwrap();
        fs::write(d.join("partition-table.bin"), b"TABLE").unwrap();
        fs::write(d.join("panicor.bin"), app_image()).unwrap();
        fs::write(d.join(prepare::MANIFEST), format!("{boot} bootloader.bin\n0x10000 partition-table.bin\n0x20000 panicor.bin\n")).unwrap();
    }
    images
}

fn blank_summary(chip: &str, major: u8, minor: u8) -> String {
    format!(
        "Detecting chip type... {chip}\nSECURE_BOOT_EN (BLOCK0) x = False R/W (0b0)\nSPI_BOOT_CRYPT_CNT (BLOCK0) x = Disable R/W (0b000)\n\
KEY_PURPOSE_0 (BLOCK0) x = USER R/W\nKEY_PURPOSE_1 (BLOCK0) x = USER R/W\nKEY_PURPOSE_2 (BLOCK0) x = USER R/W\n\
KEY_PURPOSE_3 (BLOCK0) x = USER R/W\nKEY_PURPOSE_4 (BLOCK0) x = USER R/W\nKEY_PURPOSE_5 (BLOCK0) x = USER R/W\n\
WAFER_VERSION_MINOR (BLOCK1) x = {minor} R/W (0x0)\nWAFER_VERSION_MAJOR (BLOCK1) x = {major} R/W (0b01)\n\
SEC_DPA_LEVEL (BLOCK0) x = 0 R/W (0b00)\nXTS_DPA_CLK_ENABLE (BLOCK0) x = False R/W (0b0)\nECC_FORCE_CONST_TIME (BLOCK0) x = False R/W (0b0)\n"
    )
}

fn genkey_of(path: &Path) -> Result<Vec<u8>, String> {
    std::thread::sleep(Duration::from_millis(150));
    let io = Framed::new(panicor_link::serial::open_tty(path).map_err(|e| e.to_string())?);
    panicor_provision::Client::connect(io)?.genkey(true)
}

#[test]
fn signing_keys_then_prepare_a_blank_chip() {
    let root = tmp("prepare");
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let summary = tools.join("summary.txt");
    let blank = blank_summary("ESP32-H2", 0, 1);
    fs::write(&summary, &blank).unwrap();
    let espsecure = script(&tools, "espsecure", &format!(
        "{ARG}\ncase \"$1\" in\n\
         generate-signing-key) echo \"KEY $RANDOM\" > \"$(eval echo \\${{$#}})\" ;;\n\
         digest-sbv2-public-key) head -c 32 /dev/urandom > \"$(arg --output \"$@\")\" ;;\n\
         sign-data) out=$(arg --output \"$@\"); cp \"$(eval echo \\${{$#}})\" \"$out\"; echo SIGNED >> \"$out\" ;;\n\
         verify-signature) grep -q SIGNED \"$(eval echo \\${{$#}})\" ;;\n\
         esac\n"
    ));
    // espefuse: the summary; burn-efuse NAME VALUE ... rewrites those fields in it
    let espefuse = script(&tools, "espefuse", &format!(
        "s=\"{}\"\nwhile [ $# -gt 0 ] && [ \"$1\" != burn-efuse ]; do shift; done\n\
         if [ \"$1\" = burn-efuse ]; then shift; while [ $# -ge 2 ]; do\n\
           v=$2; [ \"$v\" = 1 ] && [ \"$1\" != SEC_DPA_LEVEL ] && v=True\n\
           sed -i \"s/^$1 (BLOCK0) x = [^ ]*/$1 (BLOCK0) x = $v/\" \"$s\"; shift 2; done; exit 0; fi\n\
         cat \"$s\"\n",
        summary.display()
    ));
    let esptool = script(&tools, "esptool", "exit 0\n");
    std::env::set_var("PANICOR_ESPSECURE", &espsecure);
    std::env::set_var("PANICOR_ESPEFUSE", &espefuse);
    std::env::set_var("PANICOR_ESPTOOL", &esptool);

    // keys: host key next to the CA, backup elsewhere; never overwritten
    let dir = root.join("host");
    let backup = root.join("stick").join("backup.pem");
    fs::create_dir_all(backup.parent().unwrap()).unwrap();
    let (h, b) = prepare::create_signing_keys(&dir, &backup).unwrap();
    assert_ne!(h, b);
    assert_eq!(fs::metadata(dir.join(prepare::SIGNING_KEY)).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(fs::read_to_string(dir.join(prepare::SIGNING_DIGESTS)).unwrap().contains(&h));
    assert!(prepare::create_signing_keys(&dir, &backup).unwrap_err().contains("already exists"));
    assert!(prepare::create_signing_keys(&dir, &dir.join("b.pem")).is_err(), "backup next to the host key");

    // ESP32-H2: the project's (unsigned) image set and its key stage
    let images = image_set(&root, 0x10, 0, "0x0");
    let sim = panicor_sim::spawn(Store { release: true, ..Store::blank_efuse() }, Quirks::default()).unwrap();
    let p = Prepare { dir: &dir, port: &sim.path, images: &images, backup: &backup, work: dir.join("prepared") };
    let path = sim.path.clone();
    let mut info = || info_of(&path);
    let mut genkey = || genkey_of(&path);

    // no "burn": nothing flashed or burnt
    let mut out = Vec::new();
    let e = prepare::prepare(&p, &mut Cursor::new(b"yes\n".to_vec()), &mut out, &mut info, &mut genkey).unwrap_err();
    assert!(e.contains("nothing flashed"), "{e}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    assert!(!calls.contains("write-flash") && !calls.contains("erase-flash") && !calls.contains("burn-efuse"), "{calls}");
    assert!(calls.contains("esptool --port") && calls.contains("hard-reset run"), "the chip is started again: {calls}");

    // "burn": key stage first (device key), then the signed release set; first boot reports
    // the release state; the public key is kept for `enroll --ik-public`
    let mut out = Vec::new();
    prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut out, &mut info, &mut genkey).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("release state   yes") && text.contains("DIS_DOWNLOAD_MODE"), "{text}");
    assert!(text.contains("--ik-public 04"), "{text}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    assert!(!calls.contains("burn-efuse"), "no side-channel eFuses on the H2: {calls}");
    let sign_bl = calls.lines().find(|l| l.contains("sign-data") && l.contains("bootloader.bin")).unwrap();
    assert!(sign_bl.contains(prepare::SIGNING_KEY) && sign_bl.contains("backup.pem"), "{sign_bl}");
    let sign_app = calls.lines().find(|l| l.contains("sign-data") && l.contains("panicor.bin")).unwrap();
    assert!(!sign_app.contains("backup.pem"), "the app is signed with the host key only: {sign_app}");
    let writes: Vec<&str> = calls.lines().filter(|l| l.contains("write-flash")).collect();
    assert_eq!(writes.len(), 2, "{calls}");
    assert!(writes[0].contains("keystage/bootloader.bin") && !writes[0].contains("prepared/"), "key stage first: {}", writes[0]);
    assert!(writes[1].contains("0x0 ") && writes[1].contains("prepared/bootloader.bin") && writes[1].contains("0x20000"), "{}", writes[1]);
    let serial = fs::read_dir(dir.join("prepared")).unwrap().filter_map(|e| e.ok()).find(|e| e.path().extension().is_some_and(|x| x == "ik_public"));
    assert!(serial.is_some(), "public key file written");
    drop(sim);

    // a chip that is not blank is refused before anything is written
    fs::write(&summary, blank.replace("KEY_PURPOSE_0 (BLOCK0) x = USER", "KEY_PURPOSE_0 (BLOCK0) x = ECDSA_KEY")).unwrap();
    fs::write(tools.join("calls.log"), "").unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    let path = sim.path.clone();
    let mut info = || info_of(&path);
    let mut genkey = || genkey_of(&path);
    let p = Prepare { dir: &dir, port: &sim.path, images: &images, backup: &backup, work: dir.join("prepared") };
    let e = prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info, &mut genkey).unwrap_err();
    assert!(e.contains("not blank") && e.contains("KEY_PURPOSE_0"), "{e}");
    assert!(!fs::read_to_string(tools.join("calls.log")).unwrap().contains("write-flash"));

    // a first boot that does not end in the release state is reported as such
    fs::write(&summary, &blank).unwrap();
    let e = prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info, &mut genkey).unwrap_err();
    assert!(e.contains("NOT in the release state") && e.contains("Secure Boot"), "{e}");
    drop(sim);

    // ESP32-C5: release images need v1.2; the devkit's v1.0 is refused before anything burns
    let c5 = image_set(&root, 0x17, 102, "0x2000");
    fs::write(&summary, blank_summary("ESP32-C5", 1, 0)).unwrap();
    fs::write(tools.join("calls.log"), "").unwrap();
    let sim = panicor_sim::spawn(Store { release: true, ..Store::blank_efuse() }, Quirks::default()).unwrap();
    let path = sim.path.clone();
    let mut info = || info_of(&path);
    let mut genkey = || genkey_of(&path);
    let p = Prepare { dir: &dir, port: &sim.path, images: &c5, backup: &backup, work: dir.join("prepared-c5") };
    let e = prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info, &mut genkey).unwrap_err();
    assert!(e.contains("v1.0") && e.contains("nothing burnt"), "{e}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    assert!(!calls.contains("burn-efuse") && !calls.contains("write-flash"), "{calls}");
    // an H2 image set on a C5 is refused too
    let p_h2 = Prepare { dir: &dir, port: &sim.path, images: &images, backup: &backup, work: dir.join("prepared-c5") };
    let e = prepare::prepare(&p_h2, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info, &mut genkey).unwrap_err();
    assert!(e.contains("ESP32-C5") && e.contains("ESP32-H2"), "{e}");

    // a v1.2 C5: side-channel eFuses first, then the key stage, then the release set at 0x2000
    fs::write(&summary, blank_summary("ESP32-C5", 1, 2)).unwrap();
    fs::write(tools.join("calls.log"), "").unwrap();
    let mut out = Vec::new();
    prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut out, &mut info, &mut genkey).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("ESP32-C5 v1.2") && text.contains("burnt: SEC_DPA_LEVEL=3, XTS_DPA_CLK_ENABLE=1, ECC_FORCE_CONST_TIME=1"), "{text}");
    assert!(text.contains("enroll).") && !text.contains("--ik-public"), "the C5 reads its public key back: {text}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    let pos = |pat: &str| calls.find(pat).unwrap_or_else(|| panic!("{pat} not in {calls}"));
    assert!(pos("burn-efuse") < pos("write-flash"), "{calls}");
    let writes: Vec<&str> = calls.lines().filter(|l| l.contains("write-flash")).collect();
    assert!(writes[0].contains("esp32c5") && writes[0].contains("0x2000 ") && writes[0].contains("keystage/"), "{}", writes[0]);
    assert!(writes[1].contains("0x2000 ") && writes[1].contains("prepared-c5/bootloader.bin"), "{}", writes[1]);
    let sum = fs::read_to_string(&summary).unwrap();
    assert!(sum.contains("SEC_DPA_LEVEL (BLOCK0) x = 3") && sum.contains("XTS_DPA_CLK_ENABLE (BLOCK0) x = True"), "{sum}");
}
