//! Fire panicord's real trigger at once: key wipe of every dm-crypt device, then the power-off
//! routes, through the production code (PLAN.md C18/C19 experiments, ramdump-exp.sh).
//!
//! POWERS THE MACHINE OFF AND WIPES THE DISK KEYS. Test machines only; not installed.

use std::time::Duration;

use panicord::config::DmCrypt;
use panicord::poweroff::RealPowerOff;
use panicord::trigger::{Reason, Timing, Trigger, WipeStage};

fn main() {
    let wipe = WipeStage::prepare(&DmCrypt::All, false).expect("dm-crypt");
    eprintln!("wipe: {}", wipe.describe());
    let power = RealPowerOff::prepare().expect("no power-off route");
    let t = Trigger::prepare(Box::new(power), wipe, Timing::bounded(0, 800, 700), true, None).expect("trigger");
    std::thread::sleep(Duration::from_millis(100));
    t.fire(Reason::Motion);
}
