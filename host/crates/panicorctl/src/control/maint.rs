//! Maintenance (docs/control-concept.md §6–§7): move panicor and its dongle to another machine
//! (kit export / import, replacing host/hwtest/make-kit.sh and install-kit.sh), and remove
//! panicor (the identity and the device records stay).
//!
//! The kit is one tar (0600): the host identity WITHOUT ca.key and the signing keys, the device
//! records, panicor.toml (dry run, the standard paths) and the udev rule, with SHA256SUMS. It
//! holds host.key, the private key the dongle trusts: it travels over a trusted channel and is
//! deleted after the import.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::edit;
use super::facts::{Env, Facts};
use super::steps::Io;

/// Identity files a kit carries (never ca.key, never the signing keys).
const IDENTITY: [&str; 5] = ["host.crt", "host.key", "ca.crt", "ca.name", "ca.role"];
const UDEV_RULE: &str = "/etc/udev/rules.d/99-panicor.rules";

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn sha256_hex(data: &[u8]) -> String {
    panicor_proto::to_hex(ring::digest::digest(&ring::digest::SHA256, data).as_ref())
}

/// The kit's files: (path inside the kit, content, mode).
pub fn kit_files(env: &Env, f: &Facts) -> Result<Vec<(String, Vec<u8>, u32)>, String> {
    let c = f.config.as_ref().ok_or("no valid panicor.toml")?;
    let id_dir = c.pki.host_key.parent().map(Path::to_path_buf).unwrap_or_else(|| "/etc/panicor".into());
    let mut v = Vec::new();
    for name in IDENTITY {
        let p = env.path(&id_dir.join(name).display().to_string());
        match fs::read(&p) {
            Ok(b) => v.push((format!("etc/panicor/{name}"), b, if name == "host.key" { 0o600 } else { 0o644 })),
            Err(_) if matches!(name, "ca.crt" | "ca.name" | "ca.role") => {}
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    let rec_dir = env.path(&c.system.record_dir.display().to_string());
    let mut recs: Vec<PathBuf> = fs::read_dir(&rec_dir)
        .map_err(|e| format!("{}: {e}", rec_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "rec" || x == "log"))
        .collect();
    recs.sort();
    if !recs.iter().any(|p| p.extension().is_some_and(|x| x == "rec")) {
        return Err(format!("no device record in {}", rec_dir.display()));
    }
    for p in recs {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        v.push((format!("var/lib/panicor/{name}"), fs::read(&p).map_err(err)?, 0o600));
    }
    // the settings, with this machine's paths left out (the standard locations apply there)
    // and in dry run: the new machine is checked before it protects
    let mut t = f.config_text.clone().unwrap_or_default();
    for (sec, key) in [("", "device"), ("pki", "host_cert"), ("pki", "host_key"), ("pki", "ca_cert"), ("system", "record_dir"), ("system", "state_dir")] {
        t = edit::set_toml(&t, sec, key, None).0;
    }
    t = edit::set_toml(&t, "", "dry_run", Some("true")).0;
    panicord::config::Config::parse(&t).map_err(|e| format!("the kit's panicor.toml: {e}"))?;
    v.push(("etc/panicor/panicor.toml".into(), t.into_bytes(), 0o600));
    if let Ok(r) = fs::read(env.path(UDEV_RULE)) {
        v.push((UDEV_RULE.trim_start_matches('/').into(), r, 0o644));
    }
    let sums: String = v.iter().map(|(p, b, _)| format!("{}  {p}\n", sha256_hex(b))).collect();
    v.push(("SHA256SUMS".into(), sums.into_bytes(), 0o644));
    Ok(v)
}

/// A private working directory on tmpfs (the kit holds host.key).
fn workdir(env: &Env, what: &str) -> Result<PathBuf, String> {
    let d = env.path(&format!("/run/panicor-{what}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(err)?;
    Ok(d)
}

pub fn export(env: &Env, f: &Facts, io: &mut Io) -> Result<String, String> {
    let files = kit_files(env, f)?;
    let c = f.config.as_ref().ok_or("no valid panicor.toml")?;
    let short = env.identity(c).map(|i| panicor_link::ids::short_id(&i)).unwrap_or_else(|_| "dongles".into());
    writeln!(io.out, "The kit holds:").ok();
    for (p, b, _) in &files {
        writeln!(io.out, "  {p} ({} bytes)", b.len()).ok();
    }
    writeln!(io.out, "Not in it: ca.key and the firmware signing keys (they stay here).").ok();
    writeln!(io.out, "WARNING: it contains host.key, the key the dongle trusts. Move it over a trusted channel and delete it after the import.").ok();
    let default = format!("/root/panicor-kit-{short}.tar");
    let out = io.ask(&format!("Write the kit to [{default}]: ")).map_err(err)?;
    let out = PathBuf::from(if out.is_empty() { default } else { out });
    if !out.is_absolute() {
        return Err("an absolute path".into());
    }
    let out = env.path(&out.display().to_string());
    if out.exists() && !io.yes(&format!("{} exists. Replace it?", out.display())).map_err(err)? {
        return Ok("not written".into());
    }
    let w = workdir(env, "kit")?;
    let r = (|| {
        for (p, b, mode) in &files {
            let dst = w.join(p);
            fs::create_dir_all(dst.parent().unwrap()).map_err(err)?;
            fs::write(&dst, b).map_err(err)?;
            fs::set_permissions(&dst, std::os::unix::fs::PermissionsExt::from_mode(*mode)).map_err(err)?;
        }
        let names: Vec<&str> = files.iter().map(|(p, _, _)| p.as_str()).collect();
        let tmp = out.with_extension("tar.part");
        let st = Command::new("tar").arg("-C").arg(&w).arg("-cf").arg(&tmp).arg("--owner=0").arg("--group=0").args(&names).status().map_err(|e| format!("tar: {e}"))?;
        if !st.success() {
            return Err(format!("tar exited with {st}"));
        }
        fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600)).map_err(err)?;
        fs::rename(&tmp, &out).map_err(err)
    })();
    let _ = fs::remove_dir_all(&w);
    r?;
    writeln!(io.out, "kit written: {} (0600)", out.display()).ok();
    if io.yes("Retire the dongle here (park this machine's device records, so it no longer arms the dongle; the other machine becomes its only host)?").map_err(err)? {
        let rec_dir = env.path(&c.system.record_dir.display().to_string());
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let names: Vec<&str> =
            files.iter().filter(|(p, _, _)| p.starts_with("var/lib/panicor/")).map(|(p, _, _)| p.trim_start_matches("var/lib/panicor/")).collect();
        // a new directory, never a planted link under its name (C48, scan F8)
        let park = panicor_link::fsutil::park(&rec_dir, &format!("moved-{secs}"), &names).map_err(err)?;
        writeln!(io.out, "records parked in {}", park.display()).ok();
    }
    Ok(format!("kit {}: copy it to the other machine, run panicorctl there (Maintenance → Import), then delete it", out.display()))
}

/// The names a kit may contain: anything else (or a link) makes the import refuse it.
fn allowed(name: &str) -> bool {
    let name = name.trim_start_matches("./");
    if name.split('/').any(|c| c == ".." || c.is_empty()) && !name.ends_with('/') {
        return false;
    }
    let plain = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    match name {
        "SHA256SUMS" | "etc/" | "etc/panicor/" | "var/" | "var/lib/" | "var/lib/panicor/" | "etc/udev/" | "etc/udev/rules.d/" => true,
        "etc/udev/rules.d/99-panicor.rules" | "etc/panicor/panicor.toml" => true,
        n => {
            n.strip_prefix("etc/panicor/").is_some_and(|f| IDENTITY.contains(&f))
                || n.strip_prefix("var/lib/panicor/").is_some_and(|f| plain(f) && (f.ends_with(".rec") || f.ends_with(".log")))
        }
    }
}

/// Check the kit's member list (`tar -tvf`): only the allowed names, only plain files and
/// directories.
pub fn check_listing(verbose: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for l in verbose.lines().filter(|l| !l.trim().is_empty()) {
        let kind = l.chars().next().unwrap_or('?');
        let name = l.split_whitespace().nth(5).ok_or_else(|| format!("unreadable member: {l}"))?;
        if !matches!(kind, '-' | 'd') {
            return Err(format!("{name}: not a plain file (links are refused)"));
        }
        if !allowed(name) {
            return Err(format!("{name}: not something a panicor kit holds"));
        }
        if kind == '-' {
            names.push(name.trim_start_matches("./").to_string());
        }
    }
    if !names.iter().any(|n| n == "SHA256SUMS") || !names.iter().any(|n| n == "etc/panicor/host.key") {
        return Err("not a panicor kit (SHA256SUMS or host.key missing)".into());
    }
    Ok(names)
}

pub fn import(env: &Env, io: &mut Io) -> Result<String, String> {
    let kit = io.ask("The kit (tar from Maintenance → Export on the other machine): ").map_err(err)?;
    if kit.is_empty() {
        return Ok("nothing imported".into());
    }
    let kit = env.path(&kit);
    let list = Command::new("tar").arg("-tvf").arg(&kit).output().map_err(|e| format!("tar: {e}"))?;
    if !list.status.success() {
        return Err(format!("{}: not readable as tar", kit.display()));
    }
    let names = check_listing(&String::from_utf8_lossy(&list.stdout))?;
    let w = workdir(env, "import")?;
    let r = import_from(env, io, &kit, &w, &names);
    let _ = fs::remove_dir_all(&w);
    r
}

fn import_from(env: &Env, io: &mut Io, kit: &Path, w: &Path, names: &[String]) -> Result<String, String> {
    let st = Command::new("tar").arg("-C").arg(w).arg("--no-same-owner").arg("--no-same-permissions").arg("-xf").arg(kit).status().map_err(|e| format!("tar: {e}"))?;
    if !st.success() {
        return Err(format!("tar exited with {st}"));
    }
    // checksums
    let sums = fs::read_to_string(w.join("SHA256SUMS")).map_err(err)?;
    for n in names.iter().filter(|n| *n != "SHA256SUMS") {
        let want = sums.lines().find_map(|l| l.split_once("  ").filter(|(_, p)| p == n).map(|(h, _)| h.to_string())).ok_or_else(|| format!("{n}: not in SHA256SUMS"))?;
        if sha256_hex(&fs::read(w.join(n)).map_err(err)?) != want {
            return Err(format!("{n}: checksum does not match (kit damaged)"));
        }
    }
    // the plan: what goes where, what is kept
    let mut plan: Vec<(PathBuf, PathBuf, u32)> = Vec::new();
    for n in names.iter().filter(|n| *n != "SHA256SUMS") {
        let dst = env.path(&format!("/{n}"));
        let mode = if n.ends_with("host.key") || n.starts_with("var/") || n.ends_with("panicor.toml") { 0o600 } else { 0o644 };
        if n == "etc/panicor/panicor.toml" && dst.exists() {
            plan.push((w.join(n), dst.with_extension("toml.kit"), mode));
            continue;
        }
        if dst.exists() && fs::read(&dst).ok() != fs::read(w.join(n)).ok() && (n.ends_with("host.key") || n.ends_with(".rec")) {
            writeln!(io.out, "{} exists and differs (another identity or another state of this dongle).", dst.display()).ok();
            if io.ask("Type replace to overwrite it, Enter to stop: ").map_err(err)? != "replace" {
                return Ok("nothing imported".into());
            }
        }
        plan.push((w.join(n), dst, mode));
    }
    writeln!(io.out, "The import writes:").ok();
    for (_, dst, mode) in &plan {
        writeln!(io.out, "  {} ({mode:o})", dst.display()).ok();
    }
    if !io.yes("Import?").map_err(err)? {
        return Ok("nothing imported".into());
    }
    for (src, dst, mode) in &plan {
        let parent = dst.parent().unwrap();
        fs::create_dir_all(parent).map_err(err)?;
        if parent.ends_with("etc/panicor") || parent.ends_with("var/lib/panicor") {
            fs::set_permissions(parent, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(err)?;
        }
        edit::write_atomic(dst, &String::from_utf8_lossy(&fs::read(src).map_err(err)?), *mode)?;
        fs::set_permissions(dst, std::os::unix::fs::PermissionsExt::from_mode(*mode)).map_err(err)?;
    }
    if env.live && names.iter().any(|n| n.ends_with("99-panicor.rules")) {
        let _ = Command::new("udevadm").args(["control", "--reload"]).status();
        let _ = Command::new("udevadm").args(["trigger", "--subsystem-match=tty", "--action=add"]).status();
    }
    let kept = plan.iter().any(|(_, d, _)| d.extension().is_some_and(|x| x == "kit"));
    Ok(format!(
        "imported{}; delete the kit file now (it holds host.key). Next: the wizard checks this machine (dry run first)",
        if kept { " (the existing panicor.toml is kept; the kit's is panicor.toml.kit)" } else { "" }
    ))
}

/// The package manager command that removes panicor, if one is found.
pub fn remove_command(env: &Env) -> Option<Vec<&'static str>> {
    if env.path("/usr/bin/pacman").exists() {
        Some(vec!["pacman", "-R", "--noconfirm", "panicor"])
    } else if env.path("/usr/bin/dpkg").exists() {
        Some(vec!["dpkg", "-r", "panicor"])
    } else {
        None
    }
}

pub fn remove(env: &Env, io: &mut Io) -> Result<String, String> {
    let cmd = remove_command(env).ok_or("neither pacman nor dpkg found: remove the files by hand (README.md)")?;
    writeln!(
        io.out,
        "Removes the panicor package: panicord disarms cleanly and stops, systemd gets Ctrl-Alt-Del, suspend and \
         the power button back.\nKept: the host identity in /etc/panicor and the device records in /var/lib/panicor \
         (a reinstall arms again with them; delete them by hand if they should go).\n$ {}",
        cmd.join(" ")
    )
    .ok();
    if io.ask("Type remove to remove panicor: ").map_err(err)? != "remove" {
        return Ok("not removed".into());
    }
    let st = Command::new(cmd[0]).args(&cmd[1..]).status().map_err(|e| format!("{}: {e}", cmd[0]))?;
    if st.success() { Ok("panicor removed (identity and records kept)".into()) } else { Err(format!("{} exited with {st}", cmd[0])) }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::facts::{gather, tests::fake};

    #[test]
    fn kit_members_are_checked() {
        let ok = "drwx------ root/root 0 2026-12-01 10:00 etc/\n\
                  -rw------- root/root 10 2026-12-01 10:00 etc/panicor/host.key\n\
                  -rw-r--r-- root/root 10 2026-12-01 10:00 etc/panicor/host.crt\n\
                  -rw------- root/root 10 2026-12-01 10:00 var/lib/panicor/0011223344556677.rec\n\
                  -rw-r--r-- root/root 10 2026-12-01 10:00 SHA256SUMS\n";
        assert_eq!(check_listing(ok).unwrap().len(), 4);
        for bad in [
            "-rw-r--r-- root/root 10 2026-12-01 10:00 etc/panicor/ca.key\n",
            "-rw-r--r-- root/root 10 2026-12-01 10:00 etc/passwd\n",
            "-rw-r--r-- root/root 10 2026-12-01 10:00 var/lib/panicor/../../../etc/shadow.rec\n",
            "lrwxrwxrwx root/root 0 2026-12-01 10:00 etc/panicor/host.crt -> /etc/shadow\n",
        ] {
            assert!(check_listing(&format!("{ok}{bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_kit_moves_identity_records_and_settings() {
        let (a_root, a) = fake("kit-from");
        for f in ["host.crt", "host.key", "ca.crt", "ca.key"] {
            fs::write(a_root.join("etc/panicor").join(f), format!("{f}-content")).unwrap();
        }
        let cfg = fs::read_to_string(&a.config).unwrap().replace("dry_run = true", "dry_run = false");
        fs::write(&a.config, cfg).unwrap();
        let fa = gather(&a);
        let files = kit_files(&a, &fa).unwrap();
        let names: Vec<&str> = files.iter().map(|(p, _, _)| p.as_str()).collect();
        assert!(names.contains(&"etc/panicor/host.key") && !names.iter().any(|n| n.ends_with("ca.key")), "{names:?}");
        assert!(names.iter().any(|n| n.starts_with("var/lib/panicor/") && n.ends_with(".rec")));
        let toml = String::from_utf8(files.iter().find(|(p, _, _)| p.ends_with("panicor.toml")).unwrap().1.clone()).unwrap();
        assert!(toml.lines().any(|l| l == "dry_run = true") && !toml.lines().any(|l| l.starts_with("host_key")), "{toml}");
        // export to a file, import on another machine
        let mut out = Vec::new();
        let mut input: &[u8] = b"/kit.tar\nn\n";
        export(&a, &fa, &mut Io { input: &mut input, out: &mut out, lines: None }).unwrap();
        let kit = a_root.join("kit.tar");
        assert!(kit.exists(), "{}", String::from_utf8_lossy(&out));
        assert_eq!(fs::metadata(&kit).unwrap().permissions().mode() & 0o777, 0o600);
        let (b_root, b) = fake("kit-to");
        fs::remove_file(&b.config).unwrap();
        for e in fs::read_dir(b_root.join("var/lib/panicor")).unwrap() {
            fs::remove_file(e.unwrap().path()).unwrap();
        }
        fs::copy(&kit, b_root.join("kit.tar")).unwrap();
        let mut out = Vec::new();
        let mut input: &[u8] = b"/kit.tar\ny\n";
        let r = import(&b, &mut Io { input: &mut input, out: &mut out, lines: None });
        assert!(r.is_ok(), "{r:?} {}", String::from_utf8_lossy(&out));
        assert_eq!(fs::read_to_string(b_root.join("etc/panicor/host.key")).unwrap(), "host.key-content");
        assert!(!b_root.join("etc/panicor/ca.key").exists());
        assert!(fs::read_to_string(&b.config).unwrap().contains("dry_run = true"));
        assert_eq!(fs::metadata(b_root.join("etc/panicor/host.key")).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(b.identity(&gather(&b).config.unwrap()).is_ok(), "the imported record is the only one");
        fs::remove_dir_all(&a_root).unwrap();
        fs::remove_dir_all(&b_root).unwrap();
    }

    use std::os::unix::fs::PermissionsExt;
}
