//! Clock helpers. CLOCK_BOOTTIME keeps counting during suspend, CLOCK_MONOTONIC does not;
//! their difference is the total time spent suspended.

fn now_ns(clock: libc::clockid_t) -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ts is a valid out-pointer.
    unsafe { libc::clock_gettime(clock, &mut ts) };
    (ts.tv_sec as u64) * 1_000_000_000 + ts.tv_nsec as u64
}

pub fn boottime_ns() -> u64 {
    now_ns(libc::CLOCK_BOOTTIME)
}

pub fn suspended_ns() -> u64 {
    boottime_ns().saturating_sub(now_ns(libc::CLOCK_MONOTONIC))
}
