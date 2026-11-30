//! The power button while armed (PLAN.md C21, C36): logind is told to leave it alone
//! (inhibitor `handle-power-key`), panicord reads the "Power Button" input device itself. A
//! press released within `HOLD` is a coordinated power-off; a button still held after `HOLD`
//! is someone about to cut the power (the controller does after ~4 s, keys still in RAM): that
//! triggers.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

/// Held this long, the button is a power cut in progress, not a request.
pub const HOLD: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Released within `HOLD`.
    Short,
    /// Still down after `HOLD` (reported once per press, while it is still held).
    Held,
}

/// Key events (value 1 down, 0 up, 2 autorepeat) and the passing time, as presses.
#[derive(Debug, Default)]
pub struct Tracker {
    down_since: Option<Instant>,
    held: bool,
}

impl Tracker {
    pub fn key(&mut self, value: i32, now: Instant) -> Option<Press> {
        match value {
            1 => {
                if self.down_since.is_none() {
                    self.down_since = Some(now);
                    self.held = false;
                }
                None
            }
            0 => {
                // A release at or after HOLD that the timer did not report yet is a hold too.
                let r = match self.down_since.take() {
                    Some(t) if !self.held => Some(if now - t < HOLD { Press::Short } else { Press::Held }),
                    _ => None,
                };
                self.held = false;
                r
            }
            _ => self.tick(now),
        }
    }

    /// Time passed without an event.
    pub fn tick(&mut self, now: Instant) -> Option<Press> {
        match self.down_since {
            Some(t) if !self.held && now - t >= HOLD => {
                self.held = true;
                Some(Press::Held)
            }
            _ => None,
        }
    }

    /// How long to wait for the next event before `tick` (None: no press in progress).
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.down_since.filter(|_| !self.held).map(|t| (t + HOLD).saturating_duration_since(now))
    }
}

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

/// The value of a power key event (1 down, 0 up, 2 autorepeat), None for other events.
fn power_key_value(ev: &[u8; EVENT_LEN]) -> Option<i32> {
    let ty = u16::from_ne_bytes([ev[16], ev[17]]);
    let code = u16::from_ne_bytes([ev[18], ev[19]]);
    (ty == EV_KEY && code == KEY_POWER).then(|| i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]))
}

/// Wait up to `timeout` (None: forever) for `f` to become readable.
fn readable(f: &File, timeout: Option<Duration>) -> bool {
    let mut pfd = libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ms = timeout.map(|d| d.as_millis().min(i32::MAX as u128) as libc::c_int).unwrap_or(-1);
    // SAFETY: pfd is a valid pollfd for the duration of the call.
    unsafe { libc::poll(&mut pfd, 1, ms) > 0 }
}

/// Open the buttons now (arming) and call `on_press` for every press. Returns how many
/// devices are watched.
pub fn watch(on_press: impl Fn(Press) + Send + Sync + Clone + 'static) -> io::Result<usize> {
    // All devices open before the first watcher starts: a failure then leaves nothing running
    // (the caller leaves the button to logind, and both would act on a press).
    let files = find().iter().map(File::open).collect::<io::Result<Vec<_>>>()?;
    let mut n = 0;
    for mut f in files {
        let cb = on_press.clone();
        thread::Builder::new().name("panicor-powerkey".into()).spawn(move || {
            let mut ev = [0u8; EVENT_LEN];
            let mut t = Tracker::default();
            loop {
                let press = if readable(&f, t.wait(Instant::now())) {
                    if f.read_exact(&mut ev).is_err() {
                        return;
                    }
                    power_key_value(&ev).and_then(|v| t.key(v, Instant::now()))
                } else {
                    t.tick(Instant::now())
                };
                if let Some(p) = press {
                    cb(p);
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
    fn decodes_power_key_events() {
        let mut ev = [0u8; EVENT_LEN];
        ev[16..18].copy_from_slice(&EV_KEY.to_ne_bytes());
        ev[18..20].copy_from_slice(&KEY_POWER.to_ne_bytes());
        ev[20..24].copy_from_slice(&1i32.to_ne_bytes());
        assert_eq!(power_key_value(&ev), Some(1));
        ev[20..24].copy_from_slice(&0i32.to_ne_bytes());
        assert_eq!(power_key_value(&ev), Some(0));
        ev[18..20].copy_from_slice(&30u16.to_ne_bytes()); // KEY_A
        assert_eq!(power_key_value(&ev), None);
    }

    #[test]
    fn a_quick_press_is_short_a_held_one_triggers_once() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut t = Tracker::default();
        assert_eq!(t.wait(t0), None, "nothing to wait for");
        assert_eq!(t.key(1, ms(0)), None);
        assert_eq!(t.wait(ms(300)), Some(Duration::from_millis(700)));
        assert_eq!(t.key(0, ms(400)), Some(Press::Short));

        assert_eq!(t.key(1, ms(1000)), None);
        assert_eq!(t.key(2, ms(1500)), None, "autorepeat before HOLD");
        assert_eq!(t.tick(ms(1999)), None);
        assert_eq!(t.tick(ms(2000)), Some(Press::Held));
        assert_eq!(t.tick(ms(3000)), None, "reported once");
        assert_eq!(t.wait(ms(3000)), None);
        assert_eq!(t.key(0, ms(4000)), None, "the release after a hold is no short press");

        // released at HOLD before the timer saw it: still a hold, never lost
        assert_eq!(t.key(1, ms(5000)), None);
        assert_eq!(t.key(0, ms(6000)), Some(Press::Held));
        assert_eq!(t.key(0, ms(6100)), None, "a stray release");
    }
}
