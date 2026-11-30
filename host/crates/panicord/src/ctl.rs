//! Coordinated reboot and power-off (PLAN.md C20).
//!
//! `panicorctl reboot|poweroff` announces the shutdown over a Unix socket in the state
//! directory (`/run/panicor/ctl`, 0600). The kernel tells us the peer's uid (SO_PEERCRED);
//! only root is accepted. An announcement is confirmed once systemd has queued the matching
//! target (`reboot.target` / `poweroff.target`), and expires if that does not happen within
//! [`ANNOUNCE_TTL`]. A stop signal during a confirmed shutdown disarms cleanly; any other stop
//! during a shutdown still triggers. A confirmed shutdown that takes longer than
//! `system.shutdown_cap_s` triggers.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const SOCKET: &str = "ctl";
pub const ANNOUNCE_TTL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Reboot,
    Poweroff,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reboot" => Some(Self::Reboot),
            "poweroff" => Some(Self::Poweroff),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reboot => "reboot",
            Self::Poweroff => "poweroff",
        }
    }
}

/// Which shutdown systemd has queued right now (None: none, or halt/kexec/soft-reboot).
pub type QueuedProbe = Box<dyn Fn() -> Option<Kind> + Send + Sync>;

/// Start the orderly shutdown through PID 1 itself (root only). Inhibitors are logind's: with
/// panicord's own block inhibitor active, logind refuses even root's `systemctl reboot -i`
/// (systemd 257: "Access denied"); PID 1 runs the same shutdown logind would start.
pub fn start_shutdown(kind: Kind) -> std::process::Command {
    let mut c = Command::new("systemctl");
    c.args(["start", &format!("{}.target", kind.as_str()), "--job-mode=replace-irreversibly", "--no-block"]);
    c
}

/// `systemctl list-jobs`: the queued reboot.target / poweroff.target job.
pub fn systemd_queued() -> Option<Kind> {
    let out = Command::new("systemctl")
        .args(["list-jobs", "--no-legend", "--plain"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let has = |t: &str| text.split_whitespace().any(|w| w == t);
    if has("reboot.target") {
        Some(Kind::Reboot)
    } else if has("poweroff.target") {
        Some(Kind::Poweroff)
    } else {
        None
    }
}

#[derive(Default)]
struct State {
    announced: Option<(Kind, Instant)>,
    confirmed: Option<(Kind, Instant)>,
    /// The link as panicord sees it (`link` request, PLAN.md C34 #8): `key=value` pairs.
    link: String,
    /// A physical event reported while armed (`suspend` from the systemd-sleep hook, C36;
    /// `ctrl-alt-del` from its unit, C37); the armed loop triggers on it.
    physical: Option<Physical>,
}

pub struct Coordination {
    state: Mutex<State>,
    queued: QueuedProbe,
    poll: Duration,
}

impl Coordination {
    pub fn new(queued: QueuedProbe) -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(State::default()), queued, poll: Duration::from_millis(100) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Note a shutdown announced by root (or by panicord itself for the power button) and
    /// watch for systemd to queue it.
    pub fn announce(self: &Arc<Self>, kind: Kind) {
        let now = Instant::now();
        self.lock().announced = Some((kind, now));
        let me = self.clone();
        let _ = thread::Builder::new().name("panicor-announce".into()).spawn(move || {
            while now.elapsed() < ANNOUNCE_TTL {
                if (me.queued)() == Some(kind) {
                    let mut s = me.lock();
                    if s.announced == Some((kind, now)) {
                        s.confirmed = Some((kind, Instant::now()));
                        crate::log::warn(&format!("coordinated {}: systemd queued it, disarm on stop", kind.as_str()));
                    }
                    return;
                }
                thread::sleep(me.poll);
            }
            let mut s = me.lock();
            if s.announced == Some((kind, now)) && s.confirmed.is_none() {
                s.announced = None;
                crate::log::warn(&format!("announced {} did not follow within {ANNOUNCE_TTL:?}: dropped", kind.as_str()));
            }
        });
    }

    /// The physical event reported while armed, if any (the armed loop triggers on it).
    pub fn physical(&self) -> Option<Physical> {
        self.lock().physical
    }

    pub fn set_link(&self, line: String) {
        self.lock().link = line;
    }

    pub fn link(&self) -> String {
        self.lock().link.clone()
    }

    /// The confirmed shutdown and since when it runs.
    pub fn confirmed(&self) -> Option<(Kind, Instant)> {
        self.lock().confirmed
    }
}

fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt into a correctly sized ucred.
    let rc = unsafe {
        libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// The control socket; removed again when dropped.
pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Server {
    /// `armed`: whether panicord is armed right now. `allowed_uid`: 0 in production.
    pub fn start(dir: &Path, coord: Arc<Coordination>, armed: Arc<AtomicBool>, allowed_uid: u32) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let path = dir.join(SOCKET);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        thread::Builder::new().name("panicor-ctl".into()).spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(c) = conn {
                    let _ = handle(c, &coord, &armed, allowed_uid);
                }
            }
        })?;
        Ok(Self { path, stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.path); // wake the accept loop
        let _ = fs::remove_file(&self.path);
    }
}

/// How long a physical event's request waits for the trigger.
pub const PHYSICAL_WAIT: Duration = Duration::from_secs(5);

/// A physical event a systemd hook reports to panicord; while armed each one triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Physical {
    /// A suspend is starting (systemd-sleep hook).
    Suspend,
    /// Ctrl-Alt-Del (`ctrl-alt-del.target`): a keyboard is physical access too.
    CtrlAltDel,
}

impl Physical {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "suspend" => Some(Self::Suspend),
            "ctrl-alt-del" => Some(Self::CtrlAltDel),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::CtrlAltDel => "ctrl-alt-del",
        }
    }

    pub fn what(self) -> &'static str {
        match self {
            Self::Suspend => "a suspend is starting",
            Self::CtrlAltDel => "Ctrl-Alt-Del pressed",
        }
    }
}

fn handle(mut c: UnixStream, coord: &Arc<Coordination>, armed: &AtomicBool, allowed_uid: u32) -> io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(2)))?;
    let uid = peer_uid(&c)?;
    let mut line = String::new();
    BufReader::new(&c).take(64).read_line(&mut line)?;
    let reply = match line.split_whitespace().collect::<Vec<_>>().as_slice() {
        _ if uid != allowed_uid => {
            crate::log::warn(&format!("control socket: uid {uid} refused"));
            "denied".to_string()
        }
        ["status"] => if armed.load(Ordering::SeqCst) { "armed" } else { "disarmed" }.into(),
        ["link"] => coord.link(),
        // A physical event while armed: systemd-sleep's hook (C36) or Ctrl-Alt-Del (C37).
        // The reply comes once panicord is no longer armed (for real the machine is off by
        // then), so the caller holds the suspend or the reboot until the trigger ran.
        [ev] if Physical::parse(ev).is_some() => match Physical::parse(ev) {
            _ if !armed.load(Ordering::SeqCst) => "disarmed".into(),
            Some(p) => {
                crate::log::warn(&format!("{} while armed", p.what()));
                coord.lock().physical = Some(p);
                let end = Instant::now() + PHYSICAL_WAIT;
                while armed.load(Ordering::SeqCst) && Instant::now() < end {
                    thread::sleep(Duration::from_millis(10));
                }
                if armed.load(Ordering::SeqCst) { "still armed".into() } else { "triggered".into() }
            }
            None => unreachable!(),
        },
        ["announce", k] => match Kind::parse(k) {
            Some(_) if !armed.load(Ordering::SeqCst) => "disarmed".into(),
            Some(kind) => {
                crate::log::warn(&format!("coordinated {} announced by root", kind.as_str()));
                coord.announce(kind);
                "ok".into()
            }
            None => "error: unknown kind".into(),
        },
        _ => "error: unknown command".into(),
    };
    writeln!(c, "{reply}")
}

/// Client side (panicorctl): one request, one reply line. None if panicord is not listening.
pub fn request(dir: &Path, line: &str) -> Option<String> {
    request_within(dir, line, Duration::from_secs(3))
}

/// The same with its own wait for the reply (a physical event waits for the trigger).
pub fn request_within(dir: &Path, line: &str, wait: Duration) -> Option<String> {
    let mut c = UnixStream::connect(dir.join(SOCKET)).ok()?;
    c.set_read_timeout(Some(wait)).ok()?;
    writeln!(c, "{line}").ok()?;
    let mut reply = String::new();
    BufReader::new(&c).read_line(&mut reply).ok()?;
    Some(reply.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU8;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panicor-ctl-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// 0 = nothing queued, 1 = reboot, 2 = poweroff
    fn probe(q: Arc<AtomicU8>) -> QueuedProbe {
        Box::new(move || match q.load(Ordering::SeqCst) {
            1 => Some(Kind::Reboot),
            2 => Some(Kind::Poweroff),
            _ => None,
        })
    }

    #[test]
    fn root_announcement_is_confirmed_when_systemd_queues_it() {
        let d = dir("ok");
        let q = Arc::new(AtomicU8::new(0));
        let coord = Coordination::new(probe(q.clone()));
        let armed = Arc::new(AtomicBool::new(true));
        let me = unsafe { libc::geteuid() };
        let _s = Server::start(&d, coord.clone(), armed.clone(), me).unwrap();
        assert_eq!(request(&d, "status").as_deref(), Some("armed"));
        assert_eq!(request(&d, "announce reboot").as_deref(), Some("ok"));
        thread::sleep(Duration::from_millis(250));
        assert!(coord.confirmed().is_none(), "confirmed before systemd queued it");
        q.store(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(250));
        assert_eq!(coord.confirmed().map(|c| c.0), Some(Kind::Reboot));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn other_uid_and_other_kind_are_not_accepted() {
        let d = dir("deny");
        let q = Arc::new(AtomicU8::new(2)); // systemd queued a power-off
        let coord = Coordination::new(probe(q));
        let armed = Arc::new(AtomicBool::new(true));
        let me = unsafe { libc::geteuid() };
        {
            let _s = Server::start(&d, coord.clone(), armed.clone(), me.wrapping_add(1)).unwrap();
            assert_eq!(request(&d, "announce poweroff").as_deref(), Some("denied"));
        }
        let _s = Server::start(&d, coord.clone(), armed.clone(), me).unwrap();
        assert_eq!(request(&d, "announce reboot").as_deref(), Some("ok")); // but a power-off runs
        thread::sleep(Duration::from_millis(300));
        assert!(coord.confirmed().is_none());
        armed.store(false, Ordering::SeqCst);
        assert_eq!(request(&d, "announce poweroff").as_deref(), Some("disarmed"));
        assert_eq!(request(&d, "bogus").as_deref(), Some("error: unknown command"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_server_no_answer() {
        assert!(request(&dir("none"), "status").is_none());
    }
}
