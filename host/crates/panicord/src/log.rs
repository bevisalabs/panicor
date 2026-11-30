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

/// To the capture, if any. A capture whose receiver is gone (the screen ended without
/// `capture(None)`, e.g. it panicked) is dropped: the line and the next ones go to stderr.
fn deliver(capture: &mut Option<Sender<String>>, line: impl FnOnce() -> String) -> bool {
    match capture.as_ref() {
        Some(tx) if tx.send(line()).is_ok() => true,
        Some(_) => {
            *capture = None;
            false
        }
        None => false,
    }
}

fn emit(prio: u8, tag: &str, msg: &str) {
    if deliver(&mut CAPTURE.lock().unwrap_or_else(|e| e.into_inner()), || format!("{tag}: {msg}")) {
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

#[cfg(test)]
mod tests {
    /// A capture whose receiver is gone does not swallow later lines.
    #[test]
    fn a_dead_capture_falls_back_to_stderr() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Some(tx);
        assert!(super::deliver(&mut c, || "one".into()));
        assert_eq!(rx.recv().unwrap(), "one");
        drop(rx);
        assert!(!super::deliver(&mut c, || "two".into()));
        assert!(c.is_none());
    }
}
