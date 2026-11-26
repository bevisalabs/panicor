//! Protection against the daemon itself going away while armed (TODO-SEC.md item 5).
//!
//! - [`ArmedMarker`]: a file in a per-boot directory (`/run/panicor`) that exists exactly while
//!   armed. It is removed only on an orderly end (disarm or trigger). A new instance that
//!   finds it knows the previous one died while armed (crash, SIGKILL, OOM killer) and
//!   triggers instead of arming again with a fresh baseline somewhere else.
//! - [`Watchdog`]: optional hardware watchdog (`/dev/watchdog*`). Opened when arming, fed by
//!   the monitor thread, closed with the magic character on an orderly end. If the process
//!   dies or is frozen (SIGSTOP), the hardware resets the machine.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MARKER: &str = "armed";

pub struct ArmedMarker {
    path: PathBuf,
}

impl ArmedMarker {
    /// True if a previous instance left the marker behind in `dir`.
    pub fn left_behind(dir: &Path) -> bool {
        dir.join(MARKER).exists()
    }

    /// Create the marker (and `dir` if missing). Fails if it cannot be written: without it a
    /// killed daemon would silently re-arm.
    pub fn set(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(MARKER);
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
        writeln!(f, "{}", std::process::id())?;
        f.sync_all()?;
        Ok(Self { path })
    }

    /// Remove the marker of an earlier instance after its death has been acted upon.
    pub fn clear_left_behind(dir: &Path) -> io::Result<()> {
        match fs::remove_file(dir.join(MARKER)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Orderly end: remove the marker. Deliberately not done in `Drop`, so an unwinding
    /// panic leaves it behind like any other abnormal end.
    pub fn clear(self) -> io::Result<()> {
        fs::remove_file(&self.path)
    }
}

/// A watchdog the monitor thread feeds while armed.
pub trait Watchdog: Send + Sync {
    fn feed(&self);
    /// Orderly end: stop the watchdog (if the driver allows it). The device is closed when
    /// the last reference is dropped.
    fn close(&self);
}

// <linux/watchdog.h>: _IOR('W', 5, int) and _IOWR('W', 6, int).
const WDIOC_KEEPALIVE: libc::c_ulong = 0x8004_5705;
const WDIOC_SETTIMEOUT: libc::c_ulong = 0xC004_5706;

pub struct HwWatchdog {
    file: File,
}

fn write_magic(file: &File) {
    let _ = (&*file).write_all(b"V");
}

impl HwWatchdog {
    /// Open the device (this starts it) and set the timeout in seconds.
    pub fn open(path: &Path, timeout_s: u32) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).open(path)?;
        let mut t: libc::c_int = timeout_s as libc::c_int;
        // SAFETY: valid fd, pointer to a live c_int as the ioctl expects.
        if unsafe { libc::ioctl(file.as_raw_fd(), WDIOC_SETTIMEOUT, &mut t) } != 0 {
            let e = io::Error::last_os_error();
            write_magic(&file);
            return Err(io::Error::new(e.kind(), format!("setting the timeout: {e}")));
        }
        let wd = Self { file };
        wd.feed();
        Ok(wd)
    }
}

impl Watchdog for HwWatchdog {
    fn feed(&self) {
        let mut dummy: libc::c_int = 0;
        // SAFETY: valid fd; KEEPALIVE ignores the argument.
        unsafe { libc::ioctl(self.file.as_raw_fd(), WDIOC_KEEPALIVE, &mut dummy) };
    }

    fn close(&self) {
        // Magic close: the driver stops the timer when it sees 'V' before the close, unless
        // the kernel was built or booted with nowayout (then the machine resets after the
        // timeout: documented in the config example).
        write_magic(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_lifecycle() {
        let dir = std::env::temp_dir().join(format!("panicord-marker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(!ArmedMarker::left_behind(&dir));
        let m = ArmedMarker::set(&dir).unwrap();
        assert!(ArmedMarker::left_behind(&dir));
        m.clear().unwrap();
        assert!(!ArmedMarker::left_behind(&dir));
        // a dropped (not cleared) marker stays, like after a crash
        drop(ArmedMarker::set(&dir).unwrap());
        assert!(ArmedMarker::left_behind(&dir));
        ArmedMarker::clear_left_behind(&dir).unwrap();
        assert!(!ArmedMarker::left_behind(&dir));
        ArmedMarker::clear_left_behind(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn watchdog_on_a_regular_file_fails() {
        let p = std::env::temp_dir().join(format!("panicord-wd-{}", std::process::id()));
        fs::write(&p, b"").unwrap();
        assert!(HwWatchdog::open(&p, 5).is_err());
        assert!(HwWatchdog::open(Path::new("/nonexistent/watchdog"), 5).is_err());
        fs::remove_file(&p).unwrap();
    }
}
