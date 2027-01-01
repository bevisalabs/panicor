//! Provisioning (PLAN.md C14): host identity with or without a project CA, enrolment of a
//! device over USB (identity certificate, host pin, COMMIT = new epoch), the host's device
//! record, and re-confirmation of a device's counters.

pub mod cli;
pub mod prepare;

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::sync::{Arc, Mutex};

use panicor_link::framed::Framed;
use panicor_link::ids::{key_id, short_id};
use panicor_link::role::{self, CaRole};
use panicor_link::record::{chain_step, check_label, new_label, new_nonce, LabelCheck, Record};
use panicor_link::session::Session;
use panicor_link::tls::{client_config, EpochPin, Identity};
use panicor_link::LinkError;
use panicor_pki::{ca_cn, create_ca_named, self_signed_host, Ca, DEFAULT_CA_CN};
use panicor_proto::app::{state_flag, status_result, DeviceCounters, Message};
use panicor_proto::link::{Kind, Mode};
use panicor_proto::prov::{self, DeviceProvState, Info, KeyBackend};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;

pub const CA_CERT: &str = "ca.crt";
pub const CA_KEY: &str = "ca.key";
/// Common name of the CA (C30, named after its host); absent: [`DEFAULT_CA_CN`].
pub const CA_NAME: &str = "ca.name";
pub const HOST_CERT: &str = "host.crt";
pub const HOST_KEY: &str = "host.key";

const TIMEOUT: Duration = Duration::from_secs(10);
/// Extra time for a session that writes the sensor label (one more sensor reset).
const LABEL_EXTRA: Duration = Duration::from_secs(5);

pub(crate) fn write_new(path: &Path, data: &str, mode: u32) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(data.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Create the host identity in `dir`, with a CA named `ca_name` (CN "panicor CA <name>"; empty:
/// "panicor CA") unless `with_ca` is false (self-signed). Refuses to overwrite existing files.
pub fn init(dir: &Path, host_name: &str, with_ca: bool, ca_name: &str, role: CaRole) -> Result<(), String> {
    if ca_name.chars().any(|c| c.is_control()) || ca_name.len() > 48 {
        return Err("CA name: at most 48 characters, no control characters".into());
    }
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for n in [CA_CERT, CA_KEY, CA_NAME, role::ROLE_FILE, HOST_CERT, HOST_KEY] {
        if dir.join(n).exists() {
            return Err(format!("{} already exists; refusing to overwrite", dir.join(n).display()));
        }
    }
    let host = if with_ca {
        let cn = ca_cn(ca_name.trim());
        let ca = create_ca_named(&cn).map_err(|e| e.to_string())?;
        let issuer = Ca::from_key_pem_named(ca.key_pem.as_deref().expect("ca key"), &cn).map_err(|e| e.to_string())?;
        write_new(&dir.join(CA_KEY), ca.key_pem.as_deref().expect("ca key"), 0o600)?;
        write_new(&dir.join(CA_NAME), &format!("{cn}\n"), 0o644)?;
        write_new(&dir.join(role::ROLE_FILE), &format!("{}\n", role.as_str()), 0o644)?;
        write_new(&dir.join(CA_CERT), &ca.cert_pem, 0o644)?;
        issuer.issue_host(host_name).map_err(|e| e.to_string())?
    } else {
        self_signed_host(host_name).map_err(|e| e.to_string())?
    };
    write_new(&dir.join(HOST_KEY), host.key_pem.as_deref().expect("host key"), 0o600)?;
    write_new(&dir.join(HOST_CERT), &host.cert_pem, 0o644)?;
    Ok(())
}

/// The CA's common name: `ca.name`, or the name of the CAs from before it existed.
pub fn ca_name(dir: &Path) -> Result<String, String> {
    match fs::read_to_string(dir.join(CA_NAME)) {
        Ok(s) => Ok(s.trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DEFAULT_CA_CN.to_string()),
        Err(e) => Err(format!("{CA_NAME}: {e}")),
    }
}

/// IK public keys from this host's device records (option B candidates, PLAN.md C32).
/// The INFO security report, one line per item, then the release verdict.
pub fn describe_security(r: &prov::SecurityReport) -> String {
    use prov::efuse;
    let mut out = vec![];
    let set: Vec<&str> = (0..efuse::NAMES.len()).filter(|i| r.efuse & (1 << i) != 0).map(|i| efuse::NAMES[i]).collect();
    out.push(format!("eFuses set      {}", if set.is_empty() { "none".into() } else { set.join(", ") }));
    out.push(format!("flash encrypt.  counter {} of 3 ({})", r.crypt_cnt, match r.crypt_cnt { 0 => "off", 1 => "development", 3 => "release", _ => "off (disabled again)" }));
    out.push(format!("secure version  eFuse {}, running app {}", r.secure_version, r.app_secure_version));
    for k in 0..6 {
        let rs = r.rs_errors(4 + k).map(|(n, f)| if f { " UNCORRECTABLE eFuse error".to_string() } else if n > 0 { format!(", {n} corrected eFuse error(s)") } else { String::new() }).unwrap_or_default();
        let rd = if r.rd_dis & (1 << k) != 0 { ", read-protected" } else { "" };
        out.push(format!("KEY{k}            {}{rd}{rs}", efuse::purpose_name(r.key_purpose[k])));
    }
    out.push(format!("bootloader      version {}", r.bootloader_version));
    let gaps = r.release_gaps();
    if gaps.is_empty() {
        out.push("release state   yes".into());
    } else {
        out.push(format!("release state   no, missing: {}", gaps.join("; ")));
    }
    out.join("\n")
}

/// Whether `dir` holds a project CA (then devices get CA-issued identity certificates).
pub fn has_ca(dir: &Path) -> bool {
    dir.join(CA_CERT).exists()
}

/// Provisioning client on an open link.
pub struct Client<F> {
    io: Framed<F>,
}

/// What `info` finds: a device open for provisioning, or a committed one. A committed
/// device refuses provisioning mode entirely, so it reveals nothing but that fact.
pub enum Probe {
    Open(Info),
    Committed,
}

pub fn probe<F: Read + Write + AsRawFd>(mut io: Framed<F>) -> Result<Probe, String> {
    match io.hello(Mode::Provision, Instant::now() + TIMEOUT) {
        Ok(()) => Client { io }.info().map(Probe::Open),
        Err(LinkError::Refused(s)) if s == panicor_proto::link::ack::LOCKED => Ok(Probe::Committed),
        Err(e) => Err(e.to_string()),
    }
}

/// A provisioning call that failed: the device answered with a status, or the link failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProvError {
    Device(u8),
    Link(String),
}

impl std::fmt::Display for ProvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Device(s) => write!(f, "device: {}", prov::status::describe(*s)),
            Self::Link(e) => f.write_str(e),
        }
    }
}

impl From<ProvError> for String {
    fn from(e: ProvError) -> Self {
        e.to_string()
    }
}

impl<F: Read + Write + AsRawFd> Client<F> {
    pub fn connect(mut io: Framed<F>) -> Result<Self, String> {
        io.hello(Mode::Provision, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
        Ok(Self { io })
    }

    fn call(&mut self, cmd: u8, data: &[u8]) -> Result<Vec<u8>, ProvError> {
        let link = |e: String| ProvError::Link(e);
        let mut req = vec![cmd];
        req.extend_from_slice(data);
        self.io.send(Kind::ProvReq, &req).map_err(|e| link(e.to_string()))?;
        self.io.set_deadline(Some(Instant::now() + TIMEOUT));
        let f = self.io.recv().map_err(|e: LinkError| link(e.to_string()))?;
        if f.kind != Kind::ProvRsp {
            return Err(link("expected PROV_RSP".into()));
        }
        let (rcmd, status, rest) = prov::split_response(&f.payload).map_err(|e| link(e.to_string()))?;
        if rcmd != cmd {
            return Err(link("response for a different command".into()));
        }
        if status != prov::status::OK {
            return Err(ProvError::Device(status));
        }
        Ok(rest.to_vec())
    }

    pub fn info(&mut self) -> Result<Info, String> {
        Info::decode(&self.call(prov::CMD_INFO, &[])?).map_err(|e| e.to_string())
    }

    /// GENKEY with the device's status kept apart from link failures.
    pub fn genkey_typed(&mut self, burn_confirmed: bool) -> Result<Vec<u8>, ProvError> {
        let k = self.call(prov::CMD_GENKEY, &prov::genkey::request(burn_confirmed))?;
        if k.len() != prov::PUBKEY_LEN || k[0] != 0x04 {
            return Err(ProvError::Link("device returned a malformed public key".into()));
        }
        Ok(k)
    }

    /// `burn_confirmed`: the user agreed that a device without a key may burn one
    /// irreversibly (eFuse backend). Devices that already have a key return it unchanged.
    pub fn genkey(&mut self, burn_confirmed: bool) -> Result<Vec<u8>, String> {
        Ok(self.genkey_typed(burn_confirmed)?)
    }

    pub fn set_cert(&mut self, der: &[u8]) -> Result<(), String> {
        Ok(self.call(prov::CMD_SET_CERT, der).map(drop)?)
    }

    pub fn set_ca(&mut self, der: &[u8]) -> Result<(), String> {
        Ok(self.call(prov::CMD_SET_CA, der).map(drop)?)
    }

    pub fn set_host_pin(&mut self, pin: &[u8; 32]) -> Result<(), String> {
        Ok(self.call(prov::CMD_SET_HOST_PIN, pin).map(drop)?)
    }

    pub fn commit(&mut self) -> Result<(), String> {
        Ok(self.call(prov::CMD_COMMIT, &[]).map(drop)?)
    }
}

#[derive(Debug)]
pub struct Enrolled {
    pub serial: String,
    /// Hex SHA-256 of the identity key (panicord `pki.device_identity`).
    pub identity: String,
    pub record: Record,
    /// Re-enrolment of a known identity (the device was reset).
    pub re_enrolment: bool,
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// What `enroll` prints when a device would burn its key without the confirmation flag.
pub const BURN_REFUSED: &str = "the device has no key yet and creating it burns an eFuse key block, which is \
irreversible; run enroll again with --burn-ecdsa-key to allow it";

/// Enrolment options.
#[derive(Debug, Clone, Default)]
pub struct EnrollOptions {
    /// Allow a device without a key to burn its eFuse key (irreversible).
    pub burn_confirmed: bool,
    /// Accept a device that carries the eFuse tamper marker.
    pub accept_tampered: bool,
}

fn host_identity(dir: &Path) -> Result<Identity, String> {
    let ca = has_ca(dir).then(|| dir.join(CA_CERT));
    Identity::load(ca.as_deref(), &dir.join(HOST_CERT), &dir.join(HOST_KEY))
}

/// A configuration the device accepts, for the enrolment and reconfirm sessions.
fn probe_config(nonce: [u8; 16], sensor_label: [u8; 16]) -> panicor_proto::app::Config {
    panicor_proto::app::Config {
        frame_rate_hz: 10,
        sensor_rate_hz: 50,
        gyro_mrad_s: 150,
        accel_mm_s2: 400,
        tilt_mdeg: 3000,
        orientation_mdeg: 10_000,
        debounce_samples: 3,
        baseline_samples: 50,
        sensor_timeout_ms: 1000,
        mag_delta_cut: 1000,
        nonce,
        inputs: 0,
        sensor_label,
    }
}

/// One session (HELLO, TLS, CONFIG, STATUS), then close: the device's state as it reports
/// it, authenticated by the TLS session, and the session chain after this session.
/// One session: counters, the chain after it, and the sensor label the device reports
/// (`label`: written into the sensor's user record if that is empty, PLAN.md C34 #3).
fn session_state<F: Read + Write + AsRawFd>(
    io: Framed<F>,
    host: &Identity,
    device: [u8; 32],
    epoch: EpochPin,
    label: [u8; 16],
) -> Result<(DeviceCounters, [u8; 32], [u8; 16]), String> {
    let tls = client_config(host, device, epoch).map_err(|e| e.to_string())?;
    // Writing the label resets the sensor once more (about 2 s).
    let deadline = Instant::now() + TIMEOUT + if label == [0; 16] { Duration::ZERO } else { LABEL_EXTRA };
    let mut s = Session::connect(io, tls, deadline).map_err(|e| e.to_string())?;
    let nonce = new_nonce();
    s.send(&Message::Config(probe_config(nonce, label))).map_err(|e| e.to_string())?;
    let r = match s.recv(deadline).map_err(|e| e.to_string())? {
        Message::Status(st) if st.result == status_result::TAMPERED => {
            Err("device reports tampering (tamper flag set); do not trust it".to_string())
        }
        Message::Status(st) if st.result == status_result::OK => {
            Ok((st.state, chain_step(&st.chain_before, &nonce, st.state.boot_count), st.sensor_label))
        }
        Message::Status(st) => Err(format!("device: {}", status_result::describe(st.result))),
        _ => Err("expected STATUS".into()),
    };
    s.close();
    r
}

/// Full enrolment: identity certificate (from the project CA, if `dir` has one, otherwise
/// self-issued by the device), CA, host pin, COMMIT (the device creates a new epoch key),
/// then a first session that learns the epoch and the counters. Writes the device record
/// into `record_dir`.
///
/// `open` opens the device port; it is called twice (provisioning, then the first session).
pub fn enroll<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    mut open: impl FnMut() -> Result<Framed<F>, String>,
    opts: &EnrollOptions,
) -> Result<Enrolled, String> {
    let host = host_identity(dir)?;
    let host_der = host.chain[0].clone();
    let ca = if has_ca(dir) {
        let issuer = Ca::from_key_pem_named(&read(&dir.join(CA_KEY))?, &ca_name(dir)?).map_err(|e| e.to_string())?;
        let der = CertificateDer::from_pem_file(dir.join(CA_CERT)).map_err(|e| format!("{CA_CERT}: {e}"))?;
        if der.len() > prov::MAX_CERT_LEN {
            return Err("CA certificate too large for the device".into());
        }
        Some((issuer, der))
    } else {
        None
    };

    let mut io = open()?;
    match io.hello(Mode::Provision, Instant::now() + TIMEOUT) {
        Ok(()) => {}
        Err(LinkError::Refused(s)) if s == panicor_proto::link::ack::LOCKED => {
            drop(io);
            return resume_enrolment(&host, record_dir, open, opts);
        }
        Err(e) => return Err(e.to_string()),
    }
    let mut c = Client { io };
    let info = c.info()?;
    if info.state == DeviceProvState::Committed {
        return Err("device is already provisioned (committed); erase it to re-enrol".into());
    }
    if info.state == DeviceProvState::Empty && info.backend.generation_is_irreversible() && !opts.burn_confirmed {
        return Err(BURN_REFUSED.into());
    }
    if role::read(dir)? == CaRole::Release && has_ca(dir) {
        let mut gaps = info.security.release_gaps();
        if info.backend != KeyBackend::EfuseEcdsa {
            gaps.push(format!("device key backend {:?}, not the eFuse key", info.backend));
        }
        if !gaps.is_empty() {
            return Err(format!(
                "this host's CA is a release CA and enrols only locked-down dongles; this one is not:\n  - {}\n\
                 (prepare it with `panicor-provision prepare`, or use a dev CA for development boards)",
                gaps.join("\n  - ")
            ));
        }
    }
    let serial = info.serial_hex();
    let refused = |e: ProvError| match e {
        ProvError::Device(prov::status::CONFIRM_REQUIRED) => BURN_REFUSED.to_string(),
        e => e.to_string(),
    };
    let pubkey = c.genkey_typed(opts.burn_confirmed).map_err(refused)?;
    let identity = key_id(&pubkey);
    if let Some((issuer, ca_der)) = &ca {
        let ik = issuer.issue_identity(&pubkey).map_err(|e| e.to_string())?;
        if ik.cert_der.len() > prov::MAX_CERT_LEN {
            return Err("identity certificate too large for the device".into());
        }
        c.set_cert(&ik.cert_der)?;
        c.set_ca(ca_der)?;
    }
    c.set_host_pin(&panicor_link::fingerprint(&host_der))?;
    // From COMMIT on the dongle refuses provisioning: if the first session fails, the marker
    // lets the next `enroll` finish the enrolment instead of needing an erase.
    let pending = PendingEnrolment { identity, ik_public: pubkey.clone(), serial: serial.clone() };
    pending.store(record_dir)?;
    c.commit()?;
    drop(c);
    finish_enrolment(&host, record_dir, open, opts, &pending)
}

/// Written before COMMIT, removed with the first record of the enrolment (`<id>.enrolling`).
struct PendingEnrolment {
    identity: [u8; 32],
    ik_public: Vec<u8>,
    serial: String,
}

impl PendingEnrolment {
    fn path(record_dir: &Path, identity: &[u8; 32]) -> std::path::PathBuf {
        record_dir.join(format!("{}.enrolling", short_id(identity)))
    }

    fn store(&self, record_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(record_dir).map_err(|e| format!("{}: {e}", record_dir.display()))?;
        let text = format!(
            "identity = {}\nik_public = {}\nserial = {}\n",
            panicor_proto::to_hex(&self.identity),
            panicor_proto::to_hex(&self.ik_public),
            self.serial
        );
        let p = Self::path(record_dir, &self.identity);
        panicor_link::fsutil::write_atomic(&p, text.as_bytes(), 0o600).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn load_all(record_dir: &Path) -> Vec<Self> {
        let Ok(rd) = fs::read_dir(record_dir) else { return vec![] };
        rd.flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "enrolling"))
            .filter_map(|e| fs::read_to_string(e.path()).ok())
            .filter_map(|t| {
                let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
                Some(Self {
                    identity: panicor_link::parse_fingerprint(&get("identity = ")?)?,
                    ik_public: panicor_proto::parse_hex(&get("ik_public = ")?)?,
                    serial: get("serial = ")?,
                })
            })
            .collect()
    }

    fn remove(&self, record_dir: &Path) {
        let _ = fs::remove_file(Self::path(record_dir, &self.identity));
    }
}

/// A committed dongle whose enrolment did not get to its first session: finish it with the
/// marker of the enrolment that committed it (the TLS session proves it is that dongle).
fn resume_enrolment<F: Read + Write + AsRawFd>(
    host: &Identity,
    record_dir: &Path,
    mut open: impl FnMut() -> Result<Framed<F>, String>,
    opts: &EnrollOptions,
) -> Result<Enrolled, String> {
    let pending = PendingEnrolment::load_all(record_dir);
    if pending.is_empty() {
        return Err("device is already provisioned (committed); erase it to re-enrol".into());
    }
    let mut last = String::new();
    for p in &pending {
        match finish_enrolment(host, record_dir, &mut open, opts, p) {
            Ok(e) => return Ok(e),
            Err(e) => last = e,
        }
    }
    Err(format!("device is committed; finishing its interrupted enrolment failed: {last}"))
}

/// First session: learn the epoch key (issued by the pinned identity key) and the counters;
/// write the record. Tried a few times: the dongle restarts after COMMIT, its port may still
/// be busy or slow to answer.
fn finish_enrolment<F: Read + Write + AsRawFd>(
    host: &Identity,
    record_dir: &Path,
    mut open: impl FnMut() -> Result<Framed<F>, String>,
    opts: &EnrollOptions,
    pending: &PendingEnrolment,
) -> Result<Enrolled, String> {
    let identity = pending.identity;
    let mut attempt = 0;
    // First enrolment: a fresh random label for the motion sensor's user record (C34 #3).
    let label = new_label();
    let (state, chain, epoch, reported) = loop {
        attempt += 1;
        let seen = Arc::new(Mutex::new(None));
        let r = open().and_then(|io| session_state(io, host, identity, EpochPin::Learn(seen.clone()), label));
        match r {
            Ok((state, chain, reported)) => {
                let epoch = (*seen.lock().unwrap_or_else(|e| e.into_inner())).ok_or("device did not present an epoch key")?;
                break (state, chain, epoch, reported);
            }
            Err(e) if attempt >= 4 => {
                return Err(format!("{e} (the dongle is committed: run `panicor-provision enroll` again to finish)"))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    };
    if state.flags & state_flag::TAMPER_MARKER != 0 && !opts.accept_tampered {
        return Err("device carries the eFuse tamper marker (it was tampered with before); \
                    enrol it only after inspection, with --accept-tampered"
            .into());
    }
    let previous = Record::load(record_dir, &identity).ok();
    let mut record = Record::new(
        identity,
        epoch,
        previous.as_ref().map(|r| r.enrol_count + 1).unwrap_or(1),
        opts.accept_tampered,
    );
    record.accept(&state, chain);
    record.ik_public = Some(pending.ik_public.clone());
    record.bootloader_version = previous.as_ref().map(|r| r.bootloader_version).unwrap_or(0);
    record.sensor_label = match check_label(None, label, reported) {
        LabelCheck::PinNew(l) | LabelCheck::AdoptExisting(l) => Some(l),
        _ => None, // not written: panicord writes it at the first arming
    };
    record.store(record_dir)?;
    pending.remove(record_dir);
    let serial = pending.serial.clone();
    record.log(
        record_dir,
        &format!(
            "{} (serial {serial}, flags {})",
            if previous.is_some() { "re-enrolled after a reset" } else { "enrolled" },
            state_flag::describe(state.flags)
        ),
    );
    Ok(Enrolled { serial, identity: panicor_proto::to_hex(&identity), record, re_enrolment: previous.is_some() })
}

/// Accept the device's current counters after a refused boot jump or unknown session (the
/// admin checked the device). The epoch must still match: a reset needs a re-enrolment.
/// Tamper events are only accepted with `accept_tampered`.
pub fn reconfirm<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    accept_tampered: bool,
) -> Result<Record, String> {
    let host = host_identity(dir)?;
    let mut record = Record::load(record_dir, identity)?;
    // An accepted state includes the motion sensor as it is now: a label is written if the
    // record has none, a different one is adopted (the admin checked the dongle).
    let label = if record.sensor_label.is_none() { new_label() } else { [0; 16] };
    let (state, chain, reported) = session_state(io, &host, *identity, EpochPin::Expect(record.epoch), label)?;
    match check_label(record.sensor_label, label, reported) {
        LabelCheck::Match | LabelCheck::NotWritten => {}
        LabelCheck::PinNew(l) | LabelCheck::AdoptExisting(l) => record.sensor_label = Some(l),
        c @ LabelCheck::Mismatch { reported, .. } => {
            eprintln!("WARNING: {c}; accepted with this reconfirm");
            record.sensor_label = (reported != [0; 16]).then_some(reported);
        }
    }
    let tamper = state.tamper_count != record.tamper_count
        || (state.flags & state_flag::TAMPER_MARKER != 0 && !record.tamper_marker_accepted);
    if tamper && !accept_tampered {
        return Err(format!(
            "device reports tamper events (count {}) or the eFuse tamper marker; accept only after \
             inspection, with --accept-tampered",
            state.tamper_count
        ));
    }
    let before = (record.boot_count, record.session_count, record.tamper_count);
    record.accept(&state, chain);
    record.tamper_marker_accepted |= accept_tampered && state.flags & state_flag::TAMPER_MARKER != 0;
    record.store(record_dir)?;
    record.log(
        record_dir,
        &format!(
            "reconfirmed: boot {}->{} session {}->{} tamper {}->{}",
            before.0, record.boot_count, before.1, record.session_count, before.2, record.tamper_count
        ),
    );
    Ok(record)
}

/// The only record in `record_dir`, for commands run without `--identity`.
pub fn single_identity(record_dir: &Path) -> Result<[u8; 32], String> {
    panicor_link::record::single_identity(record_dir)
}

/// The dongle's serial port without `--port`: `/dev/panicor` (the udev rule), else the only
/// Espressif USB serial port in /dev/serial/by-id (a fresh dongle, before the rule exists).
pub fn find_port() -> Result<PathBuf, String> {
    let fixed = Path::new("/dev/panicor");
    if fixed.exists() {
        return Ok(fixed.into());
    }
    let by_id = Path::new("/dev/serial/by-id");
    let mut found: Vec<PathBuf> = std::fs::read_dir(by_id)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains("Espressif"))).collect())
        .unwrap_or_default();
    found.sort();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("no dongle found (neither /dev/panicor nor an Espressif serial port): plug it in, or pass --port".into()),
        many => Err(format!(
            "several Espressif serial ports, pass --port: {}",
            many.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Short label of an identity (record file names).
pub fn label(identity: &[u8; 32]) -> String {
    short_id(identity)
}

/// USB serial number string of the device's USB-Serial-JTAG: the MAC address in upper-case
/// hex with colons (`serial` is the INFO serial, the base MAC in hex).
pub fn usb_serial(serial_hex: &str) -> String {
    serial_hex
        .as_bytes()
        .chunks(2)
        .map(|c| String::from_utf8_lossy(c).to_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

/// udev rule giving this device the stable name /dev/panicor (host/systemd/99-panicor.rules).
pub fn udev_rule(e: &Enrolled) -> String {
    format!(
        "SUBSYSTEM==\"tty\", ATTRS{{idVendor}}==\"303a\", ATTRS{{idProduct}}==\"1001\", \
         ATTRS{{serial}}==\"{}\", SYMLINK+=\"panicor\", TAG+=\"systemd\", MODE=\"0600\"\n",
        usb_serial(&e.serial)
    )
}

/// Configuration snippet for panicord.
pub fn config_snippet(dir: &Path, record_dir: &Path, e: &Enrolled, device: &Path) -> String {
    let ca = if has_ca(dir) { format!("ca_cert = \"{}/{CA_CERT}\"\n", dir.display()) } else { String::new() };
    format!(
        "device = \"{dev}\"\n\n[pki]\n{ca}host_cert = \"{d}/{HOST_CERT}\"\nhost_key = \"{d}/{HOST_KEY}\"\n\
         device_identity = \"{id}\"\n\n[system]\nrecord_dir = \"{r}\"\n",
        dev = device.display(),
        d = dir.display(),
        id = e.identity,
        r = record_dir.display(),
    )
}

// --- firmware update (PLAN.md C29) ------------------------------------------------------

/// What the host reads from an ESP-IDF app image before sending it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInfo {
    pub size: u32,
    pub secure_version: u32,
    pub version: String,
    pub project: String,
    pub sha256: [u8; 32],
}

fn cstr(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// Image header (magic 0xE9), first segment header, then `esp_app_desc_t` at offset 32:
/// magic 0xABCD5432, secure_version, 8 reserved bytes, version[32], project_name[32].
/// The build number in a firmware version string "<x.y.z>+<build>.g<commit>" (PLAN.md C44;
/// firmware `pc_version.h`): 0 without one (images before C44).
pub fn fw_build(version: &str) -> u32 {
    version
        .split_once('+')
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|d| d.parse().ok())
        .unwrap_or(0)
}

pub fn image_info(img: &[u8]) -> Result<ImageInfo, String> {
    if img.len() < 32 + 80 || img[0] != 0xE9 {
        return Err("not an ESP-IDF app image (magic 0xE9)".into());
    }
    let le32 = |o: usize| u32::from_le_bytes(img[o..o + 4].try_into().expect("4"));
    if le32(32) != 0xABCD_5432 {
        return Err("no app description in the image (not an app image?)".into());
    }
    let size = u32::try_from(img.len()).map_err(|_| "image too large")?;
    if size > panicor_proto::app::update::SLOT_SIZE {
        return Err(format!("image of {size} bytes does not fit the update slot"));
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, img);
    Ok(ImageInfo {
        size,
        secure_version: le32(36),
        version: cstr(&img[48..80]),
        project: cstr(&img[80..112]),
        sha256: digest.as_ref().try_into().expect("32"),
    })
}

/// The start of `confirm_update`'s error when UPDATE_CONFIRM went out but no answer came back:
/// retry with `confirm_sent`.
pub const CONFIRM_UNANSWERED: &str = "UPDATE_CONFIRM sent, no answer";

/// After an update: exactly one boot more, no tamper event, no session this host did not
/// record. Returns the dongle's counters to accept.
fn explained_by_one_boot(record: &Record, st: &panicor_proto::app::UpdateState, what: &str) -> Result<DeviceCounters, String> {
    let expected_boot = record.boot_count.saturating_add(1);
    if st.boot_count != expected_boot || st.tamper_count != record.tamper_count || st.chain != record.chain {
        return Err(format!(
            "device state after {what} is not explained by it (boot {} expected {expected_boot}, tamper {} recorded {}{}): \
             check the device, then `panicor-provision reconfirm`",
            st.boot_count,
            st.tamper_count,
            record.tamper_count,
            if st.chain != record.chain { ", sessions this host did not record" } else { "" }
        ));
    }
    Ok(DeviceCounters { boot_count: st.boot_count, session_count: st.session_count, tamper_count: st.tamper_count, flags: st.flags })
}

/// The dongle's record and an update-mode session to it (frozen since 1.0: works whatever
/// main protocol version the dongle speaks).
fn open_update<F: Read + Write + AsRawFd>(dir: &Path, record_dir: &Path, identity: &[u8; 32], io: Framed<F>) -> Result<(Record, Session<F>), String> {
    let host = host_identity(dir)?;
    let record = Record::load(record_dir, identity)?;
    let tls = client_config(&host, *identity, EpochPin::Expect(record.epoch)).map_err(|e| e.to_string())?;
    let s = Session::connect_update(io, tls, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
    Ok((record, s))
}

/// Send `img` in an update session. Returns once the device accepted it (it reboots).
pub fn send_update<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    img: &[u8],
    progress: &mut dyn FnMut(u32, u32),
) -> Result<ImageInfo, String> {
    let info = image_info(img)?;
    if info.project != "panicor" {
        return Err(format!("image is for project {:?}, not panicor", info.project));
    }
    let (record, mut s) = open_update(dir, record_dir, identity, io)?;
    let state = query_state(&mut s)?;
    if state.project != "panicor" {
        s.close();
        return Err(format!("the dongle runs project {:?}", state.project));
    }
    // No downgrade (PLAN.md C44): not older than what runs, nor than what this host installed.
    let (next, running) = (fw_build(&info.version), fw_build(&state.version));
    let floor = running.max(record.firmware_build);
    if next < floor {
        s.close();
        return Err(format!(
            "firmware build {next} ({}) is older than build {floor} (running: {}, installed by this host: {}): refused",
            info.version, state.version, record.firmware_build
        ));
    }
    // The other slot holds the last confirmed image: overwriting it leaves nothing to roll
    // back to (the dongle accepts it - frozen behaviour - so the host refuses).
    if state.pending {
        s.close();
        return Err(format!(
            "the dongle runs an unconfirmed firmware update ({}): confirm it first (`panicor-provision confirm`) or let it roll back",
            state.version
        ));
    }
    let begin = Message::UpdateBegin { size: info.size, secure_version: info.secure_version, sha256: info.sha256 };
    transfer(&mut s, begin, img, progress)?;
    Ok(info)
}

/// UPDATE_BEGIN(_BOOTLOADER), the windowed chunks, UPDATE_END; then the session is closed.
fn transfer<F: Read + Write + AsRawFd>(
    s: &mut Session<F>,
    begin: Message,
    img: &[u8],
    progress: &mut dyn FnMut(u32, u32),
) -> Result<(), String> {
    use panicor_proto::app::update as u;
    let size = img.len() as u32;
    let ack = |s: &mut Session<F>, stage: u8, wait: Duration| -> Result<u32, String> {
        match s.recv(Instant::now() + wait).map_err(|e| e.to_string())? {
            Message::UpdateAck { stage: st, status, offset } if st == stage => {
                if status == u::OK {
                    Ok(offset)
                } else {
                    Err(format!("device refused the update: {}", u::describe(status)))
                }
            }
            other => Err(format!("unexpected answer: {other:?}")),
        }
    };
    s.send(&begin).map_err(|e| e.to_string())?;
    ack(s, u::STAGE_BEGIN, TIMEOUT)?;
    let chunks: Vec<&[u8]> = img.chunks(u::CHUNK).collect();
    let (mut sent, mut acked) = (0usize, 0usize);
    while acked < chunks.len() {
        while sent < chunks.len() && sent - acked < u::WINDOW {
            let offset = (sent * u::CHUNK) as u32;
            s.send(&Message::UpdateData { offset, data: chunks[sent].to_vec() }).map_err(|e| e.to_string())?;
            sent += 1;
        }
        let at = ack(s, u::STAGE_DATA, TIMEOUT)?;
        acked += 1;
        let want = (acked * u::CHUNK).min(img.len()) as u32;
        if at != want {
            return Err(format!("device is at offset {at}, expected {want}"));
        }
        progress(at, size);
    }
    s.send(&Message::UpdateEnd).map_err(|e| e.to_string())?;
    // the device checks the hash and the image (with Secure Boot: the signature) now; a
    // bootloader is also copied over offset 0 before the answer
    ack(s, u::STAGE_END, Duration::from_secs(30))?;
    s.close();
    Ok(())
}

/// A bootloader image (PLAN.md C30c): ESP image magic, `esp_bootloader_desc_t` (magic 0x50)
/// at offset 32 with its version at 36, at most the bootloader region (64 KB), and the
/// number of Secure Boot v2 signature blocks at its end.
#[derive(Debug, Clone)]
pub struct BootloaderInfo {
    pub size: u32,
    pub version: u32,
    pub signatures: usize,
    pub sha256: [u8; 32],
}

pub const BOOTLOADER_MAX: usize = 0x10000;

pub fn bootloader_info(img: &[u8]) -> Result<BootloaderInfo, String> {
    if img.len() < 40 + 80 || img[0] != 0xE9 || img[32] != 0x50 {
        return Err("not an ESP-IDF bootloader image (magic 0xE9, description 0x50)".into());
    }
    if img.len() > BOOTLOADER_MAX {
        return Err(format!("bootloader of {} bytes does not fit the 64 KB region", img.len()));
    }
    // Secure Boot v2: up to 3 signature blocks of 1216 bytes (magic 0xE7, version 0x02) in
    // the sector after the 4 KB-aligned image
    let mut signatures = 0;
    let start = img.len().saturating_sub(4096) / 4096 * 4096;
    for i in 0..3 {
        let o = start + i * 1216;
        if o + 2 <= img.len() && img[o] == 0xE7 && img[o + 1] == 0x02 {
            signatures += 1;
        } else {
            break;
        }
    }
    Ok(BootloaderInfo {
        size: img.len() as u32,
        version: u32::from_le_bytes(img[36..40].try_into().expect("4")),
        signatures,
        sha256: ring::digest::digest(&ring::digest::SHA256, img).as_ref().try_into().expect("32"),
    })
}

/// Send a bootloader in the update mode. `min_signatures`: refuse an image with fewer
/// Secure Boot signatures (a host with a backup key signs with both, so slot 0 can be revoked
/// later without leaving the bootloader unverifiable). Returns once the device has written it
/// over offset 0 (it reboots).
pub fn send_bootloader<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    img: &[u8],
    min_signatures: usize,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<BootloaderInfo, String> {
    let info = bootloader_info(img)?;
    if info.signatures < min_signatures {
        return Err(format!("the bootloader carries {} signature(s), this host needs {min_signatures}", info.signatures));
    }
    let host = host_identity(dir)?;
    let record = Record::load(record_dir, identity)?;
    if record.bootloader_version > info.version {
        return Err(format!(
            "bootloader version {} is older than the {} this host installed on the dongle",
            info.version, record.bootloader_version
        ));
    }
    let tls = client_config(&host, *identity, EpochPin::Expect(record.epoch)).map_err(|e| e.to_string())?;
    let mut s = Session::connect_update(io, tls, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
    let state = query_state(&mut s)?;
    let refusal = if state.pending {
        Some("the dongle runs an unconfirmed firmware update: confirm it first".to_string())
    } else if state.bootloader_version > info.version {
        Some(format!("the dongle runs bootloader {}, newer than {}", state.bootloader_version, info.version))
    } else {
        None
    };
    if let Some(r) = refusal {
        s.close();
        return Err(r);
    }
    let begin = Message::UpdateBeginBootloader { size: info.size, version: info.version, sha256: info.sha256 };
    transfer(&mut s, begin, img, progress)?;
    Ok(info)
}

/// After the reboot with the new bootloader: the dongle must report it, with the boot of the
/// update (+1) and nothing else changed. The version is recorded: this host never installs an
/// older one afterwards.
pub fn confirm_bootloader<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    version: u32,
    digest: Option<[u8; 32]>,
) -> Result<Record, String> {
    let (mut record, mut s) = open_update(dir, record_dir, identity, io)?;
    let st = query_state(&mut s)?;
    s.close();
    let counters = explained_by_one_boot(&record, &st, "the bootloader update")?;
    let chain = record.chain;
    record.accept(&counters, chain);
    if st.bootloader_version != version {
        record.store(record_dir)?;
        return Err(format!("the dongle reports bootloader {}, not {version}", st.bootloader_version));
    }
    record.bootloader_version = version;
    // The attestation now expects this bootloader (PLAN.md C46); unknown: pinned again.
    record.attest.bootloader = digest;
    record.store(record_dir)?;
    record.log(record_dir, &format!("bootloader {version} installed: boot {}", record.boot_count));
    Ok(record)
}

/// A TEE image (PLAN.md C46 step 4): ESP-TEE's app image (project `esp_tee`).
#[derive(Debug, Clone)]
pub struct TeeInfo {
    pub size: u32,
    pub secure_version: u32,
    pub version: String,
    pub sha256: [u8; 32],
    /// What the attestation will report for it (`calc_digest`).
    pub digest: [u8; 32],
}

/// The TEE update slot (firmware/partitions-tee.csv: tee_0 / tee_1).
pub const TEE_SLOT_SIZE: u32 = 0x4_0000;

pub fn tee_image_info(img: &[u8]) -> Result<TeeInfo, String> {
    let app = image_info(img)?;
    if app.project != "esp_tee" {
        return Err(format!("not a TEE image (project \"{}\", expected \"esp_tee\")", app.project));
    }
    if app.size > TEE_SLOT_SIZE {
        return Err(format!("TEE image of {} bytes does not fit the TEE slot", app.size));
    }
    let digest = panicor_link::attest::image_digest(img).ok_or("TEE image without an appended hash")?;
    Ok(TeeInfo { size: app.size, secure_version: app.secure_version, version: app.version, sha256: app.sha256, digest })
}

/// Sends a TEE image (update mode, UPDATE_BEGIN_TEE). The dongle refuses a lower secure
/// version than its running TEE; after the answer to UPDATE_END it lets ESP-TEE verify the
/// image (signature) and restarts into it.
pub fn send_tee_update<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    img: &[u8],
    progress: &mut dyn FnMut(u32, u32),
) -> Result<TeeInfo, String> {
    let info = tee_image_info(img)?;
    let host = host_identity(dir)?;
    let record = Record::load(record_dir, identity)?;
    if !record.attests {
        return Err("this dongle has not attested yet (no ESP-TEE seen): arm it once first".into());
    }
    let tls = client_config(&host, *identity, EpochPin::Expect(record.epoch)).map_err(|e| e.to_string())?;
    let mut s = Session::connect_update(io, tls, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
    let state = query_state(&mut s)?;
    if state.pending {
        s.close();
        return Err("the dongle runs an unconfirmed firmware update: confirm it first".into());
    }
    let begin = Message::UpdateBeginTee { size: info.size, secure_version: info.secure_version, sha256: info.sha256 };
    transfer(&mut s, begin, img, progress)?;
    Ok(info)
}

/// After the restart with the new TEE: exactly one boot more (update mode), then an
/// attestation in a session (not counted: no CONFIG) must report the TEE image this host sent.
/// The record then expects it.
pub fn confirm_tee_update<F: Read + Write + AsRawFd, G: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io_update: Framed<F>,
    io_session: impl FnOnce() -> Result<Framed<G>, String>,
    info: &TeeInfo,
) -> Result<Record, String> {
    let (mut record, mut s) = open_update(dir, record_dir, identity, io_update)?;
    let st = query_state(&mut s)?;
    s.close();
    drop(s); // releases the tty lock for the next session
    let counters = explained_by_one_boot(&record, &st, "the TEE update")?;
    let chain = record.chain;
    record.accept(&counters, chain);
    record.store(record_dir)?;

    let host = host_identity(dir)?;
    let tls = client_config(&host, *identity, EpochPin::Expect(record.epoch)).map_err(|e| e.to_string())?;
    let mut s = Session::connect(io_session()?, tls, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
    let ik = s.peer_ik_point().ok_or("no device key in the session chain")?;
    let nonce: [u8; 32] = new_nonce().repeat(2).try_into().expect("32");
    let bundle = panicor_link::attest::fetch(&mut s, &nonce, Instant::now() + Duration::from_secs(15));
    s.close();
    let bundle = bundle.map_err(|e| e.to_string())?.ok_or("the dongle no longer attests (TEE missing?)")?;
    let claims = panicor_link::attest::verify(&bundle, &ik, &nonce)?;
    if !claims.tee.digest_validated || !claims.tee.sign_verified {
        return Err("the dongle reports its TEE image as unverified".into());
    }
    if claims.tee.digest != info.digest {
        record.log(record_dir, "TEE update NOT running (the old TEE stayed or rolled back)");
        return Err("the dongle does not run the TEE image that was sent (refused at the switch, or rolled back)".into());
    }
    record.attest.tee = Some(info.digest);
    record.store(record_dir)?;
    record.log(record_dir, &format!("TEE {} (secure version {}) installed: boot {}", info.version, info.secure_version, record.boot_count));
    Ok(record)
}

/// UPDATE_QUERY -> UPDATE_STATE in an update-mode session.
fn query_state<F: Read + Write + AsRawFd>(s: &mut Session<F>) -> Result<panicor_proto::app::UpdateState, String> {
    s.send(&Message::UpdateQuery).map_err(|e| e.to_string())?;
    match s.recv(Instant::now() + TIMEOUT).map_err(|e| e.to_string())? {
        Message::UpdateState(st) if st.update_protocol == u32::from(panicor_proto::UPDATE_PROTOCOL_VERSION) => Ok(st),
        Message::UpdateState(st) => Err(format!("update protocol {} (expected {})", st.update_protocol, panicor_proto::UPDATE_PROTOCOL_VERSION)),
        other => Err(format!("unexpected answer to UPDATE_QUERY: {other:?}")),
    }
}

/// Read-only: the dongle's UPDATE_STATE (versions, counters, pending image) in the update mode,
/// which every firmware from 1.0 on answers. Changes nothing, not even the record.
pub fn query<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
) -> Result<panicor_proto::app::UpdateState, String> {
    let (_, mut s) = open_update(dir, record_dir, identity, io)?;
    let st = query_state(&mut s);
    s.close();
    st
}

/// After the update's reboot: an update-mode session (frozen since 1.0, independent of the
/// main protocol version) that checks the dongle runs exactly `version` as a pending image
/// and is exactly where the record left it plus the update's one boot, then confirms it.
/// Refused: a rolled-back update (no pending image, or another version), another power-up,
/// or a session this host did not record (check, then `reconfirm`).
pub fn confirm_update<F: Read + Write + AsRawFd>(
    dir: &Path,
    record_dir: &Path,
    identity: &[u8; 32],
    io: Framed<F>,
    version: &str,
    confirm_sent: bool,
    digest: Option<[u8; 32]>,
) -> Result<Record, String> {
    use panicor_proto::app::update as u;
    let (mut record, mut s) = open_update(dir, record_dir, identity, io)?;
    let st = query_state(&mut s)?;
    let counters = explained_by_one_boot(&record, &st, "the update")?;
    let before = record.boot_count;
    let chain = record.chain;
    // Confirmed already, only the answer was lost: this host sent UPDATE_CONFIRM before
    // (`confirm_sent`, the retry after a missing UPDATE_ACK) and the dongle runs `version`
    // without a pending image and no boot since. Without that, the same picture is a rollback
    // to an image of the same version.
    if confirm_sent && !st.pending && st.version == version {
        s.close();
        record.accept(&counters, chain);
        record.store(record_dir)?;
        record.log(record_dir, &format!("firmware update {version} confirmed (the earlier answer was lost): boot {before}->{}", record.boot_count));
        return Ok(record);
    }
    // The boot is explained either way, so it is recorded. A dongle without a pending image,
    // or with another version, rolled back (self-check, reset or the 60 s timer).
    if !st.pending || st.version != version {
        record.accept(&counters, chain);
        record.store(record_dir)?;
        record.log(record_dir, &format!("firmware update NOT running (rolled back): boot {before}->{}, runs {}", record.boot_count, st.version));
        s.close();
        return Err(format!(
            "the device runs {} ({}), not the update {version}: the update was rolled back (see its log); nothing to confirm",
            st.version,
            if st.pending { "pending" } else { "confirmed earlier" }
        ));
    }
    s.send(&Message::UpdateConfirm).map_err(|e| format!("{CONFIRM_UNANSWERED}: {e}"))?;
    match s.recv(Instant::now() + TIMEOUT).map_err(|e| format!("{CONFIRM_UNANSWERED}: {e}"))? {
        Message::UpdateAck { stage, status: u::OK, .. } if stage == u::STAGE_CONFIRM => {}
        Message::UpdateAck { stage, status, .. } if stage == u::STAGE_CONFIRM => {
            return Err(format!("the device did not confirm: {}", u::describe(status)));
        }
        other => return Err(format!("unexpected answer to UPDATE_CONFIRM: {other:?}")),
    }
    s.close();
    record.accept(&counters, chain);
    record.firmware_build = record.firmware_build.max(fw_build(version));
    // The attestation now expects this app (PLAN.md C46); unknown: pinned again.
    record.attest.app = digest;
    record.store(record_dir)?;
    record.log(record_dir, &format!("firmware update {version} confirmed: boot {before}->{}", record.boot_count));
    Ok(record)
}
