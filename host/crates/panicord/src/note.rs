//! The reason of the last trigger, kept across the power-off (PLAN.md C49). A trigger cannot
//! write it to the disk: anything written before the wipe delays it (dm-crypt finishes pending
//! writes before the suspend), and after the wipe the encrypted volumes are suspended. It goes
//! into a UEFI variable instead, written by a thread prepared at arming, in parallel with the
//! wipe: nothing waits for it (the power-off stays bounded by `power_off_ms`). The next start
//! of panicord reports it (journal, device record log) and deletes it. Without UEFI there is
//! no note.

use std::ffi::CString;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use crate::trigger::Reason;

const EFIVARS: &str = "/sys/firmware/efi/efivars";
/// panicor's own vendor GUID for this variable.
const NAME: &str = "PanicorLastTrigger-5d9e3c1a-7b2f-4e8d-a6c4-1f0b9e2d7c35";
/// EFI_VARIABLE_NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS.
const ATTRS: u32 = 7;
/// attributes (4), magic "PCT1" (4), reason (1), unix seconds (8).
const LEN: usize = 17;

/// A note prepared at arming: the path and buffer, so the trigger allocates nothing.
pub struct Note {
    path: CString,
    buf: [u8; LEN],
}

impl Note {
    /// The UEFI note, if this machine has efivarfs.
    pub fn efi() -> Option<Self> {
        Self::at(Path::new(EFIVARS))
    }

    pub fn at(dir: &Path) -> Option<Self> {
        if !dir.is_dir() {
            return None;
        }
        let path = CString::new(dir.join(NAME).into_os_string().into_encoded_bytes()).ok()?;
        Some(Self { path, buf: [0; LEN] })
    }

    /// Write `reason` with the current time (trigger thread: no allocation).
    pub fn write(&mut self, reason: Reason) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.buf[0..4].copy_from_slice(&ATTRS.to_le_bytes());
        self.buf[4..8].copy_from_slice(b"PCT1");
        self.buf[8] = reason as u8;
        self.buf[9..17].copy_from_slice(&secs.to_le_bytes());
        // SAFETY: a valid NUL-terminated path; the buffer is LEN bytes.
        unsafe {
            let fd = libc::open(self.path.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o600);
            if fd >= 0 {
                libc::write(fd, self.buf.as_ptr().cast(), LEN);
                libc::close(fd);
            }
        }
    }
}

/// The note a trigger left (reason, unix seconds), removed. None: there is none.
pub fn take() -> Option<(Reason, u64)> {
    take_at(Path::new(EFIVARS))
}

pub fn take_at(dir: &Path) -> Option<(Reason, u64)> {
    let path: PathBuf = dir.join(NAME);
    let b = fs::read(&path).ok()?;
    if let Err(e) = remove(&path) {
        // left in place it would be reported again, and the next trigger could not replace it
        crate::log::warn(&format!("trigger note {}: not removed ({e})", path.display()));
    }
    if b.len() != LEN || &b[4..8] != b"PCT1" {
        return None;
    }
    let reason = Reason::from_u8(b[8])?;
    Some((reason, u64::from_le_bytes(b[9..17].try_into().ok()?)))
}

/// efivarfs marks variables immutable; clear that before the removal (CAP_LINUX_IMMUTABLE).
fn remove(path: &Path) -> std::io::Result<()> {
    const FS_IOC_GETFLAGS: libc::c_ulong = 0x8008_6601;
    const FS_IOC_SETFLAGS: libc::c_ulong = 0x4008_6602;
    const FS_IMMUTABLE_FL: libc::c_long = 0x10;
    if let Ok(f) = fs::File::open(path) {
        let mut flags: libc::c_long = 0;
        // SAFETY: ioctls with a pointer to a long, as efivarfs expects.
        unsafe {
            if libc::ioctl(f.as_raw_fd(), FS_IOC_GETFLAGS as _, &mut flags) == 0 && flags & FS_IMMUTABLE_FL != 0 {
                flags &= !FS_IMMUTABLE_FL;
                libc::ioctl(f.as_raw_fd(), FS_IOC_SETFLAGS as _, &flags);
            }
        }
    }
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_survives_and_is_taken_once() {
        let d = std::env::temp_dir().join(format!("panicor-note-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert!(take_at(&d).is_none());
        let mut n = Note::at(&d).unwrap();
        n.write(Reason::Motion);
        let (r, secs) = take_at(&d).unwrap();
        assert_eq!(r, Reason::Motion);
        assert!(secs > 1_700_000_000);
        assert!(take_at(&d).is_none(), "removed after reading");
        assert!(Note::at(&d.join("missing")).is_none());
        fs::remove_dir_all(&d).unwrap();
    }
}
