use std::path::PathBuf;
use std::process::ExitCode;

use panicor_link::framed::Framed;
use panicor_provision::{config_snippet, enroll, init, probe, udev_rule, Probe, CA_KEY};

const USAGE: &str = "\
usage:
  panicor-provision init   --dir DIR [--host-name NAME]
      create the project CA and the host identity in DIR
  panicor-provision enroll --dir DIR --port TTY [--burn-ecdsa-key]
      provision a new device: key, certificate, CA, host pin, commit (irreversible over USB)
      --burn-ecdsa-key  allow a device without a key to burn its P-256 key into eFuse
                        (irreversible; needed once per ESP32-H2, later enrolments reuse it)
  panicor-provision info   --port TTY
      show firmware version, provisioning state, key backend and serial
      (a committed device refuses provisioning mode and only reports that)

Keep DIR/ca.key offline after enrolling your devices; panicord does not need it.";

struct Args {
    cmd: String,
    dir: Option<PathBuf>,
    port: Option<PathBuf>,
    host_name: String,
    burn_ecdsa_key: bool,
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().ok_or("missing command")?;
    let mut a = Args { cmd, dir: None, port: None, host_name: "default".into(), burn_ecdsa_key: false };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dir" => a.dir = Some(it.next().ok_or("--dir needs a path")?.into()),
            "--port" => a.port = Some(it.next().ok_or("--port needs a path")?.into()),
            "--host-name" => a.host_name = it.next().ok_or("--host-name needs a value")?,
            "--burn-ecdsa-key" => a.burn_ecdsa_key = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

fn run(a: Args) -> Result<(), String> {
    let need = |v: &Option<PathBuf>, what: &str| v.clone().ok_or(format!("{what} is required"));
    match a.cmd.as_str() {
        "init" => {
            let dir = need(&a.dir, "--dir")?;
            init(&dir, &a.host_name)?;
            println!("created CA and host identity in {}", dir.display());
            println!("WARNING: {} is the root of trust. Keep it offline once devices are enrolled.", dir.join(CA_KEY).display());
            Ok(())
        }
        "enroll" => {
            let dir = need(&a.dir, "--dir")?;
            let port = need(&a.port, "--port")?;
            let io = Framed::new(panicor_link::serial::open_tty(&port).map_err(|e| format!("{}: {e}", port.display()))?);
            let e = enroll(&dir, io, a.burn_ecdsa_key)?;
            println!("enrolled device {} (certificate {})", e.serial, e.cert_path.display());
            println!("device fingerprint: {}", e.fingerprint);
            println!("\n# panicord configuration snippet\n{}", config_snippet(&dir, &e, &port));
            println!("# udev rule (/etc/udev/rules.d/99-panicor.rules), then use device = \"/dev/panicor\"");
            print!("{}", udev_rule(&e));
            Ok(())
        }
        "info" => {
            let port = need(&a.port, "--port")?;
            let io = Framed::new(panicor_link::serial::open_tty(&port).map_err(|e| format!("{}: {e}", port.display()))?);
            let i = match probe(io)? {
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
