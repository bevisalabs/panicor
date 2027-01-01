//! The power button while armed (PLAN.md C21, C37): logind is told to leave it alone
//! (inhibitor `handle-power-key`, which covers every KEY_POWER source), panicord reads every
//! input device that can send KEY_POWER itself, and every press triggers. Devices are chosen by
//! capability, not name: intel-vbtn, intel-hid or gpio-keys send the power button under other
//! names (security scan 2026-12-05, F6); keyboards with a power key are watched too. Only the
//! KEY_POWER press is looked at. ACPI buttons (laptops) report press and release together, so a hold
//! cannot be told from a tap, and a hold ends in the controller's power cut after ~4 s with
//! the keys in RAM (measured on a ThinkPad, 2026-11-30). A coordinated power-off is
//! `panicorctl poweroff` (root).

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::PathBuf;
use std::thread;

const EV_KEY: u16 = 1;
const KEY_POWER: u16 = 116;
/// `struct input_event` on 64-bit: timeval (16), type (2), code (2), value (4).
const EVENT_LEN: usize = 24;

/// Input devices that can send KEY_POWER (their `capabilities/key` bitmap).
pub fn find() -> Vec<PathBuf> {
    let Ok(dir) = fs::read_dir("/sys/class/input") else { return vec![] };
    let mut out: Vec<PathBuf> = dir
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| fs::read_to_string(e.path().join("device/capabilities/key")).is_ok_and(|c| has_key(&c, KEY_POWER)))
        .map(|e| PathBuf::from("/dev/input").join(e.file_name()))
        .collect();
    out.sort();
    out
}

/// Whether a sysfs key bitmap (hex words of the kernel's `long` size, highest word first)
/// has bit `code` set.
fn has_key(bitmap: &str, code: u16) -> bool {
    let bits = std::mem::size_of::<std::ffi::c_long>() * 8;
    let words: Vec<&str> = bitmap.split_whitespace().collect();
    let idx = code as usize / bits;
    words
        .len()
        .checked_sub(1 + idx)
        .and_then(|i| u64::from_str_radix(words[i], 16).ok())
        .is_some_and(|w| w >> (code as usize % bits) & 1 == 1)
}

fn is_press(ev: &[u8; EVENT_LEN]) -> bool {
    let ty = u16::from_ne_bytes([ev[16], ev[17]]);
    let code = u16::from_ne_bytes([ev[18], ev[19]]);
    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
    ty == EV_KEY && code == KEY_POWER && value == 1
}

/// Open the buttons now (arming) and call `on_press` for every press. Returns how many
/// devices are watched.
pub fn watch(on_press: impl Fn() + Send + Sync + Clone + 'static) -> io::Result<usize> {
    // All devices open before the first watcher starts: a failure then leaves nothing running
    // (the caller leaves the button to logind, and both would act on a press).
    let files = find().iter().map(File::open).collect::<io::Result<Vec<_>>>()?;
    let mut n = 0;
    for mut f in files {
        let cb = on_press.clone();
        thread::Builder::new().name("panicor-powerkey".into()).spawn(move || {
            let mut ev = [0u8; EVENT_LEN];
            while f.read_exact(&mut ev).is_ok() {
                if is_press(&ev) {
                    cb();
                }
            }
        })?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_key_power_in_the_capability_bitmap() {
        // ACPI "Power Button": only KEY_POWER (bit 116 = word 1, bit 52)
        assert!(has_key("10000000000000 0", KEY_POWER));
        // a keyboard: KEY_POWER among many keys
        assert!(has_key("1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe", KEY_POWER));
        // a mouse (buttons only, bit 272+) and an empty bitmap
        assert!(!has_key("1f0000 0 0 0 0", KEY_POWER));
        assert!(!has_key("", KEY_POWER));
        assert!(!has_key("0", KEY_POWER));
    }

    #[test]
    fn decodes_a_power_key_press() {
        let mut ev = [0u8; EVENT_LEN];
        ev[16..18].copy_from_slice(&EV_KEY.to_ne_bytes());
        ev[18..20].copy_from_slice(&KEY_POWER.to_ne_bytes());
        ev[20..24].copy_from_slice(&1i32.to_ne_bytes());
        assert!(is_press(&ev));
        ev[20..24].copy_from_slice(&0i32.to_ne_bytes()); // release
        assert!(!is_press(&ev));
        ev[20..24].copy_from_slice(&1i32.to_ne_bytes());
        ev[18..20].copy_from_slice(&30u16.to_ne_bytes()); // KEY_A
        assert!(!is_press(&ev));
    }
}
