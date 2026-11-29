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

#[test]
fn signing_keys_then_prepare_a_blank_chip() {
    let root = tmp("prepare");
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let blank = "Detecting chip type... ESP32-H2\nSECURE_BOOT_EN (BLOCK0) x = False R/W (0b0)\nSPI_BOOT_CRYPT_CNT (BLOCK0) x = Disable R/W (0b000)\n\
KEY_PURPOSE_0 (BLOCK0) x = USER R/W\nKEY_PURPOSE_1 (BLOCK0) x = USER R/W\nKEY_PURPOSE_2 (BLOCK0) x = USER R/W\n\
KEY_PURPOSE_3 (BLOCK0) x = USER R/W\nKEY_PURPOSE_4 (BLOCK0) x = USER R/W\nKEY_PURPOSE_5 (BLOCK0) x = USER R/W\n";
    fs::write(tools.join("summary.txt"), blank).unwrap();
    let espsecure = script(&tools, "espsecure", &format!(
        "{ARG}\ncase \"$1\" in\n\
         generate_signing_key) echo \"KEY $RANDOM\" > \"$(eval echo \\${{$#}})\" ;;\n\
         digest_sbv2_public_key) head -c 32 /dev/urandom > \"$(arg --output \"$@\")\" ;;\n\
         sign_data) out=$(arg --output \"$@\"); cp \"$(eval echo \\${{$#}})\" \"$out\"; echo SIGNED >> \"$out\" ;;\n\
         verify_signature) grep -q SIGNED \"$(eval echo \\${{$#}})\" ;;\n\
         esac\n"
    ));
    let espefuse = script(&tools, "espefuse", &format!("cat \"{}\"\n", tools.join("summary.txt").display()));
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

    // the project's (unsigned) image set
    let images = root.join("images");
    fs::create_dir_all(&images).unwrap();
    fs::write(images.join("bootloader.bin"), b"BOOTLOADER").unwrap();
    fs::write(images.join("partition-table.bin"), b"TABLE").unwrap();
    fs::write(images.join("panicor.bin"), app_image()).unwrap();
    fs::write(images.join(prepare::MANIFEST), "0x0 bootloader.bin\n0x10000 partition-table.bin\n0x20000 panicor.bin\n").unwrap();

    let sim = panicor_sim::spawn(Store { release: true, ..Store::blank_efuse() }, Quirks::default()).unwrap();
    let p = Prepare { dir: &dir, port: &sim.path, images: &images, backup: &backup, work: dir.join("prepared") };
    let path = sim.path.clone();
    let mut info = || info_of(&path);

    // no "burn": nothing flashed
    let mut out = Vec::new();
    let e = prepare::prepare(&p, &mut Cursor::new(b"yes\n".to_vec()), &mut out, &mut info).unwrap_err();
    assert!(e.contains("nothing flashed"), "{e}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    assert!(!calls.contains("write_flash") && !calls.contains("erase_flash"), "{calls}");

    // "burn": signed (bootloader with both keys), flashed, first boot reports the release state
    let mut out = Vec::new();
    prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut out, &mut info).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("release state   yes") && text.contains("DIS_DOWNLOAD_MODE"), "{text}");
    let calls = fs::read_to_string(tools.join("calls.log")).unwrap();
    let sign_bl = calls.lines().find(|l| l.contains("sign_data") && l.contains("bootloader.bin")).unwrap();
    assert!(sign_bl.contains(prepare::SIGNING_KEY) && sign_bl.contains("backup.pem"), "{sign_bl}");
    let sign_app = calls.lines().find(|l| l.contains("sign_data") && l.contains("panicor.bin")).unwrap();
    assert!(!sign_app.contains("backup.pem"), "the app is signed with the host key only: {sign_app}");
    let wf = calls.lines().find(|l| l.contains("write_flash")).unwrap();
    assert!(wf.contains("0x0 ") && wf.contains("prepared/bootloader.bin") && wf.contains("0x20000") && wf.contains("prepared/panicor.bin"), "{wf}");
    drop(sim);

    // a chip that is not blank is refused before anything is written
    fs::write(tools.join("summary.txt"), blank.replace("KEY_PURPOSE_0 (BLOCK0) x = USER", "KEY_PURPOSE_0 (BLOCK0) x = ECDSA_KEY")).unwrap();
    fs::write(tools.join("calls.log"), "").unwrap();
    let sim = panicor_sim::spawn(Store::blank_efuse(), Quirks::default()).unwrap();
    let path = sim.path.clone();
    let mut info = || info_of(&path);
    let p = Prepare { dir: &dir, port: &sim.path, images: &images, backup: &backup, work: dir.join("prepared") };
    let e = prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info).unwrap_err();
    assert!(e.contains("not blank") && e.contains("KEY_PURPOSE_0"), "{e}");
    assert!(!fs::read_to_string(tools.join("calls.log")).unwrap().contains("write_flash"));

    // a first boot that does not end in the release state is reported as such
    fs::write(tools.join("summary.txt"), blank).unwrap();
    let e = prepare::prepare(&p, &mut Cursor::new(b"burn\n".to_vec()), &mut Vec::new(), &mut info).unwrap_err();
    assert!(e.contains("NOT in the release state") && e.contains("Secure Boot"), "{e}");
}
