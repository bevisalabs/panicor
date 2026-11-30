//! The power button while armed (PLAN.md C21, C37): logind is told to leave it alone
//! (inhibitor `handle-power-key`), panicord reads the "Power Button" input device itself, and
//! every press triggers. ACPI buttons (laptops) report press and release together, so a hold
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

/// Input devices named like an ACPI/PMIC power button.
pub fn find() -> Vec<PathBuf> {
    let Ok(dir) = fs::read_dir("/sys/class/input") else { return vec![] };
    let mut out: Vec<PathBuf> = dir
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| {
            fs::read_to_string(e.path().join("device/name"))
                .is_ok_and(|n| n.trim().eq_ignore_ascii_case("Power Button"))
        })
        .map(|e| PathBuf::from("/dev/input").join(e.file_name()))
        .collect();
    out.sort();
    out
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
