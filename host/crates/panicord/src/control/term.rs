//! A small terminal layer (PLAN.md C25): raw mode on termios, the alternate screen, keys,
//! size; everything restored on every way out (Drop, also while unwinding). std + libc only,
//! like kira's go-tui-slim.

use std::io::{self, Write};

pub struct Raw {
    orig: libc::termios,
    /// The outermost Raw: its saved state is what the panic hook restores.
    outer: bool,
}

/// The terminal state before the outermost Raw, for the panic hook: release builds abort on a
/// panic (`panic = "abort"`), no Drop runs, and the terminal would stay raw, in the alternate
/// screen, with Ctrl+C off.
static SAVED: std::sync::Mutex<Option<libc::termios>> = std::sync::Mutex::new(None);

/// Put the terminal back as it was before raw mode (panic hook; also safe when not raw).
pub fn restore() {
    // try_lock: a panic while the lock is held must not hang the hook
    if let Ok(mut g) = SAVED.try_lock() {
        if let Some(t) = g.take() {
            print!("\x1b[0m\x1b[?25h\x1b[?1049l\r\n");
            let _ = io::stdout().flush();
            // SAFETY: restore the saved termios.
            unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &t) };
        }
    }
}

/// Run `f` from the panic hook, before the earlier hooks and the default report.
pub fn on_panic(f: fn()) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        f();
        prev(info);
    }));
}

impl Raw {
    pub fn enter() -> io::Result<Self> {
        // SAFETY: termios calls on stdin with a zero-initialised struct.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let orig = t;
            t.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
            t.c_iflag &= !(libc::IXON | libc::ICRNL | libc::BRKINT | libc::ISTRIP | libc::INPCK);
            t.c_oflag &= !libc::OPOST;
            t.c_cc[libc::VMIN] = 0;
            t.c_cc[libc::VTIME] = 2; // 0.2 s: a lone ESC is ESC, SIGWINCH is noticed
            if libc::tcsetattr(0, libc::TCSAFLUSH, &t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let outer = {
                let mut g = SAVED.lock().unwrap_or_else(|e| e.into_inner());
                let outer = g.is_none();
                if outer {
                    *g = Some(orig);
                }
                outer
            };
            static HOOK: std::sync::Once = std::sync::Once::new();
            HOOK.call_once(|| on_panic(restore));
            print!("\x1b[?1049h\x1b[?25l");
            io::stdout().flush()?;
            Ok(Self { orig, outer })
        }
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        print!("\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
        // SAFETY: restore the saved termios.
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.orig) };
        if self.outer {
            *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
}

pub fn size() -> Option<(usize, usize)> {
    // SAFETY: TIOCGWINSZ into a zeroed winsize.
    unsafe {
        let mut w: libc::winsize = std::mem::zeroed();
        (libc::ioctl(1, libc::TIOCGWINSZ, &mut w) == 0 && w.ws_col > 0).then_some((w.ws_col as usize, w.ws_row as usize))
    }
}

pub fn is_tty() -> bool {
    // SAFETY: plain calls.
    unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PgUp,
    PgDn,
    Home,
    End,
    Enter,
    Tab,
    Esc,
    Backspace,
    Char(char),
    Ctrl(char),
    /// Nothing within the read timeout.
    None,
}

/// Decode one key from a byte stream (escape sequences of xterm-like terminals).
pub fn decode(b: &[u8]) -> (Key, usize) {
    match b {
        [] => (Key::None, 0),
        [0x1b, b'[', b'A', ..] | [0x1b, b'O', b'A', ..] => (Key::Up, 3),
        [0x1b, b'[', b'B', ..] | [0x1b, b'O', b'B', ..] => (Key::Down, 3),
        [0x1b, b'[', b'C', ..] | [0x1b, b'O', b'C', ..] => (Key::Right, 3),
        [0x1b, b'[', b'D', ..] | [0x1b, b'O', b'D', ..] => (Key::Left, 3),
        [0x1b, b'[', b'H', ..] => (Key::Home, 3),
        [0x1b, b'[', b'F', ..] => (Key::End, 3),
        [0x1b, b'[', b'5', b'~', ..] => (Key::PgUp, 4),
        [0x1b, b'[', b'6', b'~', ..] => (Key::PgDn, 4),
        [0x1b, b'[', ..] => {
            // unknown CSI: skip to its final byte
            let n = b.iter().skip(2).position(|c| (0x40..=0x7e).contains(c)).map(|p| p + 3).unwrap_or(b.len());
            (Key::None, n)
        }
        [0x1b, ..] => (Key::Esc, 1),
        [b'\r' | b'\n', ..] => (Key::Enter, 1),
        [b'\t', ..] => (Key::Tab, 1),
        [0x7f | 0x08, ..] => (Key::Backspace, 1),
        [c @ 1..=26, ..] => (Key::Ctrl((b'a' + c - 1) as char), 1),
        _ => {
            let s = String::from_utf8_lossy(&b[..b.len().min(4)]);
            let c = s.chars().next().unwrap_or('?');
            (Key::Char(c), c.len_utf8().min(b.len()))
        }
    }
}

pub struct Keys {
    buf: Vec<u8>,
}

/// True when stdin has input within `ms` (poll), so a screen can redraw at its own pace
/// instead of blocking in the read timeout.
pub fn input_within(ms: u16) -> bool {
    let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd for the duration of the call.
    unsafe { libc::poll(&mut p, 1, i32::from(ms)) > 0 }
}

impl Keys {
    pub fn new() -> Self {
        Self { buf: vec![] }
    }

    /// Bytes of an earlier read not yet decoded.
    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }

    pub fn read(&mut self) -> Key {
        if self.buf.is_empty() {
            let mut b = [0u8; 64];
            // Straight from fd 0, not io::stdin(): a caller may hold the (non-reentrant) stdin
            // lock - `control` does while a step such as the tuning screen runs - and
            // io::stdin().read() would wait for it forever (2026-11-30: control hung at the
            // first key in the tuning screen, Ctrl+C included).
            // SAFETY: read into a local buffer of its own length.
            let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), b.len()) };
            if n <= 0 {
                return Key::None;
            }
            self.buf.extend_from_slice(&b[..n as usize]);
        }
        let (k, n) = decode(&self.buf);
        self.buf.drain(..n.max(1).min(self.buf.len()));
        k
    }
}

impl Default for Keys {
    fn default() -> Self {
        Self::new()
    }
}

/// Visible width (one column per char; the glyphs used here are all single-width).
pub fn width(s: &str) -> usize {
    s.chars().count()
}

/// Cut or pad to exactly `w` columns.
pub fn fit(s: &str, w: usize) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).take(w).collect();
    let n = width(&out);
    out.extend(std::iter::repeat_n(' ', w.saturating_sub(n)));
    out
}

/// Word-wrap to `w` columns.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = vec![];
    for para in s.split('\n') {
        if para.starts_with("  ") {
            // preformatted (tables): cut, do not reflow
            out.push(para.chars().take(w).collect());
            continue;
        }
        let mut line = String::new();
        for word in para.split_whitespace() {
            if !line.is_empty() && width(&line) + 1 + width(word) > w {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held stdin lock must not block reading keys (the deadlock of 2026-11-30).
    #[test]
    fn keys_read_while_stdin_is_locked() {
        // fd 0 = /dev/null: a read returns at once, so only the lock could make it wait
        let null = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: duplicating a valid descriptor onto 0 (no other test reads stdin).
        assert!(unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&null), 0) } == 0);
        let lock = io::stdin().lock();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut k = Keys::new();
            tx.send(k.read()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "Keys::read waited for the stdin lock");
        drop(lock);
    }

    #[test]
    fn keys_and_layout() {
        assert_eq!(decode(b"\x1b[A"), (Key::Up, 3));
        assert_eq!(decode(b"\x1b[6~x"), (Key::PgDn, 4));
        assert_eq!(decode(b"\x1b"), (Key::Esc, 1));
        assert_eq!(decode(b"\x03"), (Key::Ctrl('c'), 1));
        assert_eq!(decode("ü".as_bytes()), (Key::Char('ü'), 2));
        assert_eq!(decode(b"\x1b[1;5Cq").1, 6);
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("abcdef", 3), "abc");
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("  bit  function", 8), vec!["  bit  f"]);
    }
}
