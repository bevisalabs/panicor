//! Measure the dm-crypt key wipe exactly as the trigger does it (PLAN.md C18 experiments):
//! `DM_DEV_SUSPEND` (NOFLUSH | SKIP_LOCKFS), then `DM_TARGET_MSG "key wipe"`.
//!
//!   wipe_bench NAME     prints "suspend_ms wipe_ms" for the dm device NAME
//!
//! THE DEVICE STAYS SUSPENDED WITH ITS KEY WIPED: resume it with `cryptsetup luksResume NAME`.
//! For test volumes only (host/vmtest/wipe-exp.sh). Not installed with panicord.

use std::time::Instant;

fn main() {
    let name = std::env::args().nth(1).expect("usage: wipe_bench NAME");
    let ctl = panicord::dmcrypt::open_control().expect("/dev/mapper/control");
    let mut w = panicord::dmcrypt::PreparedWipe::new(&name).expect("prepare");
    use std::os::fd::AsRawFd;
    let fd = ctl.as_raw_fd();
    let t0 = Instant::now();
    w.suspend(fd).expect("suspend");
    let t1 = Instant::now();
    w.wipe_key(fd).expect("key wipe");
    let t2 = Instant::now();
    println!("{} {}", (t1 - t0).as_millis(), (t2 - t1).as_millis());
}
