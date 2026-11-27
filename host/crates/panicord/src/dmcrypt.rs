//! dm-crypt key wipe through the device-mapper control interface (`/dev/mapper/control`).
//!
//! Equivalent of `cryptsetup luksSuspend` without the userspace overhead:
//! 1. `DM_DEV_SUSPEND` with NOFLUSH | SKIP_LOCKFS (no I/O is flushed, nothing waits for disks)
//! 2. `DM_TARGET_MSG "key wipe"` (dm-crypt only accepts it while suspended)
//!
//! Everything is prepared at arming: the control fd is opened and one ioctl buffer per device
//! is filled in, so the trigger path only issues syscalls on pre-allocated memory.
//! Layout follows `<linux/dm-ioctl.h>` (interface version 4).

use std::ffi::CStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const DM_NAME_LEN: usize = 128;
const DM_UUID_LEN: usize = 129;
const DM_IOCTL_SIZE: usize = 312;
const DM_TARGET_SPEC_SIZE: usize = 40;

const DM_LIST_DEVICES_CMD: u64 = 2;
const DM_DEV_SUSPEND_CMD: u64 = 6;
const DM_TABLE_STATUS_CMD: u64 = 12;
const DM_TARGET_MSG_CMD: u64 = 14;

const DM_SUSPEND_FLAG: u32 = 1 << 1;
const DM_BUFFER_FULL_FLAG: u32 = 1 << 8;
const DM_SKIP_LOCKFS_FLAG: u32 = 1 << 10;
const DM_NOFLUSH_FLAG: u32 = 1 << 11;
const DM_SECURE_DATA_FLAG: u32 = 1 << 15;

#[repr(C)]
#[derive(Clone, Copy)]
struct DmIoctl {
    version: [u32; 3],
    data_size: u32,
    data_start: u32,
    target_count: u32,
    open_count: i32,
    flags: u32,
    event_nr: u32,
    padding: u32,
    dev: u64,
    name: [u8; DM_NAME_LEN],
    uuid: [u8; DM_UUID_LEN],
    data: [u8; 7],
}

const _: () = assert!(std::mem::size_of::<DmIoctl>() == DM_IOCTL_SIZE);

/// `_IOWR(0xfd, nr, struct dm_ioctl)`
const fn dm_ioc(nr: u64) -> u64 {
    (3 << 30) | ((DM_IOCTL_SIZE as u64) << 16) | (0xfd << 8) | nr
}

/// An 8-byte aligned ioctl buffer starting with a `dm_ioctl` header.
struct Buf {
    words: Vec<u64>,
}

impl Buf {
    fn new(total: usize, name: Option<&str>, flags: u32) -> io::Result<Self> {
        let mut b = Self { words: vec![0u64; total.div_ceil(8)] };
        let mut h = DmIoctl {
            version: [4, 0, 0],
            data_size: (b.words.len() * 8) as u32,
            data_start: DM_IOCTL_SIZE as u32,
            target_count: 0,
            open_count: 0,
            flags,
            event_nr: 0,
            padding: 0,
            dev: 0,
            name: [0; DM_NAME_LEN],
            uuid: [0; DM_UUID_LEN],
            data: [0; 7],
        };
        if let Some(n) = name {
            if n.len() >= DM_NAME_LEN || n.as_bytes().contains(&0) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid dm device name"));
            }
            h.name[..n.len()].copy_from_slice(n.as_bytes());
        }
        // SAFETY: the buffer is at least DM_IOCTL_SIZE bytes and 8-byte aligned.
        unsafe { std::ptr::write(b.words.as_mut_ptr() as *mut DmIoctl, h) };
        Ok(b)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: plain bytes view of the Vec<u64>.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr() as *const u8, self.words.len() * 8) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: plain bytes view of the Vec<u64>.
        unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr() as *mut u8, self.words.len() * 8) }
    }

    fn header(&self) -> DmIoctl {
        // SAFETY: the buffer starts with a DmIoctl written in new() / by the kernel.
        unsafe { std::ptr::read(self.words.as_ptr() as *const DmIoctl) }
    }

    fn ioctl(&mut self, fd: i32, nr: u64) -> io::Result<()> {
        // SAFETY: the buffer is data_size bytes, as the header states.
        let rc = unsafe { libc::ioctl(fd, dm_ioc(nr) as libc::c_ulong, self.words.as_mut_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn read_u32(b: &[u8], o: usize) -> u32 {
    u32::from_ne_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn cstr_at(b: &[u8], o: usize) -> Option<String> {
    let s = CStr::from_bytes_until_nul(b.get(o..)?).ok()?;
    Some(s.to_string_lossy().into_owned())
}

pub fn open_control() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(libc::O_CLOEXEC).open("/dev/mapper/control")
}

/// Names of all device-mapper devices.
pub fn list_devices(ctl: &File) -> io::Result<Vec<String>> {
    let mut size = 16 * 1024;
    loop {
        let mut b = Buf::new(size, None, 0)?;
        b.ioctl(ctl.as_raw_fd(), DM_LIST_DEVICES_CMD)?;
        let h = b.header();
        if h.flags & DM_BUFFER_FULL_FLAG != 0 {
            size *= 4;
            if size > 4 * 1024 * 1024 {
                return Err(io::Error::other("device-mapper list too large"));
            }
            continue;
        }
        let bytes = b.bytes();
        let mut names = Vec::new();
        let mut off = h.data_start as usize;
        // An empty list is a single record with dev == 0.
        if bytes.len() < off + 12 || bytes[off..off + 8] == [0u8; 8] {
            return Ok(names);
        }
        loop {
            if bytes.len() < off + 12 {
                return Err(io::Error::other("truncated dm_name_list"));
            }
            let next = read_u32(bytes, off + 8) as usize;
            names.push(cstr_at(bytes, off + 12).ok_or_else(|| io::Error::other("bad dm name"))?);
            if next == 0 {
                return Ok(names);
            }
            off += next;
        }
    }
}

/// Target types of a device's live table (status only, never the table with key material).
pub fn target_types(ctl: &File, name: &str) -> io::Result<Vec<String>> {
    let mut b = Buf::new(16 * 1024, Some(name), DM_SECURE_DATA_FLAG)?;
    b.ioctl(ctl.as_raw_fd(), DM_TABLE_STATUS_CMD)?;
    let h = b.header();
    let bytes = b.bytes();
    let mut off = h.data_start as usize;
    let mut types = Vec::new();
    for _ in 0..h.target_count {
        if bytes.len() < off + DM_TARGET_SPEC_SIZE {
            return Err(io::Error::other("truncated dm_target_spec"));
        }
        let next = read_u32(bytes, off + 20) as usize;
        types.push(cstr_at(&bytes[..off + DM_TARGET_SPEC_SIZE], off + 24).unwrap_or_default());
        if next == 0 {
            break;
        }
        // `next` is relative to the start of the data area for TABLE_STATUS.
        off = h.data_start as usize + next;
    }
    Ok(types)
}

/// All devices that have a `crypt` target.
pub fn crypt_devices(ctl: &File) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    for n in list_devices(ctl)? {
        if target_types(ctl, &n)?.iter().any(|t| t == "crypt") {
            out.push(n);
        }
    }
    Ok(out)
}

/// Prepared ioctl buffers for wiping one device's key.
pub struct PreparedWipe {
    pub name: String,
    suspend: Buf,
    message: Buf,
}

impl PreparedWipe {
    pub fn new(name: &str) -> io::Result<Self> {
        let suspend = Buf::new(DM_IOCTL_SIZE, Some(name), DM_SUSPEND_FLAG | DM_NOFLUSH_FLAG | DM_SKIP_LOCKFS_FLAG)?;
        let mut message = Buf::new(DM_IOCTL_SIZE + 8 + 16, Some(name), DM_SECURE_DATA_FLAG)?;
        // struct dm_target_msg { u64 sector = 0; char message[] = "key wipe" }
        let msg = b"key wipe\0";
        message.bytes_mut()[DM_IOCTL_SIZE + 8..DM_IOCTL_SIZE + 8 + msg.len()].copy_from_slice(msg);
        Ok(Self { name: name.to_string(), suspend, message })
    }

    /// Suspend (no flush) and wipe the key. Errors are returned, never panicked on.
    pub fn execute(&mut self, ctl_fd: i32) -> io::Result<()> {
        self.suspend.ioctl(ctl_fd, DM_DEV_SUSPEND_CMD)?;
        self.message.ioctl(ctl_fd, DM_TARGET_MSG_CMD)
    }

    /// The two ioctls separately (examples/wipe_bench.rs measures each).
    pub fn suspend(&mut self, ctl_fd: i32) -> io::Result<()> {
        self.suspend.ioctl(ctl_fd, DM_DEV_SUSPEND_CMD)
    }

    pub fn wipe_key(&mut self, ctl_fd: i32) -> io::Result<()> {
        self.message.ioctl(ctl_fd, DM_TARGET_MSG_CMD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_kernel_header() {
        // Values computed from <linux/dm-ioctl.h>: _IOWR(0xfd, nr, struct dm_ioctl).
        assert_eq!(dm_ioc(DM_LIST_DEVICES_CMD), 0xc138_fd02);
        assert_eq!(dm_ioc(DM_DEV_SUSPEND_CMD), 0xc138_fd06);
        assert_eq!(dm_ioc(DM_TABLE_STATUS_CMD), 0xc138_fd0c);
        assert_eq!(dm_ioc(DM_TARGET_MSG_CMD), 0xc138_fd0e);
    }

    #[test]
    fn prepared_wipe_layout() {
        let w = PreparedWipe::new("cryptroot").unwrap();
        let h = w.message.header();
        assert_eq!(h.data_start as usize, DM_IOCTL_SIZE);
        assert_eq!(&h.name[..9], b"cryptroot");
        let b = w.message.bytes();
        assert_eq!(&b[DM_IOCTL_SIZE..DM_IOCTL_SIZE + 8], &[0u8; 8]);
        assert_eq!(&b[DM_IOCTL_SIZE + 8..DM_IOCTL_SIZE + 17], b"key wipe\0");
        assert_eq!(w.suspend.header().flags, DM_SUSPEND_FLAG | DM_NOFLUSH_FLAG | DM_SKIP_LOCKFS_FLAG);
        assert!(PreparedWipe::new(&"x".repeat(128)).is_err());
    }
}
