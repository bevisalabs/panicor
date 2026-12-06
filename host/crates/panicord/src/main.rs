use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use panicord::checks::{self, Level};
use panicord::config::Config;
use panicord::daemon::{self, Deps, Outcome};
use panicord::log;
use panicord::shutdown;
use panicord::poweroff::RealPowerOff;
use panicord::trigger::{DryRunPowerOff, PowerOff};

const EXIT_CONFIG: u8 = 1;
const EXIT_ARM_FAILED: u8 = 2;
const EXIT_TRIGGERED: u8 = 3;

const USAGE: &str = "\
usage: panicord [--config PATH] [--dry-run] [--telemetry] [--check]

  --config PATH   configuration file (default /etc/panicor/panicor.toml)
  --dry-run       force dry run regardless of the configuration
  --telemetry     write every telemetry frame as CSV to stdout (threshold tuning)
  --check         validate the configuration, run the system checks, exit

Exit codes: 0 disarmed by SIGTERM/SIGINT, 1 configuration error,
            2 arming failed (machine NOT protected), 3 triggered in dry run.
While armed, SIGTERM/SIGINT during a system shutdown or reboot triggers instead of disarming.";

/// Set once before the handlers are installed; the handler only does an atomic load + store.
static STOP: OnceLock<Arc<AtomicBool>> = OnceLock::new();

extern "C" fn on_signal(_: libc::c_int) {
    if let Some(s) = STOP.get() {
        s.store(true, Ordering::SeqCst);
    }
}

fn install_signals() {
    for sig in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler only stores to an atomic. No SA_RESTART, so blocking reads
        // return EINTR and the loop notices the stop request.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

struct Args {
    config: PathBuf,
    dry_run: bool,
    telemetry: bool,
    check: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { config: "/etc/panicor/panicor.toml".into(), dry_run: false, telemetry: false, check: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" => a.config = it.next().ok_or("--config needs a path")?.into(),
            "--dry-run" => a.dry_run = true,
            "--telemetry" => a.telemetry = true,
            "--check" => a.check = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let mut cfg = match Config::load(&args.config) {
        Ok(c) => c,
        Err(e) => {
            log::error(&e);
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    if args.dry_run {
        cfg.dry_run = true;
    }

    for f in checks::run(cfg.system.inhibit_suspend, cfg.system.watchdog.as_deref(), cfg.trigger.on_hotplug)
        .into_iter()
        .chain(checks::power_ups_finding(cfg.link.power_ups))
        .chain(std::iter::once(checks::power_button_finding()))
    {
        let line = format!("check {}: {}", f.what, f.detail);
        match f.level {
            Level::Ok => log::info(&line),
            Level::Warn => log::warn(&line),
        }
    }
    if args.check {
        log::info("configuration is valid");
        return ExitCode::SUCCESS;
    }

    if !cfg.dry_run {
        // SAFETY: plain syscall.
        if unsafe { libc::geteuid() } != 0 {
            log::error("arming for real requires root (CAP_SYS_BOOT, /dev/mapper/control)");
            return ExitCode::from(EXIT_ARM_FAILED);
        }
    }
    if cfg.system.mlock {
        // SAFETY: plain syscall.
        if unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } != 0 {
            let e = std::io::Error::last_os_error();
            if cfg.dry_run {
                log::warn(&format!("mlockall failed ({e}); continuing in dry run"));
            } else {
                log::error(&format!("mlockall failed: {e}"));
                return ExitCode::from(EXIT_ARM_FAILED);
            }
        }
    }

    let stop = STOP.get_or_init(|| Arc::new(AtomicBool::new(false))).clone();
    install_signals();
    let power: Box<dyn PowerOff> = if cfg.dry_run {
        Box::new(DryRunPowerOff)
    } else {
        match RealPowerOff::prepare() {
            Ok(p) => Box::new(p),
            Err(e) => {
                log::error(&format!("arming failed, the machine is NOT protected: {e}"));
                return ExitCode::from(EXIT_ARM_FAILED);
            }
        }
    };

    let deps = Deps {
        power,
        stop,
        shutdown: Box::new(shutdown::systemd),
        events: None,
        telemetry_out: args.telemetry.then(|| Box::new(std::io::stdout()) as Box<dyn std::io::Write + Send>),
        frames: None,
        queued: Box::new(panicord::ctl::systemd_queued),
        ctl_uid: 0,
        power_key: true,
        arm_failure_triggers: true,
    };
    if cfg.dry_run {
        log::warn("DRY RUN: the trigger will only be logged (set dry_run = false to arm for real)");
    }
    match daemon::run(&cfg, deps) {
        Ok(Outcome::Stopped) => ExitCode::SUCCESS,
        Ok(Outcome::Triggered(r)) => {
            log::warn(&format!("triggered: {}", r.as_str()));
            ExitCode::from(EXIT_TRIGGERED)
        }
        Err(e) => {
            log::error(&format!("arming failed, the machine is NOT protected: {e}"));
            ExitCode::from(EXIT_ARM_FAILED)
        }
    }
}
