//! Durable, link-safe file writes for files that root may write into a directory owned by an
//! ordinary user (device records, `panicor.toml` under `~/.panicor`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Replace `path` with `bytes` atomically: a temporary file in the same directory, fsync,
/// rename, fsync of the directory.
///
/// - The temporary name is unique to this process and call, created exclusively and without
///   following links: nothing planted in the directory is ever opened, two writers never share
///   a temporary file, a crashed writer's leftover never blocks the next one.
/// - The mode: that of the file replaced, `new_mode` for a new one.
/// - Written by root, the file keeps the owner of the file it replaces (a new one: of the
///   directory), set before anything is written into it; root must not lock an ordinary user's
///   files away (2026-11-30, `~/.panicor/records` became root-owned).
pub fn write_atomic(path: &Path, bytes: &[u8], new_mode: u32) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let old = fs::symlink_metadata(path).ok();
    let mode = old.as_ref().map(|m| m.permissions().mode() & 0o7777).unwrap_or(new_mode);
    let (tmp, mut f) = create_temp(dir, path, mode)?;
    let r = (|| {
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        keep_owner(&f, old.as_ref(), dir)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(dir)?.sync_all()
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn create_temp(dir: &Path, path: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    static N: AtomicU32 = AtomicU32::new(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    loop {
        let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        match OpenOptions::new().write(true).create_new(true).mode(mode).custom_flags(libc::O_NOFOLLOW).open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Open `path` for appending without following a link; a file root creates keeps the
/// directory's owner.
pub fn open_append(path: &Path, new_mode: u32) -> io::Result<File> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let old = fs::symlink_metadata(path).ok();
    let f = OpenOptions::new().append(true).create(true).mode(new_mode).custom_flags(libc::O_NOFOLLOW).open(path)?;
    keep_owner(&f, old.as_ref(), dir)?;
    Ok(f)
}

/// Root only: give `new` the owner of the file it replaces, else of `dir` (lstat: the entry
/// itself, never a link's target). Nothing to do for other users, or for root-owned places.
fn keep_owner(new: &File, old: Option<&fs::Metadata>, dir: &Path) -> io::Result<()> {
    // SAFETY: plain call.
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    let owner = match old {
        Some(m) => m.clone(),
        None => fs::symlink_metadata(dir)?,
    };
    if owner.uid() == 0 {
        return Ok(());
    }
    std::os::unix::fs::fchown(new, Some(owner.uid()), Some(owner.gid()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
