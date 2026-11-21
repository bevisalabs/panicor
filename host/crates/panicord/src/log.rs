//! Minimal stderr logging. Under systemd (JOURNAL_STREAM set) lines carry sd-daemon
//! priority prefixes so journald assigns the right level.

use std::io::Write;
use std::sync::OnceLock;

fn journal() -> bool {
    static J: OnceLock<bool> = OnceLock::new();
    *J.get_or_init(|| std::env::var_os("JOURNAL_STREAM").is_some())
}

fn emit(prio: u8, tag: &str, msg: &str) {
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
