//! Raw serial (CDC-ACM or pseudo-terminal) device with deadline-aware reads.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::path::Path;
use std::time::Instant;

/// A file descriptor plus an optional read deadline. A read past the deadline takes what is
/// already there and fails with `ErrorKind::TimedOut` only when nothing is (a deadline of
/// "now" is a non-blocking poll); loops that read until a deadline check it themselves, a peer
/// that keeps sending would otherwise hold them. A hang-up (device unplugged, pty master
/// closed) is reported as EOF. A write that makes no progress for WRITE_STALL fails with
/// `TimedOut`.
#[derive(Debug)]
pub struct Port<F> {
    inner: F,
    deadline: Option<Instant>,
}

impl<F: Read + Write + AsRawFd> Port<F> {
    pub fn new(inner: F) -> Self {
        Self { inner, deadline: None }
    }

    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn get_ref(&self) -> &F {
        &self.inner
    }

    /// Wait until readable. `Ok(false)` means the deadline passed.
    fn wait_readable(&self) -> io::Result<bool> {
        let timeout_ms: libc::c_int = match self.deadline {
            None => -1,
            Some(d) => {
                let now = Instant::now();
                if d <= now {
                    0
                } else {
                    // Round up so we never wake before the deadline.
                    let us = (d - now).as_micros();
                    us.div_ceil(1000).min(libc::c_int::MAX as u128) as libc::c_int
                }
            }
        };
        let mut pfd = libc::pollfd { fd: self.inner.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: pfd is a valid pollfd for the duration of the call.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        if rc == 0 {
            return Ok(false);
        }
        if pfd.revents & libc::POLLNVAL != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        Ok(true)
    }
}

impl<F: Read + Write + AsRawFd> Read for Port<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.wait_readable()? {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "read deadline passed"));
        }
        match self.inner.read(buf) {
            // A pty slave reports EIO once the master is gone; a removed USB device as well.
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            other => other,
        }
    }
}

/// A peer that stops reading (stalled firmware, nobody on the pty) must not block a writer
/// forever. Not the read deadline: that may already have passed when a reply is sent.
const WRITE_STALL_MS: libc::c_int = 2000;

impl<F: Read + Write + AsRawFd> Write for Port<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut pfd = libc::pollfd { fd: self.inner.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        // SAFETY: pfd is a valid pollfd for the duration of the call.
        let rc = unsafe { libc::poll(&mut pfd, 1, WRITE_STALL_MS) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        if rc == 0 {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "write stalled"));
        }
        if pfd.revents & libc::POLLNVAL != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Open a tty in raw mode, exclusively, blocking I/O. Two locks: TIOCEXCL keeps other
/// programs out, but not a second process with CAP_SYS_ADMIN; an flock keeps out every other
/// panicor process, root included (2026-11-30: a tuning run and a root panicord could share
/// the dongle and corrupt each other's session). A held lock is `WouldBlock`.
pub fn open_tty(path: &Path) -> io::Result<Port<File>> {
    let c = CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // SAFETY: c is a valid NUL-terminated string.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd was just opened and is owned by the File from here on.
    let file = unsafe { File::from_raw_fd(fd) };
    set_raw(fd)?;
    // SAFETY: plain call on the fd owned by `file`.
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } < 0 {
        let e = io::Error::last_os_error();
        return Err(if e.kind() == io::ErrorKind::WouldBlock {
            io::Error::new(io::ErrorKind::WouldBlock, format!("{}: in use by another panicor process", path.display()))
        } else {
            e
        });
    }
    // SAFETY: TIOCEXCL takes no argument.
    if unsafe { libc::ioctl(fd, libc::TIOCEXCL) } < 0 {
        return Err(io::Error::last_os_error());
    }
    flush_input(fd)?;
    Ok(Port::new(file))
}

/// Put a tty into raw 8N1 mode.
pub fn set_raw(fd: RawFd) -> io::Result<()> {
    // SAFETY: termios is plain data; tcgetattr fills it.
    let mut t: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut t) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: t is a valid termios.
    unsafe { libc::cfmakeraw(&mut t) };
    t.c_cflag |= libc::CLOCAL | libc::CREAD;
    t.c_cc[libc::VMIN] = 1;
    t.c_cc[libc::VTIME] = 0;
    // Baud rate is irrelevant for CDC-ACM but must be valid.
    unsafe {
        libc::cfsetispeed(&mut t, libc::B115200);
        libc::cfsetospeed(&mut t, libc::B115200);
    }
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn flush_input(fd: RawFd) -> io::Result<()> {
    // SAFETY: plain syscall on a valid fd.
    if unsafe { libc::tcflush(fd, libc::TCIFLUSH) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Root passes TIOCEXCL; the flock still keeps a second panicor process off the port.
    /// Simulated by clearing TIOCEXCL on the first opener.
    #[test]
    fn a_second_opener_is_refused_even_without_tiocexcl() {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty fills both descriptors; names/termios/winsize may be null.
        assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
        // SAFETY: slave is a valid pty fd; ttyname returns a static NUL-terminated string.
        let path = unsafe { std::ffi::CStr::from_ptr(libc::ttyname(slave)) }.to_str().unwrap().to_string();
        let first = open_tty(Path::new(&path)).unwrap();
        // SAFETY: TIOCNXCL takes no argument.
        assert_eq!(unsafe { libc::ioctl(first.get_ref().as_raw_fd(), libc::TIOCNXCL) }, 0);
        let e = open_tty(Path::new(&path)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
        drop(first);
        let again = open_tty(Path::new(&path)).unwrap();
        drop(again);
        // SAFETY: closing the descriptors openpty gave us.
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
    }
}
