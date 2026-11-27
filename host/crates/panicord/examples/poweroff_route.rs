//! Power off by one of panicord's two routes, exactly as the trigger does (PLAN.md C18
//! experiments, host/vmtest/poweroff-exp.sh):
//!
//!   poweroff_route sysrq     sysrq o through /proc/sysrq-trigger
//!   poweroff_route syscall   reboot(LINUX_REBOOT_CMD_POWER_OFF)
//!
//! POWERS THE MACHINE OFF WITHOUT SYNCING. Test machines only; not installed with panicord.

use panicord::poweroff::RealPowerOff;
use panicord::trigger::{PowerOff, Reason};

fn main() {
    let route = std::env::args().nth(1).unwrap_or_default();
    let p = RealPowerOff::prepare().expect("no power-off route");
    p.mark("route test: go");
    match route.as_str() {
        "sysrq" => p.power_off(Reason::Motion),
        "syscall" => p.retry(Reason::Motion),
        _ => panic!("usage: poweroff_route sysrq|syscall"),
    }
    std::thread::sleep(std::time::Duration::from_secs(30));
    eprintln!("still running 30 s after the {route} power-off");
}
