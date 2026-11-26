//! Provisioning: project CA, host identity, and enrolment of a device over USB.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use panicor_link::framed::Framed;
use panicor_link::LinkError;
use panicor_pki::{create_ca, fingerprint_hex, Ca};
use panicor_proto::link::{Kind, Mode};
use panicor_proto::prov::{self, DeviceProvState, Info};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;

pub const CA_CERT: &str = "ca.crt";
pub const CA_KEY: &str = "ca.key";
pub const HOST_CERT: &str = "host.crt";
pub const HOST_KEY: &str = "host.key";

const TIMEOUT: Duration = Duration::from_secs(10);

fn write_new(path: &Path, data: &str, mode: u32) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(data.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Create CA and host identity in `dir`. Refuses to overwrite existing files.
pub fn init(dir: &Path, host_name: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for n in [CA_CERT, CA_KEY, HOST_CERT, HOST_KEY] {
        if dir.join(n).exists() {
            return Err(format!("{} already exists; refusing to overwrite", dir.join(n).display()));
        }
    }
    let ca = create_ca().map_err(|e| e.to_string())?;
    let issuer = Ca::from_key_pem(ca.key_pem.as_deref().expect("ca key")).map_err(|e| e.to_string())?;
    let host = issuer.issue_host(host_name).map_err(|e| e.to_string())?;
    write_new(&dir.join(CA_KEY), ca.key_pem.as_deref().expect("ca key"), 0o600)?;
    write_new(&dir.join(CA_CERT), &ca.cert_pem, 0o644)?;
    write_new(&dir.join(HOST_KEY), host.key_pem.as_deref().expect("host key"), 0o600)?;
    write_new(&dir.join(HOST_CERT), &host.cert_pem, 0o644)?;
    Ok(())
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

impl<F: Read + Write + AsRawFd> Client<F> {
    pub fn connect(mut io: Framed<F>) -> Result<Self, String> {
        io.hello(Mode::Provision, Instant::now() + TIMEOUT).map_err(|e| e.to_string())?;
        Ok(Self { io })
    }

    fn call(&mut self, cmd: u8, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut req = vec![cmd];
        req.extend_from_slice(data);
        self.io.send(Kind::ProvReq, &req).map_err(|e| e.to_string())?;
        self.io.set_deadline(Some(Instant::now() + TIMEOUT));
        let f = self.io.recv().map_err(|e: LinkError| e.to_string())?;
        if f.kind != Kind::ProvRsp {
            return Err("expected PROV_RSP".into());
        }
        let (rcmd, status, rest) = prov::split_response(&f.payload).map_err(|e| e.to_string())?;
        if rcmd != cmd {
            return Err("response for a different command".into());
        }
        if status != prov::status::OK {
            return Err(format!("device: {}", prov::status::describe(status)));
        }
        Ok(rest.to_vec())
    }

    pub fn info(&mut self) -> Result<Info, String> {
        Info::decode(&self.call(prov::CMD_INFO, &[])?).map_err(|e| e.to_string())
    }

    /// `burn_confirmed`: the user agreed that a device without a key may burn one
    /// irreversibly (eFuse backend). Devices that already have a key return it unchanged.
    pub fn genkey(&mut self, burn_confirmed: bool) -> Result<Vec<u8>, String> {
        let k = self.call(prov::CMD_GENKEY, &prov::genkey::request(burn_confirmed))?;
        if k.len() != prov::PUBKEY_LEN || k[0] != 0x04 {
            return Err("device returned a malformed public key".into());
        }
        Ok(k)
    }

    pub fn set_cert(&mut self, der: &[u8]) -> Result<(), String> {
        self.call(prov::CMD_SET_CERT, der).map(drop)
    }

    pub fn set_ca(&mut self, der: &[u8]) -> Result<(), String> {
        self.call(prov::CMD_SET_CA, der).map(drop)
    }

    pub fn set_host_pin(&mut self, pin: &[u8; 32]) -> Result<(), String> {
        self.call(prov::CMD_SET_HOST_PIN, pin).map(drop)
    }

    pub fn commit(&mut self) -> Result<(), String> {
        self.call(prov::CMD_COMMIT, &[]).map(drop)
    }
}

#[derive(Debug)]
pub struct Enrolled {
    pub serial: String,
    pub fingerprint: String,
    pub cert_path: PathBuf,
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// What `enroll` prints when a device would burn its key without the confirmation flag.
pub const BURN_REFUSED: &str = "the device has no key yet and creating it burns an eFuse key block, which is \
irreversible; run enroll again with --burn-ecdsa-key to allow it";

/// Full enrolment: key, certificate, CA, host pin, commit.
///
/// `burn_confirmed` allows a device whose key generation is irreversible (eFuse ECDSA) to
/// create its key; without it such a device is refused before anything is written.
pub fn enroll<F: Read + Write + AsRawFd>(dir: &Path, io: Framed<F>, burn_confirmed: bool) -> Result<Enrolled, String> {
    let issuer = Ca::from_key_pem(&read(&dir.join(CA_KEY))?).map_err(|e| e.to_string())?;
    let ca_der = CertificateDer::from_pem_file(dir.join(CA_CERT)).map_err(|e| format!("{CA_CERT}: {e}"))?;
    let host_der = CertificateDer::from_pem_file(dir.join(HOST_CERT)).map_err(|e| format!("{HOST_CERT}: {e}"))?;
    if ca_der.len() > prov::MAX_CERT_LEN {
        return Err("CA certificate too large for the device".into());
    }

    let mut c = Client::connect(io)?;
    let info = c.info()?;
    if info.state == DeviceProvState::Committed {
        return Err("device is already provisioned (committed)".into());
    }
    if info.state == DeviceProvState::Empty && info.backend.generation_is_irreversible() && !burn_confirmed {
        return Err(BURN_REFUSED.into());
    }
    let serial = info.serial_hex();
    let pubkey = c.genkey(burn_confirmed).map_err(|e| {
        if e.ends_with(prov::status::describe(prov::status::CONFIRM_REQUIRED)) {
            BURN_REFUSED.to_string()
        } else {
            e
        }
    })?;
    let dev = issuer.issue_device(&serial, &pubkey).map_err(|e| e.to_string())?;
    if dev.cert_der.len() > prov::MAX_CERT_LEN {
        return Err("device certificate too large for the device".into());
    }
    c.set_cert(&dev.cert_der)?;
    c.set_ca(&ca_der)?;
    c.set_host_pin(&panicor_link::fingerprint(&host_der))?;
    c.commit()?;

    let cert_path = dir.join(format!("device-{serial}.crt"));
    fs::write(&cert_path, &dev.cert_pem).map_err(|e| format!("{}: {e}", cert_path.display()))?;
    Ok(Enrolled { serial, fingerprint: fingerprint_hex(&dev.cert_der), cert_path })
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
pub fn config_snippet(dir: &Path, e: &Enrolled, device: &Path) -> String {
    format!(
        "device = \"{dev}\"\n\n[pki]\nca_cert = \"{d}/{CA_CERT}\"\nhost_cert = \"{d}/{HOST_CERT}\"\n\
         host_key = \"{d}/{HOST_KEY}\"\ndevice_fingerprint = \"{fp}\"\n",
        dev = device.display(),
        d = dir.display(),
        fp = e.fingerprint
    )
}
