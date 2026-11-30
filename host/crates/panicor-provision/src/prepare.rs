//! Preparing a fresh ESP32-H2 (PLAN.md C30b): the host's own Secure Boot signing key, then
//! flashing the project's release image set signed with it, so that the first boot locks the
//! chip down. Needs only esptool's tools (`esptool`, `espefuse`, `espsecure`, from the esptool
//! package; no ESP-IDF). After the first boot everything goes over the panicor protocol:
//! the security report in INFO, then the normal enrolment.

use std::fs;
use std::io::{BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::{describe_security, image_info, write_new};

/// The host's Secure Boot v2 signing key (RSA-3072), next to the CA. Its digest is burnt into
/// every dongle this host prepares.
pub const SIGNING_KEY: &str = "secure_boot_key.pem";
/// Public digests of the host key and the backup key (to compare with a dongle's eFuses).
pub const SIGNING_DIGESTS: &str = "secure_boot_digests.txt";
/// The image set: `flash.txt` lists `offset file` per line (from `secure.sh export release`).
pub const MANIFEST: &str = "flash.txt";

/// One of esptool's tools (esptool v5: `esptool`, `espefuse`, `espsecure`, hyphenated
/// commands), or the path in `PANICOR_<NAME>` (tests).
pub fn tool(name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(format!("PANICOR_{}", name.to_uppercase())) {
        return Some(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false))
}

fn need_tool(name: &str) -> Result<PathBuf, String> {
    tool(name).ok_or_else(|| format!("{name} not found: install the esptool package (it provides esptool, espefuse, espsecure)"))
}

/// Longest a tool may run: flashing a full image set takes well under a minute; a tool waiting
/// on a dead port must not hang `prepare` with nothing shown.
const TOOL_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

fn run(tool: &Path, args: &[&str]) -> Result<String, String> {
    run_with(tool, args, false)
}

/// `private`: files the tool creates are readable by the owner only from the start (umask
/// 077; a signing key must never be world-readable, not even until a chmod).
fn run_with(tool: &Path, args: &[&str], private: bool) -> Result<String, String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let mut cmd = Command::new(tool);
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    if private {
        // SAFETY: umask is async-signal-safe and only affects the child.
        unsafe {
            cmd.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", tool.display()))?;
    // both pipes read meanwhile: a full one would stop the tool before it can exit
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut v);
            }
            v
        })
    };
    let out = drain(child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>));
    let end = std::time::Instant::now() + TOOL_LIMIT;
    let status = loop {
        match child.try_wait().map_err(|e| format!("{}: {e}", tool.display()))? {
            Some(st) => break st,
            None if std::time::Instant::now() < end => std::thread::sleep(std::time::Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} {} did not finish within {} s: stopped", tool.display(), args.join(" "), TOOL_LIMIT.as_secs()));
            }
        }
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.join().unwrap_or_default()),
        String::from_utf8_lossy(&err.join().unwrap_or_default())
    );
    if status.success() {
        Ok(text)
    } else {
        Err(format!("{} {} failed ({status}):\n{}", tool.display(), args.join(" "), text.trim_end()))
    }
}

fn digest_of(espsecure: &Path, key: &Path, out: &Path) -> Result<String, String> {
    run(espsecure, &["digest-sbv2-public-key", "--keyfile", &key.display().to_string(), "--output", &out.display().to_string()])?;
    let d = fs::read(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let _ = fs::remove_file(out);
    Ok(d.iter().map(|b| format!("{b:02x}")).collect())
}

/// Create the host's signing key in `dir` and the backup key at `backup` (another medium,
/// kept offline afterwards). Refuses to overwrite either.
pub fn create_signing_keys(dir: &Path, backup: &Path) -> Result<(String, String), String> {
    let espsecure = need_tool("espsecure")?;
    let key = dir.join(SIGNING_KEY);
    for p in [&key, &backup.to_path_buf()] {
        if p.exists() {
            return Err(format!("{} already exists; refusing to overwrite", p.display()));
        }
    }
    let canon = |p: &Path| p.parent().and_then(|d| d.canonicalize().ok());
    if canon(backup).is_some() && canon(backup) == dir.canonicalize().ok() {
        return Err("the backup key must not be next to the host key: put it on another medium".into());
    }
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut digests = vec![];
    for p in [&key, &backup.to_path_buf()] {
        run_with(&espsecure, &["generate-signing-key", "--version", "2", "--scheme", "rsa3072", &p.display().to_string()], true)?;
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", p.display()))?;
        digests.push(digest_of(&espsecure, p, &dir.join(".digest.tmp"))?);
    }
    write_new(
        &dir.join(SIGNING_DIGESTS),
        &format!("# Secure Boot v2 key digests of this host (public)\nhost {}\nbackup {}\n", digests[0], digests[1]),
        0o644,
    )?;
    Ok((digests[0].clone(), digests[1].clone()))
}

/// Sign a bootloader for this host's dongles: with the host key and, if given, the backup
/// key (both digests are burnt on its dongles, so both must sign: C30c). Returns the signed
/// image.
pub fn sign_bootloader(dir: &Path, backup: Option<&Path>, unsigned: &Path, out: &Path) -> Result<Vec<u8>, String> {
    let espsecure = need_tool("espsecure")?;
    let key = dir.join(SIGNING_KEY);
    if !key.exists() {
        return Err(format!("no signing key {}", key.display()));
    }
    let mut args = vec!["sign-data".to_string(), "--version".into(), "2".into(), "--keyfile".into(), key.display().to_string()];
    if let Some(b) = backup {
        if !b.exists() {
            return Err(format!("backup key {} not there: plug in its medium", b.display()));
        }
        args.extend(["--keyfile".into(), b.display().to_string()]);
    }
    let _ = fs::remove_file(out);
    args.extend(["--output".into(), out.display().to_string(), unsigned.display().to_string()]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&espsecure, &refs)?;
    run(&espsecure, &["verify-signature", "--version", "2", "--keyfile", &key.display().to_string(), &out.display().to_string()])?;
    fs::read(out).map_err(|e| format!("{}: {e}", out.display()))
}

/// How many Secure Boot keys this host's dongles trust (digests recorded by `signing-key`):
/// every bootloader it sends must carry that many signatures. 1 without the record (a
/// development host signing with one key).
pub fn trusted_keys(dir: &Path) -> usize {
    fs::read_to_string(dir.join(SIGNING_DIGESTS))
        .map(|t| t.lines().filter(|l| l.starts_with("host ") || l.starts_with("backup ")).count().max(1))
        .unwrap_or(1)
}

/// The image set to flash: (offset, file) from `flash.txt`, checked.
pub fn manifest(images: &Path) -> Result<Vec<(u32, PathBuf)>, String> {
    let m = images.join(MANIFEST);
    let text = fs::read_to_string(&m).map_err(|e| format!("{}: {e}", m.display()))?;
    let mut out = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (off, file) = line.split_once(char::is_whitespace).ok_or_else(|| format!("{MANIFEST}: bad line {line:?}"))?;
        let off = u32::from_str_radix(off.trim_start_matches("0x"), 16).map_err(|_| format!("{MANIFEST}: bad offset {off:?}"))?;
        let file = file.trim();
        if file.contains('/') || file.starts_with('.') {
            return Err(format!("{MANIFEST}: {file:?} must be a file name in {}", images.display()));
        }
        out.push((off, images.join(file)));
    }
    let names: Vec<String> = out.iter().map(|(_, p)| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    for want in ["bootloader.bin", "partition-table.bin", "panicor.bin"] {
        if !names.iter().any(|n| n == want) {
            return Err(format!("{MANIFEST}: no {want}"));
        }
    }
    if out.iter().find(|(_, p)| p.ends_with("bootloader.bin")).map(|(o, _)| *o) != Some(0) {
        return Err(format!("{MANIFEST}: the bootloader goes to 0x0"));
    }
    Ok(out)
}

/// A blank chip, from `espefuse summary`: nothing security-relevant burnt yet.
pub fn check_blank(summary: &str) -> Result<(), String> {
    if !summary.contains("ESP32-H2") {
        return Err("not an ESP32-H2 (espefuse summary)".into());
    }
    let field = |name: &str| -> Option<String> {
        summary.lines().find(|l| l.starts_with(&format!("{name} "))).and_then(|l| l.split_once("= ")).map(|(_, v)| v.split_whitespace().next().unwrap_or("").to_string())
    };
    let mut problems = vec![];
    match field("SECURE_BOOT_EN").as_deref() {
        Some("False") => {}
        v => problems.push(format!("SECURE_BOOT_EN is {v:?}")),
    }
    match field("SPI_BOOT_CRYPT_CNT").as_deref() {
        Some("Disable") => {}
        v => problems.push(format!("SPI_BOOT_CRYPT_CNT is {v:?}")),
    }
    for k in 0..6 {
        match field(&format!("KEY_PURPOSE_{k}")).as_deref() {
            Some("USER") => {}
            v => problems.push(format!("KEY_PURPOSE_{k} is {v:?}")),
        }
    }
    match field("DIS_DOWNLOAD_MODE").as_deref() {
        Some("False") | None => {}
        v => problems.push(format!("DIS_DOWNLOAD_MODE is {v:?}")),
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("the chip is not blank, refusing to prepare it: {}", problems.join(", ")))
    }
}

pub const BURN_LIST: &str = "\
The first boot burns, irreversibly:
  - SECURE_BOOT_EN, DIS_DIRECT_BOOT; KEY0 = digest of this host's signing key, KEY1 = digest of
    the backup key, Secure Boot digest slot 2 revoked (no further key can ever be added)
  - a new flash encryption key (KEY2, read-protected), SPI_BOOT_CRYPT_CNT=0b111 and its write
    protection, DIS_DOWNLOAD_MANUAL_ENCRYPT (flash encryption release: no plaintext flashing)
  - DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG (no JTAG, ever)
  - DIS_DOWNLOAD_MODE (no esptool/espefuse on this chip, ever; updates over panicor only)
The enrolment afterwards burns the device key (KEY3, ECDSA).
From then on the dongle only takes images signed with this host's key or the backup key.";

pub struct Prepare<'a> {
    pub dir: &'a Path,
    pub port: &'a Path,
    pub images: &'a Path,
    pub backup: &'a Path,
    /// Where the signed copies are written (default: `dir`/prepared).
    pub work: PathBuf,
}

/// Sign the image set with the host key (bootloader also with the backup key), check the
/// chip is blank, ask for the typed word `burn`, flash, wait for the first boot and print the
/// security report. `info` is called to read INFO after the first boot.
pub fn prepare(
    p: &Prepare,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    info: &mut dyn FnMut() -> Result<panicor_proto::prov::Info, String>,
) -> Result<(), String> {
    let w = |out: &mut dyn Write, s: &str| writeln!(out, "{s}").map_err(|e| e.to_string());
    let (esptool, espefuse, espsecure) = (need_tool("esptool")?, need_tool("espefuse")?, need_tool("espsecure")?);
    let key = p.dir.join(SIGNING_KEY);
    if !key.exists() {
        return Err(format!("no signing key {} (panicor-provision signing-key first)", key.display()));
    }
    if !p.backup.exists() {
        return Err(format!("backup key {} not there: plug in its medium (its signature goes into the bootloader once)", p.backup.display()));
    }
    let files = manifest(p.images)?;
    let app = files.iter().find(|(_, f)| f.ends_with("panicor.bin")).expect("checked").1.clone();
    let img = fs::read(&app).map_err(|e| format!("{}: {e}", app.display()))?;
    let ii = image_info(&img)?;
    if ii.project != "panicor" {
        return Err(format!("{} is {:?}, not panicor", app.display(), ii.project));
    }
    w(out, &format!("image set {}: panicor {} (secure version {})", p.images.display(), ii.version, ii.secure_version))?;

    // sign: the bootloader with both keys (both digests are burnt), the app with the host key
    fs::create_dir_all(&p.work).map_err(|e| format!("{}: {e}", p.work.display()))?;
    let mut flash: Vec<(u32, PathBuf)> = vec![];
    for (off, f) in &files {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let signed = p.work.join(&name);
        let _ = fs::remove_file(&signed);
        let (fs_, ss) = (f.display().to_string(), signed.display().to_string());
        let (ks, bs) = (key.display().to_string(), p.backup.display().to_string());
        match name.as_str() {
            "bootloader.bin" => {
                run(&espsecure, &["sign-data", "--version", "2", "--keyfile", &ks, "--keyfile", &bs, "--output", &ss, &fs_])?;
                for k in [&ks, &bs] {
                    run(&espsecure, &["verify-signature", "--version", "2", "--keyfile", k, &ss])?;
                }
            }
            "panicor.bin" => {
                run(&espsecure, &["sign-data", "--version", "2", "--keyfile", &ks, "--output", &ss, &fs_])?;
                run(&espsecure, &["verify-signature", "--version", "2", "--keyfile", &ks, &ss])?;
            }
            _ => {
                fs::copy(f, &signed).map_err(|e| format!("{}: {e}", f.display()))?;
            }
        }
        flash.push((*off, signed));
    }
    w(out, "signed: bootloader with the host and the backup key, app with the host key")?;

    // the chip: read-only first
    let port = p.port.display().to_string();
    let summary = run(&espefuse, &["--port", &port, "summary"])?;
    check_blank(&summary)?;
    w(out, "chip: ESP32-H2, blank (read-only eFuse summary)")?;
    w(out, BURN_LIST)?;
    write!(out, "Type 'burn' to go on: ").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    let mut a = String::new();
    input.read_line(&mut a).map_err(|e| e.to_string())?;
    if a.trim() != "burn" {
        return Err("stopped, nothing flashed or burnt".into());
    }
    run(&esptool, &["--chip", "esp32h2", "--port", &port, "erase-flash"])?;
    let mut args: Vec<String> = ["--chip", "esp32h2", "--port", &port, "--after", "hard-reset", "write-flash"].iter().map(|s| s.to_string()).collect();
    for (off, f) in &flash {
        args.push(format!("{off:#x}"));
        args.push(f.display().to_string());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&esptool, &refs)?;
    w(out, "flashed; first boot running (encrypts the flash in place and burns the eFuses; do not unplug)")?;

    // the first boot takes a few seconds; then INFO answers with the security report
    let end = Instant::now() + Duration::from_secs(90);
    let i = loop {
        std::thread::sleep(Duration::from_secs(2));
        match info() {
            Ok(i) => break i,
            Err(e) if Instant::now() > end => return Err(format!("no answer after the first boot: {e}")),
            Err(_) => continue,
        }
    };
    w(out, &describe_security(&i.security))?;
    let gaps = i.security.release_gaps();
    if !gaps.is_empty() {
        return Err(format!("the dongle is NOT in the release state: {}", gaps.join("; ")));
    }
    w(out, "prepared: release state. Next: enrol it (panicor-provision enroll --burn-ecdsa-key).")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_chip_check() {
        let blank = "Detecting chip type... ESP32-H2\nSECURE_BOOT_EN (BLOCK0)    Set ... = False R/W (0b0)\n\
SPI_BOOT_CRYPT_CNT (BLOCK0)  Enables ... = Disable R/W (0b000)\n\
KEY_PURPOSE_0 (BLOCK0) P = USER R/W (0x0)\nKEY_PURPOSE_1 (BLOCK0) P = USER R/W (0x0)\n\
KEY_PURPOSE_2 (BLOCK0) P = USER R/W (0x0)\nKEY_PURPOSE_3 (BLOCK0) P = USER R/W (0x0)\n\
KEY_PURPOSE_4 (BLOCK0) P = USER R/W (0x0)\nKEY_PURPOSE_5 (BLOCK0) P = USER R/W (0x0)\n\
DIS_DOWNLOAD_MODE (BLOCK0) R = False R/W (0b0)\n";
        assert_eq!(check_blank(blank), Ok(()));
        let devkit = blank.replace("KEY_PURPOSE_0 (BLOCK0) P = USER", "KEY_PURPOSE_0 (BLOCK0) P = ECDSA_KEY").replace("= False R/W (0b0)\nSPI", "= True R/W (0b1)\nSPI");
        let e = check_blank(&devkit).unwrap_err();
        assert!(e.contains("SECURE_BOOT_EN") && e.contains("KEY_PURPOSE_0"), "{e}");
        assert!(check_blank(&blank.replace("ESP32-H2", "ESP32-C6")).is_err());
    }

    #[test]
    fn manifest_checks() {
        let d = std::env::temp_dir().join(format!("panicor-manifest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(MANIFEST), "# release\n0x0 bootloader.bin\n0x10000 partition-table.bin\n0x20000 panicor.bin\n").unwrap();
        let m = manifest(&d).unwrap();
        assert_eq!(m[2], (0x20000, d.join("panicor.bin")));
        fs::write(d.join(MANIFEST), "0x0 ../bootloader.bin\n").unwrap();
        assert!(manifest(&d).is_err());
        fs::write(d.join(MANIFEST), "0x1000 bootloader.bin\n0x10000 partition-table.bin\n0x20000 panicor.bin\n").unwrap();
        assert!(manifest(&d).unwrap_err().contains("0x0"));
        fs::remove_dir_all(&d).unwrap();
    }
}
