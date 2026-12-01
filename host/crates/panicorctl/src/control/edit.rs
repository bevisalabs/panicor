//! File changes made by `panicorctl control` (PLAN.md C25): one line at a time, shown as it is
//! and as it will read, written atomically (temporary file, fsync, rename, fsync of the
//! directory, mode kept) and only if the file did not change since it was read. Comments and
//! the layout of the file stay untouched.

use std::fs;
use std::path::{Path, PathBuf};

/// A planned change of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// The file as read (None: it does not exist yet).
    pub before: Option<String>,
    pub after: String,
    /// The changed line, before and after (None: added / removed).
    pub old_line: Option<String>,
    pub new_line: Option<String>,
}

impl Change {
    pub fn describe(&self) -> String {
        let mut s = format!("{}:\n", self.path.display());
        if let Some(o) = &self.old_line {
            s += &format!("  - {o}\n");
        }
        if let Some(n) = &self.new_line {
            s += &format!("  + {n}\n");
        }
        s
    }

    /// Write it, unless the file changed since it was read.
    pub fn apply(&self) -> Result<(), String> {
        let now = fs::read_to_string(&self.path).ok();
        if now != self.before {
            return Err(format!("{} changed meanwhile: look again", self.path.display()));
        }
        write_atomic(&self.path, &self.after, 0o644)
    }
}

/// Atomic, link-safe, owner-keeping write (`panicor_link::fsutil::write_atomic`): `control`
/// runs as root and the configuration may live in a user's directory. An existing file keeps
/// its mode; a new one gets `new_mode`.
pub fn write_atomic(path: &Path, text: &str, new_mode: u32) -> Result<(), String> {
    panicor_link::fsutil::write_atomic(path, text.as_bytes(), new_mode).map_err(|e| format!("{}: {e}", path.display()))
}

fn header(line: &str) -> Option<&str> {
    let t = line.trim();
    (t.starts_with('[') && t.ends_with(']') && !t.starts_with("[[")).then(|| t[1..t.len() - 1].trim())
}

fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with('#') {
        return None;
    }
    let (k, _) = t.split_once('=')?;
    Some(k.trim())
}

/// Set `key` in `[section]` ("" = top level) to the TOML literal `value`, or comment it out
/// (`None`). Keeps an inline comment after the value. Returns the new text and the line
/// before/after.
pub fn set_toml(text: &str, section: &str, key: &str, value: Option<&str>) -> (String, Option<String>, Option<String>) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut cur = "";
    let mut start = if section.is_empty() { Some(0) } else { None };
    let mut end = lines.len();
    let mut hit = None;
    for (i, l) in lines.iter().enumerate() {
        if let Some(h) = header(l) {
            if start.is_some() && cur == section {
                end = i;
                break;
            }
            cur = h;
            if h == section {
                start = Some(i + 1);
            }
            continue;
        }
        if cur == section && key_of(l) == Some(key) {
            hit = Some(i);
        }
    }
    let new_line = value.map(|v| format!("{key} = {v}"));
    let mut out: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    let old_line;
    match (hit, &new_line) {
        (Some(i), Some(n)) => {
            let l = lines[i];
            let comment = l.split_once('#').filter(|(v, _)| v.matches('"').count() % 2 == 0).map(|(_, c)| c.trim_end());
            let indent: String = l.chars().take_while(|c| c.is_whitespace()).collect();
            old_line = Some(l.trim_end().to_string());
            out[i] = match comment {
                Some(c) => format!("{indent}{n}  #{c}\n"),
                None => format!("{indent}{n}\n"),
            };
        }
        (Some(i), None) => {
            old_line = Some(lines[i].trim_end().to_string());
            out[i] = format!("# {}", lines[i].trim_start());
        }
        (None, Some(n)) => {
            old_line = None;
            match start {
                Some(s) => {
                    // after the last key of the section, or right after its header
                    let at = (s..end).rev().find(|&i| key_of(lines[i]).is_some()).map(|i| i + 1).unwrap_or(s);
                    out.insert(at, format!("{n}\n"));
                }
                None => {
                    if !text.ends_with('\n') && !text.is_empty() {
                        out.push("\n".into());
                    }
                    out.push(format!("\n[{section}]\n{n}\n"));
                }
            }
        }
        (None, None) => old_line = None,
    }
    (out.concat(), old_line, new_line)
}

/// A planned panicor.toml change, validated with the daemon's own parser.
pub fn config_change(path: &Path, section: &str, key: &str, value: Option<&str>) -> Result<Change, String> {
    let before = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (after, old_line, new_line) = set_toml(&before, section, key, value);
    panicord::config::Config::parse(&after).map_err(|e| format!("not accepted by panicord: {e}"))?;
    Ok(Change { path: path.to_path_buf(), before: Some(before), after, old_line, new_line })
}

/// How this machine's kernel command line is configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot {
    /// /etc/kernel/cmdline (UKI / systemd-boot; regenerate with mkinitcpio -P or kernel-install).
    KernelCmdline(PathBuf),
    /// GRUB_CMDLINE_LINUX_DEFAULT in /etc/default/grub (regenerate with update-grub).
    Grub(PathBuf),
    Unknown,
}

pub fn boot(root: &Path) -> Boot {
    let k = root.join("etc/kernel/cmdline");
    if k.exists() {
        return Boot::KernelCmdline(k);
    }
    let g = root.join("etc/default/grub");
    if g.exists() {
        return Boot::Grub(g);
    }
    Boot::Unknown
}

/// Add `param` (e.g. "init_on_free=1") to the configured kernel command line.
pub fn kernel_param_change(boot: &Boot, param: &str) -> Result<Option<Change>, String> {
    type LineEdit = fn(&str, &str) -> Option<(String, String, String)>;
    let (path, edit): (&PathBuf, LineEdit) = match boot {
        Boot::KernelCmdline(p) => (p, |text, param| {
            let first = text.lines().next().unwrap_or("");
            if first.split_whitespace().any(|w| w == param) {
                return None;
            }
            let new = format!("{} {param}", first.trim_end()).trim().to_string();
            Some((text.replacen(first, &new, 1).trim_end().to_string() + "\n", first.to_string(), new))
        }),
        Boot::Grub(p) => (p, |text, param| {
            let line = text.lines().find(|l| l.trim_start().starts_with("GRUB_CMDLINE_LINUX_DEFAULT="))?;
            let (k, v) = line.split_once('=')?;
            let inner = v.trim().trim_matches('"');
            if inner.split_whitespace().any(|w| w == param) {
                return None;
            }
            let new = format!("{k}=\"{}\"", format!("{inner} {param}").trim());
            Some((text.replacen(line, &new, 1), line.to_string(), new))
        }),
        Boot::Unknown => return Err("unknown boot setup: add it to the kernel command line by hand".into()),
    };
    let before = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(edit(&before, param).map(|(after, o, n)| Change {
        path: path.clone(),
        before: Some(before),
        after,
        old_line: Some(o),
        new_line: Some(n),
    }))
}

/// The command that makes a kernel command line change take effect at the next boot.
pub fn regenerate(boot: &Boot, root: &Path) -> Option<Vec<&'static str>> {
    match boot {
        Boot::KernelCmdline(_) if root.join("etc/mkinitcpio.conf").exists() => Some(vec!["mkinitcpio", "-P"]),
        Boot::KernelCmdline(_) => Some(vec!["kernel-install", "add-all"]),
        Boot::Grub(_) if root.join("usr/sbin/update-grub").exists() => Some(vec!["update-grub"]),
        Boot::Grub(_) => Some(vec!["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]),
        Boot::Unknown => None,
    }
}

pub const SYSCTL_FILE: &str = "etc/sysctl.d/99-panicor.conf";

/// `kernel.sysrq = value` in panicor's sysctl drop-in.
pub fn sysrq_change(root: &Path, value: u32) -> Change {
    let path = root.join(SYSCTL_FILE);
    let before = fs::read_to_string(&path).ok();
    let line = format!("kernel.sysrq = {value}");
    let text = before.clone().unwrap_or_else(|| {
        "# panicor: magic SysRq keys on the keyboard (docs/hardening.md, kernel.sysrq table)\n".into()
    });
    let (after, old_line) = match text.lines().find(|l| l.trim_start().starts_with("kernel.sysrq")) {
        Some(l) => (text.replacen(l, &line, 1), Some(l.to_string())),
        None => (format!("{}{line}\n", if text.ends_with('\n') { text.clone() } else { format!("{text}\n") }), None),
    };
    Change { path, before, after, old_line, new_line: Some(line) }
}

pub const LOGIND_FILE: &str = "etc/systemd/logind.conf.d/50-panicor.conf";

/// Closing the lid respects block inhibitors (panicord's suspend block): logind's default
/// LidSwitchIgnoreInhibited=yes suspends anyway (PLAN.md C34 #2).
pub fn lid_change(root: &Path) -> Change {
    let path = root.join(LOGIND_FILE);
    let before = fs::read_to_string(&path).ok();
    let line = "LidSwitchIgnoreInhibited=no".to_string();
    let text = before.clone().unwrap_or_else(|| "# panicor: a lid close respects panicord's suspend block while armed\n[Login]\n".into());
    let (after, old_line) = match text.lines().find(|l| l.trim_start().starts_with("LidSwitchIgnoreInhibited")) {
        Some(l) => (text.replacen(l, &line, 1), Some(l.to_string())),
        None => (format!("{}{line}\n", if text.ends_with('\n') { text.clone() } else { format!("{text}\n") }), None),
    };
    Change { path, before, after, old_line, new_line: Some(line) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lid_drop_in_is_created_and_then_kept() {
        let root = std::env::temp_dir().join(format!("panicord-lid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let c = lid_change(&root);
        assert!(c.before.is_none() && c.after.contains("[Login]\nLidSwitchIgnoreInhibited=no\n"), "{}", c.after);
        fs::create_dir_all(c.path.parent().unwrap()).unwrap();
        fs::write(&c.path, "[Login]\nLidSwitchIgnoreInhibited=yes\n").unwrap();
        let c = lid_change(&root);
        assert_eq!(c.after, "[Login]\nLidSwitchIgnoreInhibited=no\n");
        assert_eq!(c.old_line.as_deref(), Some("LidSwitchIgnoreInhibited=yes"));
    }

    const T: &str = "device = \"/dev/panicor\"\ndry_run = true\n\n[link]\n# gap\ntimeout_ms = 300   # frames\nhandshake_timeout_ms = 5000\n\n[trigger]\nmode = \"protect\"\n";

    #[test]
    fn replaces_in_the_right_section_and_keeps_the_comment() {
        let (t, o, n) = set_toml(T, "link", "timeout_ms", Some("500"));
        assert_eq!(o.as_deref(), Some("timeout_ms = 300   # frames"));
        assert_eq!(n.as_deref(), Some("timeout_ms = 500"));
        assert!(t.contains("timeout_ms = 500  # frames\n") && t.contains("# gap\n"), "{t}");
        assert_eq!(t.lines().count(), T.lines().count());
        let (t, _, _) = set_toml(T, "", "dry_run", Some("false"));
        assert!(t.starts_with("device = \"/dev/panicor\"\ndry_run = false\n"));
    }

    #[test]
    fn adds_missing_keys_and_sections_and_comments_out() {
        let (t, o, _) = set_toml(T, "trigger", "power_off_ms", Some("900"));
        assert!(o.is_none());
        assert!(t.contains("mode = \"protect\"\npower_off_ms = 900\n"), "{t}");
        let (t, _, _) = set_toml(T, "system", "watchdog", Some("\"/dev/watchdog0\""));
        assert!(t.ends_with("\n[system]\nwatchdog = \"/dev/watchdog0\"\n"), "{t}");
        let (t, o, n) = set_toml(T, "link", "handshake_timeout_ms", None);
        assert!(t.contains("# handshake_timeout_ms = 5000\n") && o.is_some() && n.is_none());
    }

    #[test]
    fn kernel_params_for_grub_and_uki() {
        let d = std::env::temp_dir().join(format!("panicor-edit-{}", std::process::id()));
        fs::create_dir_all(d.join("etc/default")).unwrap();
        fs::write(d.join("etc/default/grub"), "GRUB_TIMEOUT=3\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet console=ttyS0\"\n").unwrap();
        let b = boot(&d);
        let c = kernel_param_change(&b, "init_on_free=1").unwrap().unwrap();
        assert_eq!(c.new_line.as_deref(), Some("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet console=ttyS0 init_on_free=1\""));
        c.apply().unwrap();
        assert!(kernel_param_change(&b, "init_on_free=1").unwrap().is_none(), "already there");
        fs::create_dir_all(d.join("etc/kernel")).unwrap();
        fs::write(d.join("etc/kernel/cmdline"), "root=/dev/mapper/root rw\n").unwrap();
        let c = kernel_param_change(&boot(&d), "init_on_free=1").unwrap().unwrap();
        assert_eq!(c.after, "root=/dev/mapper/root rw init_on_free=1\n");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sysrq_drop_in_and_stale_check() {
        let d = std::env::temp_dir().join(format!("panicor-sysrq-{}", std::process::id()));
        fs::create_dir_all(d.join("etc/sysctl.d")).unwrap();
        let c = sysrq_change(&d, 16);
        assert!(c.before.is_none() && c.after.ends_with("kernel.sysrq = 16\n"));
        c.apply().unwrap();
        let c2 = sysrq_change(&d, 0);
        assert_eq!(c2.old_line.as_deref(), Some("kernel.sysrq = 16"));
        fs::write(d.join(SYSCTL_FILE), "changed by someone\n").unwrap();
        assert!(c2.apply().unwrap_err().contains("changed meanwhile"));
        fs::remove_dir_all(&d).unwrap();
    }
}
