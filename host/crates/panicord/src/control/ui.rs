//! `panicorctl control` (PLAN.md C25): full screen on a terminal (sections left, steps and
//! detail right), numbered line menus with `--lines` or on small/dumb terminals, and the
//! analysis with the recommended step when there is no terminal at all.

use std::io::{self, BufRead, Write};

use super::facts::{self, Env, Facts, Level};
use super::steps::{self, Io, State, Step, SECTIONS};
use super::term::{self, fit, wrap, Key, Keys, Raw};
use super::tune::ChanInput;

struct Ui {
    facts: Facts,
    steps: Vec<Step>,
    sec: usize,
    sel: usize,
    on_steps: bool,
    scroll: usize,
    search: Option<String>,
    typing: bool,
    msg: String,
    color: bool,
    /// Expert level (docs/control-concept.md §5); remembered in control.toml.
    expert: bool,
    /// Where the preference is kept (control.toml under the system root).
    prefs: std::path::PathBuf,
}

/// UI preferences only, never security settings (docs/control-concept.md §2).
const PREFS: &str = super::prefs::PATH;

pub fn expert_level(env: &Env) -> bool {
    super::prefs::get(env, "level").as_deref() == Some("expert")
}

pub fn set_expert_level(path: &std::path::Path, on: bool) -> Result<(), String> {
    super::prefs::set(path, "level", if on { "expert" } else { "standard" })
}

const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const INV: &str = "\x1b[7m";
const RESET: &str = "\x1b[0m";

fn mark(s: &State) -> &'static str {
    match s {
        State::Done => "[x]",
        State::Open => "[ ]",
        State::Blocked(_) => "[-]",
        State::Dirty => "[!]",
        State::Info => " · ",
    }
}

fn mark_color(s: &State) -> &'static str {
    match s {
        State::Done => GREEN,
        State::Open => YELLOW,
        State::Blocked(_) => DIM,
        State::Dirty => RED,
        State::Info => "",
    }
}

fn level_color(l: Level) -> &'static str {
    match l {
        Level::Ok => GREEN,
        Level::Warn => YELLOW,
        Level::Bad => RED,
        Level::Info => "",
    }
}

impl Ui {
    fn new(env: &Env) -> Self {
        let facts = facts::gather(env);
        let steps = steps::build(&facts, env);
        let color = std::env::var_os("NO_COLOR").is_none();
        Self { facts, steps, sec: 0, sel: 0, on_steps: false, scroll: 0, search: None, typing: false, msg: String::new(), color, expert: expert_level(env), prefs: env.path(PREFS) }
    }

    fn refresh(&mut self, env: &Env) {
        self.facts = facts::gather(env);
        self.steps = steps::build(&self.facts, env);
        self.sel = self.sel.min(self.visible().len().saturating_sub(1));
    }

    fn paint(&self, style: &str, text: String) -> String {
        if self.color && !style.is_empty() { format!("{style}{text}{RESET}") } else { text }
    }

    /// Steps shown on the right: the section's, the Overview's (open first, the recommended on
    /// top) or the search hits.
    fn visible(&self) -> Vec<usize> {
        if let Some(q) = self.search.as_ref().filter(|q| !q.is_empty()) {
            let q = q.to_lowercase();
            return (0..self.steps.len())
                .filter(|&i| {
                    let s = &self.steps[i];
                    (self.expert || !s.expert) && (s.title.to_lowercase().contains(&q) || s.explain.to_lowercase().contains(&q) || s.key.contains(&q))
                })
                .collect();
        }
        let name = SECTIONS[self.sec];
        if name == "Overview" {
            let mut v: Vec<usize> = (0..self.steps.len())
                .filter(|&i| matches!(self.steps[i].state, State::Open | State::Dirty) && self.steps[i].key != "sysrq_off" && (self.expert || !self.steps[i].expert))
                .collect();
            if let Some(r) = steps::recommended(&self.steps) {
                if let Some(p) = v.iter().position(|&i| self.steps[i].key == r.key) {
                    let x = v.remove(p);
                    v.insert(0, x);
                }
            }
            return v;
        }
        (0..self.steps.len()).filter(|&i| self.steps[i].section == name && (self.expert || !self.steps[i].expert)).collect()
    }

    fn header(&self) -> String {
        let h = &self.facts.header;
        let mut s = format!(
            " panicor {} · {} · panicord: {} · Secure Boot {} · lockdown {} · {}",
            h.version,
            h.host,
            h.daemon,
            h.secure_boot,
            h.lockdown,
            if self.expert { "Expert" } else { "Standard" }
        );
        if !h.reboot_needed.is_empty() {
            s += &format!(" · reboot needed ({})", h.reboot_needed.len());
        }
        s
    }

    fn facts_lines(&self, w: usize) -> Vec<String> {
        let name = SECTIONS[self.sec];
        let items: Vec<&facts::Item> = if name == "Overview" || self.search.is_some() {
            self.facts.sections.iter().flat_map(|s| &s.items).filter(|i| matches!(i.level, Level::Warn | Level::Bad)).collect()
        } else {
            self.facts.sections.iter().filter(|s| s.name == name).flat_map(|s| &s.items).collect()
        };
        let mut out = vec![];
        if name == "Overview" {
            for r in &self.facts.header.reboot_needed {
                out.push(self.paint(YELLOW, fit(&format!("reboot needed for {r}"), w)));
            }
            if items.is_empty() {
                out.push(self.paint(GREEN, fit("nothing to warn about", w)));
            }
        }
        for i in items {
            let line = format!("{:<5} {}: {}", i.level.as_str(), i.label, i.value);
            out.push(self.paint(level_color(i.level), fit(&line, w)));
            if !i.detail.is_empty() {
                for l in wrap(&i.detail, w.saturating_sub(6)) {
                    out.push(fit(&format!("      {l}"), w));
                }
            }
        }
        out
    }

    fn detail(&self, w: usize) -> Vec<String> {
        let v = self.visible();
        let mut out = vec![];
        if let Some(&i) = v.get(self.sel) {
            let s = &self.steps[i];
            out.push(self.paint(BOLD, fit(&s.title, w)));
            let state = match &s.state {
                State::Done => "done".to_string(),
                State::Open => "open".into(),
                State::Blocked(r) => format!("blocked: {r}"),
                State::Dirty => "changed, active after a reboot".into(),
                State::Info => "available".into(),
            };
            out.push(self.paint(mark_color(&s.state), fit(&state, w)));
            out.extend(wrap(&s.explain, w).into_iter().map(|l| fit(&l, w)));
            if !s.command.is_empty() {
                out.push(self.paint(DIM, fit(&format!("equals: {}", s.command), w)));
            }
            if let Some(d) = &s.danger {
                out.extend(wrap(&format!("! {d}"), w).into_iter().map(|l| self.paint(YELLOW, fit(&l, w))));
            }
            out.push(fit("", w));
        }
        out.push(self.paint(DIM, fit(if SECTIONS[self.sec] == "Overview" { "— what needs attention —" } else { "— this machine —" }, w)));
        out.extend(self.facts_lines(w));
        out
    }

    fn render(&self, w: usize, h: usize) -> Vec<String> {
        let mut lines = vec![self.paint(INV, fit(&self.header(), w))];
        let body = h.saturating_sub(2);
        let v = self.visible();
        let rec = steps::recommended(&self.steps).map(|s| s.key.clone());
        let step_line = |idx: usize, i: usize, width: usize| {
            let s = &self.steps[i];
            let star = if Some(&s.key) == rec.as_ref() { "»" } else { " " };
            let text = fit(&format!("{star}{} {}", mark(&s.state), s.title), width);
            if self.on_steps && idx == self.sel { self.paint(INV, text) } else { self.paint(mark_color(&s.state), text) }
        };
        let wide = w >= 72;
        if wide {
            let lw = 22;
            let rw = w - lw - 3;
            let mut left: Vec<String> = SECTIONS
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let warn = self.facts.sections.iter().filter(|s| s.name == *name).flat_map(|s| &s.items).filter(|i| matches!(i.level, Level::Warn | Level::Bad)).count();
                    let t = fit(&format!(" {name}{}", if warn > 0 { format!(" ({warn})") } else { String::new() }), lw);
                    if i == self.sec && self.search.is_none() {
                        self.paint(if self.on_steps { BOLD } else { INV }, t)
                    } else {
                        t
                    }
                })
                .collect();
            if let Some(q) = &self.search {
                left.push(fit("", lw));
                left.push(self.paint(INV, fit(&format!(" /{q}{}", if self.typing { "_" } else { "" }), lw)));
            }
            let steps_h = (v.len() + 1).min(body / 2).max(3);
            let mut right: Vec<String> = v.iter().enumerate().skip(self.sel.saturating_sub(steps_h.saturating_sub(2))).take(steps_h - 1).map(|(idx, &i)| step_line(idx, i, rw)).collect();
            if v.is_empty() {
                right.push(self.paint(GREEN, fit(" nothing open here", rw)));
            }
            right.push(fit("", rw));
            right.extend(self.detail(rw).into_iter().skip(self.scroll));
            for r in 0..body {
                let l = left.get(r).cloned().unwrap_or_else(|| fit("", lw));
                let rr = right.get(r).cloned().unwrap_or_else(|| fit("", rw));
                lines.push(format!("{l} │ {rr}"));
            }
        } else {
            // narrow: one pane at a time
            let mut pane: Vec<String> = if self.on_steps {
                let mut p: Vec<String> = v.iter().enumerate().map(|(idx, &i)| step_line(idx, i, w)).collect();
                p.push(fit("", w));
                p.extend(self.detail(w).into_iter().skip(self.scroll));
                p
            } else {
                SECTIONS.iter().enumerate().map(|(i, n)| if i == self.sec { self.paint(INV, fit(n, w)) } else { fit(n, w) }).collect()
            };
            pane.resize(body, fit("", w));
            lines.extend(pane);
        }
        let help = if self.typing {
            "type to search · Enter keep · Esc cancel".to_string()
        } else if self.msg.is_empty() {
            "↑↓ move · → steps · Enter run · ← back · / search · r look again · PgUp/PgDn scroll · q quit".to_string()
        } else {
            self.msg.clone()
        };
        lines.push(self.paint(DIM, fit(&help, w)));
        lines
    }

    /// Returns the step to run, if Enter was pressed on one; false = quit.
    fn key(&mut self, k: Key) -> Result<Option<usize>, ()> {
        let n = self.visible().len();
        if self.typing {
            match k {
                Key::Enter => self.typing = false,
                Key::Esc => {
                    self.typing = false;
                    self.search = None;
                }
                Key::Backspace => {
                    if let Some(q) = &mut self.search {
                        q.pop();
                    }
                }
                Key::Char(c) => self.search.get_or_insert_with(String::new).push(c),
                _ => {}
            }
            self.sel = 0;
            self.on_steps = self.search.is_some();
            return Ok(None);
        }
        self.msg.clear();
        match k {
            Key::Char('q') | Key::Ctrl('c') => return Err(()),
            Key::Esc if !self.on_steps && self.search.is_none() => return Err(()),
            Key::Char('/') => {
                self.typing = true;
                self.search = Some(String::new());
            }
            Key::Char('?') => self.msg = "Enter runs a step (it asks before changing anything) · x Standard/Expert · [x] done [ ] open [-] blocked [!] needs a reboot · » recommended".into(),
            Key::Char('x') => {
                self.expert = !self.expert;
                self.sel = 0;
                self.scroll = 0;
                let level = if self.expert { "Expert" } else { "Standard" };
                self.msg = match set_expert_level(&self.prefs, self.expert) {
                    Ok(()) => format!("{level} level"),
                    Err(e) => format!("{level} level (not remembered: {e})"),
                };
            }
            Key::Up | Key::Char('k') => {
                if self.on_steps {
                    self.sel = self.sel.saturating_sub(1);
                } else {
                    self.sec = self.sec.saturating_sub(1);
                    self.sel = 0;
                }
                self.scroll = 0;
            }
            Key::Down | Key::Char('j') => {
                if self.on_steps {
                    self.sel = (self.sel + 1).min(n.saturating_sub(1));
                } else {
                    self.sec = (self.sec + 1).min(SECTIONS.len() - 1);
                    self.sel = 0;
                }
                self.scroll = 0;
            }
            Key::Right | Key::Tab | Key::Char('l') if !self.on_steps => self.on_steps = true,
            Key::Enter if !self.on_steps => self.on_steps = true,
            Key::Left | Key::Char('h') | Key::Esc => {
                self.on_steps = false;
                self.search = None;
            }
            Key::PgDn => self.scroll += 10,
            Key::PgUp => self.scroll = self.scroll.saturating_sub(10),
            Key::Enter => return Ok(self.visible().get(self.sel).copied()),
            _ => {}
        }
        Ok(None)
    }
}

fn run_step(ui: &mut Ui, env: &Env, i: usize) -> String {
    let s = ui.steps[i].clone();
    println!("\n== {} ==", s.title);
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut out = io::stdout();
    let r = steps::run(&s, env, &ui.facts, &mut Io { input: &mut input, out: &mut out, lines: None });
    let line = match &r {
        Ok(m) if m.is_empty() => format!("{}: done", s.title),
        Ok(m) => format!("{}: {m}", s.title),
        Err(e) => format!("{}: FAILED: {e}", s.title),
    };
    println!("{line}");
    line
}

fn full_screen(env: &Env) -> io::Result<()> {
    let mut ui = Ui::new(env);
    loop {
        let raw = Raw::enter()?;
        let mut keys = Keys::new();
        let run = loop {
            let (w, h) = term::size().unwrap_or((80, 24));
            let frame = ui.render(w, h);
            // each line cleared to its end, the rest of the screen below: a shorter frame leaves
            // nothing of the previous one
            print!("\x1b[H{}\x1b[J", frame.iter().map(|l| format!("{l}\x1b[K")).collect::<Vec<_>>().join("\r\n"));
            io::stdout().flush()?;
            match keys.read() {
                Key::None => continue,
                Key::Ctrl('l') => print!("\x1b[2J"),
                Key::Char('r') if !ui.typing => {
                    ui.refresh(env);
                    ui.msg = "looked again".into();
                }
                k => match ui.key(k) {
                    Err(()) => {
                        drop(raw);
                        return Ok(());
                    }
                    Ok(Some(i)) => break i,
                    Ok(None) => {}
                },
            }
        };
        drop(raw);
        let line = run_step(&mut ui, env, run);
        print!("\nPress Enter to go back ");
        io::stdout().flush()?;
        let mut l = String::new();
        io::stdin().read_line(&mut l)?;
        ui.refresh(env);
        ui.msg = line;
    }
}

/// Numbered menus on stdin/stdout (`--lines`, small or dumb terminals, scripted tests).
pub fn lines(env: &Env, input: &mut ChanInput, out: &mut dyn Write) -> io::Result<()> {
    // an incomplete setup starts with the wizard (docs/control-concept.md §2)
    let f = facts::gather(env);
    if !super::wizard::complete(&f, env, &steps::build(&f, env)) {
        let rx = input.receiver();
        match super::wizard::run(env, &mut Io { input, out, lines: Some(rx) }, None) {
            Ok(m) => writeln!(out, "{m}")?,
            Err(e) => writeln!(out, "setup: {e}")?,
        }
    }
    loop {
        let f = facts::gather(env);
        let expert = expert_level(env);
        // Standard hides the Expert steps (numbers and keys stay those of the full list)
        let st = steps::build(&f, env);
        writeln!(out, "\n{} · {}", facts::text(&f).lines().next().unwrap_or(""), if expert { "Expert" } else { "Standard" })?;
        let mut cur = "";
        for (n, s) in st.iter().enumerate().filter(|(_, s)| expert || !s.expert) {
            if s.section != cur {
                cur = s.section;
                writeln!(out, "{cur}")?;
            }
            let extra = match &s.state {
                State::Blocked(r) => format!("  ({r})"),
                _ => String::new(),
            };
            writeln!(out, "  {:>3} {} {}{extra}   [{}]", n + 1, mark(&s.state), s.title, s.key)?;
        }
        if let Some(r) = steps::recommended(&st) {
            writeln!(out, "Recommended: {} [{}]", r.title, r.key)?;
        }
        write!(out, "Number or [key] (s = status, x = Standard/Expert, q = quit): ")?;
        out.flush()?;
        let mut l = String::new();
        if input.read_line(&mut l)? == 0 {
            return Ok(());
        }
        let l = l.trim();
        let pick = match l {
            "q" | "quit" => return Ok(()),
            "" => continue,
            "s" => {
                writeln!(out, "{}", facts::text(&f))?;
                continue;
            }
            "x" => {
                match set_expert_level(&env.path(PREFS), !expert) {
                    Ok(()) => writeln!(out, "{} level", if expert { "Standard" } else { "Expert" })?,
                    Err(e) => writeln!(out, "not changed: {e}")?,
                }
                continue;
            }
            _ => l.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|&n| n < st.len()).or_else(|| st.iter().position(|s| s.key == l)),
        };
        let Some(i) = pick else {
            writeln!(out, "no such step: {l}")?;
            continue;
        };
        writeln!(out, "== {} ==", st[i].title)?;
        let rx = input.receiver();
        let r = steps::run(&st[i], env, &f, &mut Io { input, out, lines: Some(rx) });
        match r {
            Ok(m) => writeln!(out, "{}: {}", st[i].title, if m.is_empty() { "done" } else { &m })?,
            Err(e) => writeln!(out, "{}: FAILED: {e}", st[i].title)?,
        }
    }
}

/// The line menus on this process's stdin: one reader thread for the whole session.
fn lines_on_stdin(env: &Env) -> io::Result<()> {
    let rx = super::tune::input_lines(io::BufReader::new(io::stdin()));
    lines(env, &mut ChanInput::new(&rx), &mut io::stdout())
}

/// `panicorctl control [--lines]`.
pub fn control(env: &Env, line_mode: bool) -> io::Result<()> {
    term::on_panic(|| {
        term::restore();
        if steps::PANICORD_STOPPED_FOR_TUNING.load(std::sync::atomic::Ordering::SeqCst) {
            let ok = std::process::Command::new("systemctl").args(["start", "panicord"]).status().is_ok_and(|s| s.success());
            eprintln!("\npanicorctl control failed while tuning; panicord {}", if ok { "started again" } else { "could NOT be started again: the machine is NOT protected" });
        }
    });
    let dumb = std::env::var("TERM").map(|t| t == "dumb").unwrap_or(true);
    let small = term::size().is_none_or(|(w, h)| w < 40 || h < 12);
    if line_mode {
        return lines_on_stdin(env);
    }
    if !term::is_tty() {
        let f = facts::gather(env);
        print!("{}", facts::text(&f));
        if let Some(r) = steps::recommended(&steps::build(&f, env)) {
            println!("\nRecommended next step: {} ({})", r.title, if r.command.is_empty() { r.key.clone() } else { r.command.clone() });
        }
        println!("(no terminal: run panicorctl control on a terminal, or --lines for menus)");
        return Ok(());
    }
    if dumb || small {
        return lines_on_stdin(env);
    }
    // an incomplete setup starts with the wizard (docs/control-concept.md §2)
    let f = facts::gather(env);
    if !super::wizard::complete(&f, env, &steps::build(&f, env)) {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut out = io::stdout();
        match super::wizard::run(env, &mut Io { input: &mut input, out: &mut out, lines: None }, None) {
            Ok(m) => println!("{m}"),
            Err(e) => println!("setup: {e}"),
        }
        let mut l = String::new();
        print!("Enter opens the overview, q quits: ");
        io::Write::flush(&mut out)?;
        input.read_line(&mut l)?;
        if l.trim() == "q" {
            return Ok(());
        }
    }
    full_screen(env)
}

#[cfg(test)]
mod tests {
    use super::super::facts::tests::fake;
    use super::*;

    #[test]
    fn frames_fit_the_terminal_and_navigation_works() {
        let (root, env) = fake("ui");
        let mut ui = Ui::new(&env);
        ui.color = false;
        for (w, h) in [(120, 40), (80, 24), (60, 20)] {
            let f = ui.render(w, h);
            assert_eq!(f.len(), h, "{w}x{h}");
            assert!(f.iter().all(|l| term::width(l) == w), "{w}x{h}: {:?}", f.iter().map(|l| term::width(l)).collect::<Vec<_>>());
        }
        let f = ui.render(120, 40).join("\n");
        assert!(f.contains("Overview") && f.contains("Hardening") && f.contains("»"), "{f}");
        // into Hardening, then the steps
        for _ in 0..7 {
            ui.key(Key::Down).unwrap();
        }
        assert_eq!(SECTIONS[ui.sec], "Hardening");
        ui.key(Key::Right).unwrap();
        let f = ui.render(120, 40).join("\n");
        assert!(f.contains("init_on_free") && f.contains("kernel.sysrq"), "{f}");
        // search
        ui.key(Key::Char('/')).unwrap();
        for c in "watchdog".chars() {
            ui.key(Key::Char(c)).unwrap();
        }
        ui.key(Key::Enter).unwrap();
        assert!(ui.visible().iter().all(|&i| { let s = &ui.steps[i]; (s.title.clone() + &s.explain + &s.key).to_lowercase().contains("watchdog") }));
        assert!(ui.key(Key::Char('q')).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    /// Every step of every section can be selected and drawn (2026-11-30: control hung when
    /// moving from gyro to accel in the Detection section).
    #[test]
    fn every_step_of_every_section_renders() {
        let (root, env) = fake("ui-all");
        let (tx, rx) = std::sync::mpsc::channel();
        let env2 = Env { root: env.root.clone(), config: env.config.clone(), live: env.live };
        std::thread::spawn(move || {
            let mut ui = Ui::new(&env2);
            ui.color = false;
            for sec in 0..SECTIONS.len() {
                while ui.sec > 0 {
                    ui.key(Key::Left).unwrap();
                    ui.key(Key::Up).unwrap();
                }
                for _ in 0..sec {
                    ui.key(Key::Down).unwrap();
                }
                ui.key(Key::Right).unwrap();
                for n in 0..40 {
                    let _ = ui.render(120, 40);
                    tx.send(format!("{} step {n}", SECTIONS[sec])).unwrap();
                    ui.key(Key::Down).unwrap();
                }
                ui.key(Key::Left).unwrap();
            }
            tx.send("done".into()).unwrap();
        });
        let mut last = String::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(m) if m == "done" => break,
                Ok(m) => last = m,
                Err(_) => panic!("control hangs after: {last}"),
            }
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// docs/control-concept.md §5: Standard hides the Expert values unless changed; x switches
    /// and is remembered.
    #[test]
    fn expert_level_shows_more_and_is_remembered() {
        let (root, env) = fake("expert");
        let shown = |ui: &Ui, key: &str| {
            let mut ui2 = Ui { sec: SECTIONS.iter().position(|s| *s == "Device").unwrap(), ..Ui::new(&env) };
            ui2.expert = ui.expert;
            ui2.visible().iter().any(|&i| ui2.steps[i].key == key)
        };
        let mut ui = Ui::new(&env);
        assert!(!ui.expert && !shown(&ui, "set:link.timeout_ms"));
        ui.key(Key::Char('x')).unwrap();
        assert!(ui.expert && shown(&ui, "set:link.timeout_ms"));
        assert!(Ui::new(&env).expert, "remembered in control.toml");
        ui.key(Key::Char('x')).unwrap();
        assert!(!Ui::new(&env).expert);
        // an Expert value changed from its default stays visible in Standard, marked
        let cfg = fs::read_to_string(&env.config).unwrap().replace("timeout_ms = 300", "timeout_ms = 250");
        fs::write(&env.config, cfg).unwrap();
        let ui = Ui::new(&env);
        assert!(shown(&ui, "set:link.timeout_ms"));
        assert!(ui.steps.iter().any(|s| s.key == "set:link.timeout_ms" && s.title.contains("changed (expert)")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn line_menus_run_a_step_by_key() {
        let (root, env) = fake("lines");
        let rx = super::super::tune::input_lines(io::Cursor::new(b"\nq\nset:trigger.retry_ms\n900\nyes\ny\nq\n".to_vec()));
        let mut out = Vec::new();
        lines(&env, &mut ChanInput::new(&rx), &mut out).unwrap();
        let o = String::from_utf8(out).unwrap();
        // an incomplete setup opens the wizard first (left with q after the system check)
        assert!(o.contains("1/12 System check") && o.contains("setup step(s) still open"), "{o}");
        assert!(o.contains("Recommended:") && o.contains("+ retry_ms = 900"), "{o}");
        assert!(fs::read_to_string(&env.config).unwrap().contains("retry_ms = 900"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// `control --lines` without a terminal: the tuning step reads its commands from the
    /// menu's own input (it used to start a second stdin reader that waited for the menu's
    /// lock: `q` was never seen, the step ran its 60 s and then waited 600 s at the prompt).
    #[test]
    fn line_menus_hand_their_input_to_the_tuning_step() {
        let (root, env) = fake("lines-tune");
        let rx = super::super::tune::input_lines(io::Cursor::new(b"\nq\ntune\nq\nn\nq\n".to_vec()));
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let r = lines(&env, &mut ChanInput::new(&rx), &mut out);
            let _ = tx.send((r.is_ok(), String::from_utf8(out).unwrap()));
        });
        let (ok, o) = done.recv_timeout(std::time::Duration::from_secs(30)).expect("the tuning step did not see its input");
        assert!(ok && o.contains("dry-run tuning"), "{o}");
        fs::remove_dir_all(&root).unwrap();
    }

    use std::fs;
}
