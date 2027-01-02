//! `panicorctl setup --answers FILE` (docs/control-concept.md §7): the wizard's steps without
//! questions, for test machines, VM tests and fleets. The answers are TOML:
//!
//! ```toml
//! # top-level keys come before the first [section]
//! level = "standard"          # control's level (UI only)
//! profile = "server"          # laptop / desktop / server; default: detected
//! recommendations = true      # write the recommendation of every wizard decision not given
//! enable = true               # systemctl enable --now panicord
//! protect = false             # true: dry_run = false, protect for real
//! confirm_irreversible = false
//!
//! [identity]                  # created only if there is none
//! ca = true                   # false: no CA, the dongle is trusted by its pin alone
//! ca_name = "fortress"        # default: the hostname
//! role = "release"            # or "dev" (development boards)
//!
//! [enroll]                    # only if no dongle is enrolled yet
//! port = "/dev/ttyACM0"       # default: /dev/panicor or the only dongle plugged in
//! burn_ecdsa_key = false      # IRREVERSIBLE: also needs confirm_irreversible = true
//! udev_rule = true            # install the printed rule (/dev/panicor); false keeps your own
//!
//! [settings]                  # panicor.toml values by their names
//! "system.watchdog" = "/dev/watchdog0"
//! "detection.gyro_mrad_s" = 200
//!
//! [hardening]
//! init_on_free = true         # kernel command line (a reboot applies it)
//! ```
//!
//! The same checks as the wizard: every value through the daemon's parser, a value that
//! protects less than recommended is reported as a WARNING (it was asked for explicitly),
//! irreversible steps only with `confirm_irreversible = true`.

use std::fs;
use std::io::Write;

use toml::Value;

use super::edit;
use super::facts::{self, Env};
use super::settings::{self, Setting};
use super::steps::{self, State};
use super::wizard;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A TOML value as the text a person would type for it.
fn as_input(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::String(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string).ok_or("a list of names")).collect::<Result<Vec<_>, _>>()?.join(", "),
        other => return Err(format!("unsupported value {other:?}")),
    })
}

fn get_bool(t: &toml::Table, k: &str) -> Result<bool, String> {
    match t.get(k) {
        None => Ok(false),
        Some(Value::Boolean(b)) => Ok(*b),
        Some(_) => Err(format!("{k}: true or false")),
    }
}

fn get_str<'a>(t: &'a toml::Table, k: &str) -> Result<Option<&'a str>, String> {
    match t.get(k) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{k}: a string")),
    }
}

const KNOWN: [&str; 11] =
    ["level", "profile", "recommendations", "identity", "enroll", "settings", "hardening", "enable", "protect", "confirm_irreversible", "comment"];

/// The keys of the sections; [settings] holds names of panicor.toml, checked where they are read.
const KNOWN_IN: [(&str, &[&str]); 3] =
    [("identity", &["ca", "ca_name", "role"]), ("enroll", &["port", "burn_ecdsa_key", "udev_rule"]), ("hardening", &["init_on_free"])];

/// No key may be ignored silently: in TOML, a `protect = true` after a [section] belongs to that
/// section, and the machine would stay in dry run.
fn check_keys(a: &toml::Table) -> Result<(), String> {
    if let Some(k) = a.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(format!("answers: unknown key {k:?}"));
    }
    for (section, known) in KNOWN_IN {
        let Some(v) = a.get(section) else { continue };
        let t = v.as_table().ok_or_else(|| format!("answers: [{section}] must be a section"))?;
        if let Some(k) = t.keys().find(|k| !known.contains(&k.as_str())) {
            let hint = if KNOWN.contains(&k.as_str()) { " (top-level keys come before the first [section])" } else { "" };
            return Err(format!("answers: unknown key {k:?} in [{section}]{hint}"));
        }
    }
    Ok(())
}

pub fn run(env: &Env, answers: &str, out: &mut dyn Write) -> Result<(), String> {
    let a: toml::Table = answers.parse().map_err(|e| format!("answers: {e}"))?;
    check_keys(&a)?;
    let irreversible_ok = get_bool(&a, "confirm_irreversible")?;
    let say = |out: &mut dyn Write, s: String| {
        let _ = writeln!(out, "{s}");
    };
    let prefs = env.path(super::prefs::PATH);

    // 2–3: level and profile (UI preferences)
    if let Some(l) = get_str(&a, "level")? {
        if !matches!(l, "standard" | "expert") {
            return Err("level: standard or expert".into());
        }
        super::prefs::set(&prefs, "level", l)?;
    }
    if let Some(p) = get_str(&a, "profile")? {
        super::machine::Chassis::parse(p).ok_or("profile: laptop, desktop or server")?;
        super::prefs::set(&prefs, "profile", p)?;
    }

    // 4: identity
    let f = facts::gather(env);
    let have_identity = f.sections.iter().flat_map(|s| &s.items).any(|i| i.key == "pki" && i.level == facts::Level::Ok);
    let id = a.get("identity").and_then(Value::as_table).cloned().unwrap_or_default();
    if have_identity {
        say(out, "identity: present, kept".into());
    } else {
        let mut args = vec!["init".to_string(), "--dir".into(), env.path("/etc/panicor").display().to_string()];
        if id.get("ca").and_then(Value::as_bool) == Some(false) {
            args.push("--no-ca".into());
        } else {
            if let Some(n) = get_str(&id, "ca_name")? {
                args.extend(["--ca-name".into(), n.to_string()]);
            }
            if let Some(r) = get_str(&id, "role")? {
                args.extend(["--role".into(), r.to_string()]);
            }
        }
        panicor_provision::cli::run(&args, &mut &b""[..], out)?;
    }

    // 5: the dongle
    let f = facts::gather(env);
    let st = steps::build(&f, env);
    let enrolled = st.iter().any(|s| s.key == "enroll" && s.state == State::Done);
    let en = a.get("enroll").and_then(Value::as_table).cloned().unwrap_or_default();
    if enrolled {
        say(out, "dongle: enrolled, kept".into());
    } else {
        let mut args = vec!["enroll".to_string(), "--dir".into(), env.path("/etc/panicor").display().to_string(), "--record-dir".into(), env.path("/var/lib/panicor").display().to_string()];
        if let Some(p) = get_str(&en, "port")? {
            args.extend(["--port".into(), p.to_string()]);
        }
        if get_bool(&en, "burn_ecdsa_key")? {
            if !irreversible_ok {
                return Err("enroll.burn_ecdsa_key burns an eFuse block (irreversible): also set confirm_irreversible = true".into());
            }
            args.push("--burn-ecdsa-key".into());
        }
        let mut text = Vec::new();
        let r = panicor_provision::cli::run(&args, &mut &b""[..], &mut text);
        out.write_all(&text).map_err(err)?;
        r?;
        let udev = match en.get("udev_rule") {
            None => true,
            Some(Value::Boolean(b)) => *b,
            Some(_) => return Err("enroll.udev_rule: true or false".into()),
        };
        if !udev {
            say(out, "udev rule: kept as it is (enroll.udev_rule = false)".into());
        } else if let Some(c) = steps::udev_rule_change(env, &String::from_utf8_lossy(&text)) {
            c.apply()?;
            steps::udev_reload(env);
            say(out, format!("udev rule: {}", c.path.display()));
        }
    }

    // the values: recommendations for the wizard's decisions, then the explicit ones
    if !env.config.exists() {
        edit::write_atomic(&env.config, steps::MINIMAL_CONFIG, 0o600)?;
        say(out, format!("created {}", env.config.display()));
    }
    let f = facts::gather(env);
    let mut values: Vec<(&'static Setting, String)> = Vec::new();
    if get_bool(&a, "recommendations")? {
        for n in wizard::ALL.iter().flat_map(|w| w.decides()).chain(wizard::THRESHOLDS.iter()) {
            if let Some(s) = settings::find(n) {
                values.push((s, s.recommendation(&f.machine).value));
            }
        }
    }
    if let Some(t) = a.get("settings") {
        let t = t.as_table().ok_or("settings: a table of name = value")?;
        for (k, v) in t {
            let s = settings::find(k).ok_or_else(|| format!("settings: unknown setting {k:?}"))?;
            let v = as_input(v).map_err(|e| format!("settings.{k}: {e}"))?;
            let rec = s.recommendation(&f.machine).value;
            if s.weakens(&rec, &v) {
                say(out, format!("WARNING: {k} = {v} protects less than the recommended {rec}. {}", s.protects));
            }
            values.retain(|(x, _)| x.name() != s.name());
            values.push((s, v));
        }
    }
    let protect = get_bool(&a, "protect")?;
    if let Some(d) = settings::find("dry_run") {
        values.retain(|(x, _)| x.name() != "dry_run");
        values.push((d, (!protect).to_string()));
    }
    let before = fs::read_to_string(&env.config).map_err(|e| format!("{}: {e}", env.config.display()))?;
    let mut after = before.clone();
    for (s, v) in &values {
        let lit = s.literal(v).map_err(|e| format!("{}: {e}", s.name()))?;
        after = edit::set_toml(&after, s.section, s.key, lit.as_deref()).0;
    }
    panicord::config::Config::parse(&after).map_err(|e| format!("not accepted by panicord: {e}"))?;
    if after != before {
        edit::write_atomic(&env.config, &after, 0o600)?;
        say(out, format!("{}: {} value(s) written", env.config.display(), values.len()));
    }
    if protect {
        say(out, "WARNING: dry_run = false: panicor protects for real (a trigger wipes the disk keys and powers off)".into());
    }

    // 9: kernel hardening
    if let Some(h) = a.get("hardening").and_then(Value::as_table) {
        if get_bool(h, "init_on_free")? {
            match edit::kernel_param_change(&f.boot, "init_on_free=1")? {
                Some(c) => {
                    c.apply()?;
                    if let Some(cmd) = edit::regenerate(&f.boot, &env.root) {
                        if env.live {
                            let _ = std::process::Command::new(cmd[0]).args(&cmd[1..]).status();
                        }
                    }
                    say(out, "init_on_free=1 on the kernel command line (a reboot applies it)".into());
                }
                None => say(out, "init_on_free=1: configured already".into()),
            }
        }
    }

    // 11: the service
    if get_bool(&a, "enable")? {
        if env.live {
            let st = std::process::Command::new("systemctl").args(["enable", "--now", "panicord"]).status().map_err(err)?;
            if !st.success() {
                return Err(format!("systemctl enable --now panicord: {st}"));
            }
        }
        say(out, "panicord enabled and started".into());
    }
    let f = facts::gather(env);
    let st = steps::build(&f, env);
    say(out, format!("setup: {} of {} wizard steps open", wizard::open_count(&f, env, &st), wizard::ALL.len()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::facts::tests::fake;

    #[test]
    fn answers_create_the_identity_and_write_the_values() {
        let (root, env) = fake("setup");
        fs::write(&env.config, steps::MINIMAL_CONFIG).unwrap();
        let answers = r#"
            level = "expert"
            profile = "server"
            recommendations = true
            [identity]
            ca_name = "fleet"
            role = "dev"
            [settings]
            "system.watchdog" = "/dev/watchdog0"
            "detection.gyro_mrad_s" = 300
            "trigger.dm_crypt" = ["cryptroot"]
        "#;
        let mut out = Vec::new();
        run(&env, answers, &mut out).unwrap();
        let o = String::from_utf8(out).unwrap();
        assert!(root.join("etc/panicor/host.key").exists(), "{o}");
        assert!(o.contains("dongle: enrolled, kept"), "{o}");
        let cfg = fs::read_to_string(&env.config).unwrap();
        for l in ["on_hotplug = true", "topology = \"refuse\"", "watchdog = \"/dev/watchdog0\"", "gyro_mrad_s = 300", "dm_crypt = [\"cryptroot\"]", "dry_run = true"] {
            assert!(cfg.contains(l), "{l}\n{cfg}");
        }
        assert!(o.contains("WARNING: detection.gyro_mrad_s = 300") && o.contains("WARNING: trigger.dm_crypt"), "{o}");
        assert_eq!(super::super::prefs::get(&env, "profile").as_deref(), Some("server"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn irreversible_steps_and_unknown_keys_are_refused() {
        let (root, env) = fake("setup-refuse");
        let mut out = Vec::new();
        assert!(run(&env, "colour = 1", &mut out).unwrap_err().contains("unknown key"));
        let e = run(&env, "[hardening]\ninit_on_free = true\nprotect = true", &mut out).unwrap_err();
        assert!(e.contains("\"protect\" in [hardening]") && e.contains("before the first [section]"), "{e}");
        assert!(run(&env, "[identity]\nroll = \"dev\"", &mut out).unwrap_err().contains("\"roll\" in [identity]"));
        assert!(run(&env, "[settings]\n\"detection.nonsense\" = 1", &mut out).unwrap_err().contains("unknown setting"));
        assert!(run(&env, "[settings]\n\"trigger.power_off_ms\" = 0", &mut out).unwrap_err().contains("power_off_ms"));
        // no record: enrolment would run, and the burn needs the confirmation first
        for e in fs::read_dir(root.join("var/lib/panicor")).unwrap() {
            fs::remove_file(e.unwrap().path()).unwrap();
        }
        let e = run(&env, "[identity]\nrole = \"dev\"\n[enroll]\nport = \"/nonexistent\"\nburn_ecdsa_key = true", &mut out).unwrap_err();
        assert!(e.contains("confirm_irreversible"), "{e}");
        fs::remove_dir_all(&root).unwrap();
    }
}
