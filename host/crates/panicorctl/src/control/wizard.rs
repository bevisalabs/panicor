//! The setup wizard (docs/control-concept.md §4): twelve steps in order, each with an
//! explanation, the detected facts and the recommended choice preselected.
//!
//! Its progress is read from the system each time, never from a state file: a step is done
//! when what it decides is in place (the identity exists, the dongle is enrolled, its values
//! are written explicitly in panicor.toml, the service is enabled, …). Accepting a
//! recommendation writes it; skipping leaves the default in effect and the step open, so the
//! wizard resumes there next time and the Overview lists it.


use super::facts::{self, Env, Facts, Level as FactLevel};
use super::machine::Chassis;
use super::settings::{self, Level, Setting};
use super::steps::{self, Io, State, Step};

/// The steps in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Id {
    Check,
    Level,
    Profile,
    Identity,
    Dongle,
    UsbPath,
    Detection,
    Trigger,
    Hardening,
    Policies,
    DryRun,
    Protect,
}

pub const ALL: [Id; 12] = [
    Id::Check,
    Id::Level,
    Id::Profile,
    Id::Identity,
    Id::Dongle,
    Id::UsbPath,
    Id::Detection,
    Id::Trigger,
    Id::Hardening,
    Id::Policies,
    Id::DryRun,
    Id::Protect,
];

impl Id {
    pub fn title(self) -> &'static str {
        match self {
            Id::Check => "System check",
            Id::Level => "Level: Standard or Expert",
            Id::Profile => "Machine profile",
            Id::Identity => "Host identity",
            Id::Dongle => "The dongle",
            Id::UsbPath => "Placement and USB path",
            Id::Detection => "Detection: measure and tune",
            Id::Trigger => "Trigger",
            Id::Hardening => "Physical access and hardening",
            Id::Policies => "Policies",
            Id::DryRun => "Dry run",
            Id::Protect => "Protect for real",
        }
    }

    fn intro(self) -> &'static str {
        match self {
            Id::Check => "What this machine offers and what needs attention. Red items name the step that fixes them.",
            Id::Level => "Standard shows what an owner decides. Expert also shows every timing, path and key, and the risky dongle operations (prepare, bootloader). The level changes what is shown, never the defaults; x switches it later.",
            Id::Profile => "Laptop, desktop or server: the recommendations of the later steps follow it (lid, hotplug, USB path).",
            Id::Identity => "This host's key and certificate, and the project CA that vouches for the dongles. The CA key (ca.key) is the root of trust: move it off this machine once the dongles are enrolled.",
            Id::Dongle => "The dongle is enrolled to this host: it gets its identity certificate and pins this host. A dongle that creates its key in an eFuse block burns it: irreversible.",
            Id::UsbPath => "Put the dongle where it will stay: directly in a port of the machine, no hub, no extender. Its USB path is pinned at the first arming; a later change shows an extender or relay put in between.",
            Id::Detection => "At the machine's final place: rest at least a minute (measures the environment), then the disturbances that must not trigger, then movements that must. panicor proposes thresholds with a margin.",
            Id::Trigger => "What a trigger wipes and how fast the power goes.",
            Id::Hardening => "While armed the power button and Ctrl-Alt-Del trigger (a coordinated power-off is `panicorctl poweroff`). Below: suspend, the watchdog and the kernel settings that keep the keys from staying in RAM.",
            Id::Policies => "Rules that trade convenience for protection.",
            Id::DryRun => "panicord starts at boot and arms, but a trigger only logs. Use the machine normally for a while (at least 5 minutes): carry it, close the lid, type. The Overview shows what would have triggered.",
            Id::Protect => "From now on a trigger wipes the disk keys and powers the machine off. Recommended only after at least 5 minutes of dry run without a false trigger.",
        }
    }

    /// The panicor.toml values the step decides.
    pub fn decides(self) -> &'static [&'static str] {
        match self {
            Id::UsbPath => &["link.topology"],
            Id::Detection => &["detection.frozen_ms"],
            Id::Trigger => &["trigger.dm_crypt", "trigger.drop_cache", "trigger.power_off_ms", "trigger.mode", "trigger.sync_ms", "trigger.retry_ms", "trigger.rescan_ms"],
            Id::Hardening => &["system.inhibit_suspend", "system.watchdog", "system.watchdog_timeout_s", "system.mlock"],
            Id::Policies => &["trigger.on_hotplug", "system.red_mode", "detection.switch_loop", "system.shutdown_cap_s", "link.max_lag_ms"],
            _ => &[],
        }
    }
}

/// Thresholds the tuning (or "keep the defaults") writes.
pub const THRESHOLDS: [&str; 5] = ["detection.gyro_mrad_s", "detection.accel_mm_s2", "detection.tilt_mdeg", "detection.orientation_mdeg", "detection.mag_delta_cut"];

/// The keys present in panicor.toml (`section.key`).
fn explicit(f: &Facts) -> Vec<String> {
    let Some(t) = f.config_text.as_deref().and_then(|t| t.parse::<toml::Table>().ok()) else { return vec![] };
    let mut v = Vec::new();
    for (k, val) in &t {
        match val.as_table() {
            Some(sub) => v.extend(sub.keys().map(|s| format!("{k}.{s}"))),
            None => v.push(k.clone()),
        }
    }
    v
}

fn find_step<'a>(st: &'a [Step], key: &str) -> Option<&'a Step> {
    st.iter().find(|s| s.key == key)
}

fn item_ok(f: &Facts, key: &str) -> bool {
    f.sections.iter().flat_map(|s| &s.items).any(|i| i.key == key && i.level == FactLevel::Ok)
}

/// Whether a step is done (see the module comment).
pub fn done(id: Id, f: &Facts, env: &Env, st: &[Step]) -> bool {
    let ex = explicit(f);
    // a decision step is done when its Standard values are written (paths left unset are a
    // decision too: they have no value to write)
    let decided = |id: Id| {
        id.decides().iter().filter_map(|n| settings::find(n)).filter(|s| s.level == Level::Standard && !matches!(s.kind, settings::Kind::OptPath | settings::Kind::OptHex64)).all(|s| ex.contains(&s.name()))
    };
    let step_state = |k: &str| find_step(st, k).map(|s| s.state.clone());
    match id {
        Id::Check => super::prefs::get(env, "level").is_some(),
        Id::Level => super::prefs::get(env, "level").is_some(),
        Id::Profile => super::prefs::get(env, "profile").is_some(),
        Id::Identity => item_ok(f, "pki"),
        Id::Dongle => step_state("enroll") == Some(State::Done),
        Id::UsbPath => decided(id),
        Id::Detection => THRESHOLDS.iter().all(|n| ex.contains(&n.to_string())),
        Id::Trigger => decided(id),
        Id::Hardening => {
            decided(id) && ["init_on_free", "lid_switch"].iter().all(|k| !matches!(step_state(k), Some(State::Open)))
        }
        Id::Policies => decided(id),
        Id::DryRun => step_state("enable") == Some(State::Done),
        Id::Protect => f.config.as_ref().is_some_and(|c| !c.dry_run),
    }
}

/// Setup complete (docs/control-concept.md §2): identity, an enrolled dongle, a valid
/// panicor.toml, the service enabled. Without it `panicorctl` opens the wizard.
pub fn complete(f: &Facts, env: &Env, st: &[Step]) -> bool {
    // disarmed on purpose is not an unfinished setup: armed at the next boot, or (disarmed
    // permanently) already past the dry run. The Overview then offers to arm.
    let set_up = done(Id::DryRun, f, env, st) || done(Id::Protect, f, env, st);
    f.config.is_some() && set_up && [Id::Identity, Id::Dongle].iter().all(|&i| done(i, f, env, st))
}

/// How many steps are still open.
pub fn open_count(f: &Facts, env: &Env, st: &[Step]) -> usize {
    ALL.iter().filter(|&&i| !done(i, f, env, st)).count()
}

/// The same with a fresh look at the system.
fn status(env: &Env) -> (Facts, Vec<Step>) {
    let f = facts::gather(env);
    let st = steps::build(&f, env);
    (f, st)
}

enum Nav {
    Next,
    Back,
    Quit,
}

fn err(e: std::io::Error) -> String {
    e.to_string()
}

/// Run the wizard from the first open step (or `from`).
pub fn run(env: &Env, io: &mut Io, from: Option<Id>) -> Result<String, String> {
    let (f, st) = status(env);
    let mut i = match from {
        Some(id) => ALL.iter().position(|&x| x == id).unwrap_or(0),
        None => ALL.iter().position(|&id| !done(id, &f, env, &st)).unwrap_or(0),
    };
    writeln!(io.out, "\npanicor setup: {} steps; Enter accepts the recommendation, s skips (the default stays, the step stays open), b goes back, q leaves.", ALL.len()).ok();
    while i < ALL.len() {
        let (f, st) = status(env);
        let id = ALL[i];
        let d = done(id, &f, env, &st);
        writeln!(io.out, "\n── {}/{} {}{} ──\n{}", i + 1, ALL.len(), id.title(), if d { " (done)" } else { "" }, id.intro()).ok();
        let nav = step(id, env, &f, io, d)?;
        match nav {
            Nav::Next => i += 1,
            Nav::Back => i = i.saturating_sub(1),
            Nav::Quit => break,
        }
    }
    let (f, st) = status(env);
    let open = open_count(&f, env, &st);
    Ok(if open == 0 { "setup complete".into() } else { format!("{open} setup step(s) still open (the Overview lists them; `panicorctl` resumes the wizard)") })
}

/// Ask how to go on: None = do it (Enter), or skip / back / quit.
fn choose(io: &mut Io, what: &str) -> Result<Option<Nav>, String> {
    loop {
        match io.ask(&format!("{what} [Enter] · s skip · b back · q quit: ")).map_err(err)?.as_str() {
            "" | "y" | "yes" => return Ok(None),
            "s" => return Ok(Some(Nav::Next)),
            "b" => return Ok(Some(Nav::Back)),
            "q" => return Ok(Some(Nav::Quit)),
            other => writeln!(io.out, "{other:?}: Enter, s, b or q").ok(),
        };
    }
}

/// Run one existing control step by key, reporting its outcome.
fn run_step(env: &Env, f: &Facts, io: &mut Io, key: &str) -> Result<(), String> {
    let st = steps::build(f, env);
    let Some(s) = find_step(&st, key) else { return Err(format!("step {key} is not available here")) };
    if let State::Blocked(why) = &s.state {
        writeln!(io.out, "{}: not possible yet ({why})", s.title).ok();
        return Ok(());
    }
    match steps::run(s, env, f, io) {
        Ok(m) => writeln!(io.out, "{}: {}", s.title, if m.is_empty() { "done" } else { &m }).ok(),
        Err(e) => writeln!(io.out, "{}: FAILED: {e}", s.title).ok(),
    };
    Ok(())
}

fn step(id: Id, env: &Env, f: &Facts, io: &mut Io, done: bool) -> Result<Nav, String> {
    let expert = super::ui::expert_level(env);
    match id {
        Id::Check => {
            let mut any = false;
            for s in &f.sections {
                for it in s.items.iter().filter(|i| matches!(i.level, FactLevel::Bad | FactLevel::Warn)) {
                    any = true;
                    let m = if it.level == FactLevel::Bad { "!!" } else { " !" };
                    let value = if it.value.is_empty() { String::new() } else { format!(" {}", it.value) };
                    let detail = if it.detail.is_empty() { String::new() } else { format!(" — {}", it.detail) };
                    writeln!(io.out, "  {m} {}:{value}{detail}", it.label).ok();
                }
            }
            if !any {
                writeln!(io.out, "  nothing needs attention").ok();
            }
            Ok(choose(io, "Continue")?.unwrap_or(Nav::Next))
        }
        Id::Level => {
            let cur = if expert { "expert" } else { "standard" };
            let v = loop {
                match io.ask(&format!("standard or expert [{cur}] (b back, q quit): ")).map_err(err)?.as_str() {
                    "" => break cur,
                    "s" | "standard" => break "standard",
                    "e" | "expert" => break "expert",
                    "b" => return Ok(Nav::Back),
                    "q" => return Ok(Nav::Quit),
                    other => writeln!(io.out, "{other:?}: standard or expert").ok(),
                };
            };
            super::prefs::set(&env.path(super::prefs::PATH), "level", v)?;
            Ok(Nav::Next)
        }
        Id::Profile => {
            let m = &f.machine;
            writeln!(io.out, "Detected: {}", m.describe()).ok();
            let v = loop {
                match io.ask(&format!("laptop, desktop or server [{}] (b back, q quit): ", m.chassis.as_str())).map_err(err)?.as_str() {
                    "" => break m.chassis,
                    "b" => return Ok(Nav::Back),
                    "q" => return Ok(Nav::Quit),
                    other => match Chassis::parse(other) {
                        Some(c) => break c,
                        None => writeln!(io.out, "{other:?}: laptop, desktop or server").ok(),
                    },
                };
            };
            // an undetectable machine is treated as a desktop until the owner says otherwise
            let v = if v == Chassis::Unknown { Chassis::Desktop } else { v };
            super::prefs::set(&env.path(super::prefs::PATH), "profile", v.as_str())?;
            Ok(Nav::Next)
        }
        Id::Identity | Id::Dongle => {
            if done {
                return Ok(choose(io, "Done already; continue")?.unwrap_or(Nav::Next));
            }
            if let Some(n) = choose(io, if id == Id::Identity { "Create it" } else { "Enrol it" })? {
                return Ok(n);
            }
            if id == Id::Dongle && expert && io.yes("Prepare a blank dongle first (flash and lock down, irreversible)?").map_err(err)? {
                run_step(env, f, io, "prepare")?;
            }
            run_step(env, f, io, if id == Id::Identity { "init" } else { "enroll" })?;
            Ok(Nav::Next)
        }
        Id::UsbPath => {
            if let Some(s) = find_step(&steps::build(f, env), "usb_link") {
                writeln!(io.out, "{}", s.explain).ok();
            }
            decide(id, env, f, io, expert)
        }
        Id::Detection => {
            let a = io.ask("[Enter] tune now · d keep the default thresholds · s skip · b back · q quit: ").map_err(err)?;
            match a.as_str() {
                "s" => Ok(Nav::Next),
                "b" => Ok(Nav::Back),
                "q" => Ok(Nav::Quit),
                "d" => {
                    let names: Vec<&str> = THRESHOLDS.to_vec();
                    write_values(env, io, &names.iter().filter_map(|n| settings::find(n)).map(|s| (s, s.default_value())).collect::<Vec<_>>())?;
                    Ok(Nav::Next)
                }
                _ => {
                    run_step(env, f, io, "tune")?;
                    decide(id, env, &facts::gather(env), io, expert)
                }
            }
        }
        Id::Trigger => {
            if expert && io.yes("Measure how long emptying the page cache takes on this machine first (a few seconds)?").map_err(err)? {
                run_step(env, f, io, "calibrate")?;
            }
            decide(id, env, &facts::gather(env), io, expert)
        }
        Id::Hardening => {
            let nav = decide(id, env, f, io, expert)?;
            if !matches!(nav, Nav::Next) {
                return Ok(nav);
            }
            let f = facts::gather(env);
            let st = steps::build(&f, env);
            for key in ["lid_switch", "init_on_free"] {
                let Some(s) = find_step(&st, key) else { continue };
                if s.state != State::Open || (key == "lid_switch" && f.machine.chassis != Chassis::Laptop) {
                    continue;
                }
                writeln!(io.out, "\n{}\n{}", s.title, s.explain).ok();
                if io.yes("Recommended. Do it?").map_err(err)? {
                    run_step(env, &f, io, key)?;
                }
            }
            Ok(Nav::Next)
        }
        Id::Policies => decide(id, env, f, io, expert),
        Id::DryRun => {
            if done {
                return Ok(choose(io, "panicor arms at every boot already; continue")?.unwrap_or(Nav::Next));
            }
            if let Some(n) = choose(io, "Arm in dry run (alarms are only logged)")? {
                return Ok(n);
            }
            if f.config.as_ref().is_some_and(|c| !c.dry_run) {
                writeln!(io.out, "panicor.toml says dry_run = false: it protects for real from the start").ok();
            } else if let Some(s) = settings::find("dry_run") {
                write_values(env, io, &[(s, "true".into())])?;
            }
            run_step(env, f, io, "enable")?;
            Ok(Nav::Next)
        }
        Id::Protect => {
            if done {
                writeln!(io.out, "panicor protects for real.").ok();
                return Ok(Nav::Next);
            }
            writeln!(io.out, "{}", summary(f)).ok();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            match super::events::dry_run_status(&super::events::read(env, 3000), now) {
                Some((secs, 0)) if secs >= 300 => writeln!(io.out, "Dry run: {} min without a would-be trigger. Recommended now.", secs / 60).ok(),
                Some((secs, 0)) => writeln!(io.out, "Dry run: only {} min so far; at least 5 minutes of normal use are recommended first.", secs / 60).ok(),
                Some((secs, n)) => writeln!(io.out, "WARNING: the dry run ({} min) had {n} would-be trigger(s) (Events): tune the detection first, or the machine powers off in normal use.", secs / 60).ok(),
                None => writeln!(io.out, "No dry run is running: start one first (step 11) and use the machine normally for at least 5 minutes.").ok(),
            };
            if let Some(n) = choose(io, "Protect for real")? {
                return Ok(n);
            }
            run_step(env, f, io, "arm_for_real")?;
            let f = facts::gather(env);
            if f.config.as_ref().is_some_and(|c| !c.dry_run) {
                // disarmed meanwhile (a would-be trigger ends the dry run): arm instead
                let armed = f.header.daemon != facts::DISARMED;
                let at_boot = self::done(Id::DryRun, &f, env, &steps::build(&f, env));
                run_step(env, &f, io, if armed { "restart" } else if at_boot { "arm" } else { "enable" })?;
            }
            Ok(Nav::Next)
        }
    }
}

/// What powers the machine off once it protects for real.
fn summary(f: &Facts) -> String {
    let Some(c) = &f.config else { return String::new() };
    let mut s = String::from("Once armed, the machine powers off (disk keys wiped first) on:\n");
    s += "  - movement beyond the thresholds, the dongle unplugged or silent, a wrong answer from it\n";
    s += "  - the power button, Ctrl-Alt-Del, a suspend, an unannounced shutdown\n";
    if c.trigger.on_hotplug {
        s += "  - any new USB, Thunderbolt or PCI device\n";
    }
    if c.detection.switch_loop {
        s += "  - the switch loop opening\n";
    }
    if c.system.red_mode {
        s += "  - any failed arming, also a boot without the dongle (red mode)\n";
    }
    s += "A coordinated reboot or power-off: panicorctl reboot / poweroff (root).";
    s
}

/// Show each value of the step as a card and ask for it (Enter = the recommendation).
fn decide(id: Id, env: &Env, f: &Facts, io: &mut Io, expert: bool) -> Result<Nav, String> {
    let Some(c) = &f.config else {
        writeln!(io.out, "no valid panicor.toml yet: enrol the dongle first").ok();
        return Ok(Nav::Next);
    };
    let shown: Vec<&'static Setting> =
        id.decides().iter().filter_map(|n| settings::find(n)).filter(|s| expert || s.level == Level::Standard).collect();
    if shown.is_empty() {
        return Ok(choose(io, "Continue")?.unwrap_or(Nav::Next));
    }
    let mut chosen: Vec<(&'static Setting, String)> = Vec::new();
    for s in shown {
        let rec = s.recommendation(&f.machine);
        writeln!(io.out, "\n{} ({}) — now: {}\n{}", s.title, s.name(), (s.get)(c), s.card_text(c, &f.machine)).ok();
        loop {
            let a = io.ask(&format!("value [{}] · d default · s skip the rest · b back · q quit: ", rec.value)).map_err(err)?;
            let v = match a.as_str() {
                "" => rec.value.clone(),
                "d" => s.default_value(),
                "s" => return finish(env, io, &chosen, Nav::Next),
                "b" => return Ok(Nav::Back),
                "q" => return finish(env, io, &chosen, Nav::Quit),
                other => other.to_string(),
            };
            if let Err(e) = s.literal(&v) {
                writeln!(io.out, "{e}").ok();
                continue;
            }
            if s.weakens(&rec.value, &v) {
                writeln!(io.out, "WARNING: {v} protects less than the recommended {}. {}", rec.value, s.protects).ok();
                if io.ask("Type yes to keep it: ").map_err(err)? != "yes" {
                    continue;
                }
            }
            chosen.push((s, v));
            break;
        }
    }
    finish(env, io, &chosen, Nav::Next)
}

fn finish(env: &Env, io: &mut Io, chosen: &[(&'static Setting, String)], nav: Nav) -> Result<Nav, String> {
    if !chosen.is_empty() {
        write_values(env, io, chosen)?;
    }
    Ok(nav)
}

/// Write several values to panicor.toml in one change (shown, validated with the daemon's
/// parser, confirmed once).
pub fn write_values(env: &Env, io: &mut Io, values: &[(&'static Setting, String)]) -> Result<bool, String> {
    let before = std::fs::read_to_string(&env.config).map_err(|e| format!("{}: {e}", env.config.display()))?;
    let mut after = before.clone();
    let mut lines = Vec::new();
    for (s, v) in values {
        let lit = s.literal(v)?;
        after = super::edit::set_toml(&after, s.section, s.key, lit.as_deref()).0;
        lines.push(match &lit {
            Some(l) => format!("{} = {l}", s.name()),
            None => format!("{}: not set (default)", s.name()),
        });
    }
    if after == before {
        writeln!(io.out, "panicor.toml: unchanged").ok();
        return Ok(false);
    }
    panicord::config::Config::parse(&after).map_err(|e| format!("not accepted by panicord: {e}"))?;
    let change = super::edit::Change { path: env.config.clone(), before: Some(before), after, old_line: None, new_line: Some(lines.join("\n  + ")) };
    io.apply(&change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::facts::tests::fake;
    use std::fs;

    fn io_run(env: &Env, input: &str, from: Option<Id>) -> (Result<String, String>, String) {
        let mut out = Vec::new();
        let mut inp = input.as_bytes();
        let r = run(env, &mut Io { input: &mut inp, out: &mut out, lines: None }, from);
        (r, String::from_utf8(out).unwrap())
    }

    /// A machine that was disarmed on purpose opens the Overview with its Arm step, not the wizard.
    #[test]
    fn a_disarmed_machine_is_set_up() {
        let (root, env) = fake("disarmed");
        let mut f = facts::gather(&env);
        for i in f.sections.iter_mut().flat_map(|s| &mut s.items).filter(|i| i.key == "pki") {
            i.level = FactLevel::Ok;
        }
        let set = |f: &mut Facts, enabled: &str, dry_run: bool| {
            f.config.as_mut().unwrap().dry_run = dry_run;
            let sv = f.sections.iter_mut().find(|s| s.name == "Service").unwrap();
            sv.items.retain(|i| i.key != "enabled");
            sv.items.push(facts::Item { key: "enabled".into(), label: "".into(), level: FactLevel::Ok, value: enabled.into(), detail: "".into() });
        };
        assert_eq!(f.header.daemon, facts::DISARMED);
        for (enabled, dry_run, expected) in [("enabled", true, true), ("enabled", false, true), ("disabled", false, true), ("disabled", true, false)] {
            set(&mut f, enabled, dry_run);
            let st = steps::build(&f, &env);
            assert_eq!(complete(&f, &env, &st), expected, "{enabled}, dry_run {dry_run}");
            assert!(find_step(&st, "arm").is_some());
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_wizard_resumes_and_writes_the_recommendations() {
        let (root, env) = fake("wizard");
        // the fake tree: config and a record, no host key, no preferences
        let (f, st) = status(&env);
        assert!(!done(Id::Level, &f, &env, &st) && !done(Id::Identity, &f, &env, &st) && done(Id::Dongle, &f, &env, &st));
        assert!(!complete(&f, &env, &st));
        // check, level, profile; then quit at the identity
        let (r, out) = io_run(&env, "\nexpert\nserver\nq\n", None);
        assert!(r.unwrap().contains("still open"), "{out}");
        assert!(out.contains("1/12 System check") && out.contains("3/12 Machine profile") && out.contains("4/12 Host identity"), "{out}");
        assert_eq!(super::super::prefs::get(&env, "profile").as_deref(), Some("server"));
        assert!(super::super::ui::expert_level(&env));
        // resumes at the first open step
        let (_, out) = io_run(&env, "q\n", None);
        assert!(out.contains("4/12 Host identity") && !out.contains("1/12"), "{out}");
        // Policies: Enter takes the server recommendations (hotplug on), written in one change
        let (_, out) = io_run(&env, "\n\n\n\n\ny\nq\n", Some(Id::Policies));
        let cfg = fs::read_to_string(&env.config).unwrap();
        assert!(cfg.contains("on_hotplug = true"), "{out}\n{cfg}");
        let (f, st) = status(&env);
        assert!(done(Id::Policies, &f, &env, &st));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_weaker_choice_than_recommended_needs_yes_and_skipping_leaves_the_step_open() {
        let (root, env) = fake("wizard-weak");
        super::super::prefs::set(&env.path(super::super::prefs::PATH), "level", "standard").unwrap();
        super::super::prefs::set(&env.path(super::super::prefs::PATH), "profile", "laptop").unwrap();
        // Trigger, Standard: dm_crypt and power_off_ms (the fake's template names dm_crypt:
        // take it out, so the wizard has to write it). "none" is weaker than "all".
        let cfg: String = fs::read_to_string(&env.config).unwrap().lines().filter(|l| !l.starts_with("dm_crypt")).map(|l| format!("{l}\n")).collect();
        fs::write(&env.config, &cfg).unwrap();
        let (_, out) = io_run(&env, "none\nno\nall\n\ny\nq\n", Some(Id::Trigger));
        assert!(!out.contains("drop_cache"), "an Expert value in Standard: {out}");
        assert!(out.contains("protects less than the recommended all"), "{out}");
        let cfg = fs::read_to_string(&env.config).unwrap();
        assert!(cfg.contains("dm_crypt = \"all\""), "{out}\n{cfg}");
        // skipping the Policies step: nothing written, the step stays open (the fake's
        // template names every key, so take the policy keys out first)
        let cfg: String = fs::read_to_string(&env.config).unwrap().lines().filter(|l| !["on_hotplug", "red_mode", "switch_loop"].iter().any(|k| l.starts_with(k))).map(|l| format!("{l}\n")).collect();
        fs::write(&env.config, &cfg).unwrap();
        let before = fs::read_to_string(&env.config).unwrap();
        let (_, _) = io_run(&env, "s\nq\n", Some(Id::Policies));
        assert_eq!(fs::read_to_string(&env.config).unwrap(), before);
        let (f, st) = status(&env);
        assert!(!done(Id::Policies, &f, &env, &st));
        fs::remove_dir_all(&root).unwrap();
    }
}
