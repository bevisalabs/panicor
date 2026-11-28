//! Minimal stderr logging. Under systemd (JOURNAL_STREAM set) lines carry sd-daemon
//! priority prefixes so journald assigns the right level.

use std::io::Write;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

fn journal() -> bool {
    static J: OnceLock<bool> = OnceLock::new();
    *J.get_or_init(|| std::env::var_os("JOURNAL_STREAM").is_some())
}

/// While set, log lines go here instead of stderr (a full-screen UI that runs the daemon's
/// code in-process, PLAN.md C27).
static CAPTURE: Mutex<Option<Sender<String>>> = Mutex::new(None);

/// Send log lines to `to` (None: back to stderr).
pub fn capture(to: Option<Sender<String>>) {
    *CAPTURE.lock().unwrap_or_else(|e| e.into_inner()) = to;
}

fn emit(prio: u8, tag: &str, msg: &str) {
    if let Some(tx) = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(format!("{tag}: {msg}"));
        return;
    }
    let mut e = std::io::stderr().lock();
    let _ = if journal() { writeln!(e, "<{prio}>{msg}") } else { writeln!(e, "panicord {tag}: {msg}") };
}

pub fn error(msg: &str) {
    emit(3, "error", msg);
}

pub fn warn(msg: &str) {
    emit(4, "warn", msg);
}

pub fn info(msg: &str) {
    emit(6, "info", msg);
}
