//! Pseudo-terminal pair: the simulator holds the master, the daemon opens the slave path.

use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::PathBuf;

pub struct Pty {
    pub master: File,
    /// Kept open so the slave stays raw and the master never sees EIO between clients.
    pub slave_keepalive: OwnedFd,
    pub slave_path: PathBuf,
}

pub fn open() -> io::Result<Pty> {
    // SAFETY: plain libc calls; every returned fd is checked and wrapped immediately.
    unsafe {
        let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if m < 0 {
            return Err(io::Error::last_os_error());
        }
        let master = File::from_raw_fd(m);
        if libc::grantpt(m) != 0 || libc::unlockpt(m) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut name = [0 as libc::c_char; 128];
        if libc::ptsname_r(m, name.as_mut_ptr(), name.len()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let path = CStr::from_ptr(name.as_ptr()).to_owned();
        let s = libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if s < 0 {
            return Err(io::Error::last_os_error());
        }
        let slave = OwnedFd::from_raw_fd(s);
        panicor_link::serial::set_raw(s)?;
        Ok(Pty {
            master,
            slave_keepalive: slave,
            slave_path: PathBuf::from(path.to_string_lossy().into_owned()),
        })
    }
}
