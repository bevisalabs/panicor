//! Preparing a fresh ESP32-C5 or ESP32-H2 (PLAN.md C30b, C41): the host's own Secure Boot
//! signing key, then the device key, then the project's release image set signed with the host
//! key, so that the first boot locks the chip down. Needs only esptool's tools (`esptool`,
//! `espefuse`, `espsecure`, from the esptool package; no ESP-IDF). After the first boot
//! everything goes over the panicor protocol: the security report in INFO, then the normal
//! enrolment.
//!
//! The device key comes first: the first secure boot write-protects RD_DIS, after which no
//! read-protected key block can be added (PLAN.md C41 c.4). A plain "key stage" image (no
//! Secure Boot, eFuse key backend) runs once and burns it on GENKEY.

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
/// The key stage image set (unsigned, no Secure Boot), in this subdirectory of the image set.
pub const KEY_STAGE: &str = "keystage";

/// The chips the release flow knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    C5,
    H2,
}

impl Chip {
    pub fn name(self) -> &'static str {
        match self {
            Chip::C5 => "ESP32-C5",
            Chip::H2 => "ESP32-H2",
        }
    }
    fn esptool(self) -> &'static str {
        match self {
            Chip::C5 => "esp32c5",
            Chip::H2 => "esp32h2",
        }
    }
    /// Where the ROM looks for the bootloader.
    pub fn bootloader_offset(self) -> u32 {
        match self {
            Chip::C5 => 0x2000,
            Chip::H2 => 0x0,
        }
    }
    /// `esp_chip_id_t` in the image header.
    fn image_id(self) -> u16 {
        match self {
            Chip::C5 => 0x0017,
            Chip::H2 => 0x0010,
        }
    }
    /// eFuses burnt with espefuse before the first boot: the side-channel settings no ESP-IDF
    /// code burns and that the release build cannot burn itself, because ESP-IDF's app start
    /// write-protects their group (WR_DIS bit 14) on the first secure boot (PLAN.md C41 c.1).
    fn pre_burn(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Chip::C5 => &[("SEC_DPA_LEVEL", "3"), ("XTS_DPA_CLK_ENABLE", "1"), ("ECC_FORCE_CONST_TIME", "1")],
            Chip::H2 => &[],
        }
    }
    pub fn from_summary(summary: &str) -> Option<Chip> {
        if summary.contains("ESP32-C5") {
            Some(Chip::C5)
        } else if summary.contains("ESP32-H2") {
            Some(Chip::H2)
        } else {
            None
        }
    }
}

/// The value text of an eFuse in `espefuse summary` ("NAME (BLOCKn) ... = VALUE R/W ...").
fn summary_field(summary: &str, name: &str) -> Option<String> {
    summary
        .lines()
        .find(|l| l.starts_with(&format!("{name} ")))
        .and_then(|l| l.rsplit_once("= "))
        .map(|(_, v)| v.split_whitespace().next().unwrap_or("").to_string())
}

/// Chip revision as major * 100 + minor, from the summary.
pub fn chip_revision(summary: &str) -> Option<u16> {
    let num = |n: &str| summary_field(summary, n).and_then(|v| v.parse::<u16>().ok());
    Some(num("WAFER_VERSION_MAJOR")? * 100 + num("WAFER_VERSION_MINOR")?)
}

/// Chip and supported revisions of an image, from its header (`esp_image_header_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageTarget {
    pub chip: Chip,
    pub min_rev: u16,
    pub max_rev: u16,
}

pub fn image_target(img: &[u8]) -> Result<ImageTarget, String> {
    if img.len() < 24 || img[0] != 0xE9 {
        return Err("not an ESP image".into());
    }
    let u16_at = |o: usize| u16::from_le_bytes([img[o], img[o + 1]]);
    let id = u16_at(12);
    let chip = [Chip::C5, Chip::H2]
        .into_iter()
        .find(|c| c.image_id() == id)
        .ok_or_else(|| format!("image for chip id {id:#06x}: neither ESP32-C5 nor ESP32-H2"))?;
    Ok(ImageTarget { chip, min_rev: u16_at(15), max_rev: u16_at(17) })
}

/// The chip in the summary can run the image.
pub fn check_target(summary: &str, t: &ImageTarget) -> Result<(), String> {
    let chip = Chip::from_summary(summary).ok_or("neither an ESP32-C5 nor an ESP32-H2 (espefuse summary)")?;
    if chip != t.chip {
        return Err(format!("the chip is an {}, the image set is for the {}", chip.name(), t.chip.name()));
    }
    let rev = chip_revision(summary).ok_or("chip revision not in the eFuse summary")?;
    if rev < t.min_rev || rev > t.max_rev {
        return Err(format!(
            "chip revision v{}.{} outside the image's v{}.{}..v{}.{}: the bootloader would refuse to start; nothing burnt",
            rev / 100,
            rev % 100,
            t.min_rev / 100,
            t.min_rev % 100,
            t.max_rev / 100,
            t.max_rev % 100
        ));
    }
    Ok(())
}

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
    Ok(out)
}

/// The bootloader of an image set sits where the chip's ROM looks for it.
pub fn check_layout(files: &[(u32, PathBuf)], chip: Chip) -> Result<(), String> {
    let want = chip.bootloader_offset();
    match files.iter().find(|(_, p)| p.ends_with("bootloader.bin")).map(|(o, _)| *o) {
        Some(o) if o == want => Ok(()),
        _ => Err(format!("{MANIFEST}: the bootloader of the {} goes to {want:#x}", chip.name())),
    }
}

/// A blank chip, from `espefuse summary`: nothing security-relevant burnt yet.
pub fn check_blank(summary: &str) -> Result<(), String> {
    if Chip::from_summary(summary).is_none() {
        return Err("neither an ESP32-C5 nor an ESP32-H2 (espefuse summary)".into());
    }
    let field = |name: &str| summary_field(summary, name);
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

/// What `prepare` burns, irreversibly, in this order.
pub fn burn_list(chip: Chip) -> String {
    let mut t = String::from("Burnt irreversibly, in this order:\n");
    if chip == Chip::C5 {
        t += "  - now, by espefuse: SEC_DPA_LEVEL=3, XTS_DPA_CLK_ENABLE, ECC_FORCE_CONST_TIME (side-channel\n    protection; write-protected by the first boot)\n";
    }
    t += "  - the key stage: the device key (KEY0, ECDSA P-256, read-protected), generated on the chip\n";
    t += "  - the first boot of the release image: SECURE_BOOT_EN, DIS_DIRECT_BOOT; KEY1 = digest of this\n    host's signing key, KEY2 = digest of the backup key, the other digest slot(s) revoked (no\n    further key can ever be added); a new flash encryption key (KEY3, read-protected),\n    SPI_BOOT_CRYPT_CNT=0b111 and its write protection, DIS_DOWNLOAD_MANUAL_ENCRYPT (no plaintext\n    flashing); DIS_PAD_JTAG, DIS_USB_JTAG, SOFT_DIS_JTAG (no JTAG, ever); DIS_DOWNLOAD_MODE (no\n    esptool/espefuse on this chip, ever; updates over panicor only); RD_DIS write-protected\n";
    if chip == Chip::C5 {
        t += "  - also at the first boot: XTS pseudo rounds HIGH, the side-channel group write-protected,\n    the recovery bootloader sector (0x3F0000); at the next boot bootloader anti-rollback\n";
    }
    t += "From then on the dongle only takes images signed with this host's key or the backup key.";
    t
}

/// The file `prepare` writes the device key's public key to (hex, uncompressed SEC1): the
/// ESP32-H2 cannot read it back after the release flash erased NVS (`enroll --ik-public`).
pub fn ik_public_file(work: &Path, serial: &str) -> PathBuf {
    work.join(format!("{serial}.ik_public"))
}

pub struct Prepare<'a> {
    pub dir: &'a Path,
    pub port: &'a Path,
    pub images: &'a Path,
    pub backup: &'a Path,
    /// Where the signed copies are written (default: `dir`/prepared).
    pub work: PathBuf,
}

/// Sign the image set with the host key (bootloader also with the backup key), check the
/// chip (type, revision, blank), ask for the typed word `burn`, burn the C5's side-channel
/// eFuses, run the key stage (`genkey` burns the device key), flash the release set, wait for
/// the first boot and print the security report. `info` reads INFO.
pub fn prepare(
    p: &Prepare,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    info: &mut dyn FnMut() -> Result<panicor_proto::prov::Info, String>,
    genkey: &mut dyn FnMut() -> Result<Vec<u8>, String>,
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
    let keystage = manifest(&p.images.join(KEY_STAGE))?;
    let app = files.iter().find(|(_, f)| f.ends_with("panicor.bin")).expect("checked").1.clone();
    let img = fs::read(&app).map_err(|e| format!("{}: {e}", app.display()))?;
    let ii = image_info(&img)?;
    if ii.project != "panicor" {
        return Err(format!("{} is {:?}, not panicor", app.display(), ii.project));
    }
    let boot = files.iter().find(|(_, f)| f.ends_with("bootloader.bin")).expect("checked").1.clone();
    let target = image_target(&fs::read(&boot).map_err(|e| format!("{}: {e}", boot.display()))?)?;
    let ks_boot = keystage.iter().find(|(_, f)| f.ends_with("bootloader.bin")).expect("checked").1.clone();
    let ks_target = image_target(&fs::read(&ks_boot).map_err(|e| format!("{}: {e}", ks_boot.display()))?)?;
    if ks_target.chip != target.chip {
        return Err(format!("the key stage is for the {}, the release set for the {}", ks_target.chip.name(), target.chip.name()));
    }
    check_layout(&files, target.chip)?;
    check_layout(&keystage, target.chip)?;
    w(out, &format!(
        "image set {}: panicor {} (secure version {}) for the {} v{}.{} or newer",
        p.images.display(),
        ii.version,
        ii.secure_version,
        target.chip.name(),
        target.min_rev / 100,
        target.min_rev % 100
    ))?;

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
    // espefuse leaves the chip in the ROM: whenever prepare stops from here on before flashing,
    // start it into its app again (best effort)
    let restart = || {
        let _ = run(&esptool, &["--port", &port, "--after", "hard-reset", "run"]);
    };
    let stop = |e: String| {
        restart();
        e
    };
    check_target(&summary, &target).map_err(stop)?;
    check_blank(&summary).map_err(stop)?;
    let chip = target.chip;
    let rev = chip_revision(&summary).unwrap_or(0);
    w(out, &format!("chip: {} v{}.{}, blank (read-only eFuse summary)", chip.name(), rev / 100, rev % 100))?;
    w(out, &burn_list(chip))?;
    write!(out, "Type 'burn' to go on: ").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    let mut a = String::new();
    input.read_line(&mut a).map_err(|e| e.to_string())?;
    if a.trim() != "burn" {
        return Err(stop("stopped, nothing flashed or burnt".into()));
    }

    // side-channel eFuses (C5), before anything else runs on the chip
    if !chip.pre_burn().is_empty() {
        let mut args: Vec<&str> = vec!["--port", &port, "--chip", chip.esptool(), "--do-not-confirm", "burn-efuse"];
        for (n, v) in chip.pre_burn() {
            args.extend([*n, *v]);
        }
        run(&espefuse, &args)?;
        let after = run(&espefuse, &["--port", &port, "summary"])?;
        for (n, v) in chip.pre_burn() {
            let got = summary_field(&after, n).unwrap_or_default();
            let ok = got == *v || (*v == "1" && got == "True");
            if !ok {
                return Err(format!("{n} reads {got:?} after burning {v}: stopped before the device key"));
            }
        }
        w(out, &format!("burnt: {}", chip.pre_burn().iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(", ")))?;
    }

    // key stage: the plain image burns the device key on GENKEY
    let write = |set: &[(u32, PathBuf)]| -> Result<(), String> {
        run(&esptool, &["--chip", chip.esptool(), "--port", &port, "erase-flash"])?;
        let mut args: Vec<String> =
            ["--chip", chip.esptool(), "--port", &port, "--after", "hard-reset", "write-flash"].iter().map(|s| s.to_string()).collect();
        for (off, f) in set {
            args.push(format!("{off:#x}"));
            args.push(f.display().to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&esptool, &refs).map(drop)
    };
    let wait_info = |info: &mut dyn FnMut() -> Result<panicor_proto::prov::Info, String>, what: &str| {
        let end = Instant::now() + Duration::from_secs(90);
        loop {
            std::thread::sleep(Duration::from_secs(2));
            match info() {
                Ok(i) => return Ok(i),
                Err(e) if Instant::now() > end => return Err(format!("no answer after {what}: {e}")),
                Err(_) => continue,
            }
        }
    };
    write(&keystage)?;
    w(out, "key stage flashed; burning the device key")?;
    let ks_info = wait_info(info, "flashing the key stage")?;
    let pubkey = genkey()?;
    let serial: String = ks_info.serial.iter().map(|b| format!("{b:02x}")).collect();
    let hex: String = pubkey.iter().map(|b| format!("{b:02x}")).collect();
    let ikf = ik_public_file(&p.work, &serial);
    let _ = fs::remove_file(&ikf);
    write_new(&ikf, &format!("{hex}\n"), 0o644)?;
    w(out, &format!("device key burnt (KEY0); public key in {}", ikf.display()))?;

    write(&flash)?;
    w(out, "release set flashed; first boot running (encrypts the flash in place and burns the eFuses; do not unplug)")?;
    let i = wait_info(info, "the first boot")?;
    w(out, &describe_security(&i.security))?;
    let gaps = i.security.release_gaps();
    if !gaps.is_empty() {
        return Err(format!("the dongle is NOT in the release state: {}", gaps.join("; ")));
    }
    match chip {
        Chip::C5 => w(out, "prepared: release state. Next: enrol it (panicor-provision enroll).")?,
        Chip::H2 => w(out, &format!("prepared: release state. Next: enrol it (panicor-provision enroll; it finds the public key in {}, or pass --ik-public {hex}).", ikf.display()))?,
    }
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
        assert_eq!(check_blank(&blank.replace("ESP32-H2", "ESP32-C5")), Ok(()));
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
        let m = manifest(&d).unwrap();
        assert!(check_layout(&m, Chip::H2).unwrap_err().contains("0x0"));
        assert!(check_layout(&m, Chip::C5).unwrap_err().contains("0x2000"));
        fs::write(d.join(MANIFEST), "0x2000 bootloader.bin\n0x10000 partition-table.bin\n0x20000 panicor.bin\n").unwrap();
        assert_eq!(check_layout(&manifest(&d).unwrap(), Chip::C5), Ok(()));
        fs::remove_dir_all(&d).unwrap();
    }

    fn header(id: u16, min: u16, max: u16) -> Vec<u8> {
        let mut h = vec![0u8; 32];
        h[0] = 0xE9;
        h[12..14].copy_from_slice(&id.to_le_bytes());
        h[15..17].copy_from_slice(&min.to_le_bytes());
        h[17..19].copy_from_slice(&max.to_le_bytes());
        h
    }

    #[test]
    fn image_and_chip_revision() {
        let c5_release = image_target(&header(0x17, 102, 199)).unwrap();
        assert_eq!(c5_release, ImageTarget { chip: Chip::C5, min_rev: 102, max_rev: 199 });
        assert_eq!(image_target(&header(0x10, 0, 199)).unwrap().chip, Chip::H2);
        assert!(image_target(&header(0x0d, 0, 199)).is_err()); // ESP32-C6
        assert!(image_target(&[0u8; 32]).is_err());

        let summary = |chip: &str, major: u8, minor: u8| {
            format!(
                "Detecting chip type... {chip}\nWAFER_VERSION_MINOR (BLOCK1)   Minor chip version = {minor} R/W (0x{minor:x})\n\
WAFER_VERSION_MAJOR (BLOCK1)   Major chip version = {major} R/W (0b{major:02b})\n"
            )
        };
        // the devkit (v1.0) cannot run the release image (v1.2+): refused before anything burns
        let devkit = summary("ESP32-C5", 1, 0);
        assert_eq!(chip_revision(&devkit), Some(100));
        assert!(check_target(&devkit, &c5_release).unwrap_err().contains("v1.0"));
        assert_eq!(check_target(&summary("ESP32-C5", 1, 2), &c5_release), Ok(()));
        assert_eq!(check_target(&summary("ESP32-C5", 1, 3), &c5_release), Ok(()));
        assert!(check_target(&summary("ESP32-C5", 2, 0), &c5_release).is_err()); // above max
        assert!(check_target(&summary("ESP32-H2", 1, 2), &c5_release).unwrap_err().contains("ESP32-H2"));
        let h2 = image_target(&header(0x10, 0, 199)).unwrap();
        assert_eq!(check_target(&summary("ESP32-H2", 0, 1), &h2), Ok(()));
    }

    #[test]
    fn burn_lists() {
        let c5 = burn_list(Chip::C5);
        assert!(c5.contains("SEC_DPA_LEVEL=3") && c5.contains("XTS_DPA_CLK_ENABLE") && c5.contains("recovery bootloader"));
        let h2 = burn_list(Chip::H2);
        assert!(!h2.contains("SEC_DPA_LEVEL") && h2.contains("device key (KEY0"));
        // the device key before the first secure boot in both
        for l in [&c5, &h2] {
            assert!(l.find("key stage").unwrap() < l.find("first boot of the release image").unwrap());
        }
    }
}
