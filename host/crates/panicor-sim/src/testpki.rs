//! Throw-away PKI for tests: host identity (with or without a project CA), a provisioned
//! software device (IK, IK certificate, EK, EK certificate) and the host's device record.

use std::fs;
use std::path::{Path, PathBuf};

use panicor_link::ids::key_id;
use panicor_link::record::Record;
use panicor_pki::{create_ca, fingerprint_hex, self_signed_host, Ca, DeviceIssuer, SoftwareKey};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;

use crate::Store;

pub struct TestPki {
    pub dir: PathBuf,
    /// None: no project CA (pinning only).
    pub ca_cert: Option<PathBuf>,
    pub ca_key: Option<PathBuf>,
    pub host_cert: PathBuf,
    pub host_key: PathBuf,
    pub host_fingerprint: String,
    /// Directory with the host's device record.
    pub record_dir: PathBuf,
    /// Hex SHA-256 of the device's IK public key (panicord `pki.device_identity`).
    pub device_identity: String,
    device: Device,
}

/// The provisioned device's key material.
struct Device {
    ik: SoftwareKey,
    ik_cert: Vec<u8>,
    ek: SoftwareKey,
    ek_cert: Vec<u8>,
    ca: Option<Vec<u8>>,
    host_pin: [u8; 32],
}

impl Device {
    fn new(ca: Option<(&Ca, Vec<u8>)>, host_pin: [u8; 32]) -> Self {
        let ik = panicor_pki::generate_software_key().expect("ik");
        let issuer = DeviceIssuer::new(&ik.pkcs8_der, &ik.public_raw).expect("device issuer");
        let ik_cert = match &ca {
            Some((ca, _)) => ca.issue_identity(&ik.public_raw).expect("ik cert").cert_der.to_vec(),
            None => issuer.self_issue_identity().expect("self-issued ik cert").cert_der.to_vec(),
        };
        let (ek, ek_cert) = issuer.issue_epoch().expect("epoch");
        Self { ik, ik_cert, ek, ek_cert: ek_cert.cert_der.to_vec(), ca: ca.map(|c| c.1), host_pin }
    }

    fn store(&self) -> Store {
        Store {
            ik: Some(SoftwareKey { pkcs8_der: self.ik.pkcs8_der.clone(), public_raw: self.ik.public_raw.clone() }),
            ik_cert: Some(self.ik_cert.clone()),
            ca: self.ca.clone(),
            host_pin: Some(self.host_pin),
            committed: true,
            ek: Some(SoftwareKey { pkcs8_der: self.ek.pkcs8_der.clone(), public_raw: self.ek.public_raw.clone() }),
            ek_cert: Some(self.ek_cert.clone()),
            ..Store::default()
        }
    }
}

fn write(path: &Path, data: &str) {
    fs::write(path, data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

impl TestPki {
    /// Host identity under a project CA; device IK certificate issued by that CA.
    pub fn generate(dir: &Path) -> Self {
        Self::build(dir, true)
    }

    /// No project CA: self-signed host certificate, self-issued IK certificate.
    pub fn generate_no_ca(dir: &Path) -> Self {
        Self::build(dir, false)
    }

    fn build(dir: &Path, with_ca: bool) -> Self {
        fs::create_dir_all(dir).expect("create pki dir");
        let p = |n: &str| dir.join(n);
        let (ca, host) = if with_ca {
            let ca = create_ca().expect("ca");
            let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).expect("issuer");
            let host = issuer.issue_host("test").expect("host");
            write(&p("ca.crt"), &ca.cert_pem);
            write(&p("ca.key"), ca.key_pem.as_deref().unwrap());
            (Some((issuer, ca.cert_der.to_vec())), host)
        } else {
            (None, self_signed_host("test").expect("host"))
        };
        write(&p("host.crt"), &host.cert_pem);
        write(&p("host.key"), host.key_pem.as_deref().unwrap());
        let host_pin = panicor_link::fingerprint(&host.cert_der);
        let device = Device::new(ca.as_ref().map(|(c, d)| (c, d.clone())), host_pin);

        let identity = key_id(&device.ik.public_raw);
        let record_dir = p("records");
        Record::new(identity, key_id(&device.ek.public_raw), 1, false)
        .store(&record_dir)
        .expect("record");
        Self {
            dir: dir.to_path_buf(),
            ca_cert: with_ca.then(|| p("ca.crt")),
            ca_key: with_ca.then(|| p("ca.key")),
            host_cert: p("host.crt"),
            host_key: p("host.key"),
            host_fingerprint: fingerprint_hex(&host.cert_der),
            record_dir,
            device_identity: panicor_proto::to_hex(&identity),
            device,
        }
    }

    /// The enrolled device.
    pub fn device_store(&self) -> Store {
        self.device.store()
    }

    /// The enrolled device with a TEE firmware: answers attestation (PLAN.md C46) with the
    /// given bootloader, TEE and app digests.
    pub fn attesting_store(&self, digests: [[u8; 32]; 3]) -> Store {
        let mut s = self.device.store();
        let issuer = DeviceIssuer::new(&self.device.ik.pkcs8_der, &self.device.ik.public_raw).unwrap();
        let (k, c) = issuer.issue_attestation().unwrap();
        s.attesting = true;
        s.att = Some((k, c.cert_der.to_vec()));
        s.att_digests = digests;
        s
    }

    /// The same die after an NVS erase and re-provisioning (by anyone): same IK, new epoch.
    pub fn reset_store(&self) -> Store {
        let mut s = self.device.store();
        let issuer = DeviceIssuer::new(&self.device.ik.pkcs8_der, &self.device.ik.public_raw).unwrap();
        let (ek, ek_cert) = issuer.issue_epoch().unwrap();
        s.ek = Some(ek);
        s.ek_cert = Some(ek_cert.cert_der.to_vec());
        s
    }

    /// Another device (different IK), provisioned for this host and, if used, this CA.
    pub fn impostor_store(&self) -> Store {
        let ca = self.ca_key.as_ref().map(|k| {
            let issuer = Ca::from_key_pem(&fs::read_to_string(k).unwrap()).unwrap();
            let der = CertificateDer::from_pem_file(self.ca_cert.as_ref().unwrap()).unwrap().to_vec();
            (issuer, der)
        });
        let host_der = CertificateDer::from_pem_file(&self.host_cert).unwrap();
        Device::new(ca.as_ref().map(|(c, d)| (c, d.clone())), panicor_link::fingerprint(&host_der)).store()
    }

    /// The enrolled device, but with an EK certificate for a name outside its IK's name
    /// constraint (a compromised device trying to impersonate another one).
    pub fn out_of_name_store(&self) -> Store {
        let mut s = self.device.store();
        let issuer = DeviceIssuer::new(&self.device.ik.pkcs8_der, &self.device.ik.public_raw).unwrap();
        let (ek, ek_cert) = issuer.issue_epoch_for_name("other.dev.panicor.invalid").unwrap();
        s.ek = Some(ek);
        s.ek_cert = Some(ek_cert.cert_der.to_vec());
        s
    }

    /// Pin the current EK of `store` in the record (as a re-enrolment would).
    pub fn pin_epoch_of(&self, store: &Store) {
        let id = panicor_link::parse_fingerprint(&self.device_identity).unwrap();
        let mut r = Record::load(&self.record_dir, &id).unwrap();
        r.epoch = key_id(&store.ek.as_ref().unwrap().public_raw);
        r.store(&self.record_dir).unwrap();
    }
}
