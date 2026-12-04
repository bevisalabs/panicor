//! Device identity (IK) and epoch (EK) ids: SHA-256 of the uncompressed P-256 public key.

use rustls_pki_types::CertificateDer;

/// Device names: `<id16>.dev.panicor.invalid`.
pub const DEVICE_DOMAIN: &str = "dev.panicor.invalid";

/// SubjectPublicKeyInfo content for P-256 (without the outer SEQUENCE header), up to the key.
pub(crate) const SPKI_P256_PREFIX: [u8; 24] = [
    0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d,
    0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// SHA-256 of an uncompressed P-256 point.
pub fn key_id(point: &[u8]) -> [u8; 32] {
    crate::fingerprint(point)
}

/// First 8 bytes of a key id in hex: the per-device name label.
pub fn short_id(id: &[u8; 32]) -> String {
    id[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// DNS name of a device in its certificates and name constraint.
pub fn device_name(identity: &[u8; 32]) -> String {
    format!("{}.{DEVICE_DOMAIN}", short_id(identity))
}

/// The 65-byte P-256 public key of a certificate (None for anything else).
pub fn cert_point(cert: &CertificateDer<'_>) -> Option<[u8; 65]> {
    let ta = webpki::anchor_from_trusted_cert(cert).ok()?;
    let spki: &[u8] = ta.subject_public_key_info.as_ref();
    let point = spki.strip_prefix(&SPKI_P256_PREFIX[..])?;
    let point: [u8; 65] = point.try_into().ok()?;
    (point[0] == 0x04).then_some(point)
}

/// Key id of a certificate's public key.
pub fn cert_key_id(cert: &CertificateDer<'_>) -> Option<[u8; 32]> {
    cert_point(cert).map(|p| key_id(&p))
}
