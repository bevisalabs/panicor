//! Certificates for panicor (PLAN.md C14). All keys are ECDSA P-256.
//!
//! ```text
//! project CA (optional, offline, pathLen 1)
//!   └─ IK certificate  "panicor device <id16>"   CA:TRUE pathLen 0, nameConstraints <id16>.dev.panicor.invalid
//!        │             issued by the project CA, or self-issued by the device without one
//!        └─ EK certificate "panicor epoch <id16>" leaf, serverAuth, SAN <id16>.dev.panicor.invalid
//!                      issued by the device at every COMMIT (epoch key, lives until a reset)
//! ```
//!
//! Identity = SHA-256 of the IK public key (65-byte uncompressed point), epoch = the same for
//! the EK. The DNs and the validity are fixed conventions shared with the firmware
//! (`firmware/main/epoch.c`), so issuer and subject names match byte for byte.

use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, DistinguishedName, DnType, ExtendedKeyUsagePurpose, GeneralSubtree,
    IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints, PublicKeyData, SignatureAlgorithm,
    PKCS_ECDSA_P256_SHA256,
};
use rustls_pki_types::CertificateDer;

pub use rcgen::Error;

pub use panicor_link::ids::{device_name, key_id, short_id, DEVICE_DOMAIN};
const VALID_YEARS: i32 = 100;

/// PEM-encoded certificate and, where it was generated here, the private key.
pub struct Issued {
    pub cert_der: CertificateDer<'static>,
    pub cert_pem: String,
    pub key_pem: Option<String>,
}

impl Issued {
    fn from(cert: rcgen::Certificate, key: Option<&KeyPair>) -> Self {
        Self { cert_pem: cert.pem(), cert_der: cert.der().clone(), key_pem: key.map(|k| k.serialize_pem()) }
    }
}

fn validity_from_now(params: &mut CertificateParams) {
    let now = time_now_year();
    params.not_before = rcgen::date_time_ymd(now - 1, 1, 1);
    params.not_after = rcgen::date_time_ymd(now + VALID_YEARS, 1, 1);
}

/// Device certificates: the device has no clock, so a fixed window that covers its life.
fn device_validity(params: &mut CertificateParams) {
    params.not_before = rcgen::date_time_ymd(2026, 1, 1);
    params.not_after = rcgen::date_time_ymd(9999, 12, 31);
}

fn time_now_year() -> i32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Good enough for choosing a validity window.
    1970 + (secs / 31_556_952) as i32
}

fn dn(cn: &str) -> DistinguishedName {
    let mut dn = DistinguishedName::new();
    dn.push(DnType::OrganizationName, "panicor");
    dn.push(DnType::CommonName, cn);
    dn
}

/// Common name of a CA created without a name (the CAs from before C30 keep it).
pub const DEFAULT_CA_CN: &str = "panicor CA";

/// Common name of a named CA (C30: production CAs are named after their host).
pub fn ca_cn(name: &str) -> String {
    if name.is_empty() { DEFAULT_CA_CN.to_string() } else { format!("{DEFAULT_CA_CN} {name}") }
}

fn ca_params(cn: &str) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name = dn(cn);
    // pathLen 1: the CA issues IK certificates, which issue EK certificates.
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(1));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
    validity_from_now(&mut p);
    p
}

/// IK certificate profile: a sub-CA limited to its own device name.
fn identity_params(identity: &[u8; 32]) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name = dn(&format!("panicor device {}", short_id(identity)));
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::DnsName(device_name(identity))],
        excluded_subtrees: vec![],
    });
    device_validity(&mut p);
    p
}

/// Subject Key Identifier for a non-CA certificate (rcgen writes it for CA certificates only);
/// same key-id method as rcgen's own.
fn add_subject_key_id(p: &mut CertificateParams, key: &impl PublicKeyData) {
    let id = p.key_identifier(key);
    let mut content = vec![0x04, id.len() as u8];
    content.extend_from_slice(&id);
    p.custom_extensions.push(CustomExtension::from_oid_content(&[2, 5, 29, 14], content));
}

/// EK certificate profile (the device's TLS server certificate). Issued by IK: carries the
/// IK's key identifier (AKID); the caller adds its own SKID.
fn epoch_params(identity: &[u8; 32]) -> Result<CertificateParams, Error> {
    let mut p = CertificateParams::new(vec![device_name(identity)])?;
    p.use_authority_key_identifier_extension = true;
    p.distinguished_name = dn(&format!("panicor epoch {}", short_id(identity)));
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    device_validity(&mut p);
    Ok(p)
}

fn host_params(name: &str) -> CertificateParams {
    let mut p = CertificateParams::default();
    p.distinguished_name = dn(&format!("panicor host {name}"));
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    validity_from_now(&mut p);
    p
}

/// Create a new CA key and self-signed CA certificate.
pub fn create_ca() -> Result<Issued, Error> {
    create_ca_named(DEFAULT_CA_CN)
}

/// As [`create_ca`], with the common name `cn` (see [`ca_cn`]).
pub fn create_ca_named(cn: &str) -> Result<Issued, Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let cert = ca_params(cn).self_signed(&key)?;
    Ok(Issued::from(cert, Some(&key)))
}

/// Host identity without a project CA: a self-signed client certificate (the device pins it).
pub fn self_signed_host(name: &str) -> Result<Issued, Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let cert = host_params(name).self_signed(&key)?;
    Ok(Issued::from(cert, Some(&key)))
}

/// The project CA as an issuer, from its PEM private key.
pub struct Ca {
    issuer: Issuer<'static, KeyPair>,
}

impl Ca {
    pub fn from_key_pem(key_pem: &str) -> Result<Self, Error> {
        Self::from_key_pem_named(key_pem, DEFAULT_CA_CN)
    }

    /// The issuer of a CA created with [`create_ca_named`]`(cn)`: its certificates then name
    /// that CA as issuer (the key identifier comes from the key).
    pub fn from_key_pem_named(key_pem: &str, cn: &str) -> Result<Self, Error> {
        let key = KeyPair::from_pem(key_pem)?;
        Ok(Self { issuer: Issuer::new(ca_params(cn), key) })
    }

    /// New host key pair and client certificate.
    pub fn issue_host(&self, name: &str) -> Result<Issued, Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut p = host_params(name);
        p.use_authority_key_identifier_extension = true;
        let cert = p.signed_by(&key, &self.issuer)?;
        Ok(Issued::from(cert, Some(&key)))
    }

    /// IK certificate over the device's 65-byte uncompressed P-256 public key.
    pub fn issue_identity(&self, public_key: &[u8]) -> Result<Issued, Error> {
        let pk = RawP256(validate_point(public_key)?);
        let mut p = identity_params(&key_id(public_key));
        // AKID = the CA's SKID (rcgen derives both with the same method from the CA key)
        p.use_authority_key_identifier_extension = true;
        let cert = p.signed_by(&pk, &self.issuer)?;
        Ok(Issued::from(cert, None))
    }
}

/// Device side of the certificate chain with a software IK (simulator; the firmware does the
/// same in `epoch.c` with the eFuse key).
pub struct DeviceIssuer {
    identity: [u8; 32],
    issuer: Issuer<'static, KeyPair>,
}

impl DeviceIssuer {
    /// `ik_pkcs8`: the IK private key, `ik_point`: its public key.
    pub fn new(ik_pkcs8: &[u8], ik_point: &[u8]) -> Result<Self, Error> {
        let key = KeyPair::try_from(ik_pkcs8)?;
        let identity = key_id(ik_point);
        Ok(Self { identity, issuer: Issuer::new(identity_params(&identity), key) })
    }

    /// Self-issued IK certificate (no project CA).
    pub fn self_issue_identity(&self) -> Result<Issued, Error> {
        let cert = identity_params(&self.identity).self_signed(self.issuer.key())?;
        Ok(Issued::from(cert, None))
    }

    /// New epoch key and its certificate, issued by IK.
    pub fn issue_epoch(&self) -> Result<(SoftwareKey, Issued), Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut p = epoch_params(&self.identity)?;
        add_subject_key_id(&mut p, &key);
        let cert = p.signed_by(&key, &self.issuer)?;
        let sk = SoftwareKey { pkcs8_der: key.serialize_der(), public_raw: key.public_key_raw().to_vec() };
        Ok((sk, Issued::from(cert, None)))
    }

    /// Certificate of an attestation key, issued by IK (PLAN.md C46; the firmware's TEE
    /// certifies its attestation key under this name only).
    pub fn issue_attestation(&self) -> Result<(SoftwareKey, Issued), Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut p = CertificateParams::default();
        p.use_authority_key_identifier_extension = true;
        p.distinguished_name = dn(&format!("panicor attestation {}", short_id(&self.identity)));
        p.is_ca = IsCa::ExplicitNoCa;
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        device_validity(&mut p);
        add_subject_key_id(&mut p, &key);
        let cert = p.signed_by(&key, &self.issuer)?;
        let sk = SoftwareKey { pkcs8_der: key.serialize_der(), public_raw: key.public_key_raw().to_vec() };
        Ok((sk, Issued::from(cert, None)))
    }

    /// An EK certificate for a name outside the IK's name constraint (tests).
    pub fn issue_epoch_for_name(&self, name: &str) -> Result<(SoftwareKey, Issued), Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        let mut p = epoch_params(&self.identity)?;
        add_subject_key_id(&mut p, &key);
        p.subject_alt_names = vec![rcgen::SanType::DnsName(name.try_into()?)];
        let cert = p.signed_by(&key, &self.issuer)?;
        let sk = SoftwareKey { pkcs8_der: key.serialize_der(), public_raw: key.public_key_raw().to_vec() };
        Ok((sk, Issued::from(cert, None)))
    }
}

/// A software P-256 key (simulator stand-in for the device keys).
pub struct SoftwareKey {
    pub pkcs8_der: Vec<u8>,
    pub public_raw: Vec<u8>,
}

pub fn generate_software_key() -> Result<SoftwareKey, Error> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    Ok(SoftwareKey { pkcs8_der: key.serialize_der(), public_raw: key.public_key_raw().to_vec() })
}

/// Reject anything that is not an uncompressed point on P-256.
pub fn validate_point(public_key: &[u8]) -> Result<Vec<u8>, Error> {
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

    /// Value of a certificate extension, found by its OID bytes (2.5.29.x = 55 1d x) followed
    /// by an OCTET STRING: enough for SKID / AKID in our own certificates.
    fn ext<'a>(der: &'a [u8], last: u8) -> Option<&'a [u8]> {
        let oid = [0x06, 0x03, 0x55, 0x1d, last];
        let i = der.windows(5).position(|w| w == oid)? + 5;
        let rest = &der[i..];
        // optional BOOLEAN critical
        let rest = if rest.first() == Some(&0x01) { &rest[3..] } else { rest };
        (rest[0] == 0x04).then(|| &rest[2..2 + rest[1] as usize])
    }

    /// SKID: OCTET STRING inside the extension value.
    pub fn skid(der: &[u8]) -> Option<Vec<u8>> {
        let v = ext(der, 0x0e)?;
        (v[0] == 0x04).then(|| v[2..2 + v[1] as usize].to_vec())
    }

    /// AKID keyIdentifier: SEQUENCE { [0] keyIdentifier }.
    pub fn akid(der: &[u8]) -> Option<Vec<u8>> {
        let v = ext(der, 0x23)?;
        (v[0] == 0x30 && v[2] == 0x80).then(|| v[4..4 + v[3] as usize].to_vec())
    }

    #[test]
    fn key_identifiers_chain_up() {
        let ca = create_ca().unwrap();
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).unwrap();
        let ca_skid = skid(&ca.cert_der).expect("CA SKID");
        let host = issuer.issue_host("test").unwrap();
        assert_eq!(akid(&host.cert_der).as_ref(), Some(&ca_skid), "host AKID");
        let dev = generate_software_key().unwrap();
        let ik = issuer.issue_identity(&dev.public_raw).unwrap();
        assert_eq!(akid(&ik.cert_der).as_ref(), Some(&ca_skid), "IK AKID");
        let ik_skid = skid(&ik.cert_der).expect("IK SKID");
        let d = DeviceIssuer::new(&dev.pkcs8_der, &dev.public_raw).unwrap();
        let (_, ek) = d.issue_epoch().unwrap();
        assert_eq!(akid(&ek.cert_der).as_ref(), Some(&ik_skid), "EK AKID");
        assert!(skid(&ek.cert_der).is_some(), "EK SKID");
        // self-issued IK: same SKID as the CA-issued one (same key, same method)
        assert_eq!(skid(&d.self_issue_identity().unwrap().cert_der), Some(ik_skid));
    }

    #[test]
    fn ca_issues_host_and_identity() {
        let ca = create_ca().unwrap();
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).unwrap();
        let host = issuer.issue_host("test").unwrap();
        let dev = generate_software_key().unwrap();
        let ik = issuer.issue_identity(&dev.public_raw).unwrap();
        assert!(host.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(ik.key_pem.is_none());
        assert_eq!(short_id(&key_id(&dev.public_raw)).len(), 16);
    }

    #[test]
    fn device_issues_identity_and_epoch() {
        let ik = generate_software_key().unwrap();
        let d = DeviceIssuer::new(&ik.pkcs8_der, &ik.public_raw).unwrap();
        let own = d.self_issue_identity().unwrap();
        let (ek, ek_cert) = d.issue_epoch().unwrap();
        assert!(!own.cert_der.is_empty() && !ek_cert.cert_der.is_empty());
        assert_ne!(key_id(&ek.public_raw), key_id(&ik.public_raw));
    }

    #[test]
    fn rejects_malformed_device_key() {
        let ca = create_ca().unwrap();
        let issuer = Ca::from_key_pem(ca.key_pem.as_deref().unwrap()).unwrap();
        assert!(issuer.issue_identity(&[0u8; 64]).is_err());
        assert!(issuer.issue_identity(&[0x02; 65]).is_err());
        assert!(issuer.issue_identity(&[0x04; 65]).is_err());
    }
}
