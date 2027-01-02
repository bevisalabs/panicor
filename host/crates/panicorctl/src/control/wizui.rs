//! The setup wizard full-screen (PLAN.md C39): seven pages in the frame of
//! `frame.rs`. The values chosen on the pages stay pending and are written once, on the review
//! page; device actions (identity, enrolment, the tuning) leave the screen while they run.
//! Progress is the same as the line wizard's (`wizard::done`): read from the system.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Read, Write};

use super::edit;
use super::events;
use super::facts::{self, Env, Facts, Level as FactLevel};
use super::frame::{self, sp, style, Line, RailItem};
use super::machine::Chassis;
use super::settings::{self, Kind, Level, Setting};
use super::steps::{self, Io, State, Step};
use super::term::{self, Key, Keys, Raw};
use super::wizard::{self, Id};

pub const PAGES: [&str; 7] = ["This machine", "Identity and dongle", "Detection", "Protection rules", "Hardening", "Review and dry run", "Protect for real"];

/// The wizard steps a page covers (for its ✓ in the rail).
fn page_steps(p: usize) -> &'static [Id] {
    match p {
        0 => &[Id::Check, Id::Level, Id::Profile],
        1 => &[Id::Identity, Id::Dongle, Id::UsbPath],
        2 => &[Id::Detection],
        3 => &[Id::Trigger, Id::Policies],
        4 => &[Id::Hardening],
        5 => &[Id::DryRun],
        _ => &[Id::Protect],
    }
}

#[derive(Debug, Clone)]
enum RowKind {
    Heading,
    Text,
    Info,
    Setting(&'static Setting),
    /// A control.toml preference and its choices (applied at once: UI only).
    Pref(&'static str, &'static [&'static str]),
    /// A control step run outside the screen (identity, enrolment, prepare).
    Action(&'static str),
    /// A hardening step done on the review page (init_on_free, SysRq, lid).
    Harden(&'static str),
    /// The tuning screen.
    Tune,
}

#[derive(Debug, Clone)]
struct PRow {
    kind: RowKind,
    glyph: Option<frame::Span>,
    label: String,
    value: Line,
    mark: Option<frame::Span>,
    details: Vec<Line>,
    /// Text rows: the whole line.
    line: Line,
}

impl PRow {
    fn selectable(&self) -> bool {
        !matches!(self.kind, RowKind::Heading | RowKind::Text)
    }
}

fn heading(t: &str) -> PRow {
    PRow { kind: RowKind::Heading, glyph: None, label: String::new(), value: vec![], mark: None, details: vec![], line: frame::heading(t) }
}

fn text(line: Line) -> PRow {
    PRow { kind: RowKind::Text, glyph: None, label: String::new(), value: vec![], mark: None, details: vec![], line }
}

fn blank() -> PRow {
    text(vec![])
}

fn detail(k: &str, v: impl Into<String>) -> Line {
    vec![sp(style::DIM, format!("{k:<10}")), sp(style::PLAIN, v.into())]
}

/// What the screen asks the loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Step(&'static str),
    Tune,
    Apply,
    Protect,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Stay,
    Run(Job),
    Quit,
}

pub struct Wiz {
    pub page: usize,
    sel: usize,
    /// Settings chosen on the pages, written on the review page.
    pub pending: BTreeMap<String, String>,
    /// Hardening steps chosen, run on the review page.
    pub actions: BTreeSet<&'static str>,
    /// The typed confirmation (review: yes, protect: protect) or a value being edited.
    typed: String,
    editing: bool,
    quit_armed: bool,
    pub msg: Line,
    pub color: bool,
    expert: bool,
    facts: Facts,
    steps: Vec<Step>,
    events: Vec<events::Event>,
    prefs_path: std::path::PathBuf,
}

impl Wiz {
    pub fn new(env: &Env) -> Self {
        let facts = facts::gather(env);
        let steps = steps::build(&facts, env);
        let events = events::read(env, 3000);
        let mut w = Self {
            page: 0,
            sel: 0,
            pending: BTreeMap::new(),
            actions: BTreeSet::new(),
            typed: String::new(),
            editing: false,
            quit_armed: false,
            msg: vec![],
            color: std::env::var_os("NO_COLOR").is_none(),
            expert: super::ui::expert_level(env),
            facts,
            steps,
            events,
            prefs_path: env.path(super::prefs::PATH),
        };
        w.page = (0..PAGES.len()).find(|&p| !w.page_done(p, env)).unwrap_or(PAGES.len() - 1);
        w.sel = w.first_selectable();
        w
    }

    pub fn refresh(&mut self, env: &Env) {
        self.facts = facts::gather(env);
        self.steps = steps::build(&self.facts, env);
        self.events = events::read(env, 3000);
        self.expert = super::ui::expert_level(env);
        let n = self.rows().len();
        self.sel = self.sel.min(n.saturating_sub(1));
        if !self.rows().get(self.sel).is_some_and(PRow::selectable) {
            self.sel = self.first_selectable();
        }
    }

    fn page_done(&self, p: usize, env: &Env) -> bool {
        page_steps(p).iter().all(|&id| wizard::done(id, &self.facts, env, &self.steps))
    }

    fn first_selectable(&self) -> usize {
        self.rows().iter().position(PRow::selectable).unwrap_or(0)
    }

    fn step(&self, key: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.key == key)
    }

    fn item(&self, key: &str) -> Option<&facts::Item> {
        self.facts.sections.iter().flat_map(|s| &s.items).find(|i| i.key == key)
    }

    /// The value of a setting as it will be: pending, else the file's, else the default.
    fn value(&self, s: &Setting) -> String {
        if let Some(v) = self.pending.get(&s.name()) {
            return v.clone();
        }
        match &self.facts.config {
            Some(c) => (s.get)(c),
            None => s.default_value(),
        }
    }

    fn weakened(&self) -> Vec<&'static Setting> {
        self.pending
            .iter()
            .filter_map(|(n, v)| settings::find(n).map(|s| (s, v)))
            .filter(|(s, v)| s.weakens(&s.recommendation(&self.facts.machine).value, v))
            .map(|(s, _)| s)
            .collect()
    }

    fn setting_row(&self, name: &str) -> Option<PRow> {
        let s = settings::find(name)?;
        let v = self.value(s);
        let rec = s.recommendation(&self.facts.machine);
        let pending = self.pending.contains_key(&s.name());
        let vs = if pending { style::ACCENT } else { style::PLAIN };
        let value: Line = match s.kind {
            Kind::Bool => vec![sp(if v == "true" { style::OK } else { vs }, if v == "true" { "[■] on" } else { "[ ] off" })],
            Kind::Choice(_) | Kind::DmCrypt => vec![sp(style::DIM, "‹ "), sp(vs, if v == "all" && s.key == "dm_crypt" { "all dm-crypt volumes".to_string() } else { v.clone() }), sp(style::DIM, " ›")],
            Kind::Int { unit, .. } => vec![sp(vs, format!("{v} {unit}").trim_end().to_string())],
            _ => vec![sp(vs, if v.is_empty() { "(default)".to_string() } else { v.clone() })],
        };
        let mark = if v == rec.value {
            let why = match (s.key, self.facts.machine.chassis) {
                (_, Chassis::Unknown) => "✓".into(),
                ("on_hotplug" | "topology" | "inhibit_suspend", c) => format!("✓ {}", c.as_str()),
                _ => "✓".into(),
            };
            sp(style::OK, why)
        } else if s.weakens(&rec.value, &v) {
            sp(style::WARN, "↓ less protection")
        } else if s.recommend.is_some() {
            sp(style::DIM, format!("recommended {}", rec.value))
        } else {
            sp(style::DIM, "")
        };
        let mut details = vec![frame::plain(format!("{} ({})", s.title, s.name())), detail("What", s.explain)];
        if !s.protects.is_empty() {
            details.push(detail("Protects", s.protects));
        }
        if !s.costs.is_empty() {
            details.push(detail("Costs", s.costs));
        }
        details.push(detail("Why", format!("{}: {}", rec.value, rec.why)));
        Some(PRow { kind: RowKind::Setting(s), glyph: None, label: s.title.to_string(), value, mark: Some(mark), details, line: vec![] })
    }

    fn info_row(&self, label: &str, level: FactLevel, value: &str, why: &str) -> PRow {
        let (g, gs) = match level {
            FactLevel::Ok => ("✓", style::OK),
            FactLevel::Warn => ("!", style::WARN),
            FactLevel::Bad => ("!", style::BAD),
            FactLevel::Info => ("·", style::DIM),
        };
        let vs = match level {
            FactLevel::Warn => style::WARN,
            FactLevel::Bad => style::BAD,
            _ => style::PLAIN,
        };
        let mut details = vec![frame::plain(label)];
        if !value.is_empty() {
            details.push(detail("Now", value));
        }
        if !why.is_empty() {
            details.push(detail("Note", why));
        }
        PRow { kind: RowKind::Info, glyph: Some(sp(gs, g)), label: label.into(), value: vec![sp(vs, value)], mark: None, details, line: vec![] }
    }

    fn fact_row(&self, key: &str, label: &str) -> Option<PRow> {
        let i = self.item(key)?;
        Some(self.info_row(label, i.level, &i.value, &i.detail))
    }

    fn action_row(&self, key: &'static str, label: &str) -> Option<PRow> {
        let s = self.step(key)?;
        let (glyph, value) = match &s.state {
            State::Done => (sp(style::OK, "✓"), vec![sp(style::OK, "done")]),
            State::Blocked(why) => (sp(style::FAINT, "○"), vec![sp(style::FAINT, why.clone())]),
            _ => (sp(style::ACCENT, "›"), vec![sp(style::KEY, " Enter "), sp(style::DIM, " do it")]),
        };
        let mut details = vec![frame::plain(s.title.clone()), detail("What", s.explain.clone())];
        if let Some(d) = &s.danger {
            details.push(vec![sp(style::DIM, format!("{:<10}", "Note")), sp(style::WARN, d.clone())]);
        }
        Some(PRow { kind: RowKind::Action(key), glyph: Some(glyph), label: label.into(), value, mark: None, details, line: vec![] })
    }

    fn harden_row(&self, key: &'static str, label: &str, value: &str, note: &str) -> Option<PRow> {
        let s = self.step(key)?;
        let chosen = self.actions.contains(key);
        let (box_, bs, mark) = match (&s.state, chosen) {
            (State::Done, _) => ("[■]", style::OK, sp(style::OK, "✓")),
            (State::Dirty, _) => ("[■]", style::WARN, sp(style::WARN, "reboot needed")),
            (_, true) => ("[■]", style::ACCENT, sp(style::ACCENT, "on the review page")),
            _ => ("[ ]", style::PLAIN, sp(style::WARN, note.to_string())),
        };
        let details = vec![frame::plain(s.title.clone()), detail("What", s.explain.lines().next().unwrap_or("").to_string()), detail("Changes", s.command.clone())];
        Some(PRow { kind: RowKind::Harden(key), glyph: Some(sp(bs, box_)), label: label.into(), value: vec![sp(style::PLAIN, value)], mark: Some(mark), details, line: vec![] })
    }

    fn pref_row(&self, key: &'static str, label: &str, choices: &'static [&'static str], cur: &str, why: &str) -> PRow {
        let mut value: Line = Vec::new();
        for (k, c) in choices.iter().enumerate() {
            if k > 0 {
                value.push(sp(style::PLAIN, "  "));
            }
            if *c == cur {
                value.push(sp(style::ACCENT, format!("(•) {c}")));
            } else {
                value.push(sp(style::DIM, format!("( ) {c}")));
            }
        }
        let details = vec![frame::plain(label), detail("What", why)];
        PRow { kind: RowKind::Pref(key, choices), glyph: None, label: label.into(), value, mark: Some(sp(style::OK, "✓")), details, line: vec![] }
    }

    fn rows(&self) -> Vec<PRow> {
        let m = &self.facts.machine;
        let mut r: Vec<PRow> = Vec::new();
        let push_settings = |r: &mut Vec<PRow>, names: &[&str], expert_only: bool| {
            for n in names {
                if let Some(s) = settings::find(n) {
                    if (s.level == Level::Expert) == expert_only {
                        if let Some(row) = self.setting_row(n) {
                            r.push(row);
                        }
                    }
                }
            }
        };
        match self.page {
            0 => {
                r.push(heading("What it offers"));
                let sb = &self.facts.header.secure_boot;
                r.push(self.info_row("Secure Boot", if sb == "on" { FactLevel::Ok } else { FactLevel::Warn }, sb, "the boot chain is verified"));
                r.push(self.info_row("Kernel lockdown", if self.facts.header.lockdown.contains("[none]") { FactLevel::Warn } else { FactLevel::Ok }, &self.facts.header.lockdown, ""));
                for (k, l) in [("dm_crypt", "Disk encryption"), ("watchdog", "Hardware watchdog"), ("IOMMU", "IOMMU"), ("memory encryption", "Memory encryption")] {
                    if let Some(row) = self.fact_row(k, l) {
                        r.push(row);
                    }
                }
                r.push(blank());
                r.push(heading("How much to show"));
                r.push(self.pref_row("level", "Level", &["standard", "expert"], if self.expert { "expert" } else { "standard" }, "Standard shows the owner's decisions; Expert also every timing, path and key. x switches it any time."));
                r.push(blank());
                r.push(heading("This is a"));
                let why = format!("The recommendations on the next pages follow it (lid, new devices, USB path). Detected: {}.", m.describe());
                r.push(self.pref_row("profile", "Machine profile", &["laptop", "desktop", "server"], m.chassis.as_str(), &why));
            }
            1 => {
                r.push(heading("Bound"));
                if let Some(row) = self.fact_row("pki", "Host identity") {
                    r.push(row);
                }
                if let Some(row) = self.fact_row("enrolment", "Dongle") {
                    r.push(row);
                }
                if let Some(row) = self.fact_row("ca_key", "CA key") {
                    r.push(row);
                }
                for (k, l, expert) in [("init", "Create the host identity", false), ("signing_key", "Firmware signing keys", true), ("prepare", "Prepare a fresh dongle", true), ("enroll", "Enrol the dongle", false)] {
                    if (!expert || self.expert) && self.step(k).is_some_and(|s| s.state != State::Done) {
                        if let Some(row) = self.action_row(k, l) {
                            r.push(row);
                        }
                    }
                }
                r.push(blank());
                r.push(heading("Where the dongle sits"));
                for l in &self.facts.link_picture {
                    r.push(text(vec![sp(style::PLAIN, l.clone())]));
                }
                push_settings(&mut r, &["link.topology"], false);
                if self.expert {
                    push_settings(&mut r, &["link.timeout_ms", "link.challenge_interval_ms", "link.challenge_timeout_ms", "link.max_lag_ms", "link.handshake_timeout_ms"], true);
                }
            }
            2 => {
                r.push(heading("Measure at the machine's place"));
                r.push(PRow {
                    kind: RowKind::Tune,
                    glyph: Some(sp(style::ACCENT, "›")),
                    label: "Tune now: rest, allowed, must trigger".into(),
                    value: vec![sp(style::KEY, " Enter "), sp(style::DIM, " start")],
                    mark: None,
                    details: vec![
                        frame::plain("Tuning"),
                        detail("What", "Three short phases with the machine where it will stand: rest, the disturbances that must not trigger, the movements that must. panicor proposes the thresholds with a margin."),
                        detail("Note", "panicord is stopped meanwhile (the machine is not protected until it runs again)."),
                    ],
                    line: vec![],
                });
                r.push(blank());
                r.push(heading("Thresholds"));
                for n in wizard::THRESHOLDS {
                    if let Some(row) = self.setting_row(n) {
                        r.push(row);
                    }
                }
                push_settings(&mut r, &["detection.frozen_ms"], false);
                if self.expert {
                    push_settings(&mut r, &["detection.debounce_samples", "detection.baseline_samples", "detection.mag_min_ut", "detection.mag_max_ut", "detection.frame_rate_hz", "detection.sensor_rate_hz", "detection.sensor_timeout_ms"], true);
                }
            }
            3 => {
                r.push(heading("Always, while armed"));
                r.push(text(vec![sp(style::PLAIN, "movement · dongle pulled or silent · power button · Ctrl-Alt-Del · a forced suspend · an unannounced shutdown")]));
                r.push(blank());
                r.push(heading("Your choices"));
                push_settings(&mut r, &["system.inhibit_suspend", "trigger.on_hotplug", "detection.switch_loop", "system.red_mode"], false);
                r.push(blank());
                r.push(heading("When it triggers"));
                push_settings(&mut r, &["trigger.dm_crypt", "trigger.power_off_ms"], false);
                if self.expert {
                    push_settings(&mut r, &["trigger.mode", "trigger.sync_ms", "trigger.retry_ms", "trigger.rescan_ms", "trigger.drop_cache", "system.shutdown_cap_s"], true);
                }
            }
            4 => {
                r.push(heading("Recommended"));
                push_settings(&mut r, &["system.watchdog"], false);
                if let Some(row) = self.harden_row("init_on_free", "Zero freed memory", "init_on_free=1", "reboot needed") {
                    r.push(row);
                }
                if let Some(row) = self.harden_row("sysrq", "Keyboard SysRq limited", &format!("kernel.sysrq = {}", panicord::checks::SYSRQ_RECOMMENDED), "open") {
                    r.push(row);
                }
                if m.chassis == Chassis::Laptop {
                    if let Some(row) = self.harden_row("lid_switch", "Lid respects the suspend block", "logind drop-in", "open") {
                        r.push(row);
                    }
                }
                if self.expert {
                    push_settings(&mut r, &["system.watchdog_timeout_s", "system.mlock"], true);
                }
                let outside: Vec<PRow> = [("IOMMU", "IOMMU (VT-d / AMD-Vi)"), ("memory encryption", "Memory encryption"), ("Thunderbolt", "Thunderbolt")]
                    .iter()
                    .filter_map(|(k, l)| self.fact_row(k, l))
                    .collect();
                if !outside.is_empty() {
                    r.push(blank());
                    r.push(heading("Outside panicor's reach"));
                    r.extend(outside);
                }
            }
            5 => {
                r.push(heading("What will be written"));
                if self.pending.is_empty() && self.actions.is_empty() {
                    r.push(text(vec![sp(style::DIM, "nothing chosen to change: every value stays as it is")]));
                }
                if !self.pending.is_empty() {
                    r.push(text(vec![sp(style::DIM, "/etc/panicor/panicor.toml")]));
                    for (n, v) in &self.pending {
                        let s = settings::find(n);
                        let weak = s.is_some_and(|s| s.weakens(&s.recommendation(&self.facts.machine).value, v));
                        let lit = s.and_then(|s| s.literal(v).ok().flatten()).unwrap_or_else(|| "(default)".into());
                        let line = if weak {
                            vec![sp(style::WARN, format!("! {n} = {lit}   protects less than recommended"))]
                        } else {
                            vec![sp(style::OK, format!("+ {n} = {lit}"))]
                        };
                        r.push(text(line));
                    }
                }
                for a in &self.actions {
                    let what = match *a {
                        "init_on_free" => "kernel command line + init_on_free=1   (active after a reboot)".to_string(),
                        "sysrq" => format!("/etc/sysctl.d + kernel.sysrq = {}", panicord::checks::SYSRQ_RECOMMENDED),
                        "lid_switch" => "logind: LidSwitchIgnoreInhibited=no".into(),
                        other => other.to_string(),
                    };
                    r.push(text(vec![sp(style::OK, format!("+ {what}"))]));
                }
                r.push(blank());
                r.push(heading("Then"));
                if self.step("enable").is_some_and(|s| s.state == State::Done) {
                    r.push(text(vec![sp(style::PLAIN, "panicor is armed with the new values.")]));
                } else {
                    r.push(text(vec![sp(style::PLAIN, "panicord starts at boot and arms "), sp(style::TITLE, "in dry run"), sp(style::PLAIN, ": a trigger is only logged.")]));
                    r.push(text(vec![sp(style::PLAIN, "Use the machine normally for at least 5 minutes: carry it, close the lid, type.")]));
                }
                let weak = self.weakened().len();
                r.push(blank());
                if weak > 0 {
                    r.push(text(vec![sp(style::WARN, format!("{weak} value(s) protect less than recommended. Type yes, then Enter: ")), sp(style::ACCENT, format!("{}_", self.typed))]));
                } else {
                    r.push(text(vec![sp(style::KEY, " Enter "), sp(style::PLAIN, " write and start the dry run")]));
                }
            }
            _ => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                let protecting = self.facts.config.as_ref().is_some_and(|c| !c.dry_run);
                r.push(heading("Dry run"));
                let status = match (protecting, events::dry_run_status(&self.events, now)) {
                    (true, _) => self.info_row("panicor", FactLevel::Ok, "protects for real", ""),
                    (false, Some((secs, 0))) if secs >= 300 => self.info_row("Dry run", FactLevel::Ok, &format!("{} min · 0 would-be triggers", secs / 60), "ready: at least 5 minutes, nothing would have fired"),
                    (false, Some((secs, 0))) => self.info_row("Dry run", FactLevel::Info, &format!("{} min · 0 would-be triggers", secs / 60), "at least 5 minutes of normal use are recommended first"),
                    (false, Some((secs, n))) => self.info_row("Dry run", FactLevel::Warn, &format!("{} min · {n} would-be trigger(s)", secs / 60), "tune the detection first (page 3), or normal use powers the machine off"),
                    (false, None) => self.info_row("Dry run", FactLevel::Warn, "not running", "start it on page 6 and use the machine normally for 5 minutes"),
                };
                r.push(status);
                for e in self.events.iter().rev().take(3) {
                    let es = if e.kind == events::Kind::WouldTrigger { style::WARN } else { style::DIM };
                    r.push(text(vec![sp(style::FAINT, format!("{}  ", e.time)), sp(es, format!("{}: {}", e.kind.label(), e.text))]));
                }
                r.push(blank());
                r.push(heading("Then the machine powers off on"));
                let c = self.facts.config.clone().unwrap_or_else(settings::defaults);
                let on = |b: bool| if b { vec![sp(style::OK, "on")] } else { vec![sp(style::DIM, "off")] };
                for (l, v) in [
                    ("Movement beyond the thresholds", on(true)),
                    ("Dongle pulled, silent or answering wrong", on(true)),
                    // the button only where an input device sends KEY_POWER (scan F6)
                    ("Power button", on(!panicord::powerkey::find().is_empty())),
                    ("Ctrl-Alt-Del, a forced suspend", on(true)),
                    ("New USB or PCI device", on(c.trigger.on_hotplug)),
                    ("Switch loop opening", on(c.detection.switch_loop)),
                    ("Boot without the dongle (red mode)", on(c.system.red_mode)),
                ] {
                    r.push(PRow { kind: RowKind::Info, glyph: None, label: l.into(), value: v, mark: None, details: vec![frame::plain(l), detail("Change", "page 4")], line: vec![] });
                }
                r.push(text(vec![sp(style::DIM, "A clean reboot or power-off: sudo panicorctl reboot | poweroff")]));
                r.push(blank());
                if !protecting {
                    r.push(text(vec![sp(style::PLAIN, "Type "), sp(style::TITLE, "protect"), sp(style::PLAIN, ", then Enter: "), sp(style::ACCENT, format!("{}_", self.typed))]));
                }
            }
        }
        r
    }

    fn rail(&self, env: &Env) -> Vec<RailItem> {
        PAGES.iter().enumerate().map(|(k, t)| RailItem { title: format!("{} {t}", k + 1), done: self.page_done(k, env), current: k == self.page, ..Default::default() }).collect()
    }

    pub fn render(&self, env: &Env, w: usize, h: usize) -> Vec<String> {
        let rows = self.rows();
        let inner = frame::inner_width(w, true);
        let mut content: Vec<frame::Row> = Vec::new();
        for (k, r) in rows.iter().enumerate() {
            if matches!(r.kind, RowKind::Text) {
                for l in frame::wrap_line(&r.line, inner) {
                    content.push(frame::Row { line: l, focus: false });
                }
                continue;
            }
            content.push({
                let line = match r.kind {
                    RowKind::Heading | RowKind::Text => r.line.clone(),
                    _ if self.editing && k == self.sel => frame::leader(r.glyph.clone(), &r.label, vec![sp(style::ACCENT, format!("{}_", self.typed))], Some(sp(style::DIM, "Enter keeps · Esc drops")), inner, 22),
                    _ => frame::leader(r.glyph.clone(), &r.label, r.value.clone(), r.mark.clone(), inner, 22),
                };
                frame::Row { line, focus: k == self.sel && r.selectable() }
            });
        }
        let details = rows.get(self.sel).filter(|r| r.selectable()).map(|r| r.details.clone()).unwrap_or_default();
        let (heading, subtitle, note) = match self.page {
            0 => ("This machine", "What it offers, and two choices the rest of the setup follows.", "Progress comes from the system: leave with q, come back with sudo panicorctl."),
            1 => ("Identity and dongle", "This host and the dongle know each other. Done once, for good.", "A bound dongle refuses a second enrolment: nothing here can undo it by accident."),
            2 => ("Detection", "Three short measurements, then panicor proposes the thresholds.", "Do this where the machine will stand, not on the desk you set it up at."),
            3 => ("Protection rules", "What powers the machine off while armed, and how fast.", "A few choices; the rest is fixed by design."),
            4 => ("Hardening", "Settings of this machine around panicor. Space switches one on.", "Keeps the keys from staying in RAM after the power goes."),
            5 => ("Review and dry run", "Everything the pages before decided, as it will be written.", "Nothing was written so far. This page writes it all at once."),
            _ => ("Protect for real", "The last switch. After it, a trigger wipes the disk keys and powers off.", "You can come back any time; the dry run keeps running."),
        };
        let keys: Vec<(&str, &str)> = match self.page {
            5 => vec![("Enter", "write"), ("Esc", "back"), ("q", "leave without writing")],
            6 => vec![("Enter", "switch (after protect)"), ("Esc", "back"), ("q", "leave, stay in dry run")],
            _ => vec![("↑↓", "move"), ("←→", "change"), ("a", "recommended"), ("Enter", "next page"), ("Esc", "back"), ("q", "leave")],
        };
        let f = frame::Frame {
            title: "panicor setup",
            host: &self.facts.header.host,
            right: format!("{} · {} · page {} of {}", if self.expert { "Expert" } else { "Standard" }, self.facts.machine.chassis.as_str(), self.page + 1, PAGES.len()),
            rail: self.rail(env),
            rail_note: note.into(),
            heading: heading.into(),
            subtitle: subtitle.into(),
            content,
            details,
            message: self.msg.clone(),
            keys,
            keys_right: vec![("x", if self.expert { "Standard" } else { "Expert" })],
        };
        frame::render(&f, w, h, self.color)
    }

    fn move_sel(&mut self, down: bool) {
        let rows = self.rows();
        let mut k = self.sel;
        loop {
            let next = if down { k + 1 } else { k.wrapping_sub(1) };
            match rows.get(next) {
                Some(r) if r.selectable() => {
                    self.sel = next;
                    return;
                }
                Some(_) => k = next,
                None => return,
            }
        }
    }

    fn go(&mut self, page: usize) {
        self.page = page.min(PAGES.len() - 1);
        self.typed.clear();
        self.editing = false;
        self.sel = self.first_selectable();
    }

    /// Cycle a setting's value (←→ / Space).
    fn cycle(&mut self, s: &'static Setting, back: bool) {
        let cur = self.value(s);
        let next = match s.kind {
            Kind::Bool => Some(if cur == "true" { "false" } else { "true" }.to_string()),
            Kind::Choice(c) => {
                let i = c.iter().position(|x| *x == cur).unwrap_or(0);
                Some(c[if back { (i + c.len() - 1) % c.len() } else { (i + 1) % c.len() }].to_string())
            }
            Kind::DmCrypt => Some(if cur == "all" { "none" } else { "all" }.to_string()),
            Kind::OptPath if s.key == "watchdog" => match (&self.facts.machine.watchdog, cur.as_str()) {
                (Some(w), "none") => Some(w.clone()),
                (_, "none") => None,
                _ => Some("none".into()),
            },
            _ => None,
        };
        match next {
            Some(v) => self.set(s, v),
            None => self.msg = vec![sp(style::DIM, "Enter edits this value")],
        }
    }

    fn set(&mut self, s: &'static Setting, v: String) {
        let file = self.facts.config.as_ref().map(|c| (s.get)(c)).unwrap_or_else(|| s.default_value());
        if v == file {
            self.pending.remove(&s.name());
        } else {
            self.pending.insert(s.name(), v.clone());
        }
        let rec = s.recommendation(&self.facts.machine).value;
        self.msg = if s.weakens(&rec, &v) { vec![sp(style::WARN, format!("{}: {v} protects less than the recommended {rec}", s.title))] } else { vec![] };
    }

    /// Take every recommendation of the page.
    fn accept_page(&mut self) {
        let mut n = 0;
        for r in self.rows() {
            match r.kind {
                RowKind::Setting(s) => {
                    let rec = s.recommendation(&self.facts.machine).value;
                    if self.value(s) != rec {
                        self.set(s, rec);
                        n += 1;
                    }
                }
                RowKind::Harden(k) if self.step(k).is_some_and(|s| s.state == State::Open) && self.actions.insert(k) => n += 1,
                _ => {}
            }
        }
        self.msg = vec![sp(style::OK, format!("{n} recommendation(s) taken on this page; written on page 6"))];
    }

    pub fn key(&mut self, k: Key, env: &Env) -> Out {
        if k != Key::Char('q') {
            self.quit_armed = false;
        }
        // a value being edited in place
        if self.editing {
            match k {
                Key::Enter => {
                    self.editing = false;
                    if let Some(PRow { kind: RowKind::Setting(s), .. }) = self.rows().get(self.sel).cloned() {
                        match s.literal(&self.typed) {
                            Ok(_) => {
                                let v = std::mem::take(&mut self.typed);
                                self.set(s, v);
                            }
                            Err(e) => self.msg = vec![sp(style::BAD, format!("{}: {e}", s.title))],
                        }
                    }
                    self.typed.clear();
                }
                Key::Esc => {
                    self.editing = false;
                    self.typed.clear();
                }
                Key::Backspace => {
                    self.typed.pop();
                }
                Key::Char(c) => self.typed.push(c),
                _ => {}
            }
            return Out::Stay;
        }
        // the typed confirmations (review: yes, protect: protect)
        let confirm_page = (self.page == 5 && !self.weakened().is_empty()) || (self.page == 6 && self.facts.config.as_ref().is_some_and(|c| c.dry_run));
        match k {
            Key::Char('q') | Key::Ctrl('c') => {
                if !self.pending.is_empty() && !self.quit_armed {
                    self.quit_armed = true;
                    self.msg = vec![sp(style::WARN, format!("{} chosen value(s) are not written yet: q again leaves without them", self.pending.len() + self.actions.len()))];
                    return Out::Stay;
                }
                return Out::Quit;
            }
            Key::Esc => {
                if self.page > 0 {
                    self.go(self.page - 1);
                }
            }
            Key::Backspace if confirm_page => {
                self.typed.pop();
            }
            Key::Char(c) if confirm_page && c.is_ascii_lowercase() => self.typed.push(c),
            Key::Enter if self.page == 5 => {
                if !self.weakened().is_empty() && self.typed != "yes" {
                    self.msg = vec![sp(style::WARN, "type yes first: some values protect less than recommended")];
                } else {
                    return Out::Run(Job::Apply);
                }
            }
            Key::Enter if self.page == 6 => {
                if self.facts.config.as_ref().is_some_and(|c| !c.dry_run) {
                    return Out::Quit;
                }
                if self.typed == "protect" {
                    return Out::Run(Job::Protect);
                }
                self.msg = vec![sp(style::WARN, "type protect first")];
            }
            Key::Up | Key::Char('k') => self.move_sel(false),
            Key::Down | Key::Char('j') | Key::Tab => self.move_sel(true),
            Key::Char('x') => {
                self.expert = !self.expert;
                let _ = super::prefs::set(&self.prefs_path, "level", if self.expert { "expert" } else { "standard" });
                self.sel = self.first_selectable();
            }
            Key::Char('a') => self.accept_page(),
            Key::Left | Key::Right | Key::Char('h') | Key::Char('l') | Key::Char(' ') => {
                let back = matches!(k, Key::Left | Key::Char('h'));
                match self.rows().get(self.sel).map(|r| r.kind.clone()) {
                    Some(RowKind::Setting(s)) => self.cycle(s, back),
                    Some(RowKind::Pref(key, choices)) => {
                        let cur = if key == "level" { if self.expert { "expert" } else { "standard" }.to_string() } else { self.facts.machine.chassis.as_str().to_string() };
                        let i = choices.iter().position(|c| *c == cur).unwrap_or(0);
                        let next = choices[if back { (i + choices.len() - 1) % choices.len() } else { (i + 1) % choices.len() }];
                        let _ = super::prefs::set(&self.prefs_path, key, next);
                        self.refresh(env);
                    }
                    Some(RowKind::Harden(key)) => {
                        if self.step(key).is_some_and(|s| s.state == State::Open) && !self.actions.remove(key) {
                            self.actions.insert(key);
                        }
                    }
                    _ => {}
                }
            }
            Key::Enter => match self.rows().get(self.sel).map(|r| r.kind.clone()) {
                Some(RowKind::Action(key)) if self.step(key).is_some_and(|s| !matches!(s.state, State::Done | State::Blocked(_))) => return Out::Run(Job::Step(key)),
                Some(RowKind::Tune) => return Out::Run(Job::Tune),
                Some(RowKind::Setting(s)) if matches!(s.kind, Kind::Int { .. } | Kind::Path | Kind::OptPath | Kind::OptHex64 | Kind::DmCrypt) => {
                    self.editing = true;
                    self.typed = self.value(s);
                }
                _ => self.go(self.page + 1),
            },
            _ => {}
        }
        Out::Stay
    }
}

/// Answers every question with y: the review page was the confirmation.
struct Yes;

impl Read for Yes {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(2);
        out[..n].copy_from_slice(&b"y\n"[..n]);
        Ok(n)
    }
}

impl BufRead for Yes {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(b"y\n")
    }
    fn consume(&mut self, _: usize) {}
}

/// The review page's write: the chosen values in one change, the hardening steps, then the
/// service in dry run (or a restart with the new values).
pub fn apply(w: &Wiz, env: &Env, out: &mut dyn Write) -> Result<String, String> {
    let mut done = Vec::new();
    if !env.config.exists() {
        edit::write_atomic(&env.config, steps::MINIMAL_CONFIG, 0o600)?;
    }
    if !w.pending.is_empty() {
        let before = std::fs::read_to_string(&env.config).map_err(|e| format!("{}: {e}", env.config.display()))?;
        let mut after = before.clone();
        for (n, v) in &w.pending {
            let s = settings::find(n).ok_or_else(|| format!("unknown setting {n}"))?;
            let lit = s.literal(v).map_err(|e| format!("{n}: {e}"))?;
            after = edit::set_toml(&after, s.section, s.key, lit.as_deref()).0;
        }
        panicord::config::Config::parse(&after).map_err(|e| format!("not accepted by panicord: {e}"))?;
        edit::Change { path: env.config.clone(), before: Some(before), after, old_line: None, new_line: None }.apply()?;
        done.push(format!("{} value(s) written", w.pending.len()));
    }
    // the hardening steps and the service run system commands (mkinitcpio, sysctl,
    // systemctl): only on the live system, never in a test tree
    if !env.live {
        return Ok(if done.is_empty() { "nothing to write".into() } else { done.join("; ") });
    }
    let f = facts::gather(env);
    let st = steps::build(&f, env);
    let mut yes = Yes;
    for a in &w.actions {
        if let Some(s) = st.iter().find(|s| s.key == *a) {
            let _ = writeln!(out, "== {}", s.title);
            match steps::run(s, env, &f, &mut Io { input: &mut yes, out, lines: None }) {
                Ok(m) => done.push(format!("{}: {m}", s.title)),
                Err(e) => done.push(format!("{}: FAILED: {e}", s.title)),
            }
        }
    }
    let f = facts::gather(env);
    let st = steps::build(&f, env);
    let has = |k: &str| st.iter().any(|s| s.key == k);
    let at_boot = st.iter().any(|s| s.key == "enable" && s.state == State::Done);
    // disarmed until the next reboot: there is nothing to restart
    let service = if !at_boot { "enable" } else if has("restart") { "restart" } else { "arm" };
    if let Some(s) = st.iter().find(|s| s.key == service) {
        if !matches!(s.state, State::Blocked(_)) {
            let _ = writeln!(out, "== {}", s.title);
            match steps::run(s, env, &f, &mut Io { input: &mut yes, out, lines: None }) {
                Ok(_) => done.push(if service != "restart" { "armed".into() } else { "disarmed and armed again with the new values".into() }),
                Err(e) => done.push(format!("{}: FAILED: {e}", s.title)),
            }
        }
    }
    Ok(if done.is_empty() { "nothing to write".into() } else { done.join("; ") })
}

/// Protect for real: dry_run = false, then panicord restarted.
pub fn protect(env: &Env, out: &mut dyn Write) -> Result<String, String> {
    let before = std::fs::read_to_string(&env.config).map_err(|e| format!("{}: {e}", env.config.display()))?;
    let after = edit::set_toml(&before, "", "dry_run", Some("false")).0;
    panicord::config::Config::parse(&after).map_err(|e| format!("not accepted by panicord: {e}"))?;
    edit::Change { path: env.config.clone(), before: Some(before), after, old_line: None, new_line: None }.apply()?;
    let _ = writeln!(out, "dry_run = false written");
    if env.live {
        let st = std::process::Command::new("systemctl").args(["restart", "panicord"]).status().map_err(|e| e.to_string())?;
        if !st.success() {
            return Err(format!("systemctl restart panicord: {st} — check panicorctl status"));
        }
    }
    Ok("panicor protects for real".into())
}

/// The wizard on the terminal, until q (or the last page done).
pub fn run(env: &Env) -> io::Result<()> {
    let mut w = Wiz::new(env);
    loop {
        let raw = Raw::enter()?;
        let mut keys = Keys::new();
        let job = loop {
            let (cols, lines) = term::size().unwrap_or((80, 24));
            let frame = w.render(env, cols, lines);
            print!("\x1b[H{}\x1b[J", frame.iter().map(|l| format!("{l}\x1b[K")).collect::<Vec<_>>().join("\r\n"));
            io::stdout().flush()?;
            match keys.read() {
                Key::None => continue,
                Key::Ctrl('l') => print!("\x1b[2J"),
                k => match w.key(k, env) {
                    Out::Stay => {}
                    Out::Quit => {
                        drop(raw);
                        return Ok(());
                    }
                    Out::Run(j) => break j,
                },
            }
        };
        drop(raw);
        print!("\x1b[2J\x1b[H");
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut out = io::stdout();
        let r = match &job {
            Job::Step(key) => {
                let f = facts::gather(env);
                let st = steps::build(&f, env);
                match st.iter().find(|s| s.key == *key) {
                    Some(s) => steps::run(s, env, &f, &mut Io { input: &mut input, out: &mut out, lines: None }),
                    None => Err(format!("{key}: not available")),
                }
            }
            Job::Tune => steps::tune_with_rail(env, &mut Io { input: &mut input, out: &mut out, lines: None }, &w.rail(env)),
            Job::Apply => apply(&w, env, &mut out),
            Job::Protect => protect(env, &mut out),
        };
        let ok = r.is_ok();
        let line = match r {
            Ok(m) => vec![sp(style::OK, m)],
            Err(e) => vec![sp(style::BAD, format!("FAILED: {e}"))],
        };
        if !matches!(job, Job::Tune) {
            print!("\n{}\nPress Enter to go back ", frame::paint(&line, w.color, ""));
            io::stdout().flush()?;
            let mut l = String::new();
            input.read_line(&mut l)?;
        }
        drop(input);
        w.refresh(env);
        w.msg = line;
        if ok {
            match job {
                Job::Apply => {
                    w.pending.clear();
                    w.actions.clear();
                    w.go(6);
                }
                Job::Protect => w.go(6),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::facts::tests::fake;
    use std::fs;

    fn all(w: &Wiz, env: &Env) -> String {
        w.render(env, 120, 40).join("\n")
    }

    #[test]
    fn every_page_fits_and_shows_its_rows() {
        let (root, env) = fake("wizui");
        let mut w = Wiz::new(&env);
        w.color = false;
        for p in 0..PAGES.len() {
            w.go(p);
            for (cols, lines) in [(120, 40), (80, 24), (60, 18)] {
                let f = w.render(&env, cols, lines);
                assert_eq!(f.len(), lines, "page {p} {cols}x{lines}");
                for l in &f {
                    assert_eq!(term::width(l), cols, "page {p} {cols}x{lines}: {l:?}");
                }
            }
        }
        w.go(3);
        let s = all(&w, &env);
        assert!(s.contains("Protection rules") && s.contains("Block suspend ·") && s.contains("▸ 4 Protection rules"), "{s}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn choices_stay_pending_until_the_review_writes_them() {
        let (root, env) = fake("wizui-flow");
        super::super::prefs::set(&env.path(super::super::prefs::PATH), "profile", "server").unwrap();
        let mut w = Wiz::new(&env);
        w.color = false;
        w.go(3);
        let before = fs::read_to_string(&env.config).unwrap();
        // a on the rules page: the server recommendation for new devices
        assert_eq!(w.key(Key::Char('a'), &env), Out::Stay);
        assert_eq!(w.pending.get("trigger.on_hotplug").map(String::as_str), Some("true"));
        assert_eq!(fs::read_to_string(&env.config).unwrap(), before, "nothing written before the review");
        // a weaker choice: the review asks for yes
        let red = settings::find("trigger.dm_crypt").unwrap();
        w.set(red, "none".into());
        w.go(5);
        assert!(all(&w, &env).contains("! trigger.dm_crypt"), "{}", all(&w, &env));
        assert_eq!(w.key(Key::Enter, &env), Out::Stay);
        for c in "yes".chars() {
            w.key(Key::Char(c), &env);
        }
        assert_eq!(w.key(Key::Enter, &env), Out::Run(Job::Apply));
        let mut out = Vec::new();
        apply(&w, &env, &mut out).unwrap();
        let cfg = fs::read_to_string(&env.config).unwrap();
        assert!(cfg.contains("on_hotplug = true") && cfg.contains("dm_crypt = \"none\""), "{cfg}");
        // protect: only after typing protect
        w.refresh(&env);
        w.go(6);
        assert_eq!(w.key(Key::Enter, &env), Out::Stay);
        for c in "protect".chars() {
            w.key(Key::Char(c), &env);
        }
        assert_eq!(w.key(Key::Enter, &env), Out::Run(Job::Protect));
        protect(&env, &mut out).unwrap();
        assert!(fs::read_to_string(&env.config).unwrap().contains("dry_run = false"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn values_are_edited_in_place_and_checked() {
        let (root, env) = fake("wizui-edit");
        let mut w = Wiz::new(&env);
        w.color = false;
        w.go(3);
        // to "Latest power-off"
        while !matches!(w.rows().get(w.sel).map(|r| r.kind.clone()), Some(RowKind::Setting(s)) if s.key == "power_off_ms") {
            w.move_sel(true);
        }
        w.key(Key::Enter, &env);
        for _ in 0..3 {
            w.key(Key::Backspace, &env);
        }
        w.key(Key::Char('6'), &env);
        w.key(Key::Char('0'), &env);
        w.key(Key::Char('0'), &env);
        w.key(Key::Enter, &env);
        assert_eq!(w.pending.get("trigger.power_off_ms").map(String::as_str), Some("600"));
        w.key(Key::Enter, &env);
        for c in "99999".chars() {
            w.key(Key::Char(c), &env);
        }
        w.key(Key::Enter, &env);
        assert_eq!(w.pending.get("trigger.power_off_ms").map(String::as_str), Some("600"), "an invalid value is refused");
        // q with pending values asks twice
        assert_eq!(w.key(Key::Char('q'), &env), Out::Stay);
        assert_eq!(w.key(Key::Char('q'), &env), Out::Quit);
        fs::remove_dir_all(&root).unwrap();
    }
}
