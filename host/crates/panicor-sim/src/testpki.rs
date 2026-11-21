//! Throw-away PKI for tests: CA, host identity and a software device identity, as files.

use std::fs;
use std::path::{Path, PathBuf};

use panicor_pki::{create_ca, fingerprint_hex, Ca};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

use crate::Store;

pub struct TestPki {
    pub dir: PathBuf,
    pub ca_cert: PathBuf,
    pub ca_key: PathBuf,
    pub host_cert: PathBuf,
    pub host_key: PathBuf,
    pub device_fingerprint: String,
    pub host_fingerprint: String,
    device_cert_der: Vec<u8>,
    device_key_pkcs8: Vec<u8>,
    ca_der: Vec<u8>,
}

fn write(path: &Path, data: &str) {
    fs::write(path, data).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

impl TestPki {
    pub fn generate(dir: &Path) -> Self {
        fs::create_dir_all(dir).expect("create pki dir");
        let ca = create_ca().expect("ca");
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).expect("issuer");
        let host = issuer.issue_host("test").expect("host");
        let device = issuer.issue_device_with_key("5a1100000001").expect("device");

        let p = |n: &str| dir.join(n);
        write(&p("ca.crt"), &ca.cert_pem);
        write(&p("ca.key"), ca.key_pem.as_deref().unwrap());
        write(&p("host.crt"), &host.cert_pem);
        write(&p("host.key"), host.key_pem.as_deref().unwrap());

        let device_key = PrivatePkcs8KeyDer::from_pem_slice(device.key_pem.as_deref().unwrap().as_bytes())
            .expect("device key pem");
        Self {
            dir: dir.to_path_buf(),
            ca_cert: p("ca.crt"),
            ca_key: p("ca.key"),
            host_cert: p("host.crt"),
            host_key: p("host.key"),
            device_fingerprint: fingerprint_hex(&device.cert_der),
            host_fingerprint: fingerprint_hex(&host.cert_der),
            device_cert_der: device.cert_der.to_vec(),
            device_key_pkcs8: device_key.secret_pkcs8_der().to_vec(),
            ca_der: ca.cert_der.to_vec(),
        }
    }

    /// A device store provisioned for this PKI.
    pub fn device_store(&self) -> Store {
        let host_der = CertificateDer::from_pem_file(&self.host_cert).expect("host cert");
        Store::provisioned(
            self.device_key_pkcs8.clone(),
            Vec::new(),
            self.device_cert_der.clone(),
            self.ca_der.clone(),
            panicor_link::fingerprint(&host_der),
        )
    }

    /// A device store with a different (unknown) device identity under the same CA.
    pub fn impostor_store(&self) -> Store {
        let other = TestPki::generate(&self.dir.join("impostor"));
        let mut s = other.device_store();
        // Same CA as the real device, so only the pin can tell them apart.
        let issuer = Ca::from_key_pem(&fs::read_to_string(&self.ca_key).unwrap()).unwrap();
        let fake = issuer.issue_device_with_key("5a11000000ff").unwrap();
        let key = PrivatePkcs8KeyDer::from_pem_slice(fake.key_pem.unwrap().as_bytes()).unwrap();
        s.key = Some(panicor_pki::SoftwareKey { pkcs8_der: key.secret_pkcs8_der().to_vec(), public_raw: vec![] });
        s.cert = Some(fake.cert_der.to_vec());
        s.ca = Some(self.ca_der.clone());
        let host_der = CertificateDer::from_pem_file(&self.host_cert).unwrap();
        s.host_pin = Some(panicor_link::fingerprint(&host_der));
        s
    }
}
