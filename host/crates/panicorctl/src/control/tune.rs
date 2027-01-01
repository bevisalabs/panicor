//! Detection tuning in `panicorctl control` (PLAN.md C27): the detection values live next to
//! their thresholds, a calibration with phases (rest / allowed disturbance / must trigger) and
//! threshold proposals that are written through the usual edit path.
//!
//! The values come from a dry-run session that runs the daemon's own arming code in-process
//! (`daemon::run` with the dry-run power-off, never the real one), in a state directory of its
//! own. A dry-run trigger ends that session; the driver arms again with a new baseline, so the
//! machine can be moved to test without leaving the screen. The device receives the thresholds
//! in CONFIG at session start: after a write the driver re-arms at once.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use panicor_proto::app::{reason, DeviceState, Telemetry};

use super::edit;
use super::settings::{Kind as SettingKind, SETTINGS};
use super::term::{self, Key, Keys, Raw};
use panicord::config::{Config, Detection};
use panicord::daemon::{self, Deps, Event, Outcome};

/// What the chart shows.
pub const WINDOW_MS: u64 = 20_000;
/// Default factor over the peak at rest.
pub const DEFAULT_MARGIN: f64 = 3.0;
/// Factor over the peak of the allowed disturbances.
const ALLOWED_FACTOR: f64 = 1.5;
/// Screen redraw period.
const FRAME_MS: u16 = 33;
/// Hand edits (+/-) are written after this much quiet on the keys.
const EDIT_SETTLE: Duration = Duration::from_millis(1000);

// --- checks --------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Gyro,
    Accel,
    Tilt,
    Orientation,
    Magnetic,
}

impl Check {
    pub const ALL: [Check; 5] = [Check::Gyro, Check::Accel, Check::Tilt, Check::Orientation, Check::Magnetic];

    pub fn name(self) -> &'static str {
        match self {
            Self::Gyro => "gyro",
            Self::Accel => "accel",
            Self::Tilt => "tilt",
            Self::Orientation => "orient",
            Self::Magnetic => "mag",
        }
    }

    /// Key in the [detection] section of panicor.toml.
    pub fn key(self) -> &'static str {
        match self {
            Self::Gyro => "gyro_mrad_s",
            Self::Accel => "accel_mm_s2",
            Self::Tilt => "tilt_mdeg",
            Self::Orientation => "orientation_mdeg",
            Self::Magnetic => "mag_delta_cut",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Gyro => "mrad/s",
            Self::Accel => "mm/s²",
            Self::Tilt | Self::Orientation => "mdeg",
            Self::Magnetic => "0.01µT",
        }
    }

    pub fn bit(self) -> u16 {
        match self {
            Self::Gyro => reason::GYRO,
            Self::Accel => reason::ACCEL,
            Self::Tilt => reason::TILT,
            Self::Orientation => reason::ORIENTATION,
            Self::Magnetic => reason::MAGNETIC,
        }
    }

    /// The frame's peak for this check (the device's own detection value).
    pub fn value(self, t: &Telemetry) -> u32 {
        match self {
            Self::Gyro => t.gyro_max_mrad_s,
            Self::Accel => t.accel_max_mm_s2,
            Self::Tilt => t.tilt_max_mdeg,
            Self::Orientation => t.orientation_max_mdeg,
            Self::Magnetic => t.mag_delta_max_cut,
        }
    }

    pub fn threshold(self, d: &Detection) -> u32 {
        match self {
            Self::Gyro => d.gyro_mrad_s,
            Self::Accel => d.accel_mm_s2,
            Self::Tilt => d.tilt_mdeg,
            Self::Orientation => d.orientation_mdeg,
            Self::Magnetic => d.mag_delta_cut,
        }
    }

    /// Lowest threshold a proposal goes to: below it, ordinary handling of the machine (a key
    /// press, a cable touched) triggers whatever the rest noise is.
    pub fn floor(self) -> u32 {
        match self {
            Self::Gyro => 50,
            Self::Accel => 150,
            Self::Tilt => 1_000,
            Self::Orientation => 3_000,
            Self::Magnetic => 300,
        }
    }

    /// Allowed range from the settings table (the same limits as `Set`).
    pub fn range(self) -> (u32, u32) {
        SETTINGS
            .iter()
            .find(|s| s.section == "detection" && s.key == self.key())
            .and_then(|s| match s.kind {
                SettingKind::Int { min, max, .. } => Some((min as u32, max as u32)),
                _ => None,
            })
            .unwrap_or((0, u32::MAX))
    }

    /// One `+`/`-` step from `v`: about 10 %, at least 1.
    pub fn step(v: u32) -> u32 {
        nice((v as f64 * 0.1).max(1.0))
    }
}

/// Rounded up to two significant digits (54 -> 54, 1234 -> 1300).
pub fn nice(x: f64) -> u32 {
    if x <= 1.0 {
        return 1;
    }
    let mag = 10f64.powi(x.log10().floor() as i32 - 1).max(1.0);
    ((x / mag).ceil() * mag).min(u32::MAX as f64) as u32
}

// --- phases and recording ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nothing happens next to the machine.
    Rest,
    /// Disturbances that must not trigger (door, typing, fan).
    Allowed,
    /// Movements that must trigger (gentle lift, slow slide).
    Must,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Allowed => "allowed",
            Self::Must => "must trigger",
        }
    }

    fn idx(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone)]
pub struct Sample {
    pub t_ms: u64,
    pub v: [u32; 5],
}

#[derive(Debug, Clone)]
pub struct Mark {
    pub t_ms: u64,
    pub label: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Trig {
    pub t_ms: u64,
    pub phase: Phase,
    pub reasons: u16,
}

#[derive(Debug, Clone)]
pub struct Recorder {
    pub phase: Phase,
    pub history: VecDeque<Sample>,
    pub marks: VecDeque<Mark>,
    /// Since the last `0` (display only).
    pub peak: [u32; 5],
    /// Per phase: what the proposal is made from.
    pub phase_peak: [[Option<u32>; 5]; 3],
    pub phase_frames: [u64; 3],
    /// Allowed phase: longest run of frames above the threshold in force, per check.
    pub allowed_longest: [u32; 5],
    run: [u32; 5],
    pub triggers: Vec<Trig>,
    pub frames: u64,
    pub last: Option<Telemetry>,
    /// The location itself (rest and allowed phases, quiet frames): for the host's frozen
    /// sensor and field strength checks (PLAN.md C34 #11, #4).
    pub env: EnvStats,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EnvStats {
    pub frames: u64,
    /// Longest runs of frames with exactly unchanged values.
    pub same_mag: u32,
    pub same_accel: u32,
    run_mag: u32,
    run_accel: u32,
    /// Field strength range, µT.
    pub field_min: Option<f64>,
    pub field_max: Option<f64>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        Self {
            phase: Phase::Rest,
            history: VecDeque::new(),
            marks: VecDeque::new(),
            peak: [0; 5],
            phase_peak: [[None; 5]; 3],
            phase_frames: [0; 3],
            allowed_longest: [0; 5],
            run: [0; 5],
            triggers: vec![],
            frames: 0,
            last: None,
            env: EnvStats::default(),
        }
    }

    pub fn set_phase(&mut self, p: Phase, t_ms: u64) {
        if p != self.phase {
            self.phase = p;
            self.run = [0; 5];
            self.mark(t_ms, p.name());
        }
    }

    pub fn mark(&mut self, t_ms: u64, label: &str) {
        self.marks.push_back(Mark { t_ms, label: label.into() });
    }

    pub fn reset_peaks(&mut self) {
        self.peak = [0; 5];
    }

    /// One telemetry frame at host time `t_ms` (ms since the screen started).
    pub fn frame(&mut self, t: &Telemetry, t_ms: u64, det: &Detection) {
        let v = Check::ALL.map(|c| c.value(t));
        let ph = self.phase.idx();
        for (i, c) in Check::ALL.iter().enumerate() {
            self.peak[i] = self.peak[i].max(v[i]);
            let p = &mut self.phase_peak[ph][i];
            *p = Some(p.unwrap_or(0).max(v[i]));
            if self.phase == Phase::Allowed {
                let thr = c.threshold(det);
                if thr > 0 && v[i] > thr {
                    self.run[i] += 1;
                    self.allowed_longest[i] = self.allowed_longest[i].max(self.run[i]);
                } else {
                    self.run[i] = 0;
                }
            }
        }
        self.phase_frames[ph] += 1;
        if t.state == DeviceState::Motion {
            self.triggers.push(Trig { t_ms, phase: self.phase, reasons: t.reasons });
            self.mark(t_ms, "trigger");
        }
        if self.phase != Phase::Must && t.state == DeviceState::Quiet {
            let e = &mut self.env;
            if let Some(p) = &self.last {
                e.run_mag = if p.mag_cut == t.mag_cut { e.run_mag + 1 } else { 0 };
                e.run_accel = if p.accel_mm_s2 == t.accel_mm_s2 { e.run_accel + 1 } else { 0 };
                e.same_mag = e.same_mag.max(e.run_mag);
                e.same_accel = e.same_accel.max(e.run_accel);
            }
            let b = panicord::plaus::field_ut(t);
            e.field_min = Some(e.field_min.map_or(b, |m| m.min(b)));
            e.field_max = Some(e.field_max.map_or(b, |m| m.max(b)));
            e.frames += 1;
        }
        self.history.push_back(Sample { t_ms, v });
        let keep = t_ms.saturating_sub(WINDOW_MS);
        while self.history.front().is_some_and(|s| s.t_ms < keep) {
            self.history.pop_front();
        }
        while self.marks.front().is_some_and(|m| m.t_ms < keep) {
            self.marks.pop_front();
        }
        self.frames += 1;
        self.last = Some(*t);
    }

    pub fn false_alarms(&self) -> usize {
        self.triggers.iter().filter(|t| t.phase == Phase::Allowed).count()
    }

    pub fn must_hits(&self) -> usize {
        self.triggers.iter().filter(|t| t.phase == Phase::Must).count()
    }

    /// Frames per second over the last 2 s of the window.
    pub fn rate(&self) -> f64 {
        let Some(last) = self.history.back() else { return 0.0 };
        let from = last.t_ms.saturating_sub(2000);
        let n = self.history.iter().filter(|s| s.t_ms > from).count();
        let span = last.t_ms - self.history.iter().find(|s| s.t_ms > from).map(|s| s.t_ms).unwrap_or(last.t_ms);
        if span == 0 {
            0.0
        } else {
            (n - 1) as f64 * 1000.0 / span as f64
        }
    }
}

// --- proposal ------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// Key in [detection] and its short name.
    pub key: &'static str,
    pub name: &'static str,
    pub old: u32,
    pub new: u32,
    /// How `new` came about.
    pub basis: String,
    /// What the user has to decide (overlap, hint).
    pub warn: Option<String>,
}

/// Threshold per check from the recorded phases (PLAN.md C27 step 3):
/// rest only -> rest peak x margin; with allowed peaks -> allowed peak x 1.5; with must-trigger
/// peaks too -> the geometric mean of both. Never below the floor or rest x margin; a check that
/// is off (0) stays off.
pub fn propose(r: &Recorder, det: &Detection, margin: f64) -> Vec<Proposal> {
    let frame_ms = 1000 / u32::from(det.frame_rate_hz.max(1));
    Check::ALL
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let old = c.threshold(det);
            if old == 0 {
                return Proposal { key: c.key(), name: c.name(), old, new: 0, basis: "off (0), left off".into(), warn: None };
            }
            let rest = r.phase_peak[Phase::Rest.idx()][i];
            let allowed = r.phase_peak[Phase::Allowed.idx()][i];
            let must = r.phase_peak[Phase::Must.idx()][i];
            let noise = rest.map(|p| p as f64 * margin).unwrap_or(0.0);
            let lower = noise.max(c.floor() as f64);
            let mut warn = None;
            let (candidate, mut basis) = match (allowed, must) {
                (Some(a), Some(m)) => {
                    let low = (a as f64 * ALLOWED_FACTOR).max(lower);
                    if (m as f64) > low {
                        ((low * m as f64).sqrt(), format!("between allowed {a} (x{ALLOWED_FACTOR}) and must-trigger {m}"))
                    } else {
                        warn = Some(format!(
                            "overlap: the must-trigger peak {m} is not above the allowed peak {a}: no threshold separates them; this one keeps the allowed disturbances quiet"
                        ));
                        (low, format!("allowed {a} x{ALLOWED_FACTOR}"))
                    }
                }
                (Some(a), None) => (a as f64 * ALLOWED_FACTOR, format!("allowed {a} x{ALLOWED_FACTOR}")),
                (None, Some(m)) => {
                    if (m as f64) > lower {
                        ((lower * m as f64).sqrt(), format!("between rest/floor {} and must-trigger {m}", lower as u32))
                    } else {
                        warn = Some(format!("the must-trigger peak {m} is not above rest x{margin} / floor {}", lower as u32));
                        (lower, "rest/floor".into())
                    }
                }
                (None, None) => match rest {
                    Some(p) => (p as f64 * margin, format!("rest {p} x{margin}")),
                    None => return Proposal { key: c.key(), name: c.name(), old, new: old, basis: "no data".into(), warn: None },
                },
            };
            let mut v = candidate;
            if v < lower {
                v = lower;
                basis += &format!(", raised to {}", if noise >= c.floor() as f64 { format!("rest x{margin}") } else { format!("the floor {}", c.floor()) });
            }
            let (min, max) = c.range();
            let new = nice(v).clamp(min.max(1), max);
            if let Some(m) = must.filter(|&m| new >= m && warn.is_none()) {
                warn = Some(format!("{new} is not below the must-trigger peak {m}: that movement would not trigger"));
            }
            if warn.is_none() && r.triggers.iter().any(|t| t.phase == Phase::Allowed && t.reasons & c.bit() != 0) {
                let run = r.allowed_longest[i];
                if run > 0 && run * frame_ms <= 2 * frame_ms {
                    warn = Some(format!(
                        "false alarm from short spikes (<= {} ms): raising debounce_samples (now {}) may serve better than a higher threshold",
                        run * frame_ms,
                        det.debounce_samples
                    ));
                }
            }
            Proposal { key: c.key(), name: c.name(), old, new, basis, warn }
        })
        .collect()
}

/// Environment measurement needed before the frozen-sensor proposal (one minute at 50 Hz).
pub const ENV_MIN_FRAMES: u64 = 3000;
/// Tolerance on the longest unchanged run measured at the location.
pub const FROZEN_TOLERANCE: u32 = 5;
/// Never propose a frozen-sensor time below this.
pub const FROZEN_FLOOR_MS: u32 = 500;

/// The host checks from the location (rest and allowed phases), with tolerance: the frozen
/// sensor time (longest unchanged run x5, at least 0.5 s) and the field strength range (the
/// defaults, widened to 0.6 x the weakest and 1.5 x the strongest field measured).
pub fn environment(r: &Recorder, det: &Detection) -> Vec<Proposal> {
    let e = &r.env;
    let mut out = vec![];
    if e.frames < ENV_MIN_FRAMES {
        return out;
    }
    let frame_ms = 1000 / u32::from(det.frame_rate_hz.max(1));
    let longest = e.same_mag.max(e.same_accel);
    let frozen = nice(f64::from((longest + 1) * frame_ms * FROZEN_TOLERANCE)).max(FROZEN_FLOOR_MS).max(4 * frame_ms);
    out.push(Proposal {
        key: "frozen_ms",
        name: "frozen",
        old: det.frozen_ms,
        new: frozen,
        basis: format!(
            "longest unchanged: magnetometer {} ms, acceleration {} ms (x{FROZEN_TOLERANCE}, at least {FROZEN_FLOOR_MS} ms)",
            (e.same_mag + 1) * frame_ms,
            (e.same_accel + 1) * frame_ms
        ),
        warn: None,
    });
    if let (Some(lo), Some(hi)) = (e.field_min, e.field_max) {
        let defaults = Detection::default();
        let min = ((lo * 0.6).floor() as u32).min(defaults.mag_min_ut);
        let max = ((hi * 1.5).ceil() as u32).max(defaults.mag_max_ut);
        let basis = format!("field here {lo:.0}..{hi:.0} µT");
        let warn = (hi > f64::from(defaults.mag_max_ut)).then(|| {
            format!("{hi:.0} µT is a strong field for this place (a magnet or a speaker nearby?): a wider range also lets a magnet placed before arming pass")
        });
        if det.mag_min_ut != 0 {
            out.push(Proposal { key: "mag_min_ut", name: "field min", old: det.mag_min_ut, new: min, basis: basis.clone(), warn: None });
        }
        if det.mag_max_ut != 0 {
            out.push(Proposal { key: "mag_max_ut", name: "field max", old: det.mag_max_ut, new: max, basis, warn });
        }
    }
    out
}

/// Notes for the whole calibration (not per check).
pub fn notes(r: &Recorder) -> Vec<String> {
    let mut v = vec![];
    if r.phase_frames[Phase::Rest.idx()] == 0 {
        v.push("no rest phase recorded: the proposal has no noise level".into());
    }
    if r.env.frames < ENV_MIN_FRAMES {
        v.push(format!(
            "environment: {} of {ENV_MIN_FRAMES} frames at rest/allowed: measure about a minute at the real location for the frozen-sensor and field proposals",
            r.env.frames
        ));
    }
    let fa = r.false_alarms();
    if fa > 0 {
        v.push(format!("{fa} false alarm(s) during allowed disturbances at the current thresholds"));
    }
    if r.phase_frames[Phase::Must.idx()] > 0 && r.must_hits() == 0 {
        v.push("the must-trigger phase never triggered at the current thresholds".into());
    }
    v
}

// --- rendering -----------------------------------------------------------------------------

pub struct View<'a> {
    pub rec: &'a Recorder,
    pub det: &'a Detection,
    /// Thresholds as edited but not yet written (+/-).
    pub pending: &'a [Option<u32>; 5],
    pub sel: usize,
    pub status: &'a str,
    pub messages: &'a [String],
    pub log_scale: bool,
    pub proposal: Option<(&'a [Proposal], &'a [bool], usize)>,
    pub color: bool,
    pub now_ms: u64,
    /// The live chart (the braille dots) instead of the threshold table (key g).
    pub graph: bool,
    /// The setup wizard's progress rail when the tuning runs as its Detection page.
    pub rail: &'a [super::frame::RailItem],
}

impl View<'_> {
    fn threshold(&self, i: usize) -> u32 {
        self.pending[i].unwrap_or_else(|| Check::ALL[i].threshold(self.det))
    }
}

const PARTS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];

/// Bar for `pct` percent of the threshold, scaled to 200 % over `w` columns; `│` marks 100 %.
pub fn bar(pct: f64, w: usize) -> String {
    let eighths = ((pct.clamp(0.0, 200.0) / 200.0) * (w * 8) as f64).round() as usize;
    let mut s: Vec<char> = (0..w)
        .map(|i| {
            let f = eighths.saturating_sub(i * 8).min(8);
            if f == 8 { '█' } else { PARTS[f] }
        })
        .collect();
    let mid = w / 2;
    if mid < w && s[mid] == ' ' {
        s[mid] = '│';
    }
    s.into_iter().collect()
}

/// Braille cell bits for dot column `dx` (0..2) and dot row `dy` (0..4, from the top).
const DOTS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// The selected check over the last WINDOW_MS: `h` rows inside a frame of `w` columns, as
/// styled lines (the frame measures them by their text; colour codes inside a plain line were
/// counted as text and cut the chart apart).
pub fn chart(v: &View, w: usize, h: usize) -> Vec<Line> {
    let i = v.sel;
    let c = Check::ALL[i];
    let iw = w.saturating_sub(2).max(4);
    let h = h.max(1);
    let (dw, dh) = (iw * 2, h * 4);
    let thr = v.threshold(i);
    let start = v.now_ms.saturating_sub(WINDOW_MS);
    let wmax = v.rec.history.iter().map(|s| s.v[i]).max().unwrap_or(0);
    let ymax = (wmax.max(thr.saturating_mul(2)).max(1) as f64) * 1.05;
    let y = |val: u32| -> usize {
        let f = if v.log_scale { (1.0 + val as f64).log10() / (1.0 + ymax).log10() } else { val as f64 / ymax };
        ((f.clamp(0.0, 1.0)) * (dh - 1) as f64).round() as usize
    };
    let mut cells = vec![vec![0u8; iw]; h];
    let mut set = |dx: usize, dy_up: usize| {
        let dy = dh - 1 - dy_up.min(dh - 1);
        cells[dy / 4][(dx / 2).min(iw - 1)] |= DOTS[dy % 4][dx % 2];
    };
    let mut prev: Option<usize> = None;
    let mut col: Option<(usize, usize, usize)> = None; // (dx, lo, hi)
    for s in v.rec.history.iter().filter(|s| s.t_ms >= start) {
        let dx = (((s.t_ms - start) as f64 / WINDOW_MS as f64) * (dw - 1) as f64).round() as usize;
        let yy = y(s.v[i]);
        match col {
            Some((x, lo, hi)) if x == dx => col = Some((x, lo.min(yy), hi.max(yy))),
            _ => {
                if let Some((x, lo, hi)) = col.take() {
                    for d in lo..=hi {
                        set(x, d);
                    }
                    prev = Some(hi);
                }
                let (lo, hi) = match prev {
                    Some(p) => (p.min(yy), p.max(yy)),
                    None => (yy, yy),
                };
                col = Some((dx, lo, hi));
                prev = Some(yy);
            }
        }
    }
    if let Some((x, lo, hi)) = col {
        for d in lo..=hi {
            set(x, d);
        }
    }
    let thr_row = (thr > 0).then(|| (dh - 1 - y(thr)) / 4);
    let mut out = vec![];
    let scale = if v.log_scale { "log" } else { "linear" };
    let title = format!(
        "┌ {} {}, last {} s, {scale}, max {wmax}{} ",
        c.name(),
        c.unit(),
        WINDOW_MS / 1000,
        if thr > 0 { format!(", threshold {thr} ┄") } else { ", off".into() }
    );
    out.push(vec![sp(style::FAINT, format!("{}┐", term::fit(&format!("{title}{}", "─".repeat(w)), w.saturating_sub(1))))]);
    for (r, line) in cells.iter().enumerate() {
        let mut l: Line = vec![sp(style::FAINT, "│")];
        for &b in line {
            let (st, ch) = if b != 0 {
                (style::ACCENT, char::from_u32(0x2800 + b as u32).unwrap_or(' '))
            } else if thr_row == Some(r) {
                (style::WARN, '┄')
            } else {
                (style::PLAIN, ' ')
            };
            // one span per run of the same style
            let first = l.len() == 1; // the border span stays alone
            match l.last_mut() {
                Some(last) if last.style == st && !first => last.text.push(ch),
                _ => l.push(sp(st, ch.to_string())),
            }
        }
        l.push(sp(style::FAINT, "│"));
        out.push(l);
    }
    // bottom border with the phase and trigger marks
    let mut bottom: Vec<char> = "─".repeat(iw).chars().collect();
    for m in v.rec.marks.iter().filter(|m| m.t_ms >= start) {
        let x = (((m.t_ms - start) as f64 / WINDOW_MS as f64) * (iw - 1) as f64).round() as usize;
        let label = format!("▲{}", m.label);
        for (k, ch) in label.chars().enumerate() {
            if x + k < iw {
                bottom[x + k] = ch;
            }
        }
    }
    out.push(vec![sp(style::FAINT, format!("└{}┘", bottom.into_iter().collect::<String>()))]);
    out
}

use super::frame::{self, sp, style, Line};

/// "Rotation" for gyro_mrad_s: the setting's title without " threshold".
pub fn title(c: Check) -> String {
    super::settings::find(&format!("detection.{}", c.key())).map(|s| s.title.trim_end_matches(" threshold").to_string()).unwrap_or_else(|| c.name().into())
}

/// m:ss
fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

const SPARK: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// The selected check's last `n` samples as a sparkline, scaled to its threshold.
fn sparkline(v: &View, n: usize) -> String {
    let i = v.sel;
    let thr = v.threshold(i).max(1) as f64;
    let vals: Vec<u32> = v.rec.history.iter().rev().take(n * 4).map(|s| s.v[i]).collect();
    let mut out: Vec<char> = vals.chunks(4).take(n).map(|c| {
        let m = *c.iter().max().unwrap_or(&0) as f64;
        SPARK[((m / thr).min(1.0) * 7.0).round() as usize]
    }).collect();
    out.reverse();
    let s: String = out.into_iter().collect();
    format!("{s:▁<n$}")
}

/// One phase card: (title line, hint, value, last line) inside a box of `cw` columns.
fn card(v: &View, ph: Phase, cw: usize) -> Vec<Line> {
    let k = ph.idx();
    let current = v.rec.phase == ph;
    let recorded = v.rec.phase_frames[k] > 0;
    let rate = v.rec.rate().max(1.0);
    let secs = (v.rec.phase_frames[k] as f64 / rate) as u64;
    let (g, gs) = if current { ("●", style::ACCENT) } else if recorded { ("✓", style::OK) } else { ("○", style::FAINT) };
    let (name, hint, key) = match ph {
        Phase::Rest => ("1 Rest", "hands off, at least 1 min", "r"),
        Phase::Allowed => ("2 Allowed", "type, close the lid, a phone", "d"),
        Phase::Must => ("3 Must trigger", "lift it, slide it, turn it", "t"),
    };
    let c = Check::ALL[v.sel];
    let value: Line = match ph {
        Phase::Rest if v.rec.env.field_min.is_some() => vec![sp(style::PLAIN, format!("field {:.0} µT", v.rec.env.field_max.unwrap_or(0.0)))],
        Phase::Must if recorded => vec![sp(style::PLAIN, format!("hits {}", v.rec.must_hits()))],
        _ => match v.rec.phase_peak[k][v.sel] {
            Some(p) => vec![sp(style::PLAIN, format!("peak {} {p} {}", title(c).to_lowercase(), c.unit()))],
            None => vec![sp(style::FAINT, "nothing recorded")],
        },
    };
    let last: Line = if current {
        vec![sp(style::ACCENT, sparkline(v, cw.saturating_sub(4).min(24)))]
    } else if recorded {
        vec![sp(style::OK, "recorded")]
    } else {
        vec![sp(style::FAINT, "next: "), sp(style::KEY, format!(" {key} ")), sp(style::FAINT, " start")]
    };
    let border = if current { style::ACCENT } else { style::FAINT };
    let inner = cw.saturating_sub(4);
    let wrap = |l: Line| -> Line {
        let mut o = vec![sp(border, "│ ")];
        o.extend(frame::fit(&l, inner));
        o.push(sp(border, " │"));
        o
    };
    let mut out = vec![vec![sp(border, format!("┌{}┐", "─".repeat(cw.saturating_sub(2))))]];
    let mut head = vec![sp(gs, g), sp(style::PLAIN, " "), sp(style::TITLE, name)];
    if recorded || current {
        head.push(sp(style::DIM, format!("  {}", clock(secs))));
    }
    out.push(wrap(head));
    out.push(wrap(vec![sp(style::DIM, hint)]));
    out.push(wrap(value));
    out.push(wrap(last));
    out.push(vec![sp(border, format!("└{}┘", "─".repeat(cw.saturating_sub(2))))]);
    out
}

/// The safety margin of a proposed threshold over what the allowed (else the rest) phase saw.
fn margin_of(v: &View, i: usize, new: u32) -> Option<f64> {
    let seen = v.rec.phase_peak[1][i].or(v.rec.phase_peak[0][i])?;
    (seen > 0 && new > 0).then(|| new as f64 / seen as f64)
}

/// The whole tuning screen in the frame of the setup pages (PLAN.md C39): the three phases as
/// cards, the thresholds (or the proposal) as rows, the details of the selected check, the live
/// chart on g.
pub fn render(v: &View, w: usize, h: usize) -> Vec<String> {
    let inner = frame::inner_width(w, !v.rail.is_empty());
    let mut content: Vec<frame::Row> = Vec::new();
    // the three phase cards side by side
    let cw = (inner.saturating_sub(4) / 3).max(16);
    let cards: Vec<Vec<Line>> = [Phase::Rest, Phase::Allowed, Phase::Must].iter().map(|&p| card(v, p, cw)).collect();
    for r in 0..cards[0].len() {
        let mut l: Line = Vec::new();
        for (k, c) in cards.iter().enumerate() {
            if k > 0 {
                l.push(sp(style::PLAIN, "  "));
            }
            l.extend(frame::fit(&c[r], cw));
        }
        content.push(frame::row(l));
    }
    content.push(frame::row(frame::plain("")));
    if v.graph {
        content.push(frame::row(frame::heading(&format!("Live: {}", title(Check::ALL[v.sel])))));
        let ch = h.saturating_sub(24).clamp(4, 14);
        for l in chart(v, inner.min(100), ch) {
            content.push(frame::row(l));
        }
    } else {
        let live = propose(v.rec, v.det, DEFAULT_MARGIN);
        let env = environment(v.rec, v.det);
        let (props, chosen, cur): (Vec<Proposal>, Option<&[bool]>, usize) = match v.proposal {
            Some((p, c, k)) => (p.to_vec(), Some(c), k),
            None => (live.into_iter().chain(env).collect(), None, v.sel),
        };
        let any_new = props.iter().any(|p| p.new != p.old);
        content.push(frame::row(frame::heading(if chosen.is_some() { "Proposal: Space selects, Enter writes" } else if any_new { "Thresholds and proposal" } else { "Thresholds" })));
        for (k, p) in props.iter().enumerate() {
            let i = Check::ALL.iter().position(|c| c.key() == p.key);
            let name = i.map(|i| title(Check::ALL[i])).unwrap_or_else(|| super::settings::find(&format!("detection.{}", p.key)).map(|s| s.title.to_string()).unwrap_or_else(|| p.name.into()));
            let unit = i.map(|i| Check::ALL[i].unit()).unwrap_or("");
            let shown_old = i.map(|i| v.threshold(i)).unwrap_or(p.old);
            let edited = i.is_some_and(|i| v.pending[i].is_some());
            let off = |x: u32| if x == 0 { "off".to_string() } else { format!("{x}") };
            let value: Line = if p.new != p.old {
                vec![sp(style::DIM, format!("{} → ", off(shown_old))), sp(style::PLAIN, format!("{} {unit}", off(p.new)))]
            } else {
                vec![sp(style::PLAIN, format!("{}{} {unit}", off(shown_old), if edited { "*" } else { "" }))]
            };
            let mark = match (&p.warn, i.and_then(|i| margin_of(v, i, p.new))) {
                (Some(_), _) => sp(style::WARN, "! close call"),
                (None, Some(m)) if p.new != 0 => sp(if m >= 1.5 { style::OK } else { style::WARN }, format!("margin {m:.1}×")),
                _ => sp(style::DIM, ""),
            };
            let glyph = chosen.map(|c| if p.new == p.old { sp(style::FAINT, "[=]") } else if c[k] { sp(style::ACCENT, "[x]") } else { sp(style::PLAIN, "[ ]") });
            let line = frame::leader(glyph, &name, value, Some(mark), inner, 16);
            content.push(frame::Row { line, focus: k == cur });
        }
    }
    // details of the selected check
    let i = v.sel;
    let c = Check::ALL[i];
    let cur = v.rec.history.back().map(|s| s.v[i]).unwrap_or(0);
    let thr = v.threshold(i);
    let pct = if thr == 0 { 0.0 } else { cur as f64 * 100.0 / thr as f64 };
    let bs = if pct >= 100.0 { style::BAD } else if pct >= 50.0 { style::WARN } else { style::OK };
    let mut details: Vec<Line> = vec![frame::plain(title(c))];
    details.push(vec![
        sp(style::DIM, "Now       "),
        sp(style::PLAIN, format!("{cur:>6} {:<7}", c.unit())),
        sp(bs, bar(pct, 30)),
        sp(style::DIM, if thr == 0 { "  off".to_string() } else { format!("  {:.0} % of {thr}", pct) }),
    ]);
    details.push(vec![sp(style::DIM, "Peak      "), sp(style::PLAIN, format!("{:>6} {}", v.rec.peak[i], c.unit())), sp(style::DIM, "   (0 resets)")]);
    if let Some(p) = propose(v.rec, v.det, DEFAULT_MARGIN).into_iter().find(|p| p.key == c.key()) {
        details.push(vec![sp(style::DIM, "Basis     "), sp(style::PLAIN, p.basis.clone())]);
        if let Some(wr) = p.warn {
            details.push(vec![sp(style::DIM, "Close     "), sp(style::WARN, wr)]);
        }
    }
    let message = v.messages.last().map(|m| vec![sp(if m.starts_with("would trigger") { style::WARN } else { style::DIM }, m.clone())]).unwrap_or_default();
    let keys: Vec<(&str, &str)> = if v.proposal.is_some() {
        vec![("↑↓", "move"), ("Space", "select"), ("Enter", "write"), ("Esc", "back")]
    } else {
        vec![("↑↓", "check"), ("r d t", "phase"), ("+ -", "threshold"), ("a", "adopt"), ("q", "leave")]
    };
    let f = frame::Frame {
        title: "panicor tuning",
        host: "dry run",
        right: format!("{} · {:.0} Hz · phase {} · would-be triggers {} · hits {}", v.status, v.rec.rate(), v.rec.phase.name(), v.rec.false_alarms(), v.rec.must_hits()),
        rail: v.rail.to_vec(),
        rail_note: "Do this where the machine will stand, not on the desk you set it up at.".into(),
        heading: "Detection".into(),
        subtitle: "Three short measurements, then panicor proposes the thresholds.".into(),
        content,
        details,
        message,
        keys,
        keys_right: vec![("g", if v.graph { "table" } else { "live graph" }), ("l", if v.log_scale { "linear" } else { "log" })],
    };
    frame::render(&f, w, h, v.color)
}

// --- the dry-run session driver ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Armed,
    /// A session ended: what happened, and whether it was a dry-run trigger.
    Ended(String),
}

pub struct Driver {
    quit: Arc<AtomicBool>,
    session_stop: Arc<Mutex<Arc<AtomicBool>>>,
    pub frames: Receiver<Telemetry>,
    pub msgs: Receiver<Msg>,
    join: Option<JoinHandle<()>>,
}

/// The configuration a tuning session runs with: the file as it is now, forced into dry run,
/// with its own state directory (armed marker, control socket), no watchdog, no suspend block;
/// no power button and so no reboot block either (`Deps::power_key` false, daemon.rs).
pub fn session_config(path: &Path, state_dir: &Path) -> Result<Config, String> {
    let mut cfg = Config::load(path)?;
    cfg.dry_run = true;
    cfg.system.state_dir = state_dir.to_path_buf();
    cfg.system.watchdog = None;
    cfg.system.inhibit_suspend = false;
    Ok(cfg)
}

impl Driver {
    pub fn start(config: PathBuf, state_dir: PathBuf) -> Self {
        let quit = Arc::new(AtomicBool::new(false));
        let session_stop = Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
        let (ftx, frx) = mpsc::channel();
        let (mtx, mrx) = mpsc::channel();
        let (q, ss) = (quit.clone(), session_stop.clone());
        let join = thread::spawn(move || drive(&config, &state_dir, &q, &ss, &ftx, &mtx));
        Self { quit, session_stop, frames: frx, msgs: mrx, join: Some(join) }
    }

    /// End the running session; the driver arms again (with the configuration as it is then).
    pub fn rearm(&self) {
        self.session_stop.lock().unwrap_or_else(|e| e.into_inner()).store(true, Ordering::SeqCst);
    }

    pub fn stop(mut self) {
        self.quit.store(true, Ordering::SeqCst);
        self.rearm();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        self.rearm();
    }
}

fn drive(
    config: &Path,
    state_dir: &Path,
    quit: &AtomicBool,
    session_stop: &Mutex<Arc<AtomicBool>>,
    frames: &Sender<Telemetry>,
    msgs: &Sender<Msg>,
) {
    while !quit.load(Ordering::SeqCst) {
        let stop = Arc::new(AtomicBool::new(false));
        *session_stop.lock().unwrap_or_else(|e| e.into_inner()) = stop.clone();
        if quit.load(Ordering::SeqCst) {
            break;
        }
        let r = session_config(config, state_dir).and_then(|cfg| {
            let (etx, erx) = mpsc::channel();
            let m = msgs.clone();
            let fwd = thread::spawn(move || {
                for e in erx {
                    if e == Event::Armed {
                        let _ = m.send(Msg::Armed);
                    }
                }
            });
            let deps = Deps {
                power: Box::new(panicord::trigger::DryRunPowerOff),
                stop: stop.clone(),
                shutdown: Box::new(|| Ok(false)),
                events: Some(etx),
                telemetry_out: None,
                frames: Some(frames.clone()),
                queued: Box::new(|| None),
                // SAFETY: plain syscall.
                ctl_uid: unsafe { libc::geteuid() },
                power_key: false,
                arm_failure_triggers: false,
            };
            let r = daemon::run(&cfg, deps).map_err(|e| e.to_string());
            let _ = fwd.join();
            r
        });
        let (text, pause) = match r {
            // the dry-run trigger closed the session in order: the device takes a new HELLO now
            Ok(Outcome::Triggered(reason)) => (format!("would trigger ({}): arming again", reason.as_str()), 0),
            Ok(Outcome::Stopped) => ("arming again".to_string(), 0),
            // still moving: not an error while tuning, take the next baseline at once
            Err(e) if e.contains("during baseline") => ("moving during the baseline: arming again".to_string(), 0),
            Err(e) => (format!("arming failed: {e}; retrying"), 1500),
        };
        if quit.load(Ordering::SeqCst) {
            break;
        }
        let _ = msgs.send(Msg::Ended(text));
        let end = Instant::now() + Duration::from_millis(pause);
        while Instant::now() < end && !quit.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

// --- writing thresholds --------------------------------------------------------------------

/// Write one threshold through the usual edit path (validated by `Config::parse`, atomic,
/// comments kept). Returns the changed line as it reads now.
pub fn write_threshold(config: &Path, key: &str, v: u32) -> Result<String, String> {
    let ch = edit::config_change(config, "detection", key, Some(&v.to_string()))?;
    ch.apply()?;
    Ok(ch.new_line.unwrap_or_default())
}

// --- the full screen -----------------------------------------------------------------------

/// Run the tuning screen. The caller makes sure panicord does not hold the dongle.
pub fn screen(config: &Path, state_dir: &Path, margin: f64, rail: &[super::frame::RailItem]) -> Result<String, String> {
    let mut det = Config::load(config)?.detection;
    let (ltx, lrx) = mpsc::channel();
    panicord::log::capture(Some(ltx));
    let drv = Driver::start(config.to_path_buf(), state_dir.to_path_buf());
    let r = screen_loop(config, &drv, &lrx, &mut det, margin, rail);
    drv.stop();
    panicord::log::capture(None);
    r
}

fn screen_loop(config: &Path, drv: &Driver, logs: &Receiver<String>, det: &mut Detection, margin: f64, rail: &[super::frame::RailItem]) -> Result<String, String> {
    let raw = Raw::enter().map_err(|e| format!("terminal: {e}"))?;
    let mut keys = Keys::new();
    let t0 = Instant::now();
    let mut rec = Recorder::new();
    rec.mark(0, Phase::Rest.name());
    let mut status = "arming".to_string();
    // Since when the session is being re-armed (no frames meanwhile).
    let mut rearm_since: Option<Instant> = Some(Instant::now());
    let mut messages: Vec<String> = vec!["phase REST: leave the machine alone; d = allowed disturbances, t = must trigger".into()];
    let mut written: Vec<String> = vec![];
    let mut pending: [Option<u32>; 5] = [None; 5];
    let mut last_edit = Instant::now();
    let mut sel = 0usize;
    let mut log_scale = false;
    let mut graph = false;
    let mut proposal: Option<(Vec<Proposal>, Vec<bool>, usize)> = None;
    let color = std::env::var_os("NO_COLOR").is_none();
    loop {
        let now_ms = t0.elapsed().as_millis() as u64;
        while let Ok(t) = drv.frames.try_recv() {
            rec.frame(&t, t0.elapsed().as_millis() as u64, det);
            if t.state == DeviceState::Motion {
                messages.push(format!("would trigger: {} (phase {})", reason::describe(t.reasons), rec.phase.name()));
                rearm_since.get_or_insert_with(Instant::now);
            }
        }
        while let Ok(m) = drv.msgs.try_recv() {
            match m {
                Msg::Armed => {
                    status = match rearm_since.take() {
                        Some(t) => format!("ARMED (arming took {:.1} s)", t.elapsed().as_secs_f64()),
                        None => "ARMED".into(),
                    };
                }
                Msg::Ended(s) => {
                    rearm_since.get_or_insert_with(Instant::now);
                    if !s.starts_with("arming again") {
                        messages.push(s);
                    }
                }
            }
        }
        if let Some(t) = rearm_since {
            status = format!("re-arming {:.1} s", t.elapsed().as_secs_f64());
        }
        while let Ok(l) = logs.try_recv() {
            if !l.starts_with("info") {
                messages.push(l);
            }
        }
        if messages.len() > 50 {
            messages.drain(..messages.len() - 50);
        }
        // hand edits: write once the keys are quiet
        if pending.iter().any(Option::is_some) && last_edit.elapsed() >= EDIT_SETTLE {
            for (i, p) in pending.iter_mut().enumerate() {
                if let Some(v) = p.take() {
                    match write_threshold(config, Check::ALL[i].key(), v) {
                        Ok(l) => {
                            messages.push(format!("written: {l}"));
                            written.push(format!("{} {v}", Check::ALL[i].key()));
                        }
                        Err(e) => messages.push(format!("not written: {e}")),
                    }
                }
            }
            *det = Config::load(config)?.detection;
            drv.rearm();
            rearm_since = Some(Instant::now());
        }
        let (w, h) = term::size().unwrap_or((80, 24));
        let view = View {
            rec: &rec,
            det,
            pending: &pending,
            sel,
            status: &status,
            messages: &messages,
            log_scale,
            proposal: proposal.as_ref().map(|(p, c, k)| (p.as_slice(), c.as_slice(), *k)),
            color,
            now_ms,
            graph,
            rail,
        };
        let frame = render(&view, w, h);
        let mut s = String::from("\x1b[H");
        for (k, l) in frame.iter().enumerate() {
            s += l;
            s += "\x1b[K";
            if k + 1 < frame.len() {
                s += "\r\n";
            }
        }
        s += "\x1b[J";
        print!("{s}");
        let _ = io::stdout().flush();

        // ~30 redraws per second; a key is read only when one is there
        let k = if keys.pending() || term::input_within(FRAME_MS) { keys.read() } else { Key::None };
        if let Some((p, chosen, cur)) = proposal.as_mut() {
            match k {
                Key::Up | Key::Char('k') => *cur = cur.saturating_sub(1),
                Key::Down | Key::Char('j') => *cur = (*cur + 1).min(p.len() - 1),
                Key::Char(' ') => chosen[*cur] = !chosen[*cur],
                Key::Enter => {
                    for (pr, &yes) in p.iter().zip(chosen.iter()) {
                        if yes && pr.new != pr.old {
                            match write_threshold(config, pr.key, pr.new) {
                                Ok(l) => {
                                    messages.push(format!("written: {l}"));
                                    written.push(format!("{} {} -> {}", pr.key, pr.old, pr.new));
                                }
                                Err(e) => messages.push(format!("not written: {e}")),
                            }
                        }
                    }
                    *det = Config::load(config)?.detection;
                    drv.rearm();
                    rearm_since = Some(Instant::now());
                    messages.push("re-arming with the new thresholds: check them live (new rest phase)".into());
                    rec.set_phase(Phase::Rest, now_ms);
                    proposal = None;
                }
                Key::Esc | Key::Char('q') | Key::Ctrl('c') => proposal = None,
                _ => {}
            }
            continue;
        }
        match k {
            Key::Char('q') | Key::Esc | Key::Ctrl('c') => break,
            Key::Up | Key::Char('k') => sel = sel.saturating_sub(1),
            Key::Down | Key::Char('j') => sel = (sel + 1).min(Check::ALL.len() - 1),
            Key::Char('+') | Key::Char('=') | Key::Char('-') => {
                let c = Check::ALL[sel];
                let cur = pending[sel].unwrap_or_else(|| c.threshold(det));
                if cur == 0 {
                    messages.push(format!("{} is off (0): set it in Configuration", c.key()));
                } else {
                    let (min, max) = c.range();
                    let st = Check::step(cur);
                    let v = if k == Key::Char('-') { cur.saturating_sub(st) } else { cur.saturating_add(st) };
                    pending[sel] = Some(v.clamp(min.max(1), max));
                    last_edit = Instant::now();
                }
            }
            Key::Char('r') => rec.set_phase(Phase::Rest, now_ms),
            Key::Char('d') => {
                rec.set_phase(Phase::Allowed, now_ms);
                messages.push("phase ALLOWED: close the door, type, bump the desk; a trigger now is a false alarm".into());
            }
            Key::Char('t') => {
                rec.set_phase(Phase::Must, now_ms);
                messages.push("phase MUST TRIGGER: lift gently, slide slowly, tilt; each should trigger".into());
            }
            Key::Char('0') => rec.reset_peaks(),
            Key::Char('l') => log_scale = !log_scale,
            Key::Char('g') => graph = !graph,
            Key::Char('a') => {
                let mut p = propose(&rec, det, margin);
                p.extend(environment(&rec, det));
                let chosen = p.iter().map(|x| x.new != x.old).collect();
                proposal = Some((p, chosen, 0));
            }
            _ => {}
        }
    }
    drop(raw);
    Ok(if written.is_empty() { "no threshold changed".into() } else { format!("written: {}", written.join(", ")) })
}

// --- line mode -----------------------------------------------------------------------------

/// `panicorctl tune`: one line per second, phase commands on stdin (`r`, `d`, `t`, `q`), the
/// proposal at the end; `adopt` writes it after yes/no.
pub fn lines(
    config: &Path,
    state_dir: &Path,
    seconds: u64,
    margin: f64,
    adopt: bool,
    input: &Receiver<String>,
    out: &mut dyn Write,
) -> Result<String, String> {
    let det0 = Config::load(config)?.detection;
    let (ltx, lrx) = mpsc::channel();
    panicord::log::capture(Some(ltx));
    let drv = Driver::start(config.to_path_buf(), state_dir.to_path_buf());
    let t0 = Instant::now();
    let mut rec = Recorder::new();
    let mut next = 1u64;
    let mut ended = false;
    writeln!(out, "dry-run tuning for {seconds} s; commands: r rest, d allowed, t must trigger, q stop").ok();
    while t0.elapsed() < Duration::from_secs(seconds) && !ended {
        while let Ok(t) = drv.frames.try_recv() {
            rec.frame(&t, t0.elapsed().as_millis() as u64, &det0);
            if t.state == DeviceState::Motion {
                writeln!(out, "would trigger: {} (phase {})", reason::describe(t.reasons), rec.phase.name()).ok();
            }
        }
        while let Ok(m) = drv.msgs.try_recv() {
            match m {
                Msg::Armed => writeln!(out, "armed (dry run)").ok(),
                Msg::Ended(s) => writeln!(out, "{s}").ok(),
            };
        }
        while let Ok(l) = lrx.try_recv() {
            if !l.starts_with("info") {
                writeln!(out, "{l}").ok();
            }
        }
        while let Ok(cmd) = input.try_recv() {
            let now = t0.elapsed().as_millis() as u64;
            match cmd.trim() {
                "r" => rec.set_phase(Phase::Rest, now),
                "d" => rec.set_phase(Phase::Allowed, now),
                "t" => rec.set_phase(Phase::Must, now),
                "q" => ended = true,
                "" => {}
                other => {
                    writeln!(out, "unknown command {other:?} (r, d, t, q)").ok();
                }
            }
        }
        if t0.elapsed() >= Duration::from_secs(next) {
            next += 1;
            let mut l = format!("{:>4}s {:<12} {:>5.1} Hz", t0.elapsed().as_secs(), rec.phase.name(), rec.rate());
            for (i, c) in Check::ALL.iter().enumerate() {
                l += &format!("  {} {}/{}", c.name(), rec.peak[i], c.threshold(&det0));
            }
            writeln!(out, "{l}").ok();
            rec.reset_peaks();
        }
        thread::sleep(Duration::from_millis(20));
    }
    drv.stop();
    panicord::log::capture(None);
    let mut p = propose(&rec, &det0, margin);
    p.extend(environment(&rec, &det0));
    writeln!(out, "proposal:").ok();
    for pr in &p {
        writeln!(out, "  {:<18} {:>6} -> {:<6} {}", pr.key, pr.old, pr.new, pr.basis).ok();
        if let Some(wr) = &pr.warn {
            writeln!(out, "      ! {wr}").ok();
        }
    }
    for n in notes(&rec) {
        writeln!(out, "  note: {n}").ok();
    }
    let changes: Vec<&Proposal> = p.iter().filter(|x| x.new != x.old).collect();
    if !adopt || changes.is_empty() {
        return Ok(if changes.is_empty() { "nothing to change".into() } else { "not written (--adopt writes it)".into() });
    }
    write!(out, "Write {} threshold(s) to {}? [y/N] ", changes.len(), config.display()).ok();
    out.flush().ok();
    let answer = input.recv_timeout(Duration::from_secs(600)).unwrap_or_default();
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        return Ok("unchanged".into());
    }
    let mut done = vec![];
    for pr in changes {
        writeln!(out, "written: {}", write_threshold(config, pr.key, pr.new)?).ok();
        done.push(pr.key);
    }
    Ok(format!("written: {} (panicord applies them at its next start)", done.join(", ")))
}

/// Lines from `input` as a channel (stdin in a thread). One per process: a second reader of the
/// same stdin would block on the first one's lock or steal its lines.
pub fn input_lines(input: impl BufRead + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for l in input.lines() {
            let Ok(l) = l else { break };
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    rx
}

/// `BufRead` over the lines of `input_lines`: the menu and the tuning step of `control --lines`
/// read the same channel, so there is exactly one reader of stdin (2026-11-30: the tuning step
/// started a second one, which waited for the stdin lock the menu held).
pub struct ChanInput<'a> {
    rx: &'a Receiver<String>,
    buf: Vec<u8>,
    pos: usize,
}

impl<'a> ChanInput<'a> {
    pub fn new(rx: &'a Receiver<String>) -> Self {
        Self { rx, buf: Vec::new(), pos: 0 }
    }

    pub fn receiver(&self) -> &'a Receiver<String> {
        self.rx
    }
}

impl std::io::Read for ChanInput<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = {
            let b = self.fill_buf()?;
            let n = b.len().min(out.len());
            out[..n].copy_from_slice(&b[..n]);
            n
        };
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for ChanInput<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.pos == self.buf.len() {
            // end of input when the reader thread ended
            if let Ok(l) = self.rx.recv() {
                self.buf = format!("{l}\n").into_bytes();
                self.pos = 0;
            }
        }
        Ok(&self.buf[self.pos..])
    }
    fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.buf.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u32, g: u32, a: u32, state: DeviceState, reasons: u16) -> Telemetry {
        Telemetry {
            seq,
            uptime_ms: seq * 20,
            state,
            reasons,
            samples: 2,
            gyro_max_mrad_s: g,
            accel_max_mm_s2: a,
            tilt_max_mdeg: 50,
            orientation_max_mdeg: 80,
            mag_delta_max_cut: 200,
            gyro_mrad_s: [0; 3],
            accel_mm_s2: [0; 3],
            mag_cut: [0; 3],
            rotation_q14: [0, 0, 0, 16384],
        }
    }

    fn feed(r: &mut Recorder, d: &Detection, t: &mut u64, n: u32, g: u32, a: u32) {
        for k in 0..n {
            r.frame(&frame(k, g, a, DeviceState::Quiet, 0), *t, d);
            *t += 20;
        }
    }

    /// The devkit on the desk (2026-11-30): 44 µT, magnetometer unchanged for at most 3
    /// frames, acceleration for at most 6.
    #[test]
    fn the_environment_proposes_frozen_time_and_field_range() {
        let d = Detection::default();
        let mut r = Recorder::new();
        let desk = |k: u32| {
            let mut t = frame(k, 0, 30, DeviceState::Quiet, 0);
            t.mag_cut = [-476 + (k / 3 % 5) as i32, -3968, 1911];
            t.accel_mm_s2 = [(k / 6 % 7) as i32, 0, 0];
            t
        };
        for k in 0..100 {
            r.frame(&desk(k), u64::from(k) * 20, &d);
        }
        assert!(environment(&r, &d).is_empty(), "too short");
        assert!(notes(&r).iter().any(|n| n.contains("environment")));
        for k in 100..3100 {
            r.frame(&desk(k), u64::from(k) * 20, &d);
        }
        // a must-trigger phase does not count (the sensor may lie still in a hand)
        r.set_phase(Phase::Must, 62_000);
        for k in 3100..3500 {
            let mut t = desk(k);
            t.mag_cut = [1, 2, 3];
            r.frame(&t, u64::from(k) * 20, &d);
        }
        let p = environment(&r, &d);
        let get = |k: &str| p.iter().find(|x| x.key == k).unwrap().clone();
        assert_eq!(r.env.same_accel, 5);
        assert_eq!(get("frozen_ms").new, 600, "{:?}", get("frozen_ms")); // 6 frames x 20 ms x 5
        assert_eq!((get("mag_min_ut").new, get("mag_max_ut").new), (15, 150), "44 µT: the defaults stay");
        assert!(get("mag_max_ut").warn.is_none());
    }

    #[test]
    fn nice_rounds_up_to_two_digits() {
        assert_eq!(nice(54.0), 54);
        assert_eq!(nice(54.2), 55);
        assert_eq!(nice(1234.0), 1300);
        assert_eq!(nice(0.3), 1);
        assert_eq!(Check::step(150), 15);
        assert_eq!(Check::step(5), 1);
    }

    #[test]
    fn proposal_from_rest_only_uses_margin_and_floor() {
        let d = Detection::default();
        let mut r = Recorder::new();
        let mut t = 0;
        feed(&mut r, &d, &mut t, 50, 18, 126);
        let p = propose(&r, &d, 3.0);
        let g = &p[0];
        assert_eq!((g.key, g.old, g.new), (Check::Gyro.key(), d.gyro_mrad_s, 54));
        let a = &p[1];
        assert_eq!(a.new, 380); // 126 x 3 = 378 -> 380
        // tilt rest 50 x 3 = 150 is below the floor 1000
        assert_eq!(p[2].new, 1000);
        assert!(p[2].basis.contains("floor"), "{}", p[2].basis);
    }

    #[test]
    fn proposal_between_allowed_and_must_trigger() {
        let d = Detection::default();
        let mut r = Recorder::new();
        let mut t = 0;
        feed(&mut r, &d, &mut t, 50, 18, 120);
        r.set_phase(Phase::Allowed, t);
        feed(&mut r, &d, &mut t, 50, 30, 300); // door: accel 300
        r.set_phase(Phase::Must, t);
        feed(&mut r, &d, &mut t, 20, 900, 2000); // gentle lift
        let p = propose(&r, &d, 3.0);
        // accel: low = max(300 x 1.5, 120 x 3, 150) = 450; sqrt(450 x 2000) = 948.7 -> 950
        assert_eq!(p[1].new, 950, "{:?}", p[1]);
        assert!(p[1].warn.is_none());
        // gyro: low = max(45, 54, 50) = 54; sqrt(54 x 900) = 220.5 -> 230
        assert_eq!(p[0].new, 230, "{:?}", p[0]);
    }

    #[test]
    fn overlap_is_reported_not_hidden() {
        let d = Detection::default();
        let mut r = Recorder::new();
        let mut t = 0;
        feed(&mut r, &d, &mut t, 10, 10, 100);
        r.set_phase(Phase::Allowed, t);
        feed(&mut r, &d, &mut t, 10, 10, 3000); // heavy door
        r.set_phase(Phase::Must, t);
        feed(&mut r, &d, &mut t, 10, 10, 1500); // gentle lift is weaker
        let p = propose(&r, &d, 3.0);
        assert_eq!(p[1].new, 4500);
        assert!(p[1].warn.as_deref().unwrap().contains("overlap"), "{:?}", p[1]);
    }

    #[test]
    fn short_false_alarm_hints_at_debounce_and_off_stays_off() {
        let mut d = Detection::default();
        d.tilt_mdeg = 0;
        let mut r = Recorder::new();
        let mut t = 0;
        feed(&mut r, &d, &mut t, 10, 10, 100);
        r.set_phase(Phase::Allowed, t);
        feed(&mut r, &d, &mut t, 5, 10, 100);
        r.frame(&frame(0, 10, 900, DeviceState::Quiet, 0), t, &d);
        t += 20;
        r.frame(&frame(1, 10, 900, DeviceState::Motion, reason::ACCEL), t, &d);
        t += 20;
        feed(&mut r, &d, &mut t, 5, 10, 100);
        assert_eq!(r.false_alarms(), 1);
        let p = propose(&r, &d, 3.0);
        assert!(p[1].warn.as_deref().unwrap().contains("debounce_samples"), "{:?}", p[1]);
        assert_eq!((p[2].old, p[2].new), (0, 0));
        assert!(notes(&r).iter().any(|n| n.contains("false alarm")));
    }

    #[test]
    fn bar_scales_to_twice_the_threshold() {
        assert_eq!(bar(0.0, 10), "     │    ");
        assert_eq!(bar(200.0, 4), "████");
        assert_eq!(bar(100.0, 4), "██│ ");
        assert_eq!(term::width(&bar(37.0, 13)), 13);
    }

    #[test]
    fn screen_fits_and_shows_threshold_line_and_marks() {
        let d = Detection::default();
        let mut r = Recorder::new();
        r.mark(0, "rest");
        let mut t = 0;
        feed(&mut r, &d, &mut t, 200, 20, 100);
        r.set_phase(Phase::Allowed, t);
        feed(&mut r, &d, &mut t, 100, 400, 100);
        let pending = [None, Some(450), None, None, None];
        let rail = [crate::control::frame::RailItem { title: "3 Detection".into(), current: true, ..Default::default() }];
        // the visible text of a coloured line: SGR sequences removed
        let strip = |l: &str| {
            let mut out = String::new();
            let mut it = l.chars();
            while let Some(c) = it.next() {
                if c == '\x1b' {
                    it.by_ref().find(|&c| c == 'm');
                } else {
                    out.push(c);
                }
            }
            out
        };
        for (graph, color) in [(true, false), (false, false), (true, true), (false, true)] {
            for (w, h) in [(80, 24), (120, 40), (60, 16)] {
                let v = View {
                    rec: &r,
                    det: &d,
                    pending: &pending,
                    sel: if graph { 0 } else { 1 },
                    status: "ARMED",
                    messages: &["one".into(), "two".into()],
                    log_scale: false,
                    proposal: None,
                    color,
                    now_ms: t,
                    graph,
                    rail: &rail,
                };
                // with colour, the frame must measure only the visible text (2026-12-01: the
                // chart's colour codes were counted as text and cut it apart)
                let s: Vec<String> = render(&v, w, h).iter().map(|l| strip(l)).collect();
                assert_eq!(s.len(), h, "{w}x{h}");
                for l in &s {
                    assert_eq!(term::width(l), w, "{w}x{h}: {l:?}");
                    assert!(!l.contains("[0m") && !l.contains("[3"), "colour codes shown as text: {l:?}");
                }
                let all = s.join("\n");
                if h >= 24 {
                    assert!(all.contains("1 Rest") && all.contains("2 Allowed"), "phase cards\n{all}");
                }
                if h >= 40 {
                    if graph {
                        assert!(all.contains('┄'), "threshold line\n{all}");
                        assert!(all.contains("▲allowed"), "phase mark\n{all}");
                        assert!(s.iter().any(|l| l.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c))), "braille\n{all}");
                    } else {
                        assert!(all.contains("450*") || all.contains("→"), "pending edit\n{all}");
                        assert!(all.contains("Rotation ·"), "dot leaders\n{all}");
                    }
                }
            }
        }
        let p = propose(&r, &d, 3.0);
        let chosen: Vec<bool> = p.iter().map(|x| x.new != x.old).collect();
        let v = View {
            rec: &r,
            det: &d,
            pending: &[None; 5],
            sel: 0,
            status: "ARMED",
            messages: &[],
            log_scale: true,
            proposal: Some((&p, &chosen, 1)),
            color: false,
            now_ms: t,
            graph: false,
            rail: &[],
        };
        let s = render(&v, 80, 24);
        assert_eq!(s.len(), 24);
        assert!(s.join("\n").contains("→ "), "{}", s.join("\n"));
    }
}
