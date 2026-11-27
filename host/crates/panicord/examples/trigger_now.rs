//! Fire panicord's real trigger at once: key wipe of every dm-crypt device, then the power-off
//! routes, through the production code (PLAN.md C18/C19/C24 experiments, ramdump-exp.sh).
//!
//!   trigger_now              the trigger as panicord runs it (drop_cache = auto)
//!   trigger_now drop-wait    after the wipe: empty the page cache, then power off
//!   trigger_now drop-par     after the wipe: empty the page cache while powering off
//!
//! POWERS THE MACHINE OFF AND WIPES THE DISK KEYS. Test machines only; not installed.

use std::io::Write;
use std::time::{Duration, Instant};

use panicord::config::DmCrypt;
use panicord::poweroff::RealPowerOff;
use panicord::trigger::{PowerOff, Reason, Timing, Trigger, WipeStage};

fn drop_caches() -> Duration {
    let t = Instant::now();
    let _ = std::fs::write("/proc/sys/vm/drop_caches", "1");
    t.elapsed()
}

fn kmsg(s: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        let _ = writeln!(f, "<3>{s}");
    }
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let wipe = WipeStage::prepare(&DmCrypt::All, false).expect("dm-crypt");
    let power = RealPowerOff::prepare().expect("no power-off route");
    match mode.as_str() {
        "" => {
            // as panicord with trigger.drop_cache = "auto"
            let timing = Timing::bounded(0, 800, 700).with_drop_cache(panicord::poweroff::init_on_free_active());
            let t = Trigger::prepare(Box::new(power), wipe, timing, true, None).expect("trigger");
            std::thread::sleep(Duration::from_millis(100));
            t.fire(Reason::Motion);
        }
        "drop-wait" => {
            wipe.execute();
            let d = drop_caches();
            kmsg(&format!("trigger_now: page cache dropped in {} ms", d.as_millis()));
            power.power_off(Reason::Motion);
        }
        "drop-par" => {
            wipe.execute();
            std::thread::spawn(drop_caches);
            power.power_off(Reason::Motion);
        }
        _ => panic!("usage: trigger_now [drop-wait|drop-par]"),
    }
    std::thread::sleep(Duration::from_secs(30));
}
