//! panicorctl: coordinated reboot and power-off while panicord is armed (PLAN.md C20/C21).
//!
//!   panicorctl disarm [--permanent]  stop protecting: until the next reboot, or for good
//!   panicorctl arm [--permanent]     protect now; --permanent: also after every boot
//!   panicorctl reboot | poweroff    announce to panicord (root only), then systemctl
//!   panicorctl ctrl-alt-del         armed: trigger; otherwise reboot
//!   panicorctl status [--json]      what this machine is configured for (read-only)
//!   panicorctl control [--lines]    overview and adopting the configuration (root)
//!   panicorctl tune [...]           live detection values, calibration, threshold proposal
//!                                   (dry run; full screen on a TTY, else one line per second)
//!   panicorctl shutdown-hook ACTION run by systemd-shutdown (/usr/lib/systemd/system-shutdown/)
//!
//! The shutdown hook runs on every systemd shutdown, after all services are stopped, all
//! processes are gone and the filesystems are unmounted or read-only: it drops the page cache,
//! wipes the keys of every dm-crypt device, sets UEFI MOR before a reboot, then reboots / powers
//! off itself (systemd's own final sync would block on the suspended root volume). `halt` and `kexec` keep power or
//! RAM alive and become a power-off.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use panicord::config::DmCrypt;
use panicord::ctl;
use panicord::wipe::WipeStage;

const STATE_DIR: &str = "/run/panicor";
const MOR_VAR: &str = "/sys/firmware/efi/efivars/MemoryOverwriteRequestControl-e20939be-32d4-41be-a150-897f85d49829";
/// Time the other shutdown hooks (systemd runs them in parallel) get before this hook reboots /
/// powers off itself.
const OTHER_HOOKS_MS: u64 = 1000;

fn usage() -> ExitCode {
    eprintln!(
        "usage: panicorctl                 setup (wizard) and control of panicor (root; read-only without)\n       \
         panicorctl disarm [--permanent]   stop protecting this machine until the next reboot (--permanent: also after it)\n       \
         panicorctl arm [--permanent]      protect this machine now (--permanent: also after every boot)\n       \
         panicorctl reboot | poweroff | status [--json] [--config PATH] | control [--lines] [--config PATH]\n       \
         panicorctl setup --answers FILE   unattended setup (docs/control-concept.md §7)\n       \
         panicorctl tune [--config PATH] [--lines] [--seconds N] [--margin M] [--adopt] [--state-dir DIR]\n       \
         panicorctl ctrl-alt-del | shutdown-hook ACTION   (used by systemd)"
    );
    ExitCode::from(2)
}

fn config_arg(args: &[&str]) -> std::path::PathBuf {
    args.windows(2)
        .find(|w| w[0] == "--config")
        .map(|w| w[1].into())
        .unwrap_or_else(|| "/etc/panicor/panicor.toml".into())
}

fn control(rest: &[&str]) -> ExitCode {
    let env = panicorctl::control::facts::Env::system(config_arg(rest));
    match panicorctl::control::ui::control(&env, rest.contains(&"--lines")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("panicorctl control: {e}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["disarm", rest @ ..] => arming("disarm", rest),
        ["arm", rest @ ..] => arming("arm", rest),
        ["reboot"] => coordinated(ctl::Kind::Reboot),
        ["poweroff"] => coordinated(ctl::Kind::Poweroff),
        // Armed: a trigger (C37), the reply comes once it ran. Otherwise a plain reboot.
        ["ctrl-alt-del"] => match physical(ctl::Physical::CtrlAltDel) {
            None | Some("disarmed") => coordinated(ctl::Kind::Reboot),
            Some(_) => ExitCode::SUCCESS,
        },
        ["status", rest @ ..] => {
            let env = panicorctl::control::facts::Env::system(config_arg(rest));
            let f = panicorctl::control::facts::gather(&env);
            if rest.contains(&"--json") {
                println!("{}", panicorctl::control::facts::json(&f));
            } else {
                print!("{}", panicorctl::control::facts::text(&f));
            }
            ExitCode::SUCCESS
        }
        // the application (docs/control-concept.md §2): the wizard while the setup is
        // incomplete, the dashboard afterwards; without root a read-only overview
        [] if !is_root() => {
            let env = panicorctl::control::facts::Env::system(config_arg(&[]));
            print!("{}", panicorctl::control::facts::text(&panicorctl::control::facts::gather(&env)));
            eprintln!("\n(read-only: run panicorctl as root to set up and change panicor)");
            ExitCode::SUCCESS
        }
        [] => control(&[]),
        ["control", rest @ ..] => {
            if !is_root() {
                eprintln!("panicorctl control changes system files and reads /etc/panicor: run it as root (panicorctl status works without)");
                return ExitCode::from(1);
            }
            control(rest)
        }
        // unattended setup (docs/control-concept.md §7)
        ["setup", "--answers", file, rest @ ..] => {
            if !is_root() {
                eprintln!("panicorctl setup changes system files: run it as root");
                return ExitCode::from(1);
            }
            let env = panicorctl::control::facts::Env::system(config_arg(rest));
            let r = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}")).and_then(|a| panicorctl::control::setup::run(&env, &a, &mut std::io::stdout()));
            match r {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("panicorctl setup: {e}");
                    ExitCode::from(1)
                }
            }
        }
        ["tune", rest @ ..] => tune(rest),
        ["shutdown-hook", action] => shutdown_hook(action),
        // systemd-sleep: "pre" before every suspend/hibernate (PLAN.md C36)
        ["sleep-hook", "pre", ..] => sleep_hook(),
        ["sleep-hook", ..] => ExitCode::SUCCESS,
        // systemd 262+ passes the action only in the environment
        ["shutdown-hook"] => shutdown_hook(&std::env::var("X_SYSTEMD_SHUTDOWN").unwrap_or_default()),
        _ => usage(),
    }
}

fn arg<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1])
}

/// Dry-run tuning (PLAN.md C27). Needs no root: the session cannot power off or wipe, it only
/// needs to read the host key and the device record, and to write panicor.toml on --adopt.
fn tune(args: &[&str]) -> ExitCode {
    use panicorctl::control::tune;
    let config = config_arg(args);
    let num = |name: &str, default: f64| -> Result<f64, String> {
        arg(args, name).map_or(Ok(default), |v| v.parse::<f64>().map_err(|_| format!("{name}: not a number: {v}")))
    };
    let (seconds, margin) = match (num("--seconds", 60.0), num("--margin", tune::DEFAULT_MARGIN)) {
        (Ok(s), Ok(m)) if s >= 1.0 && m >= 1.0 => (s as u64, m),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("panicorctl tune: {e}");
            return ExitCode::from(2);
        }
        _ => {
            eprintln!("panicorctl tune: --seconds and --margin must be at least 1");
            return ExitCode::from(2);
        }
    };
    // the daemon's control socket where the configuration puts it (the port lock in open_tty
    // stops a shared dongle anyway; this is the friendlier message)
    let daemon_dir = panicord::config::Config::load(&config).map(|c| c.system.state_dir).unwrap_or_else(|_| STATE_DIR.into());
    if ctl::request(&daemon_dir, "status").is_some() {
        eprintln!("panicorctl tune: panicord is running and holds the dongle; stop it first (panicorctl control → Detection does that for you)");
        return ExitCode::from(1);
    }
    let state_dir: std::path::PathBuf = match arg(args, "--state-dir") {
        Some(d) => d.into(),
        None if is_root() => panicorctl::control::steps::TUNE_STATE_DIR.into(),
        None => match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) => std::path::PathBuf::from(d).join("panicor-tune"),
            None => {
                eprintln!("panicorctl tune: no XDG_RUNTIME_DIR: pass --state-dir DIR");
                return ExitCode::from(2);
            }
        },
    };
    if let Err(e) = std::fs::create_dir_all(&state_dir)
        .and_then(|()| std::fs::set_permissions(&state_dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)))
    {
        eprintln!("panicorctl tune: {}: {e}", state_dir.display());
        return ExitCode::from(1);
    }
    let r = if panicorctl::control::term::is_tty() && !args.contains(&"--lines") {
        tune::screen(&config, &state_dir, margin, &[])
    } else {
        let rx = tune::input_lines(std::io::BufReader::new(std::io::stdin()));
        tune::lines(&config, &state_dir, seconds, margin, args.contains(&"--adopt"), &rx, &mut std::io::stdout())
    };
    match r {
        Ok(s) => {
            println!("panicorctl tune: {s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("panicorctl tune: {e}");
            ExitCode::from(1)
        }
    }
}

fn is_root() -> bool {
    // SAFETY: plain syscall.
    unsafe { libc::geteuid() == 0 }
}

/// `panicorctl disarm | arm [--permanent]` (control/arming.rs).
fn arming(what: &str, args: &[&str]) -> ExitCode {
    use panicorctl::control::arming::{self, Lasting, Live};
    let lasting = match args {
        [] => Lasting::UntilReboot,
        ["--permanent"] => Lasting::Permanent,
        _ => return usage(),
    };
    if !is_root() {
        eprintln!("panicorctl {what}: root only (sudo panicorctl {what})");
        return ExitCode::from(1);
    }
    let cfg = panicord::config::Config::load(&config_arg(&[])).ok();
    let mut sys = Live { state_dir: cfg.as_ref().map(|c| c.system.state_dir.clone()).unwrap_or_else(|| STATE_DIR.into()) };
    let who = arming::who();
    let r = if what == "disarm" {
        arming::disarm(&mut sys, lasting, &who, cfg.is_some_and(|c| c.system.red_mode))
    } else {
        eprintln!("arming, do not move the machine ...");
        arming::arm(&mut sys, lasting, &who, cfg.is_some_and(|c| c.dry_run))
    };
    match r {
        Ok(m) => {
            println!("{m}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("panicorctl {what}: {e}");
            ExitCode::from(1)
        }
    }
}

/// Announce, then hand over to systemd: armed, past panicord's own inhibitor through PID 1.
fn coordinated(kind: ctl::Kind) -> ExitCode {
    if !is_root() {
        eprintln!("panicorctl: root only");
        return ExitCode::from(1);
    }
    let k = kind.as_str();
    if kind == ctl::Kind::Reboot {
        // now, while efivarfs is still writable; the shutdown hook tries again
        match set_mor() {
            Ok(()) => eprintln!("panicorctl: UEFI MOR set: the firmware clears RAM at the next boot"),
            Err(e) => eprintln!("panicorctl: UEFI MOR not set ({e}): RAM is not cleared by the firmware"),
        }
    }
    let ignore_inhibitor = match ctl::request(Path::new(STATE_DIR), &format!("announce {k}")).as_deref() {
        Some("ok") => {
            eprintln!("panicorctl: {k} announced to panicord (armed until it is stopped, keys wiped at the end)");
            true
        }
        Some("disarmed") | None => false,
        Some(other) => {
            eprintln!("panicorctl: panicord refused: {other}");
            return ExitCode::from(1);
        }
    };
    let e = if ignore_inhibitor {
        ctl::start_shutdown(kind).exec()
    } else {
        Command::new("systemctl").arg(k).exec()
    };
    eprintln!("panicorctl: systemctl: {e}");
    ExitCode::from(1)
}

fn kmsg(f: &mut Option<File>, msg: &str) {
    if let Some(f) = f {
        let _ = f.write_all(format!("<3>panicor hook: {msg}\n").as_bytes());
    }
}

fn set_mor() -> std::io::Result<()> {
    const FS_IOC_GETFLAGS: libc::c_ulong = 0x8008_6601;
    const FS_IOC_SETFLAGS: libc::c_ulong = 0x4008_6602;
    const FS_IMMUTABLE_FL: libc::c_long = 0x10;
    if let Ok(f) = File::open(MOR_VAR) {
        let mut flags: libc::c_long = 0;
        // SAFETY: ioctls with a pointer to a long, as the efivarfs interface expects.
        unsafe {
            if libc::ioctl(f.as_raw_fd(), FS_IOC_GETFLAGS, &mut flags) == 0 && flags & FS_IMMUTABLE_FL != 0 {
                flags &= !FS_IMMUTABLE_FL;
                libc::ioctl(f.as_raw_fd(), FS_IOC_SETFLAGS, &flags);
            }
        }
    }
    // attributes NV | BS | RT, then the value: 1 = clear memory at the next boot
    OpenOptions::new().write(true).create(true).truncate(true).open(MOR_VAR)?.write_all(&[7, 0, 0, 0, 1])
}

fn power(reboot: bool) {
    // SAFETY: plain syscalls with constant arguments.
    unsafe {
        libc::reboot(if reboot { libc::LINUX_REBOOT_CMD_RESTART } else { libc::LINUX_REBOOT_CMD_POWER_OFF });
    }
    if let Ok(mut f) = OpenOptions::new().write(true).open("/proc/sysrq-trigger") {
        let _ = f.write_all(if reboot { b"b" } else { b"o" });
    }
}

/// The shutdown verb: the argument (systemd up to 257), else `X_SYSTEMD_SHUTDOWN`, else PID 1's
/// own command line: during the hooks PID 1 is `systemd-shutdown VERB ...` (systemd 262 passes
/// neither argument nor variable to the hooks, seen on Arch).
fn hook_action(arg: &str) -> String {
    if !arg.is_empty() {
        return arg.to_string();
    }
    if let Ok(v) = std::env::var("X_SYSTEMD_SHUTDOWN") {
        if !v.is_empty() {
            return v;
        }
    }
    std::fs::read("/proc/1/cmdline")
        .ok()
        .and_then(|c| {
            let args: Vec<String> = c.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            let shutdown = args.first().is_some_and(|a| a.ends_with("systemd-shutdown") || a.ends_with("shutdown"));
            args.into_iter()
                .skip(1)
                .find(|a| ["reboot", "poweroff", "halt", "kexec"].contains(&a.as_str()))
                .filter(|_| shutdown)
        })
        .unwrap_or_default()
}

/// A suspend is starting: while panicord is armed it triggers (the keys must not stay in RAM
/// while the machine sleeps). Waits for the trigger, so the suspend does not go ahead first;
/// for real the machine is off before the reply.
fn sleep_hook() -> ExitCode {
    physical(ctl::Physical::Suspend);
    ExitCode::SUCCESS
}

/// Report a physical event to panicord and wait for the trigger it starts while armed. The
/// reply: None (not running), "disarmed", "triggered", "still armed", or "" (panicord ended
/// with the trigger before it answered: a dry run; for real the machine is off by then).
fn physical(ev: ctl::Physical) -> Option<&'static str> {
    let dir = panicord::config::Config::load(&config_arg(&[]))
        .map(|c| c.system.state_dir)
        .unwrap_or_else(|_| STATE_DIR.into());
    let mut k = OpenOptions::new().write(true).open("/dev/kmsg").ok();
    let r = ctl::request_within(&dir, ev.as_str(), ctl::PHYSICAL_WAIT + std::time::Duration::from_secs(2));
    let r: Option<&'static str> = match r.as_deref() {
        None => None,
        Some("disarmed") => Some("disarmed"),
        Some("") => Some("triggered (panicord ended)"),
        Some("triggered") => Some("triggered"),
        Some(_) => Some("still armed"),
    };
    if let Some(r) = r.filter(|r| *r != "disarmed") {
        kmsg(&mut k, &format!("{} while armed: {r}", ev.what()));
    }
    r
}

fn shutdown_hook(action: &str) -> ExitCode {
    let found = hook_action(action);
    let action = found.as_str();
    let mut k = OpenOptions::new().write(true).open("/dev/kmsg").ok();
    kmsg(&mut k, &format!("{action}: final key wipe"));
    // Every page of this program in RAM before the page cache goes and the root volume is
    // suspended: a code page read back from the suspended root blocks for good (2026-11-30,
    // test machine: twice hung between "page cache dropped" and "keys wiped"). panicord does
    // the same for its trigger.
    // SAFETY: plain syscall.
    if unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } != 0 {
        kmsg(&mut k, &format!("mlockall: {} (the wipe may block)", std::io::Error::last_os_error()));
    }
    // SAFETY: plain syscall; nothing should be dirty any more (filesystems are read-only).
    unsafe { libc::sync() };
    match std::fs::write("/proc/sys/vm/drop_caches", "3") {
        Ok(()) => kmsg(&mut k, "page cache dropped"),
        Err(e) => kmsg(&mut k, &format!("drop_caches: {e}")),
    }
    match WipeStage::prepare(&DmCrypt::All, false) {
        Ok(w) => {
            let what = w.describe();
            w.execute();
            kmsg(&mut k, &format!("keys wiped: {what}"));
        }
        Err(e) => kmsg(&mut k, &format!("dm-crypt: {e}")),
    }
    let reboot = action == "reboot";
    if reboot {
        match set_mor() {
            Ok(()) => kmsg(&mut k, "UEFI MOR set: the firmware clears RAM at the next boot"),
            Err(e) => kmsg(&mut k, &format!("UEFI MOR not set: {e}")),
        }
    }
    if action != "reboot" && action != "poweroff" {
        kmsg(&mut k, &format!("{action} keeps power or RAM alive: powering off instead"));
        power(false);
        return ExitCode::SUCCESS;
    }
    // Not back to systemd: after the hooks it syncs the now suspended root volume, which blocks
    // (systemd 262 waits 30 s per attempt and kills leftover processes meanwhile, seen in the
    // VMs). The filesystems are read-only, so there is nothing left to write.
    std::thread::sleep(std::time::Duration::from_millis(OTHER_HOOKS_MS));
    kmsg(&mut k, if reboot { "rebooting" } else { "powering off" });
    power(reboot);
    ExitCode::SUCCESS
}
