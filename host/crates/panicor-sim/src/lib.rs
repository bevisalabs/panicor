//! Software simulation of a panicor device, speaking the real protocol over a pseudo-terminal.
//!
//! Used by the integration tests of `panicord` and `panicor-provision`, and by the
//! `panicor-sim` binary for manual testing. The device key is a software key here; everything
//! else (link framing, provisioning, TLS 1.3 with pinning, CONFIG/STATUS, TELEMETRY) follows
//! `docs/protocol.md`.

pub mod pty;
pub mod testpki;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use panicor_link::framed::Framed;
use panicor_link::serial::Port;
use panicor_link::session::Session;
use panicor_link::tls::Identity;
use panicor_link::LinkError;
use panicor_proto::app::{attest, 
    reason, state_flag, status_result, Config, DeviceCounters, DeviceState, Message, Status, Telemetry, RECENT_BOOTS,
};
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use panicor_proto::link::{ack, HelloAck, Kind};
use panicor_proto::prov::{self, efuse, DeviceProvState, Info, KeyBackend, SecurityReport};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

pub const FIRMWARE: [u8; 3] = [1, 0, 0];
pub const SERIAL: [u8; 6] = [0x5a, 0x11, 0x00, 0x00, 0x00, 0x01];

/// Faults and events the test injects into a running session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Next TELEMETRY reports MOTION (gyro).
    Motion,
    /// Next TELEMETRY reports MOTION (magnetic: moved without rotating).
    Magnetic,
    /// Next TELEMETRY reports SENSOR_FAULT.
    SensorFault,
    /// Next TELEMETRY reports SENSOR_FAULT with the tamper reason (mesh cut while running).
    Tamper,
    /// Keep the session open but stop sending TELEMETRY.
    Stall,
    /// Skip one sequence number.
    SkipSeq,
    /// Send one TELEMETRY again with the previous sequence number.
    RepeatSeq,
    /// Send a BASELINE frame after the device was quiet.
    Baseline,
    /// Send TLS close_notify.
    CloseTls,
    /// Close the pty master (like pulling the dongle).
    Disconnect,
    /// Write bytes that are not a valid link frame.
    Garbage,
}

/// Static misbehaviour switches, set before the session starts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Quirks {
    /// STATUS echoes a modified CONFIG.
    pub bad_echo: bool,
    /// STATUS result is "invalid config" regardless of input.
    pub reject_config: bool,
    /// Never leave BASELINE.
    pub stuck_in_baseline: bool,
    /// The tamper flag is latched: STATUS result is "tampered".
    pub tampered: bool,
    /// Before the first HELLO_ACK, write the start of a frame whose header announces more
    /// bytes than follow (an aborted send of the previous session).
    pub truncated_frame_before_ack: bool,
    /// Epoch key challenges: never answered / answered with a signature by another key /
    /// answered from the first challenge onwards only until the n-th (0 = always).
    pub ignore_challenge: bool,
    pub wrong_challenge_key: bool,
    pub answer_challenges: u32,
}

/// What an update session replaces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    App,
    Bootloader,
    Tee,
}

/// Device-side persistent state (what the firmware keeps in eFuse and NVS), PLAN.md C14.
#[derive(Default)]
pub struct Store {
    /// Identity key IK (eFuse in the firmware).
    pub ik: Option<panicor_pki::SoftwareKey>,
    /// IK certificate: from SET_CERT (project CA) or self-issued at COMMIT.
    pub ik_cert: Option<Vec<u8>>,
    pub ca: Option<Vec<u8>>,
    pub host_pin: Option<[u8; 32]>,
    pub committed: bool,
    /// Epoch key EK and its certificate (issued by IK at COMMIT).
    pub ek: Option<panicor_pki::SoftwareKey>,
    pub ek_cert: Option<Vec<u8>>,
    /// Counters since COMMIT; `flags` is derived, not stored.
    pub counters: DeviceCounters,
    /// Session chain and the boot counts of the counted sessions (newest last), PLAN.md C17.
    pub chain: [u8; 32],
    pub session_boots: Vec<u32>,
    /// One-time eFuse tamper marker.
    pub tamper_marker: bool,
    /// Behave like the eFuse ECDSA backend: the first GENKEY "burns" the key and needs the
    /// burn confirmation; later GENKEYs return the same key. Otherwise: software backend.
    pub efuse_backend: bool,
    /// Secure version of the running image (anti-rollback, PLAN.md C29).
    pub secure_version: u32,
    /// Firmware with ESP-TEE: answers attestation requests (PLAN.md C46); otherwise
    /// "unsupported", like a firmware without the TEE.
    pub attesting: bool,
    /// The attestation key and its certificate (issued by IK at COMMIT while attesting).
    pub att: Option<(panicor_pki::SoftwareKey, Vec<u8>)>,
    /// Digests the token reports for bootloader, TEE and app.
    pub att_digests: [[u8; 32]; 3],
    /// Secure version of the running TEE (UPDATE_BEGIN_TEE refuses lower ones, PLAN.md C46).
    pub tee_secure_version: u32,
    /// ESP-TEE refuses the received TEE image at the switch (bad signature): the old TEE
    /// stays, the device restarts all the same.
    pub tee_switch_fails: bool,
    /// The last image accepted by an update session (the simulated "boot slot").
    pub updated_image: Option<Vec<u8>>,
    /// Running an updated image not yet confirmed by an accepted session.
    pub pending_verify: bool,
    /// The BNO085 user record (PLAN.md C34 #3): survives everything but a sensor swap; written
    /// once from CONFIG `sensor_label` while empty (all zero).
    pub sensor_label: [u8; 16],
    /// The main protocol version the running firmware speaks (0 = the current one): another
    /// value plays a dongle of another firmware generation. The update mode (frozen, version
    /// 1) works whatever it is.
    pub protocol_version: u8,
    /// Log lines the simulated firmware hands to the host in the next session (PLAN.md C31).
    pub pending_logs: std::collections::VecDeque<(char, String)>,
    pub log_seq: u32,
    /// The bootloader version (0 reads as 1, the first one) and the last installed image.
    pub bootloader_version: u32,
    pub bootloader_image: Option<Vec<u8>>,
    /// The running firmware's version string (UPDATE_STATE); an accepted update sets it from
    /// the image's app description.
    pub running_version: String,
    /// The chip is locked down (PLAN.md C30b): Secure Boot, flash encryption release, JTAG and
    /// ROM download mode off. Reported in STATUS flags and the INFO security report.
    pub release: bool,
}

impl Store {
    /// A blank device with the eFuse ECDSA backend.
    pub fn blank_efuse() -> Self {
        Self { efuse_backend: true, ..Self::default() }
    }

    fn backend(&self) -> KeyBackend {
        if self.efuse_backend {
            KeyBackend::EfuseEcdsa
        } else {
            KeyBackend::Software
        }
    }

    fn state(&self) -> DeviceProvState {
        if self.committed {
            DeviceProvState::Committed
        } else if self.ik.is_some() {
            DeviceProvState::Key
        } else {
            DeviceProvState::Empty
        }
    }

    /// COMMIT: self-issue the IK certificate if there is no CA, then start a new epoch.
    pub fn commit(&mut self) -> Result<(), u8> {
        let (Some(ik), Some(_)) = (&self.ik, &self.host_pin) else {
            return Err(prov::status::WRONG_STATE);
        };
        let issuer = panicor_pki::DeviceIssuer::new(&ik.pkcs8_der, &ik.public_raw).map_err(|_| prov::status::INTERNAL)?;
        match (&self.ca, &self.ik_cert) {
            // The firmware verifies the certificate against the CA; containment of the key is
            // sufficient for the simulator.
            (Some(_), Some(cert)) if cert.windows(65).any(|w| w == ik.public_raw.as_slice()) => {}
            (Some(_), _) => return Err(prov::status::BAD_REQUEST),
            (None, Some(_)) => return Err(prov::status::BAD_REQUEST),
            (None, None) => {
                self.ik_cert = Some(issuer.self_issue_identity().map_err(|_| prov::status::INTERNAL)?.cert_der.to_vec())
            }
        }
        let (ek, ek_cert) = issuer.issue_epoch().map_err(|_| prov::status::INTERNAL)?;
        if self.attesting {
            let (k, c) = issuer.issue_attestation().map_err(|_| prov::status::INTERNAL)?;
            self.att = Some((k, c.cert_der.to_vec()));
        }
        self.ek = Some(ek);
        self.ek_cert = Some(ek_cert.cert_der.to_vec());
        self.counters = DeviceCounters::default();
        self.chain = [0; 32];
        self.session_boots.clear();
        self.committed = true;
        Ok(())
    }

    /// NVS erased (the eFuse key and marker stay).
    pub fn erase_nvs(&mut self) {
        let keep = (self.ik.take(), self.efuse_backend, self.tamper_marker);
        *self = Self { efuse_backend: keep.1, tamper_marker: keep.2, ..Self::default() };
        if keep.1 {
            self.ik = keep.0; // the ESP32-C5 reads the public key back from the eFuse key
        }
    }

    fn report(&self) -> DeviceCounters {
        let mut c = self.counters;
        c.flags = 0;
        if self.tamper_marker {
            c.flags |= state_flag::TAMPER_MARKER;
        }
        if self.efuse_backend {
            c.flags |= state_flag::EFUSE_IDENTITY;
        }
        if self.pending_verify {
            c.flags |= state_flag::UPDATE_PENDING;
        }
        if self.release {
            c.flags |= state_flag::RELEASE & !state_flag::EFUSE_IDENTITY;
        }
        c
    }

    /// The INFO security report: a locked-down chip or the development devkit's eFuses.
    pub fn security_report(&self) -> SecurityReport {
        let flags = self.report().flags;
        if self.release {
            SecurityReport {
                flags,
                efuse: efuse::SECURE_BOOT_EN
                    | efuse::DIS_DIRECT_BOOT
                    | efuse::DIS_DOWNLOAD_MODE
                    | efuse::DIS_DOWNLOAD_MANUAL_ENCRYPT
                    | efuse::DIS_PAD_JTAG
                    | efuse::DIS_USB_JTAG
                    | efuse::SOFT_DIS_JTAG
                    | efuse::REVOKE2
                    | efuse::WR_DIS_CRYPT_CNT,
                crypt_cnt: 3,
                secure_version: self.secure_version.min(16) as u8,
                // the release layout (PLAN.md C46 step 5): device key, TEE storage key from
                // the key stage, then the digests and the flash encryption key of the first boot
                key_purpose: [if self.efuse_backend { 1 } else { 0 }, 8, 9, 10, 4, 0],
                rd_dis: 0b10010 | if self.efuse_backend { 0b1 } else { 0 },
                app_secure_version: self.secure_version as u16,
                rs_err: [0, 0],
                bootloader_version: 1,
            }
        } else {
            SecurityReport { flags, app_secure_version: self.secure_version as u16, ..Default::default() }
        }
    }

    fn identity(&self) -> Option<Identity> {
        Some(Identity {
            ca: self.ca.clone().map(CertificateDer::from),
            chain: vec![CertificateDer::from(self.ek_cert.clone()?), CertificateDer::from(self.ik_cert.clone()?)],
            key: panicor_link::tls::file_signer(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                self.ek.as_ref()?.pkcs8_der.clone(),
            )))
            .ok()?,
        })
    }
}

/// What happened on the device side; tests use it to synchronise and to assert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Hello(u8),
    HandshakeOk,
    HandshakeFailed(String),
    ConfigReceived(Config),
    Telemetry(u32, DeviceState),
    SessionEnded(String),
    Provisioned,
    /// An update session finished: image size and secure version; the device "rebooted".
    Updated(u32, u32),
}

pub struct SimHandle {
    pub path: PathBuf,
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    pub store: Arc<Mutex<Store>>,
    join: Option<JoinHandle<()>>,
}

impl SimHandle {
    /// Wait for an event matching `pred`, failing after `timeout`.
    pub fn wait_for(&self, timeout: Duration, mut pred: impl FnMut(&Event) -> bool) -> Option<Event> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.checked_duration_since(Instant::now())?;
            match self.events.recv_timeout(left) {
                Ok(e) if pred(&e) => return Some(e),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    pub fn send(&self, c: Command) {
        let _ = self.commands.send(c);
    }
}

impl Drop for SimHandle {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Disconnect);
        // Join only if the thread already finished; a thread blocked writing into a full pty
        // (client gone) must not hang the test.
        if let Some(j) = self.join.take() {
            let end = Instant::now() + Duration::from_millis(500);
            while !j.is_finished() && Instant::now() < end {
                thread::sleep(Duration::from_millis(5));
            }
            if j.is_finished() {
                let _ = j.join();
            }
        }
    }
}

/// Start a simulated device. Returns once the pty exists.
/// Update slot size, as in `firmware/partitions.csv`.
pub use panicor_proto::app::update::SLOT_SIZE;

pub fn spawn(store: Store, quirks: Quirks) -> std::io::Result<SimHandle> {
    let pty = pty::open()?;
    let path = pty.slave_path.clone();
    let (ctx, crx) = mpsc::channel();
    let (etx, erx) = mpsc::channel();
    let mut store = store;
    if store.committed {
        store.counters.boot_count += 1; // power-up
    }
    let store = Arc::new(Mutex::new(store));
    let st = store.clone();
    let join = thread::spawn(move || {
        let keep = pty.slave_keepalive;
        let mut dev = Device {
            slave_fd: std::os::fd::AsRawFd::as_raw_fd(&keep), pending: None, framed: Some(Framed::new(Port::new(pty.master))), store: st, quirks, cmds: crx, events: etx, unplugged: false };
        dev.run();
    });
    Ok(SimHandle { path, commands: ctx, events: erx, store, join: Some(join) })
}

struct Device {
    /// The simulator's own slave fd keeps the tty alive, which would also keep TIOCEXCL set
    /// after a client closes; it is cleared whenever the device waits for a new HELLO.
    slave_fd: std::os::fd::RawFd,
    pending: Option<panicor_proto::link::Frame>,
    framed: Option<Framed<File>>,
    store: Arc<Mutex<Store>>,
    quirks: Quirks,
    cmds: Receiver<Command>,
    events: Sender<Event>,
    /// A Disconnect command ended the session: stop instead of waiting for a new HELLO.
    unplugged: bool,
}

enum Next {
    Continue,
    Stop,
}

impl Device {
    fn io(&mut self) -> &mut Framed<File> {
        self.framed.as_mut().expect("transport present outside sessions")
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    fn disconnect_requested(&self) -> bool {
        matches!(self.cmds.try_recv(), Ok(Command::Disconnect) | Err(TryRecvError::Disconnected))
    }

    fn run(&mut self) {
        loop {
            // Poll for HELLO in short slices so a Disconnect command is noticed.
            self.io().set_deadline(Some(Instant::now() + Duration::from_millis(50)));
            let next = match self.pending.take() {
                Some(f) => Ok(f),
                None => self.io().recv(),
            };
            let frame = match next {
                Ok(f) => f,
                Err(LinkError::Timeout) | Err(LinkError::Interrupted) => {
                    // SAFETY: TIOCNXCL takes no argument; slave_fd is open for the thread's life.
                    unsafe { libc::ioctl(self.slave_fd, libc::TIOCNXCL) };
                    if self.disconnect_requested() {
                        return;
                    }
                    continue;
                }
                // garbage between sessions: resynchronise, as the firmware does
                Err(LinkError::Proto(_)) => {
                    self.io().resync();
                    continue;
                }
                Err(_) => return,
            };
            if frame.kind != Kind::Hello || frame.payload.len() != 2 {
                continue;
            }
            self.emit(Event::Hello(frame.payload[1]));
            let (version, mode) = (frame.payload[0], frame.payload[1]);
            let want = if mode == 3 { panicor_proto::UPDATE_PROTOCOL_VERSION } else { self.main_version() };
            if (1..=3).contains(&mode) && version != want {
                let _ = self.ack(mode, ack::UNSUPPORTED_VERSION);
                continue;
            }
            let next = match mode {
                1 => self.session(false),
                2 => self.provisioning(),
                3 => self.session(true),
                _ => {
                    let _ = self.ack(mode, ack::UNSUPPORTED_MODE);
                    Next::Continue
                }
            };
            if let Next::Stop = next {
                return;
            }
        }
    }

    fn ack(&mut self, mode: u8, status: u8) -> Result<(), LinkError> {
        if std::mem::take(&mut self.quirks.truncated_frame_before_ack) {
            let mut stale = Vec::new();
            panicor_proto::link::encode(Kind::Tls, &[0x17; 200], &mut stale)?;
            stale.truncate(40);
            std::io::Write::write_all(self.io().port_mut(), &stale).map_err(LinkError::Io)?;
        }
        let version = if mode == 3 { panicor_proto::UPDATE_PROTOCOL_VERSION } else { self.main_version() };
        let a = HelloAck { version, mode, status };
        self.io().send(Kind::HelloAck, &a.encode())
    }

    fn main_version(&self) -> u8 {
        match self.store.lock().unwrap().protocol_version {
            0 => panicor_proto::PROTOCOL_VERSION,
            v => v,
        }
    }

    fn provisioning(&mut self) -> Next {
        if self.store.lock().unwrap().committed {
            let _ = self.ack(2, ack::LOCKED);
            return Next::Continue;
        }
        if self.ack(2, ack::OK).is_err() {
            return Next::Stop;
        }
        let mut idle_since = Instant::now();
        loop {
            self.io().set_deadline(Some(Instant::now() + Duration::from_millis(50)));
            let f = match self.io().recv() {
                Ok(f) => f,
                Err(LinkError::Timeout) if idle_since.elapsed() < Duration::from_secs(10) => {
                    // SAFETY: see run().
                    unsafe { libc::ioctl(self.slave_fd, libc::TIOCNXCL) };
                    continue;
                }
                Err(_) => return Next::Continue,
            };
            idle_since = Instant::now();
            if f.kind == Kind::Hello {
                // A new HELLO restarts; re-dispatch it through run().
                self.pending = Some(f);
                return Next::Continue;
            }
            if f.kind != Kind::ProvReq || f.payload.is_empty() {
                return Next::Continue;
            }
            let cmd = f.payload[0];
            let (status, data) = self.prov_command(cmd, &f.payload[1..]);
            let mut rsp = vec![cmd, status];
            rsp.extend_from_slice(&data);
            if self.io().send(Kind::ProvRsp, &rsp).is_err() {
                return Next::Stop;
            }
        }
    }

    fn prov_command(&mut self, cmd: u8, data: &[u8]) -> (u8, Vec<u8>) {
        let mut s = self.store.lock().unwrap();
        if s.committed && cmd != prov::CMD_INFO {
            return (prov::status::LOCKED, vec![]);
        }
        match cmd {
            prov::CMD_INFO => {
                let info = Info { firmware: FIRMWARE, state: s.state(), backend: s.backend(), serial: SERIAL, security: s.security_report() };
                (prov::status::OK, info.encode().to_vec())
            }
            prov::CMD_GENKEY => {
                let Ok(burn) = prov::genkey::parse(data) else {
                    return (prov::status::BAD_REQUEST, vec![]);
                };
                if s.efuse_backend {
                    if let Some(k) = &s.ik {
                        return (prov::status::OK, k.public_raw.clone());
                    }
                    if !burn {
                        return (prov::status::CONFIRM_REQUIRED, vec![]);
                    }
                }
                match panicor_pki::generate_software_key() {
                    Ok(k) => {
                        let pubkey = k.public_raw.clone();
                        s.ik = Some(k);
                        s.ik_cert = None;
                        (prov::status::OK, pubkey)
                    }
                    Err(_) => (prov::status::INTERNAL, vec![]),
                }
            }
            prov::CMD_SET_CERT | prov::CMD_SET_CA => {
                if data.is_empty() || data.len() > prov::MAX_CERT_LEN {
                    return (prov::status::BAD_REQUEST, vec![]);
                }
                if cmd == prov::CMD_SET_CERT {
                    s.ik_cert = Some(data.to_vec());
                } else {
                    s.ca = Some(data.to_vec());
                }
                (prov::status::OK, vec![])
            }
            prov::CMD_SET_HOST_PIN => match <[u8; 32]>::try_from(data) {
                Ok(pin) => {
                    s.host_pin = Some(pin);
                    (prov::status::OK, vec![])
                }
                Err(_) => (prov::status::BAD_REQUEST, vec![]),
            },
            prov::CMD_COMMIT => {
                if let Err(st) = s.commit() {
                    return (st, vec![]);
                }
                drop(s);
                self.emit(Event::Provisioned);
                (prov::status::OK, vec![])
            }
            _ => (prov::status::BAD_REQUEST, vec![]),
        }
    }

    fn session(&mut self, update_mode: bool) -> Next {
        let mode = if update_mode { 3 } else { 1 };
        let identity = {
            let s = self.store.lock().unwrap();
            if s.committed { s.identity().zip(s.host_pin) } else { None }
        };
        let Some((identity, host_pin)) = identity else {
            let _ = self.ack(mode, ack::NOT_PROVISIONED);
            return Next::Continue;
        };
        if self.ack(mode, ack::OK).is_err() {
            return Next::Stop;
        }
        let cfg = match panicor_link::tls::server_config(&identity, host_pin) {
            Ok(c) => c,
            Err(e) => {
                self.emit(Event::HandshakeFailed(e.to_string()));
                return Next::Stop;
            }
        };
        let framed = self.framed.take().expect("transport present");
        let mut s = match Session::accept(framed, cfg, Instant::now() + Duration::from_secs(5)) {
            Ok(s) => s,
            Err(failed) => {
                let (e, framed) = *failed;
                self.emit(Event::HandshakeFailed(e.to_string()));
                // Like the firmware: the next HELLO may come from a host it does trust.
                self.framed = Some(framed);
                return Next::Continue;
            }
        };
        self.emit(Event::HandshakeOk);
        let r = if update_mode { self.serve_update_mode(&mut s) } else { self.serve(&mut s) };
        let ended = matches!(r, Ok(())) && !self.unplugged;
        self.emit(Event::SessionEnded(match &r {
            Ok(()) => "ended".into(),
            Err(e) => e.to_string(),
        }));
        // Like the firmware: wait for the next HELLO on the same transport (enrolment runs
        // a session, then panicord its own). A broken transport ends the simulator.
        if ended {
            self.framed = Some(s.into_framed());
            Next::Continue
        } else {
            Next::Stop
        }
    }

    /// An update session, like the firmware's `serve_update` (size, secure version, SHA-256,
    /// image and app-description magic). Success "reboots": boot count +1, new secure version.
    /// `bootloader`: a bootloader update (C30c), `secure_version` is then its version.
    fn serve_update(&mut self, s: &mut Session<File>, size: u32, secure_version: u32, sha256: [u8; 32], kind: Target) -> Result<(), LinkError> {
        let bootloader = kind == Target::Bootloader;
        use panicor_proto::app::update as u;
        let ack = |s: &mut Session<File>, stage, status, offset| s.send(&Message::UpdateAck { stage, status, offset });
        let (current, pending) = {
            let st = self.store.lock().unwrap();
            let current = match kind {
                Target::Bootloader => st.bootloader_version.max(1),
                Target::Tee if !st.attesting => u32::MAX, // no ESP-TEE: refused below
                Target::Tee => st.tee_secure_version,
                Target::App => st.secure_version,
            };
            (current, st.pending_verify)
        };
        let limit = match kind {
            Target::Bootloader => 0x10000,
            Target::Tee => 0x40000,
            Target::App => SLOT_SIZE,
        };
        let status = if self.quirks.tampered {
            u::TAMPERED
        } else if kind == Target::Tee && current == u32::MAX {
            u::NO_SLOT
        } else if kind != Target::App && pending {
            u::NOT_NOW
        } else if size == 0 || size > limit {
            u::TOO_LARGE
        } else if secure_version < current {
            u::OLDER_VERSION
        } else {
            u::OK
        };
        ack(s, u::STAGE_BEGIN, status, 0)?;
        if status != u::OK {
            let _ = s.recv(Instant::now() + Duration::from_secs(5));
            return Ok(());
        }
        let mut img: Vec<u8> = Vec::with_capacity(size as usize);
        loop {
            match s.recv(Instant::now() + Duration::from_secs(10))? {
                Message::UpdateData { offset, data } => {
                    let ok = offset as usize == img.len() && img.len() + data.len() <= size as usize;
                    if ok {
                        img.extend_from_slice(&data);
                    }
                    ack(s, u::STAGE_DATA, if ok { u::OK } else { u::BAD_OFFSET }, img.len() as u32)?;
                    if !ok {
                        let _ = s.recv(Instant::now() + Duration::from_secs(5));
                        return Ok(());
                    }
                }
                Message::UpdateEnd => {
                    let digest = ring::digest::digest(&ring::digest::SHA256, &img);
                    let le32 = |o: usize| img.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
                    let status = if img.len() != size as usize {
                        u::BAD_OFFSET
                    } else if digest.as_ref() != sha256 {
                        u::HASH_MISMATCH
                    } else if bootloader && (img[0] != 0xE9 || img.get(32) != Some(&0x50) || le32(36) != Some(secure_version)) {
                        u::IMAGE_REJECTED
                    } else if kind == Target::Tee && img.get(80..87) != Some(b"esp_tee") {
                        u::IMAGE_REJECTED
                    } else if !bootloader && (img[0] != 0xE9 || le32(32) != Some(0xABCD_5432) || le32(36) != Some(secure_version)) {
                        u::IMAGE_REJECTED
                    } else {
                        u::OK
                    };
                    ack(s, u::STAGE_END, status, img.len() as u32)?;
                    if status != u::OK {
                        let _ = s.recv(Instant::now() + Duration::from_secs(5));
                        return Ok(());
                    }
                    if kind == Target::Tee {
                        let mut st = self.store.lock().unwrap();
                        if !st.tee_switch_fails {
                            st.tee_secure_version = secure_version;
                            st.att_digests[1] = panicor_link::attest::image_digest(&img).unwrap_or([0; 32]);
                        }
                        st.counters.boot_count += 1; // the restart (into the new TEE)
                        drop(st);
                        self.emit(Event::Updated(size, secure_version));
                        s.close();
                        return Ok(());
                    }
                    if bootloader {
                        let mut st = self.store.lock().unwrap();
                        st.bootloader_version = secure_version;
                        st.bootloader_image = Some(img);
                        st.counters.boot_count += 1; // the reboot with the new bootloader
                        drop(st);
                        self.emit(Event::Updated(size, secure_version));
                        s.close();
                        return Ok(());
                    }
                    {
                        let mut st = self.store.lock().unwrap();
                        st.running_version = img.get(48..80).map(|v| String::from_utf8_lossy(v).trim_end_matches('\0').to_string()).unwrap_or_default();
                        st.updated_image = Some(img);
                        st.secure_version = secure_version;
                        st.counters.boot_count += 1; // the reboot into the new image
                        st.pending_verify = true;
                    }
                    self.emit(Event::Updated(size, secure_version));
                    s.close();
                    return Ok(());
                }
                _ => return Err(LinkError::Unexpected("expected UPDATE_DATA or UPDATE_END")),
            }
        }
    }

    /// The update mode (frozen since 1.0), like the firmware's `serve_update_mode`: QUERY and
    /// CONFIRM any number of times, BEGIN ends it. Not counted as a session.
    fn serve_update_mode(&mut self, s: &mut Session<File>) -> Result<(), LinkError> {
        use panicor_proto::app::{update as u, UpdateState};
        loop {
            let m = match s.recv(Instant::now() + Duration::from_secs(10)) {
                Err(LinkError::PeerClosed) | Err(LinkError::Eof) => return Ok(()),
                other => other?,
            };
            match m {
                Message::UpdateQuery => {
                    let st = {
                        let st = self.store.lock().unwrap();
                        let c = st.report();
                        UpdateState {
                            update_protocol: u32::from(panicor_proto::UPDATE_PROTOCOL_VERSION),
                            version: st.running_version.clone(),
                            project: "panicor".into(),
                            app_secure_version: st.secure_version,
                            efuse_secure_version: st.secure_version,
                            bootloader_version: st.bootloader_version.max(1),
                            pending: st.pending_verify,
                            self_check_ok: true,
                            flags: c.flags,
                            boot_count: c.boot_count,
                            session_count: c.session_count,
                            tamper_count: c.tamper_count,
                            chain: st.chain,
                        }
                    };
                    s.send(&Message::UpdateState(st))?;
                }
                Message::UpdateConfirm => {
                    let status = {
                        let mut st = self.store.lock().unwrap();
                        if std::mem::take(&mut st.pending_verify) { u::OK } else { u::NOT_NOW }
                    };
                    s.send(&Message::UpdateAck { stage: u::STAGE_CONFIRM, status, offset: 0 })?;
                }
                Message::UpdateBegin { size, secure_version, sha256 } => {
                    return self.serve_update(s, size, secure_version, sha256, Target::App)
                }
                Message::UpdateBeginBootloader { size, version, sha256 } => {
                    return self.serve_update(s, size, version, sha256, Target::Bootloader)
                }
                Message::UpdateBeginTee { size, secure_version, sha256 } => {
                    return self.serve_update(s, size, secure_version, sha256, Target::Tee)
                }
                _ => return Err(LinkError::Unexpected("update mode: expected UPDATE_QUERY, UPDATE_CONFIRM or UPDATE_BEGIN")),
            }
        }
    }

    fn serve(&mut self, s: &mut Session<File>) -> Result<(), LinkError> {
        // Before CONFIG: attestation requests (protocol v12, PLAN.md C46), like the firmware.
        let cfg = loop {
            let m = match s.recv(Instant::now() + Duration::from_secs(5)) {
                // an attestation-only session (PLAN.md C46): not counted, the next HELLO follows
                Err(LinkError::PeerClosed) | Err(LinkError::Eof) => return Ok(()),
                other => other?,
            };
            match m {
                Message::Config(c) => break c,
                Message::AttestRequest { nonce, offset } => {
                    let bundle = attest_bundle(&self.store.lock().unwrap(), &nonce);
                    let reply = match bundle {
                        None => Message::AttestData { status: attest::UNSUPPORTED, total: 0, offset, data: vec![] },
                        Some(b) if offset as usize > b.len() => {
                            Message::AttestData { status: attest::BAD_OFFSET, total: 0, offset, data: vec![] }
                        }
                        Some(b) => {
                            let end = (offset as usize + attest::CHUNK).min(b.len());
                            Message::AttestData {
                                status: attest::OK,
                                total: b.len() as u16,
                                offset,
                                data: b[offset as usize..end].to_vec(),
                            }
                        }
                    };
                    s.send(&reply)?;
                }
                _ => return Err(LinkError::Unexpected("expected CONFIG")),
            }
        };
        self.emit(Event::ConfigReceived(cfg));
        // Counted at CONFIG, like the firmware: chain and recent boots as before this session.
        let (state, chain_before, recent_boots, ek, sensor_label) = {
            let mut st = self.store.lock().unwrap();
            if cfg.sensor_label != [0; 16] && st.sensor_label == [0; 16] {
                st.sensor_label = cfg.sensor_label;
            }
            let before = st.chain;
            let mut recent = [0u32; RECENT_BOOTS];
            let tail: Vec<u32> = st.session_boots.iter().rev().take(RECENT_BOOTS).rev().copied().collect();
            recent[RECENT_BOOTS - tail.len()..].copy_from_slice(&tail);
            st.counters.session_count += 1;
            let boot = st.counters.boot_count;
            st.chain = panicor_link::record::chain_step(&before, &cfg.nonce, boot);
            st.session_boots.push(boot);
            (st.report(), before, recent, st.ek.as_ref().map(|k| k.pkcs8_der.clone()), st.sensor_label)
        };
        let ek = ek.ok_or(LinkError::Unexpected("no epoch key"))?;
        let rng = ring::rand::SystemRandom::new();
        let signer = |key: &[u8], c: &[u8; 32]| -> Result<Vec<u8>, LinkError> {
            let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, key, &rng)
                .map_err(|_| LinkError::Unexpected("epoch key"))?;
            kp.sign(&rng, &panicor_link::challenge::message(c))
                .map(|s| s.as_ref().to_vec())
                .map_err(|_| LinkError::Unexpected("signing"))
        };
        let other_key = panicor_pki::generate_software_key().map_err(|_| LinkError::Unexpected("key"))?.pkcs8_der;
        let mut answered = 0u32;
        let valid = cfg.validate().is_ok() && !self.quirks.reject_config;
        let mut echo = cfg.encode();
        if self.quirks.bad_echo {
            echo[4] ^= 1;
        }
        let result = if self.quirks.tampered {
            status_result::TAMPERED
        } else if valid {
            status_result::OK
        } else {
            status_result::INVALID_CONFIG
        };
        s.send(&Message::Status(Status {
            result,
            firmware: FIRMWARE,
            config_echo: echo,
            state,
            chain_before,
            recent_boots,
            sensor_label,
        }))?;
        if result == status_result::OK {
            self.store.lock().unwrap().pending_verify = false; // the update is confirmed
        }
        if result != status_result::OK {
            // Like the firmware: keep the session until the host hangs up, so the STATUS is
            // not lost when the transport goes away.
            let _ = s.recv(Instant::now() + Duration::from_secs(5));
            return Ok(());
        }

        let period = Duration::from_micros(1_000_000 / u64::from(cfg.frame_rate_hz));
        let samples_per_frame = (cfg.sensor_rate_hz / cfg.frame_rate_hz).max(1);
        let baseline_frames = u32::from(cfg.baseline_samples).div_ceil(u32::from(samples_per_frame));
        let start = Instant::now();
        let mut seq: u32 = 0;
        let mut state = DeviceState::Baseline;
        let mut reasons = 0u16;
        let mut stalled = false;
        let mut next_tick = Instant::now();
        // One-off modifications apply to the next frame sent.
        let mut override_seq = None;
        let mut one_off_state = None;
        loop {
            // After CONFIG the host only sends CHALLENGE; anything else, a TLS close_notify or
            // a closed port ends the session. Then wait for the next HELLO, like the firmware.
            match s.recv(Instant::now()) {
                Err(LinkError::Timeout) | Err(LinkError::Interrupted) => {}
                Ok(Message::Challenge(c)) => {
                    let q = self.quirks;
                    answered += 1;
                    let cut = q.answer_challenges != 0 && answered > q.answer_challenges;
                    if !q.ignore_challenge && !cut {
                        let key = if q.wrong_challenge_key { &other_key } else { &ek };
                        s.send(&Message::Response(signer(key, &c)?))?;
                    }
                }
                Ok(_) => return Err(LinkError::Unexpected("message after CONFIG")),
                Err(LinkError::PeerClosed) | Err(LinkError::Eof) => return Ok(()),
                Err(e) => return Err(e),
            }
            let mut send_now = false;
            loop {
                match self.cmds.try_recv() {
                    Ok(Command::Motion) => {
                        state = DeviceState::Motion;
                        reasons |= reason::GYRO;
                        send_now = true;
                    }
                    Ok(Command::SensorFault) => {
                        state = DeviceState::SensorFault;
                        reasons |= reason::SENSOR_TIMEOUT;
                        send_now = true;
                    }
                    Ok(Command::Magnetic) => {
                        state = DeviceState::Motion;
                        reasons |= reason::MAGNETIC;
                        send_now = true;
                    }
                    Ok(Command::Tamper) => {
                        self.store.lock().unwrap().counters.tamper_count += 1;
                        state = DeviceState::SensorFault;
                        reasons |= reason::TAMPER;
                        send_now = true;
                    }
                    Ok(Command::Stall) => stalled = true,
                    Ok(Command::SkipSeq) => seq = seq.wrapping_add(1),
                    Ok(Command::RepeatSeq) => override_seq = Some(seq.wrapping_sub(1)),
                    Ok(Command::Baseline) => one_off_state = Some(DeviceState::Baseline),
                    Ok(Command::CloseTls) => {
                        s.close();
                        // Keep the transport until the host hangs up, so it sees the close.
                        let _ = s.recv(Instant::now() + Duration::from_secs(5));
                        return Ok(());
                    }
                    Ok(Command::Garbage) => {
                        s.write_raw(b"garbage!").map_err(LinkError::Io)?;
                    }
                    Ok(Command::Disconnect) | Err(TryRecvError::Disconnected) => {
                        self.unplugged = true;
                        return Ok(());
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            let now = Instant::now();
            if !stalled && (send_now || now >= next_tick) {
                if state == DeviceState::Baseline && seq >= baseline_frames && !self.quirks.stuck_in_baseline {
                    state = DeviceState::Quiet;
                }
                let t = Telemetry {
                    seq: override_seq.unwrap_or(seq),
                    uptime_ms: start.elapsed().as_millis() as u32,
                    state: one_off_state.unwrap_or(state),
                    reasons,
                    samples: samples_per_frame,
                    gyro_max_mrad_s: if state == DeviceState::Motion { cfg.gyro_mrad_s + 100 } else { 3 },
                    accel_max_mm_s2: 10,
                    tilt_max_mdeg: 50,
                    orientation_max_mdeg: 80,
                    mag_delta_max_cut: if reasons & reason::MAGNETIC != 0 { cfg.mag_delta_cut + 100 } else { 40 },
                    // sensor noise, as a real sensor always has (the host's frozen check)
                    gyro_mrad_s: [1, -2, 3],
                    accel_mm_s2: [4 + (seq % 3) as i32, -5, 6],
                    mag_cut: [2500 + (seq % 5) as i32, -300, 4100],
                    rotation_q14: [0, 0, 0, 16384],
                };
                s.send(&Message::Telemetry(t))?;
                // like the firmware: at most one log line per telemetry frame (PLAN.md C31)
                let line = self.store.lock().unwrap().pending_logs.pop_front();
                if let Some((level, text)) = line {
                    let seq = {
                        let mut st = self.store.lock().unwrap();
                        st.log_seq += 1;
                        st.log_seq - 1
                    };
                    s.send(&Message::Log(panicor_proto::app::DeviceLog { seq, dropped: 0, level, text }))?;
                }
                self.emit(Event::Telemetry(t.seq, t.state));
                if override_seq.take().is_none() {
                    seq = seq.wrapping_add(1);
                }
                one_off_state = None;
                next_tick = now + period;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Write a full set of PKI files for tests into `dir` and return a provisioned device store.
pub fn provisioned_store(dir: &Path) -> (testpki::TestPki, Store) {
    let pki = testpki::TestPki::generate(dir);
    let store = pki.device_store();
    (pki, store)
}

/// The attestation bundle a TEE firmware sends (PLAN.md C46): `u16 cert_len ‖ certificate ‖
/// token`, the token in ESP-TEE's JSON format, signed over header ‖ eat ‖ public_key.
fn attest_bundle(store: &Store, nonce: &[u8; 32]) -> Option<Vec<u8>> {
    if !store.attesting {
        return None;
    }
    let (key, cert) = store.att.as_ref()?;
    let hex = |b: &[u8]| panicor_proto::to_hex(b);
    let claim = |d: &[u8; 32], ty: u8| {
        format!(
            r#"{{"type":{ty},"ver":"1.0.0","idf_ver":"v6.1.1","secure_ver":1,"part_chip_rev":{{"min":0,"max":99}},"part_digest":{{"type":0,"calc_digest":"{}","digest_validated":true,"sign_verified":true}}}}"#,
            hex(d)
        )
    };
    let [bl, tee, app] = &store.att_digests;
    let header = r#"{"magic":"44fef7cc","encr_alg":"","sign_alg":"ecdsa_secp256r1_sha256","key_id":"tee_att_key0"}"#;
    let eat = format!(
        r#"{{"auth_challenge":"{}","client_id":262974944,"chip_id":23,"device_ver":100,"sw_claims":{{"tee":{},"app":{},"bootloader":{}}}}}"#,
        hex(nonce),
        claim(tee, 1),
        claim(app, 2),
        claim(bl, 0)
    );
    let p = &key.public_raw;
    let mut compressed = vec![if p[64] & 1 == 1 { 3u8 } else { 2 }];
    compressed.extend_from_slice(&p[1..33]);
    let pk = format!(r#"{{"compressed":"{}"}}"#, hex(&compressed));
    let rng = ring::rand::SystemRandom::new();
    let kp = EcdsaKeyPair::from_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, &key.pkcs8_der, &rng).ok()?;
    let sig = kp.sign(&rng, format!("{header}{eat}{pk}").as_bytes()).ok()?;
    let sig = sig.as_ref();
    let token =
        format!(r#"{{"header":{header},"eat":{eat},"public_key":{pk},"sign":{{"r":"{}","s":"{}"}}}}"#, hex(&sig[..32]), hex(&sig[32..]));
    let mut b = (cert.len() as u16).to_le_bytes().to_vec();
    b.extend_from_slice(cert);
    b.extend_from_slice(token.as_bytes());
    Some(b)
}
