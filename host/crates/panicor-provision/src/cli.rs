//! The provisioning commands (init, enroll, reconfirm, update, state, update-bootloader,
//! signing-key, prepare, info) with their arguments, output and questions on the given
//! streams: panicorctl runs them in-process (PLAN.md C38 phase 4), the panicor-provision
//! binary on stdin/stdout.

/// Write a line to `out` (output errors are not the command's failure).
macro_rules! say {
    ($o:expr, $($t:tt)*) => {{
        let _ = writeln!($o, $($t)*);
    }};
}

/// The same without the newline.
macro_rules! sayn {
    ($o:expr, $($t:tt)*) => {{
        let _ = write!($o, $($t)*);
        let _ = $o.flush();
    }};
}

use panicor_link::role::CaRole;
use std::path::{Path, PathBuf};
use std::io::{BufRead, Write};

use panicor_link::framed::Framed;
use crate::prepare;
use crate::{
    config_snippet, confirm_update, enroll, has_ca, image_info, init, label, probe, reconfirm, send_update,
    single_identity, udev_rule, EnrollOptions, Probe, CA_KEY,
};

pub const USAGE: &str = "\
usage:  (defaults: --dir /etc/panicor, --port /dev/panicor or the only Espressif serial port)
  panicor-provision init   [--dir DIR] [--host-name NAME] [--ca-name NAME] [--role release|dev] [--no-ca]
      create the host identity in DIR: a project CA plus a CA-issued host certificate, or
      with --no-ca a self-signed host certificate (devices are then trusted by pinning only)
  panicor-provision state [--dir DIR] [--port TTY] [--record-dir RDIR] [--identity HEX]
      read-only: firmware and bootloader versions, pending update, counters (update mode,
      answered by every firmware from 1.0 on)
  panicor-provision update-tee [--dir DIR] [--port TTY] --image FILE [--identity HEX] [--yes]
      replace the dongle's TEE (update mode, PLAN.md C46): FILE is the signed ESP-TEE image
      (esp_tee.bin); never a lower secure version than the running TEE. The new TEE is
      confirmed by an attestation and pinned in the device record
  panicor-provision update-bootloader [--dir DIR] [--port TTY] --image FILE [--backup FILE]
                                      [--signed] [--identity HEX] [--yes]
      replace the dongle's bootloader (update mode): FILE is signed with this host's key (and
      the backup key), or sent as it is with --signed. It must carry as many signatures as the
      dongle trusts keys and not be older than the one this host installed. RISK: a power loss
      while the dongle copies it (about 0.5 s) bricks the dongle for good
  panicor-provision signing-key [--dir DIR] --backup FILE
      create this host's Secure Boot signing key in DIR and a backup key at FILE (another
      medium, kept offline): every dongle this host prepares trusts exactly these two keys
  panicor-provision prepare [--dir DIR] [--port TTY] --backup FILE [--images IDIR]
      a blank ESP32-C5 (v1.2 or newer): side-channel eFuses, the key stage (IDIR/keystage
      burns the device key), then the release image set in IDIR (default
      /usr/share/panicor/firmware, flash.txt) signed with this host's keys; its first boot
      locks it down for good (Secure Boot, flash encryption, JTAG and download mode off).
      Needs esptool, espefuse, espsecure (esptool package), asks for the typed word 'burn'
  panicor-provision enroll [--dir DIR] [--port TTY] [--record-dir RDIR] [--burn-ecdsa-key]
                           [--accept-tampered]
      provision a device (identity certificate, host pin, commit = new epoch key), then
      learn its epoch in a first session and write the device record to RDIR
      (default /var/lib/panicor). Re-enrolling a reset device increments its enrol count.
      --burn-ecdsa-key   allow a device without a key to burn its P-256 key into eFuse
                         (irreversible; once per dongle, later enrolments reuse it;
                         `prepare` burns it on release boards)
      --accept-tampered  enrol a device that carries the eFuse tamper marker
  panicor-provision reconfirm [--dir DIR] [--port TTY] [--record-dir RDIR] [--identity HEX]
                              [--accept-tampered]
      after panicord refused a boot jump or an unknown session and you checked the device:
      accept its current counters (the epoch must still match)
  panicor-provision update [--dir DIR] [--port TTY] --image FILE [--record-dir RDIR]
                           [--identity HEX] [--yes]
      send a firmware image (ESP-IDF app image; signed with Secure Boot) over an
      authenticated session; the device checks it, reboots into it and keeps it only after
      the confirming session that follows. Stop panicord first.
  panicor-provision info   [--port TTY]
      show firmware version, provisioning state, key backend and serial
      (a committed device refuses provisioning mode and only reports that)

With a project CA, keep DIR/ca.key offline after enrolling your devices; panicord does not
need it.";

struct Args {
    cmd: String,
    dir: Option<PathBuf>,
    port: Option<PathBuf>,
    record_dir: PathBuf,
    identity: Option<String>,
    host_name: String,
    no_ca: bool,
    ca_name: Option<String>,
    role: CaRole,
    burn_ecdsa_key: bool,
    accept_tampered: bool,
    image: Option<PathBuf>,
    images: Option<PathBuf>,
    signed: bool,
    backup: Option<PathBuf>,
    yes: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut it = args.iter().cloned();
    let cmd = it.next().ok_or("missing command")?;
    let mut a = Args {
        cmd,
        dir: None,
        port: None,
        record_dir: "/var/lib/panicor".into(),
        identity: None,
        host_name: "default".into(),
        no_ca: false,
        ca_name: None,
        role: CaRole::Release,
        burn_ecdsa_key: false,
        accept_tampered: false,
        image: None,
        images: None,
        signed: false,
        backup: None,
        yes: false,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dir" => a.dir = Some(it.next().ok_or("--dir needs a path")?.into()),
            "--port" => a.port = Some(it.next().ok_or("--port needs a path")?.into()),
            "--record-dir" => a.record_dir = it.next().ok_or("--record-dir needs a path")?.into(),
            "--identity" => a.identity = Some(it.next().ok_or("--identity needs a value")?),
            "--host-name" => a.host_name = it.next().ok_or("--host-name needs a value")?,
            "--no-ca" => a.no_ca = true,
            "--ca-name" => a.ca_name = Some(it.next().ok_or("--ca-name needs a value")?),
            "--role" => a.role = CaRole::parse(&it.next().ok_or("--role needs a value")?)?,
            "--burn-ecdsa-key" => a.burn_ecdsa_key = true,
            "--accept-tampered" => a.accept_tampered = true,
            "--image" => a.image = Some(it.next().ok_or("--image needs a path")?.into()),
            "--images" => a.images = Some(it.next().ok_or("--images needs a path")?.into()),
            "--signed" => a.signed = true,
            "--backup" => a.backup = Some(it.next().ok_or("--backup needs a path")?.into()),
            "--yes" => a.yes = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

fn open(port: &Path) -> Result<Framed<panicor_link::serial::Tty>, String> {
    let f = panicor_link::serial::open_tty(port).map_err(|e| format!("{}: {e}", port.display()))?;
    Ok(Framed::new(f))
}

fn run_args(a: Args, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<(), String> {
    // Standard locations (docs/control-concept.md §3): /etc/panicor, and the dongle at
    // /dev/panicor or, before the udev rule exists, the only Espressif serial port.
    let need = |v: &Option<PathBuf>, what: &str| match (v, what) {
        (Some(v), _) => Ok(v.clone()),
        (None, "--dir") => Ok(PathBuf::from("/etc/panicor")),
        (None, "--port") => crate::find_port(),
        (None, _) => Err(format!("{what} is required")),
    };
    match a.cmd.as_str() {
        "init" => {
            let dir = need(&a.dir, "--dir")?;
            let ca_name = a.ca_name.clone().unwrap_or_else(hostname);
            init(&dir, &a.host_name, !a.no_ca, &ca_name, a.role)?;
            if a.no_ca {
                say!(out, "created a self-signed host identity in {} (no project CA)", dir.display());
            } else {
                say!(out, 
                    "created {} CA \"{}\" and host identity in {}",
                    a.role.as_str(),
                    crate::ca_name(&dir)?,
                    dir.display()
                );
                say!(out, 
                    "WARNING: {} is the root of trust. Keep it offline once devices are enrolled.",
                    dir.join(CA_KEY).display()
                );
            }
            Ok(())
        }
        "enroll" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let opts = EnrollOptions { burn_confirmed: a.burn_ecdsa_key, accept_tampered: a.accept_tampered };
            let e = enroll(&dir, &a.record_dir, || open(&port), &opts)?;
            pin_link(&a.record_dir, &e.record.identity, &port, out);
            say!(out, 
                "{} device {} (identity {}, {}), enrol count {}",
                if e.re_enrolment { "re-enrolled" } else { "enrolled" },
                e.serial,
                label(&e.record.identity),
                if has_ca(&dir) { "identity certificate from the project CA" } else { "self-issued identity certificate" },
                e.record.enrol_count
            );
            if e.re_enrolment {
                say!(out, "NOTE: this device was reset since its last enrolment (new epoch key).");
            }
            say!(out, "\n# panicord configuration snippet\n{}", config_snippet(&dir, &a.record_dir, &e, &port));
            say!(out, "# udev rule (/etc/udev/rules.d/99-panicor.rules), then use device = \"/dev/panicor\"");
            sayn!(out, "{}", udev_rule(&e));
            Ok(())
        }
        "reconfirm" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let identity = match &a.identity {
                Some(h) => panicor_link::parse_fingerprint(h).ok_or("--identity must be 64 hex digits")?,
                None => single_identity(&a.record_dir)?,
            };
            let r = reconfirm(&dir, &a.record_dir, &identity, open(&port)?, a.accept_tampered)?;
            pin_link(&a.record_dir, &identity, &port, out);
            say!(out, 
                "reconfirmed device {}: boot {}, session {}, tamper {}",
                label(&identity),
                r.boot_count,
                r.session_count,
                r.tamper_count
            );
            Ok(())
        }
        "update" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let path = need(&a.image, "--image")?;
            let identity = match &a.identity {
                Some(h) => panicor_link::parse_fingerprint(h).ok_or("--identity must be 64 hex digits")?,
                None => single_identity(&a.record_dir)?,
            };
            let img = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let info = image_info(&img)?;
            say!(out, 
                "image {} {} ({} bytes, secure version {}) for device {}",
                info.project,
                info.version,
                info.size,
                info.secure_version,
                label(&identity)
            );
            if !a.yes {
                sayn!(out, "Send it? The device reboots into it; panicord must be stopped. [y/N] ");
                let mut l = String::new();
                input.read_line(&mut l).map_err(|e| e.to_string())?;
                if !matches!(l.trim(), "y" | "Y" | "yes") {
                    return Err("not sent".into());
                }
            }
            let mut last = 0;
            send_update(&dir, &a.record_dir, &identity, open(&port)?, &img, &mut |at, size| {
                let pct = u64::from(at) * 100 / u64::from(size.max(1));
                if pct >= last + 10 || at == size {
                    say!(out, "  {pct:>3} % ({at} of {size} bytes)");
                    last = pct;
                }
            })?;
            say!(out, "accepted by the device; waiting for its reboot");
            // the device reboots: its USB port goes away and comes back
            std::thread::sleep(std::time::Duration::from_secs(2));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut confirm_sent = false;
            let r = loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                match open(&port).and_then(|io| confirm_update(&dir, &a.record_dir, &identity, io, &info.version, confirm_sent, panicor_link::attest::image_digest(&img))) {
                    Ok(r) => break r,
                    Err(e) if e.starts_with(crate::CONFIRM_UNANSWERED) => confirm_sent = true,
                    Err(e) if std::time::Instant::now() >= end => {
                        return Err(format!("{e} (the device rolls the update back unless a session confirms it within 60 s)"))
                    }
                    Err(e) if e.contains("not explained") || e.contains("rolled back") => return Err(e),
                    Err(_) => continue,
                }
            };
            say!(out, "firmware {} confirmed by the device; record: boot {}", info.version, r.boot_count);
            Ok(())
        }
        "state" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let identity = match &a.identity {
                Some(h) => panicor_link::parse_fingerprint(h).ok_or("--identity must be 64 hex digits")?,
                None => single_identity(&a.record_dir)?,
            };
            let st = crate::query(&dir, &a.record_dir, &identity, open(&port)?)?;
            say!(out, 
                "firmware   {} ({}), secure version {} (eFuse {})\nbootloader version {}\npending    {}\nself-check {}\ncounters   boot {} session {} tamper {}\nflags      {}",
                st.version,
                st.project,
                st.app_secure_version,
                st.efuse_secure_version,
                st.bootloader_version,
                if st.pending { "yes (an update waits for confirmation)" } else { "no" },
                if st.self_check_ok { "ok" } else { "FAILED" },
                st.boot_count,
                st.session_count,
                st.tamper_count,
                panicor_proto::app::state_flag::describe(st.flags)
            );
            Ok(())
        }
        "update-bootloader" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let path = need(&a.image, "--image")?;
            let identity = match &a.identity {
                Some(h) => panicor_link::parse_fingerprint(h).ok_or("--identity must be 64 hex digits")?,
                None => single_identity(&a.record_dir)?,
            };
            let img = if a.signed {
                std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?
            } else {
                prepare::sign_bootloader(&dir, a.backup.as_deref(), &path, &dir.join("bootloader-signed.bin"))?
            };
            let need_sigs = prepare::trusted_keys(&dir);
            let info = crate::bootloader_info(&img)?;
            say!(out, 
                "bootloader version {} ({} bytes, {} signature(s), {need_sigs} needed) for device {}",
                info.version,
                info.size,
                info.signatures,
                label(&identity)
            );
            say!(out, 
                "WARNING: the dongle copies it over its bootloader. A power loss during that copy (about half a \
                 second) leaves it unbootable FOR GOOD unless it has a recovery bootloader (release boards prepared since PLAN.md C41)."
            );
            if !a.yes {
                sayn!(out, "Type 'bootloader' to send it (panicord must be stopped): ");
                let mut l = String::new();
                input.read_line(&mut l).map_err(|e| e.to_string())?;
                if l.trim() != "bootloader" {
                    return Err("not sent".into());
                }
            }
            let mut last = 0;
            crate::send_bootloader(&dir, &a.record_dir, &identity, open(&port)?, &img, need_sigs, &mut |at, size| {
                let pct = u64::from(at) * 100 / u64::from(size.max(1));
                if pct >= last + 25 || at == size {
                    say!(out, "  {pct:>3} % ({at} of {size} bytes)");
                    last = pct;
                }
            })?;
            say!(out, "written by the device; waiting for its reboot");
            std::thread::sleep(std::time::Duration::from_secs(2));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let r = loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                match open(&port).and_then(|io| crate::confirm_bootloader(&dir, &a.record_dir, &identity, io, info.version, panicor_link::attest::image_digest(&img))) {
                    Ok(r) => break r,
                    Err(e) if e.contains("not explained") || e.contains("reports bootloader") => return Err(e),
                    Err(e) if std::time::Instant::now() >= end => return Err(e),
                    Err(_) => continue,
                }
            };
            say!(out, "bootloader {} running; record: boot {}", info.version, r.boot_count);
            Ok(())
        }
        "update-tee" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let path = need(&a.image, "--image")?;
            let identity = match &a.identity {
                Some(h) => panicor_link::parse_fingerprint(h).ok_or("--identity must be 64 hex digits")?,
                None => single_identity(&a.record_dir)?,
            };
            let img = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let info = crate::tee_image_info(&img)?;
            say!(out, "TEE image {} ({} bytes, secure version {}) for device {}", info.version, info.size, info.secure_version, label(&identity));
            if !a.yes {
                sayn!(out, "Send it? The device switches to it and restarts; panicord must be stopped. [y/N] ");
                let mut l = String::new();
                input.read_line(&mut l).map_err(|e| e.to_string())?;
                if !matches!(l.trim(), "y" | "Y" | "yes") {
                    return Err("not sent".into());
                }
            }
            let mut last = 0;
            crate::send_tee_update(&dir, &a.record_dir, &identity, open(&port)?, &img, &mut |at, size| {
                let pct = u64::from(at) * 100 / u64::from(size.max(1));
                if pct >= last + 25 || at == size {
                    say!(out, "  {pct:>3} % ({at} of {size} bytes)");
                    last = pct;
                }
            })?;
            say!(out, "accepted by the device; waiting for its restart into the new TEE");
            std::thread::sleep(std::time::Duration::from_secs(3));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(40);
            let r = loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                match open(&port).and_then(|io| crate::confirm_tee_update(&dir, &a.record_dir, &identity, io, || open(&port), &info)) {
                    Ok(r) => break r,
                    Err(e) if e.contains("not explained") || e.contains("does not run") || e.contains("unverified") => return Err(e),
                    Err(e) if std::time::Instant::now() >= end => return Err(e),
                    Err(_) => continue,
                }
            };
            say!(out, "TEE {} running and attested; record: boot {}", info.version, r.boot_count);
            Ok(())
        }
        "signing-key" => {
            let dir = need(&a.dir, "--dir")?;
            let backup = need(&a.backup, "--backup")?;
            let (host, bk) = prepare::create_signing_keys(&dir, &backup)?;
            say!(out, "host signing key   {} (digest {host})", dir.join(prepare::SIGNING_KEY).display());
            say!(out, "backup signing key {} (digest {bk})", backup.display());
            say!(out, 
                "WARNING: keep the backup key OFFLINE (another medium, another place). It is needed when a \
                 dongle is prepared and for bootloader updates; without the host key and the backup key, the \
                 dongles of this host can never be updated again."
            );
            Ok(())
        }
        "prepare" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let images = a.images.clone().unwrap_or_else(|| "/usr/share/panicor/firmware".into());
            let backup = need(&a.backup, "--backup")?;
            let p = prepare::Prepare { dir: &dir, port: &port, images: &images, backup: &backup, work: dir.join("prepared") };
            let mut info = || match probe(open(&port)?)? {
                Probe::Open(i) => Ok(i),
                Probe::Committed => Err("the dongle is already committed".into()),
            };
            // key stage: GENKEY with the burn confirmation (the typed "burn" above it)
            let mut genkey = || crate::Client::connect(open(&port)?)?.genkey(true);
            prepare::prepare(&p, input, out, &mut info, &mut genkey)
        }
        "info" => {
            let port = need(&a.port, "--port")?;
            let i = match probe(open(&port)?)? {
                Probe::Open(i) => i,
                Probe::Committed => {
                    say!(out, "state    Committed (provisioning locked)");
                    return Ok(());
                }
            };
            say!(out, 
                "firmware {}.{}.{}\nstate    {:?}\nbackend  {:?}\nserial   {}",
                i.firmware[0], i.firmware[1], i.firmware[2], i.state, i.backend, i.serial_hex()
            );
            say!(out, "{}", crate::describe_security(&i.security));
            Ok(())
        }
        other => Err(format!("unknown command: {other}")),
    }
}


/// This machine's hostname (the default CA name, C30), empty if unknown.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Pin the dongle's USB path as it is now (PLAN.md C34 #8): enrolment and reconfirm happen
/// with the admin present and the dongle where it belongs. The challenge round trip is
/// pinned again at the next arming.
fn pin_link(record_dir: &std::path::Path, identity: &[u8; 32], port: &std::path::Path, out: &mut dyn Write) {
    let path = match panicor_link::usbpath::UsbPath::of_tty(port) {
        Ok(p) => p,
        Err(e) => {
            say!(out, "note: USB path not pinned ({e}); panicord pins it at the next arming");
            return;
        }
    };
    let r = panicor_link::record::Record::load(record_dir, identity).and_then(|mut r| {
        r.usb_path = Some(path.pinned());
        r.rtt_ms = None;
        r.store(record_dir).map(|_| r)
    });
    match r {
        Ok(_) => {
            say!(out, "USB path pinned ({} hub(s) between host and dongle):", path.hubs());
            for l in path.diagram() {
                say!(out, "  {l}");
            }
            if path.hubs() > 0 {
                say!(out, "NOTE: a hub sits between host and dongle: plug the dongle directly into the machine for a strict pin.");
            }
        }
        Err(e) => say!(out, "note: USB path not pinned: {e}"),
    }
}

/// Run one command line (without the program name), e.g. `["enroll", "--port", "/dev/x"]`.
pub fn run(args: &[String], input: &mut dyn BufRead, out: &mut dyn Write) -> Result<(), String> {
    let a = parse(args).map_err(|e| format!("{e}\n\n{USAGE}"))?;
    run_args(a, input, out)
}
