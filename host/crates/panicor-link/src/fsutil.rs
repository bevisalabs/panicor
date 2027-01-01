//! Durable, link-safe file writes for files that root may write into a directory owned by an
//! ordinary user (device records, `panicor.toml` under `~/.panicor`).

use std::ffi::{CStr, CString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

/// Replace `path` with `bytes` atomically: a temporary file in the same directory, fsync,
/// rename, fsync of the directory.
///
/// - The directory is opened without following a link (O_DIRECTORY|O_NOFOLLOW) and everything
///   happens relative to that descriptor: a user who swaps the directory for a link to another
///   place cannot make root write there (security scan 2026-12-05, F3).
/// - The temporary name is unique to this process and call, created exclusively and without
///   following links: nothing planted in the directory is ever opened, two writers never share
///   a temporary file, a crashed writer's leftover never blocks the next one.
/// - The mode: that of the regular file replaced, `new_mode` for a new one or for anything
///   else in its place (a link's 0777 is never copied, F4).
/// - Written by root, the file keeps the owner of the regular file it replaces (a new one: of
///   the opened directory), set before anything is written into it; root must not lock an
///   ordinary user's files away (2026-11-30, `~/.panicor/records` became root-owned).
pub fn write_atomic(path: &Path, bytes: &[u8], new_mode: u32) -> io::Result<()> {
    let (dir, name) = split(path)?;
    let old = stat_at(&dir, &name).filter(|m| m.st_mode & libc::S_IFMT == libc::S_IFREG);
    let mode = old.map(|m| m.st_mode & 0o7777).unwrap_or(new_mode);
    let (tmp, mut f) = create_temp(&dir, &name, mode)?;
    let r = (|| {
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        keep_owner(&f, old.as_ref(), &dir)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        // SAFETY: valid descriptors and NUL-terminated names.
        if unsafe { libc::renameat(dir.as_raw_fd(), tmp.as_ptr(), dir.as_raw_fd(), name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        dir.sync_all()
    })();
    if r.is_err() {
        // SAFETY: valid descriptor and name.
        unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
    }
    r
}

/// The directory of `path`, opened without following a link, and the file's name in it.
fn split(path: &Path) -> io::Result<(File, CString)> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let name = CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in file name"))?;
    let d = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
    Ok((d, name))
}

/// lstat of `name` in `dir` (the entry itself, never a link's target).
fn stat_at(dir: &File, name: &CStr) -> Option<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid descriptor, name and buffer.
    let r = unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    (r == 0).then_some(st)
}

fn create_temp(dir: &File, name: &CStr, mode: u32) -> io::Result<(CString, File)> {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = name.to_str().unwrap_or("file");
    loop {
        let tmp = CString::new(format!(".{base}.{}.{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad name"))?;
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: valid descriptor and name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), tmp.as_ptr(), flags, mode as libc::c_uint) };
        if fd >= 0 {
            // SAFETY: a fresh descriptor this call owns.
            return Ok((tmp, unsafe { File::from_raw_fd(fd) }));
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
}

/// Open `path` for appending without following a link (the directory neither); a file root
/// creates keeps the directory's owner.
pub fn open_append(path: &Path, new_mode: u32) -> io::Result<File> {
    let (dir, name) = split(path)?;
    let old = stat_at(&dir, &name);
    let flags = libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: valid descriptor and name.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, new_mode as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor this call owns.
    let f = unsafe { File::from_raw_fd(fd) };
    keep_owner(&f, old.as_ref(), &dir)?;
    Ok(f)
}

/// Move the entries `names` of `dir` into a new subdirectory `<prefix>` (or `<prefix>-<n>` when
/// the name is taken), created here, mode 0700. Every step works on descriptors opened without
/// following links: a planted link under the subdirectory's name is never used (C48, scan F8).
/// Returns the new directory's path.
pub fn park(dir: &Path, prefix: &str, names: &[&str]) -> io::Result<std::path::PathBuf> {
    let d = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
    let mut sub = None;
    for n in 0..100 {
        let name = if n == 0 { prefix.to_string() } else { format!("{prefix}-{n}") };
        let c = CString::new(name.clone()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad name"))?;
        // SAFETY: valid descriptor and name.
        if unsafe { libc::mkdirat(d.as_raw_fd(), c.as_ptr(), 0o700) } == 0 {
            sub = Some((name, c));
            break;
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    let (sub, c) = sub.ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "no free name for the parked records"))?;
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: valid descriptor and name.
    let fd = unsafe { libc::openat(d.as_raw_fd(), c.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor this call owns.
    let p = unsafe { File::from_raw_fd(fd) };
    for n in names {
        if n.contains('/') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain name"));
        }
        let c = CString::new(*n).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad name"))?;
        // SAFETY: valid descriptors and names.
        if unsafe { libc::renameat(d.as_raw_fd(), c.as_ptr(), p.as_raw_fd(), c.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    p.sync_all()?;
    d.sync_all()?;
    Ok(dir.join(sub))
}

/// Root only: give `new` the owner of the regular file it replaces, else of the opened
/// directory (fstat of its descriptor: the real directory, never a link). Nothing to do for
/// other users, or for root-owned places.
fn keep_owner(new: &File, old: Option<&libc::stat>, dir: &File) -> io::Result<()> {
    // SAFETY: plain call.
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    let (uid, gid) = match old.filter(|m| m.st_mode & libc::S_IFMT == libc::S_IFREG) {
        Some(m) => (m.st_uid, m.st_gid),
        None => {
            let m = dir.metadata()?;
            (m.uid(), m.gid())
        }
    };
    if uid == 0 {
        return Ok(());
    }
    std::os::unix::fs::fchown(new, Some(uid), Some(gid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panicor-fsutil-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Whatever is planted in the directory - links under any name the old code used - is
    /// never written through.
    #[test]
    fn planted_links_are_never_followed() {
        let d = tmp("links");
        let victim = d.join("victim");
        fs::write(&victim, "keep").unwrap();
        let path = d.join("x.rec");
        for planted in ["x.rec.tmp", ".x.rec.panicor-tmp"] {
            std::os::unix::fs::symlink(&victim, d.join(planted)).unwrap();
        }
        write_atomic(&path, b"new", 0o600).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // an existing file keeps its mode
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&path, b"again", 0o600).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        // a log that is a link is refused, not appended through
        std::os::unix::fs::symlink(&victim, d.join("x.log")).unwrap();
        assert!(open_append(&d.join("x.log"), 0o600).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        // no temporary files left behind
        let left: Vec<_> = fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().into_string().unwrap()).filter(|n| n.ends_with(".tmp") && !n.starts_with("x.rec.tmp")).collect();
        assert!(left.is_empty(), "{left:?}");
        fs::remove_dir_all(&d).unwrap();
    }

    /// F3: a directory swapped for a link is refused, nothing is written in the link's target.
    #[test]
    fn a_linked_directory_is_refused() {
        let d = tmp("dirlink");
        let target = d.join("target");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, d.join("records")).unwrap();
        assert!(write_atomic(&d.join("records/x.rec"), b"x", 0o600).is_err());
        assert!(open_append(&d.join("records/x.log"), 0o600).is_err());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0, "nothing in the link's target");
        fs::remove_dir_all(&d).unwrap();
    }

    /// F8: a link planted under the park directory's name is never followed.
    #[test]
    fn park_never_uses_a_planted_link() {
        let d = tmp("park");
        let target = d.join("elsewhere");
        fs::create_dir(&target).unwrap();
        let rec = d.join("rec");
        fs::create_dir(&rec).unwrap();
        fs::write(rec.join("a.log"), "x").unwrap();
        std::os::unix::fs::symlink(&target, rec.join("moved-1")).unwrap();
        let p = park(&rec, "moved-1", &["a.log"]).unwrap();
        assert_eq!(p, rec.join("moved-1-1"));
        assert!(rec.join("moved-1-1/a.log").exists());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        assert!(park(&rec, "x", &["../a"]).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    /// F4: a link in place of the file is replaced with the new mode, not the link's 0777.
    #[test]
    fn a_link_in_place_of_the_file_gets_the_new_mode() {
        let d = tmp("filelink");
        std::os::unix::fs::symlink("/dev/null", d.join("rule")).unwrap();
        write_atomic(&d.join("rule"), b"x", 0o644).unwrap();
        let m = fs::symlink_metadata(d.join("rule")).unwrap();
        assert!(m.file_type().is_file());
        assert_eq!(m.permissions().mode() & 0o777, 0o644);
        fs::remove_dir_all(&d).unwrap();
    }
}
