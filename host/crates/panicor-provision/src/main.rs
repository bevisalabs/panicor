use std::path::{Path, PathBuf};
use std::process::ExitCode;

use panicor_link::framed::Framed;
use panicor_provision::{
    config_snippet, enroll, has_ca, init, label, probe, reconfirm, single_identity, udev_rule, EnrollOptions, Probe,
    CA_KEY,
};

const USAGE: &str = "\
usage:
  panicor-provision init   --dir DIR [--host-name NAME] [--no-ca]
      create the host identity in DIR: a project CA plus a CA-issued host certificate, or
      with --no-ca a self-signed host certificate (devices are then trusted by pinning only)
  panicor-provision enroll --dir DIR --port TTY [--record-dir RDIR] [--burn-ecdsa-key]
                           [--accept-tampered]
      provision a device (identity certificate, host pin, commit = new epoch key), then
      learn its epoch in a first session and write the device record to RDIR
      (default /var/lib/panicor). Re-enrolling a reset device increments its enrol count.
      --burn-ecdsa-key   allow a device without a key to burn its P-256 key into eFuse
                         (irreversible; needed once per ESP32-H2, later enrolments reuse it)
      --accept-tampered  enrol a device that carries the eFuse tamper marker
  panicor-provision reconfirm --dir DIR --port TTY [--record-dir RDIR] [--identity HEX]
                              [--accept-tampered]
      after panicord refused a boot jump or an unknown session and you checked the device:
      accept its current counters (the epoch must still match)
  panicor-provision info   --port TTY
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
    burn_ecdsa_key: bool,
    accept_tampered: bool,
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().ok_or("missing command")?;
    let mut a = Args {
        cmd,
        dir: None,
        port: None,
        record_dir: "/var/lib/panicor".into(),
        identity: None,
        host_name: "default".into(),
        no_ca: false,
        burn_ecdsa_key: false,
        accept_tampered: false,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dir" => a.dir = Some(it.next().ok_or("--dir needs a path")?.into()),
            "--port" => a.port = Some(it.next().ok_or("--port needs a path")?.into()),
            "--record-dir" => a.record_dir = it.next().ok_or("--record-dir needs a path")?.into(),
            "--identity" => a.identity = Some(it.next().ok_or("--identity needs a value")?),
            "--host-name" => a.host_name = it.next().ok_or("--host-name needs a value")?,
            "--no-ca" => a.no_ca = true,
            "--burn-ecdsa-key" => a.burn_ecdsa_key = true,
            "--accept-tampered" => a.accept_tampered = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

fn open(port: &Path) -> Result<Framed<std::fs::File>, String> {
    let f = panicor_link::serial::open_tty(port).map_err(|e| format!("{}: {e}", port.display()))?;
    Ok(Framed::new(f))
}

fn run(a: Args) -> Result<(), String> {
    let need = |v: &Option<PathBuf>, what: &str| v.clone().ok_or(format!("{what} is required"));
    match a.cmd.as_str() {
        "init" => {
            let dir = need(&a.dir, "--dir")?;
            init(&dir, &a.host_name, !a.no_ca)?;
            if a.no_ca {
                println!("created a self-signed host identity in {} (no project CA)", dir.display());
            } else {
                println!("created CA and host identity in {}", dir.display());
                println!(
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
            println!(
                "{} device {} (identity {}, {}), enrol count {}",
                if e.re_enrolment { "re-enrolled" } else { "enrolled" },
                e.serial,
                label(&e.record.identity),
                if has_ca(&dir) { "identity certificate from the project CA" } else { "self-issued identity certificate" },
                e.record.enrol_count
            );
            if e.re_enrolment {
                println!("NOTE: this device was reset since its last enrolment (new epoch key).");
            }
            println!("\n# panicord configuration snippet\n{}", config_snippet(&dir, &a.record_dir, &e, &port));
            println!("# udev rule (/etc/udev/rules.d/99-panicor.rules), then use device = \"/dev/panicor\"");
            print!("{}", udev_rule(&e));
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
            println!(
                "reconfirmed device {}: boot {}, session {}, tamper {}",
                label(&identity),
                r.boot_count,
                r.session_count,
                r.tamper_count
            );
            Ok(())
        }
        "info" => {
            let port = need(&a.port, "--port")?;
            let i = match probe(open(&port)?)? {
                Probe::Open(i) => i,
                Probe::Committed => {
                    println!("state    Committed (provisioning locked)");
                    return Ok(());
                }
            };
            println!(
                "firmware {}.{}.{}\nstate    {:?}\nbackend  {:?}\nserial   {}",
                i.firmware[0], i.firmware[1], i.firmware[2], i.state, i.backend, i.serial_hex()
            );
            Ok(())
        }
        other => Err(format!("unknown command: {other}")),
    }
}

fn main() -> ExitCode {
    let a = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(1);
        }
    };
    match run(a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}
