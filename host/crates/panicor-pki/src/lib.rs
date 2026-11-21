//! Project CA and certificate issuance for panicor.
//!
//! - The CA has a fixed distinguished name, so an issuer can be rebuilt from the CA key alone.
//! - Device certificates are issued over the raw P-256 public key reported by the device.
//! - All keys are ECDSA P-256; certificates are valid for 100 years (the device has no clock,
//!   identity is enforced by pinning).

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PublicKeyData, SignatureAlgorithm, PKCS_ECDSA_P256_SHA256,
};
use rustls_pki_types::CertificateDer;

pub use rcgen::Error;

pub const DEVICE_SAN: &str = "device.panicor.invalid";
const VALID_YEARS: i32 = 100;

/// PEM-encoded certificate and private key.
pub struct Issued {
    pub cert_der: CertificateDer<'static>,
    pub cert_pem: String,
    pub key_pem: Option<String>,
}

fn validity(params: &mut CertificateParams) {
    let now = time_now_year();
    params.not_before = rcgen::date_time_ymd(now - 1, 1, 1);
    params.not_after = rcgen::date_time_ymd(now + VALID_YEARS, 1, 1);
}

fn time_now_year() -> i32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Good enough for choosing a validity window.
    1970 + (secs / 31_556_952) as i32
}

fn ca_params() -> CertificateParams {
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::OrganizationName, "panicor");
    dn.push(DnType::CommonName, "panicor CA");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
    validity(&mut p);
    p
}

/// Create a new CA key and self-signed CA certificate.
pub fn create_ca() -> Result<Issued, Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let cert = ca_params().self_signed(&key)?;
    Ok(Issued { cert_pem: cert.pem(), cert_der: cert.der().clone(), key_pem: Some(key.serialize_pem()) })
}

/// The CA as an issuer, from its PEM private key.
pub struct Ca {
    issuer: Issuer<'static, KeyPair>,
}

impl Ca {
    pub fn from_key_pem(key_pem: &str) -> Result<Self, Error> {
        let key = KeyPair::from_pem(key_pem)?;
        Ok(Self { issuer: Issuer::new(ca_params(), key) })
    }

    fn leaf_params(cn: &str, san: Vec<String>, eku: ExtendedKeyUsagePurpose) -> Result<CertificateParams, Error> {
        let mut p = CertificateParams::new(san)?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::OrganizationName, "panicor");
        dn.push(DnType::CommonName, cn);
        p.distinguished_name = dn;
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![eku];
        p.use_authority_key_identifier_extension = true;
        validity(&mut p);
        Ok(p)
    }

    /// New host key pair and client certificate.
    pub fn issue_host(&self, name: &str) -> Result<Issued, Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let p = Self::leaf_params(&format!("panicor host {name}"), vec![], ExtendedKeyUsagePurpose::ClientAuth)?;
        let cert = p.signed_by(&key, &self.issuer)?;
        Ok(Issued { cert_pem: cert.pem(), cert_der: cert.der().clone(), key_pem: Some(key.serialize_pem()) })
    }

    /// Server certificate for a device, over its 65-byte uncompressed P-256 public key.
    pub fn issue_device(&self, serial: &str, public_key: &[u8]) -> Result<Issued, Error> {
        let pk = RawP256(validate_point(public_key)?);
        let p = Self::leaf_params(
            &format!("panicor device {serial}"),
            vec![DEVICE_SAN.to_string()],
            ExtendedKeyUsagePurpose::ServerAuth,
        )?;
        let cert = p.signed_by(&pk, &self.issuer)?;
        Ok(Issued { cert_pem: cert.pem(), cert_der: cert.der().clone(), key_pem: None })
    }

    /// Server certificate plus key, for the simulator (software device key on the host).
    pub fn issue_device_with_key(&self, serial: &str) -> Result<Issued, Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut issued = self.issue_device(serial, key.public_key_raw())?;
        issued.key_pem = Some(key.serialize_pem());
        Ok(issued)
    }
}

/// A software P-256 key, as the simulator's stand-in for the device key.
pub struct SoftwareKey {
    pub pkcs8_der: Vec<u8>,
    pub public_raw: Vec<u8>,
}

pub fn generate_software_key() -> Result<SoftwareKey, Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    Ok(SoftwareKey { pkcs8_der: key.serialize_der(), public_raw: key.public_key_raw().to_vec() })
}

/// Reject anything that is not an uncompressed point on P-256.
fn validate_point(public_key: &[u8]) -> Result<Vec<u8>, Error> {
    if public_key.len() != 65 || public_key[0] != 0x04 {
        return Err(Error::RingUnspecified);
    }
    // ring validates the peer point (on curve, not identity) before an ECDH agreement, so an
    // agreement with a throw-away key is a full public key validation.
    let rng = ring::rand::SystemRandom::new();
    let eph = ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::ECDH_P256, &rng)
        .map_err(|_| Error::RingUnspecified)?;
    let peer = ring::agreement::UnparsedPublicKey::new(&ring::agreement::ECDH_P256, public_key);
    ring::agreement::agree_ephemeral(eph, &peer, |_| ()).map_err(|_| Error::RingUnspecified)?;
    Ok(public_key.to_vec())
}

struct RawP256(Vec<u8>);

impl PublicKeyData for RawP256 {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }
    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_ECDSA_P256_SHA256
    }
}

/// Lower-case hex SHA-256 over DER, the pin format used in configuration files.
pub fn fingerprint_hex(der: &[u8]) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, der);
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ca_issues_host_and_device() {
        let ca = create_ca().unwrap();
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).unwrap();
        let host = issuer.issue_host("test").unwrap();
        let dev = issuer.issue_device_with_key("0011223344aa").unwrap();
        assert!(host.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(dev.key_pem.is_some());
        assert_eq!(fingerprint_hex(&dev.cert_der).len(), 64);
    }

    #[test]
    fn rejects_malformed_device_key() {
        let ca = create_ca().unwrap();
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).unwrap();
        assert!(issuer.issue_device("x", &[0u8; 64]).is_err());
        assert!(issuer.issue_device("x", &[0x02; 65]).is_err());
        assert!(issuer.issue_device("x", &[0x04; 65]).is_err());
    }
}
