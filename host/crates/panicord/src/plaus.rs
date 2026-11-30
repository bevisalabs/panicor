//! The host's own checks of the telemetry (PLAN.md C34): the dongle decides motion, but the
//! host does not rely on that alone.
//!
//! - Maxima (#9): every frame carries the largest gyro, acceleration, tilt, orientation and
//!   magnetic change since the last frame. Above the host's own thresholds over several
//!   frames in a row means motion, even if a fault-injected dongle stopped latching.
//! - Magnetic field strength (#4): outside the plausible range = saturated or blinded.
//! - Frozen sensor (#11): magnetometer or linear acceleration values exactly unchanged for
//!   `frozen_ms` (measured at rest: at most 3 resp. 6 frames in a row; the gyro is calibrated
//!   to exactly 0 at rest and therefore not usable).
//! - Lag (#8): the host's receive time against the device's uptime. A relay that buffers
//!   frames makes it grow; the clock drift of both sides is allowed for.

use std::time::Instant;

use panicor_proto::app::Telemetry;

use crate::config::Config;
use crate::trigger::Reason;

/// Out-of-range frames in a row before the field strength counts (single glitches pass).
const MAG_FRAMES: u32 = 5;
/// Allowed clock drift between host and device (crystal vs. crystal: tens of ppm).
const DRIFT_PPM: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// gyro, accel, tilt, orientation, magnetic change (0 = off), as in CONFIG.
    pub maxima: [u32; 5],
    /// Frames in a row above a threshold before the host calls it motion.
    pub sustain: u32,
    /// µT squared (0 = that bound off).
    pub mag_min_sq: u64,
    pub mag_max_sq: u64,
    /// Frames in a row with unchanged values (0 = off).
    pub frozen_frames: u32,
    pub max_lag_ms: u64,
}

impl Limits {
    pub fn from_config(c: &Config) -> Self {
        let d = &c.detection;
        let samples_per_frame = u32::from((d.sensor_rate_hz / d.frame_rate_hz.max(1)).max(1));
        // The dongle needs `debounce_samples` samples in a row; the host sees only per-frame
        // maxima, so it waits twice as long (and at least three frames): a healthy dongle has
        // latched long before.
        let sustain = (2 * u32::from(d.debounce_samples).div_ceil(samples_per_frame) + 1).max(3);
        let frozen_frames = if d.frozen_ms == 0 { 0 } else { (d.frozen_ms * u32::from(d.frame_rate_hz)).div_ceil(1000).max(4) };
        Self {
            maxima: [d.gyro_mrad_s, d.accel_mm_s2, d.tilt_mdeg, d.orientation_mdeg, d.mag_delta_cut],
            sustain,
            mag_min_sq: u64::from(d.mag_min_ut).pow(2),
            mag_max_sq: u64::from(d.mag_max_ut).pow(2),
            frozen_frames,
            max_lag_ms: c.link.max_lag_ms.into(),
        }
    }
}

/// |B|² in µT² from the telemetry's calibrated field (0.01 µT).
pub fn field_sq_ut(t: &Telemetry) -> u64 {
    t.mag_cut.iter().map(|&v| (i64::from(v) * i64::from(v)) as u64).sum::<u64>() / 10_000
}

/// Field strength in µT (for messages and the tuning).
pub fn field_ut(t: &Telemetry) -> f64 {
    (field_sq_ut(t) as f64).sqrt()
}

pub struct Checks {
    lim: Limits,
    over: [u32; 5],
    mag_out: u32,
    last: Option<Telemetry>,
    same_mag: u32,
    same_accel: u32,
    start: Instant,
    /// Smallest (receive time - device uptime) seen, in ms, and when.
    min_offset: Option<(i64, u64)>,
}

impl Checks {
    pub fn new(lim: Limits) -> Self {
        Self { lim, over: [0; 5], mag_out: 0, last: None, same_mag: 0, same_accel: 0, start: Instant::now(), min_offset: None }
    }

    /// The field strength at the end of the baseline: outside the range, arming fails.
    pub fn baseline_field(&self, t: &Telemetry) -> Result<(), String> {
        if self.field_ok(t) {
            Ok(())
        } else {
            Err(format!("magnetic field {:.0} µT at arming is outside the plausible range (saturated or blinded magnetometer?)", field_ut(t)))
        }
    }

    fn field_ok(&self, t: &Telemetry) -> bool {
        let b = field_sq_ut(t);
        !(self.lim.mag_min_sq > 0 && b < self.lim.mag_min_sq || self.lim.mag_max_sq > 0 && b > self.lim.mag_max_sq)
    }

    /// One frame while armed, received at `now`.
    pub fn frame(&mut self, t: &Telemetry, now: Instant) -> Result<(), Reason> {
        let maxima = [t.gyro_max_mrad_s, t.accel_max_mm_s2, t.tilt_max_mdeg, t.orientation_max_mdeg, t.mag_delta_max_cut];
        for i in 0..5 {
            let thr = self.lim.maxima[i];
            self.over[i] = if thr > 0 && maxima[i] > thr { self.over[i] + 1 } else { 0 };
            if self.over[i] >= self.lim.sustain {
                return Err(Reason::HostMotion);
            }
        }
        self.mag_out = if self.field_ok(t) { 0 } else { self.mag_out + 1 };
        if self.mag_out >= MAG_FRAMES {
            return Err(Reason::MagRange);
        }
        if let Some(p) = &self.last {
            self.same_mag = if p.mag_cut == t.mag_cut { self.same_mag + 1 } else { 0 };
            self.same_accel = if p.accel_mm_s2 == t.accel_mm_s2 { self.same_accel + 1 } else { 0 };
            if self.lim.frozen_frames > 0 && self.same_mag.max(self.same_accel) >= self.lim.frozen_frames {
                return Err(Reason::Frozen);
            }
        }
        self.last = Some(*t);
        self.lag(t, now)
    }

    fn lag(&mut self, t: &Telemetry, now: Instant) -> Result<(), Reason> {
        if self.lim.max_lag_ms == 0 {
            return Ok(());
        }
        let host_ms = now.saturating_duration_since(self.start).as_millis() as u64;
        let offset = host_ms as i64 - i64::from(t.uptime_ms);
        let (min, at) = match self.min_offset {
            Some((m, at)) if m <= offset => (m, at),
            _ => {
                self.min_offset = Some((offset, host_ms));
                return Ok(());
            }
        };
        // The device clock may run slower than the host's: that also grows the offset.
        let drift = ((host_ms - at) * DRIFT_PPM / 1_000_000) as i64;
        if offset - min - drift > self.lim.max_lag_ms as i64 {
            return Err(Reason::Lag);
        }
        Ok(())
    }

    /// Current lag in ms (for the tuning and the log).
    pub fn current_lag_ms(&self, t: &Telemetry, now: Instant) -> i64 {
        let host_ms = now.saturating_duration_since(self.start).as_millis() as i64;
        self.min_offset.map(|(m, _)| host_ms - i64::from(t.uptime_ms) - m).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use panicor_proto::app::DeviceState;
    use std::time::Duration;

    fn lim() -> Limits {
        Limits { maxima: [150, 400, 3000, 10_000, 1000], sustain: 5, mag_min_sq: 15 * 15, mag_max_sq: 150 * 150, frozen_frames: 50, max_lag_ms: 1000 }
    }

    /// A quiet frame: 44 µT, the noise of the devkit on the desk.
    fn frame(seq: u32) -> Telemetry {
        let n = (seq % 7) as i32;
        Telemetry {
            seq,
            uptime_ms: 1000 + seq * 20,
            state: DeviceState::Quiet,
            reasons: 0,
            samples: 2,
            gyro_max_mrad_s: 0,
            accel_max_mm_s2: 30,
            tilt_max_mdeg: 300,
            orientation_max_mdeg: 400,
            mag_delta_max_cut: 200,
            gyro_mrad_s: [0; 3],
            accel_mm_s2: [n, -n, 2 * n],
            mag_cut: [-476 + n, -3968 - n, 1911 + 2 * n],
            rotation_q14: [0; 4],
        }
    }

    fn run(c: &mut Checks, frames: impl Iterator<Item = Telemetry>) -> Result<u32, (u32, Reason)> {
        let t0 = c.start;
        let mut n = 0;
        for t in frames {
            let at = t0 + Duration::from_millis(u64::from(t.seq) * 20 + 3);
            c.frame(&t, at).map_err(|r| (t.seq, r))?;
            n += 1;
        }
        Ok(n)
    }

    #[test]
    fn a_quiet_minute_passes() {
        let mut c = Checks::new(lim());
        assert_eq!(run(&mut c, (0..3000).map(frame)), Ok(3000));
        assert!(c.baseline_field(&frame(0)).is_ok());
    }

    #[test]
    fn sustained_maxima_are_motion_single_spikes_are_not() {
        let mut c = Checks::new(lim());
        // a spike every other frame: the dongle's debounce decides
        assert!(run(&mut c, (0..100).map(|s| Telemetry { gyro_max_mrad_s: if s % 2 == 0 { 900 } else { 0 }, ..frame(s) })).is_ok());
        let mut c = Checks::new(lim());
        let r = run(&mut c, (0..100).map(|s| Telemetry { tilt_max_mdeg: if s >= 10 { 4000 } else { 300 }, ..frame(s) }));
        assert_eq!(r, Err((14, Reason::HostMotion)));
    }

    #[test]
    fn a_zero_threshold_is_not_checked() {
        let mut l = lim();
        l.maxima[0] = 0;
        let mut c = Checks::new(l);
        assert!(run(&mut c, (0..100).map(|s| Telemetry { gyro_max_mrad_s: 9999, ..frame(s) })).is_ok());
    }

    #[test]
    fn the_field_strength_must_be_plausible() {
        let c = Checks::new(lim());
        let saturated = Telemetry { mag_cut: [490_000, 0, 0], ..frame(0) };
        assert!(c.baseline_field(&saturated).unwrap_err().contains("4900 µT"));
        assert!(c.baseline_field(&Telemetry { mag_cut: [500, 0, 0], ..frame(0) }).is_err()); // 5 µT: shielded
        let mut c = Checks::new(lim());
        let r = run(&mut c, (0..100).map(|s| Telemetry { mag_cut: if s >= 20 { [30_000, 0, 0] } else { frame(s).mag_cut }, ..frame(s) }));
        assert_eq!(r, Err((24, Reason::MagRange)));
        // a single glitch passes
        let mut c = Checks::new(lim());
        assert!(run(&mut c, (0..100).map(|s| Telemetry { mag_cut: if s == 20 { [0; 3] } else { frame(s).mag_cut }, ..frame(s) })).is_ok());
    }

    #[test]
    fn frozen_values_trigger_only_when_on() {
        let still = |s: u32| Telemetry { mag_cut: [-476, -3968, 1911], ..frame(s) };
        let mut c = Checks::new(lim());
        assert_eq!(run(&mut c, (0..100).map(still)), Err((50, Reason::Frozen)));
        let mut off = lim();
        off.frozen_frames = 0;
        let mut c = Checks::new(off);
        assert!(run(&mut c, (0..100).map(still)).is_ok());
        // accel frozen, magnetometer alive
        let mut c = Checks::new(lim());
        assert_eq!(run(&mut c, (0..100).map(|s| Telemetry { accel_mm_s2: [1, 2, 3], ..frame(s) })), Err((50, Reason::Frozen)));
    }

    #[test]
    fn a_growing_lag_triggers_a_steady_one_does_not() {
        let mut c = Checks::new(lim());
        let t0 = c.start;
        // steady jitter of up to 40 ms
        for s in 0..500u32 {
            let at = t0 + Duration::from_millis(u64::from(s) * 20 + u64::from(s % 3) * 20);
            assert_eq!(c.frame(&frame(s), at), Ok(()), "frame {s}");
        }
        // from now on each frame arrives 5 ms later than the last one
        let mut r = Ok(());
        let mut at_seq = 0;
        for s in 500..1000u32 {
            let at = t0 + Duration::from_millis(u64::from(s) * 20 + u64::from(s - 500) * 5);
            r = c.frame(&frame(s), at);
            if r.is_err() {
                at_seq = s;
                break;
            }
        }
        assert_eq!(r, Err(Reason::Lag));
        assert!((700..=702).contains(&at_seq), "{at_seq}");
    }
}
