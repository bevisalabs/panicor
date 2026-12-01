//! How long emptying the page cache in the trigger takes on this machine (PLAN.md C24/C26).
//!
//! The rate is measured once (`calibrate`: one real emptying of the page cache, stored in the
//! record directory) or, until then, estimated from how fast this machine zeroes memory plus
//! the per-GB overhead measured in the VMs. With init_on_free=1 the kernel zeroes every freed
//! page, which dominates the time.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Overhead of dropping the page cache besides zeroing (VMs, C24: 25-210 ms per GB).
const OVERHEAD_MS_PER_GB: f64 = 50.0;
/// Time the key wipe itself takes before the emptying starts (C18 measurements: 40-60 ms).
pub const WIPE_MS: u64 = 60;
const RATE_FILE: &str = "dropcache.rate";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Meminfo {
    pub total_mb: u64,
    /// Page cache (file contents); "Cached" in /proc/meminfo.
    pub cached_mb: u64,
    /// Written but not yet on disk: cannot be dropped, and after the wipe never written.
    pub dirty_mb: u64,
}

pub fn meminfo(text: &str) -> Meminfo {
    let kb = |k: &str| {
        text.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    Meminfo { total_mb: kb("MemTotal:") / 1024, cached_mb: kb("Cached:") / 1024, dirty_mb: kb("Dirty:") / 1024 }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rate {
    pub ms_per_gb: f64,
    /// Measured on this machine (calibrate) or estimated.
    pub measured: bool,
    pub note: String,
}

pub fn rate_path(record_dir: &Path) -> PathBuf {
    record_dir.join(RATE_FILE)
}

pub fn stored(record_dir: &Path) -> Option<Rate> {
    let t = fs::read_to_string(rate_path(record_dir)).ok()?;
    let get = |k: &str| t.split_whitespace().find_map(|w| w.strip_prefix(k)).map(str::to_string);
    let ms_per_gb: f64 = get("ms_per_gb=")?.parse().ok()?;
    let note = format!(
        "measured on this machine ({} MB emptied, init_on_free={})",
        get("freed_mb=").unwrap_or_default(),
        get("init_on_free=").unwrap_or_default()
    );
    Some(Rate { ms_per_gb, measured: true, note })
}

/// Zero 256 MiB a few times: the memory bandwidth init_on_free needs.
pub fn benchmark(init_on_free: bool) -> Rate {
    if !init_on_free {
        return Rate { ms_per_gb: OVERHEAD_MS_PER_GB, measured: false, note: format!("estimated: {OVERHEAD_MS_PER_GB:.0} ms/GB overhead; calibrate to measure") };
    }
    // measured once per process: `control` gathers its facts on every refresh
    static ZERO_MS_PER_GB: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    let zero_ms_per_gb = *ZERO_MS_PER_GB.get_or_init(|| {
        let mut buf = vec![1u8; 256 << 20];
        let mut best = f64::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            // SAFETY: writes within the buffer.
            unsafe { std::ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len()) };
            std::hint::black_box(&buf);
            best = best.min(t.elapsed().as_secs_f64());
        }
        best * 1000.0 * 4.0 // 256 MiB -> 1 GiB
    });
    let ms_per_gb = OVERHEAD_MS_PER_GB + zero_ms_per_gb;
    Rate {
        ms_per_gb,
        measured: false,
        note: format!("estimated: zeroing {zero_ms_per_gb:.0} ms/GB here + {OVERHEAD_MS_PER_GB:.0} ms/GB overhead; calibrate to measure"),
    }
}

/// Empty the page cache once and time it (root). Stores the rate.
pub fn calibrate(root: &Path, record_dir: &Path, init_on_free: bool) -> Result<Rate, String> {
    let before = meminfo(&fs::read_to_string(root.join("proc/meminfo")).map_err(|e| e.to_string())?);
    if before.cached_mb < 200 {
        return Err(format!("only {} MB in the page cache: too little to measure, use the machine for a while", before.cached_mb));
    }
    let t = Instant::now();
    fs::write(root.join("proc/sys/vm/drop_caches"), "1").map_err(|e| format!("drop_caches: {e} (root needed)"))?;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let after = meminfo(&fs::read_to_string(root.join("proc/meminfo")).map_err(|e| e.to_string())?);
    let freed = before.cached_mb.saturating_sub(after.cached_mb).max(1);
    let ms_per_gb = ms / (freed as f64 / 1024.0);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    fs::create_dir_all(record_dir).map_err(|e| e.to_string())?;
    super::edit::write_atomic(
        &rate_path(record_dir),
        &format!("ms_per_gb={ms_per_gb:.1} freed_mb={freed} ms={ms:.1} init_on_free={init_on_free} at={secs}\n"),
        0o600,
    )?;
    stored(record_dir).ok_or_else(|| "rate not stored".into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Estimate {
    pub mem: Meminfo,
    pub rate: Rate,
    /// Time to empty the current cache.
    pub needed_ms: u64,
    /// What power_off_ms leaves for it after the wipe.
    pub budget_ms: u64,
    /// Share of the current cache that is emptied in time, percent.
    pub covered_pct: u64,
    /// power_off_ms that would cover the current cache (with 20 % margin).
    pub suggest_power_off_ms: u64,
}

pub fn estimate(mem: Meminfo, rate: Rate, power_off_ms: u64) -> Estimate {
    let droppable = mem.cached_mb.saturating_sub(mem.dirty_mb) as f64 / 1024.0;
    let needed_ms = (droppable * rate.ms_per_gb).ceil() as u64;
    let budget_ms = power_off_ms.saturating_sub(WIPE_MS);
    let covered_pct = (budget_ms * 100).checked_div(needed_ms).map_or(100, |p| p.min(100));
    let suggest_power_off_ms = ((needed_ms as f64 * 1.2) as u64 + WIPE_MS).clamp(1, 10_000);
    Estimate { mem, rate, needed_ms, budget_ms, covered_pct, suggest_power_off_ms }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_and_coverage() {
        let m = meminfo("MemTotal:       16000000 kB\nCached:          3355443 kB\nDirty:             40960 kB\n");
        assert_eq!((m.total_mb, m.cached_mb, m.dirty_mb), (15625, 3276, 40));
        let r = Rate { ms_per_gb: 340.0, measured: true, note: String::new() };
        let e = estimate(m, r, 800);
        assert_eq!(e.budget_ms, 740);
        assert_eq!(e.needed_ms, 1075); // (3276 - 40) MB at 340 ms/GB
        assert_eq!(e.covered_pct, 68);
        assert_eq!(e.suggest_power_off_ms, 1350);
    }

    #[test]
    fn benchmark_gives_a_plausible_rate() {
        let r = benchmark(true);
        assert!(r.ms_per_gb > OVERHEAD_MS_PER_GB && r.ms_per_gb < 60_000.0, "{r:?}");
        assert_eq!(benchmark(false).ms_per_gb, OVERHEAD_MS_PER_GB);
    }
}
