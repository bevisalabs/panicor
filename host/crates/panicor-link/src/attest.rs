//! Attestation (protocol v12, PLAN.md C46, docs/protocol.md "Attestation").
//!
//! The device sends `u16 cert_len ‖ attestation certificate (DER) ‖ ESP-TEE token (JSON)`.
//! Trust: the certificate must be issued by the device's identity key (IK, pinned by the TLS
//! session) for a key named "panicor attestation …" — the TEE certifies ESP-TEE's
//! TEE-only attestation key only under that name, and no other key under it. The token must
//! be signed by that key over the challenge the host chose; its claims then describe the
//! bootloader, TEE and app the device runs.

use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED};

use crate::ids::SPKI_P256_PREFIX;
use crate::json;

/// CommonName prefix of the attestation certificate (firmware `PANICOR_TEE_CN_ATTEST`).
pub const CN_ATTEST: &str = "panicor attestation ";

/// One measured firmware component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub version: String,
    /// SHA-256 over the image up to its appended hash (= the appended hash when valid).
    pub digest: [u8; 32],
    pub digest_validated: bool,
    pub sign_verified: bool,
    pub secure_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claims {
    pub bootloader: Component,
    pub tee: Component,
    pub app: Component,
}

/// What the host expects (None: not known yet, pinned from the next good attestation).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Expected {
    pub bootloader: Option<[u8; 32]>,
    pub tee: Option<[u8; 32]>,
    pub app: Option<[u8; 32]>,
}

/// Why `fetch` failed: the transport, or the device's answers.
#[derive(Debug)]
pub enum FetchError {
    Link(crate::LinkError),
    Device(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link(e) => write!(f, "{e}"),
            Self::Device(s) => write!(f, "{s}"),
        }
    }
}

/// Fetches the attestation bundle for `nonce` over a session (before CONFIG). None: the
/// device answers "unsupported" (firmware without ESP-TEE).
pub fn fetch<F: std::io::Read + std::io::Write + std::os::fd::AsRawFd>(
    session: &mut crate::session::Session<F>,
    nonce: &[u8; 32],
    deadline: std::time::Instant,
) -> Result<Option<Vec<u8>>, FetchError> {
    use panicor_proto::app::{attest as a, Message};
    let dev = |s: &str| FetchError::Device(s.to_string());
    let mut bundle: Vec<u8> = Vec::new();
    session.send(&Message::AttestRequest { nonce: *nonce, offset: 0 }).map_err(FetchError::Link)?;
    loop {
        match session.recv(deadline) {
            Ok(Message::AttestData { status, total, offset, data }) => {
                if status == a::UNSUPPORTED {
                    return Ok(None);
                }
                if status != a::OK {
                    return Err(FetchError::Device(format!("attestation: {}", a::describe(status))));
                }
                let total = total as usize;
                if offset as usize != bundle.len()
                    || total > a::MAX
                    || bundle.len() + data.len() > total
                    || (data.is_empty() && bundle.len() < total)
                {
                    return Err(dev("attestation: inconsistent chunks"));
                }
                bundle.extend_from_slice(&data);
                if bundle.len() == total {
                    return Ok(Some(bundle));
                }
                session
                    .send(&Message::AttestRequest { nonce: *nonce, offset: bundle.len() as u16 })
                    .map_err(FetchError::Link)?;
            }
            Ok(_) => return Err(dev("unexpected message during attestation")),
            Err(crate::LinkError::Interrupted) => continue,
            Err(crate::LinkError::Timeout) => return Err(dev("attestation timed out")),
            Err(e) => return Err(FetchError::Link(e)),
        }
    }
}

/// Splits the bundle into the certificate (DER) and the token (JSON).
pub fn split_bundle(b: &[u8]) -> Result<(&[u8], &[u8]), String> {
    if b.len() < 2 {
        return Err("attestation bundle too short".into());
    }
    let n = u16::from_le_bytes([b[0], b[1]]) as usize;
    if n == 0 || 2 + n >= b.len() {
        return Err("attestation bundle: bad certificate length".into());
    }
    Ok((&b[2..2 + n], &b[2 + n..]))
}

/// Verifies certificate and token against the IK public key and the challenge.
pub fn verify(bundle: &[u8], ik_point: &[u8; 65], nonce: &[u8; 32]) -> Result<Claims, String> {
    let (cert, token) = split_bundle(bundle)?;
    let c = der::parse_cert(cert).map_err(|e| format!("attestation certificate: {e}"))?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, ik_point)
        .verify(c.tbs, c.signature)
        .map_err(|_| "attestation certificate is not signed by the device key".to_string())?;
    match c.common_names.as_slice() {
        [cn] if cn.starts_with(CN_ATTEST) => {}
        _ => return Err("attestation certificate: not an attestation key certificate".into()),
    }

    let root = json::parse(token).map_err(|e| format!("attestation token: {e}"))?;
    let part = |k: &str| root.get(k).ok_or_else(|| format!("attestation token: no \"{k}\""));
    let (header, eat, public_key, sign) = (part("header")?, part("eat")?, part("public_key")?, part("sign")?);
    if header.get("sign_alg").and_then(|v| v.str()) != Some("ecdsa_secp256r1_sha256") {
        return Err("attestation token: unexpected signing algorithm".into());
    }
    let compressed = public_key.get("compressed").and_then(|v| v.str()).ok_or("attestation token: no public key")?;
    if hex(compressed)? != compress(&c.subject_point) {
        return Err("attestation token: key differs from the certified attestation key".into());
    }
    let mut sig = [0u8; 64];
    for (i, k) in ["r", "s"].iter().enumerate() {
        let v = hex(sign.get(k).and_then(|v| v.str()).ok_or("attestation token: no signature")?)?;
        let v: [u8; 32] = v.try_into().map_err(|_| "attestation token: bad signature length".to_string())?;
        sig[32 * i..32 * (i + 1)].copy_from_slice(&v);
    }
    let mut signed = Vec::with_capacity(token.len());
    for n in [header, eat, public_key] {
        signed.extend_from_slice(&token[n.span.clone()]);
    }
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &c.subject_point[..])
        .verify(&signed, &sig)
        .map_err(|_| "attestation token: signature does not verify".to_string())?;

    let challenge = hex(eat.get("auth_challenge").and_then(|v| v.str()).ok_or("attestation token: no challenge")?)?;
    if challenge != nonce {
        return Err("attestation token: challenge differs (replayed token?)".into());
    }
    let sw = eat.get("sw_claims").ok_or("attestation token: no software claims")?;
    Ok(Claims { bootloader: component(sw, "bootloader")?, tee: component(sw, "tee")?, app: component(sw, "app")? })
}

fn component(sw: &json::Node, name: &str) -> Result<Component, String> {
    let c = sw.get(name).ok_or_else(|| format!("attestation token: no \"{name}\" claim"))?;
    let d = c.get("part_digest").ok_or_else(|| format!("attestation token: no digest for {name}"))?;
    let digest = hex(d.get("calc_digest").and_then(|v| v.str()).unwrap_or_default())?;
    Ok(Component {
        version: c.get("ver").and_then(|v| v.str()).unwrap_or_default().to_string(),
        digest: digest.try_into().map_err(|_| format!("attestation token: bad digest for {name}"))?,
        digest_validated: d.get("digest_validated").and_then(|v| v.bool()) == Some(true),
        sign_verified: d.get("sign_verified").and_then(|v| v.bool()) == Some(true),
        secure_version: c.get("secure_ver").and_then(|v| v.int()).unwrap_or(-1),
    })
}

/// Checks the claims against the expectations. Returns the expectations to store: unknown
/// entries are pinned from these claims (the caller logs that).
pub fn check(claims: &Claims, expected: &Expected) -> Result<Expected, String> {
    let mut pinned = *expected;
    for (name, c, want) in [
        ("bootloader", &claims.bootloader, &mut pinned.bootloader),
        ("TEE", &claims.tee, &mut pinned.tee),
        ("app", &claims.app, &mut pinned.app),
    ] {
        if !c.digest_validated || !c.sign_verified {
            return Err(format!("attestation: the {name} image failed its digest or signature check on the device"));
        }
        match want {
            Some(d) if *d != c.digest => {
                return Err(format!(
                    "attestation: the device runs another {name} ({} …, expected {} …)",
                    hex_str(&c.digest[..8]),
                    hex_str(&d[..8])
                ))
            }
            Some(_) => {}
            None => *want = Some(c.digest),
        }
    }
    Ok(pinned)
}

/// The digest ESP-TEE reports for an ESP image file (`calc_digest`): SHA-256 over the image
/// up to its appended hash, cross-checked against that hash. None if the image is malformed
/// or has no appended hash.
pub fn image_digest(image: &[u8]) -> Option<[u8; 32]> {
    // esp_image_header_t (24 bytes): segment count at 1, hash_appended at 23.
    if image.len() < 24 || image[0] != 0xE9 || image[23] != 1 {
        return None;
    }
    let mut off = 24usize;
    for _ in 0..image[1] {
        let len = u32::from_le_bytes(image.get(off + 4..off + 8)?.try_into().ok()?) as usize;
        off = off.checked_add(8 + len)?;
    }
    // checksum byte at the end of 16-byte padding
    let end = (off + 1).div_ceil(16) * 16;
    let appended: [u8; 32] = image.get(end..end + 32)?.try_into().ok()?;
    let d = ring::digest::digest(&ring::digest::SHA256, image.get(..end)?);
    (d.as_ref() == appended).then_some(appended)
}

fn compress(point: &[u8; 65]) -> Vec<u8> {
    let mut c = Vec::with_capacity(33);
    c.push(if point[64] & 1 == 1 { 0x03 } else { 0x02 });
    c.extend_from_slice(&point[1..33]);
    c
}

fn hex(s: &str) -> Result<Vec<u8>, String> {
    panicor_proto::parse_hex(s).ok_or_else(|| "attestation token: bad hex".to_string())
}

fn hex_str(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Just enough DER for the attestation certificate.
mod der {
    pub struct Cert<'a> {
        pub tbs: &'a [u8],
        pub signature: &'a [u8],
        pub subject_point: [u8; 65],
        pub common_names: Vec<String>,
    }

    /// ecdsa-with-SHA256
    const ALG_ECDSA_SHA256: [u8; 12] = [0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
    const OID_CN: [u8; 3] = [0x55, 0x04, 0x03];

    /// One TLV at the start of `b`: (tag, content, whole TLV, rest).
    fn tlv(b: &[u8]) -> Result<(u8, &[u8], &[u8], &[u8]), &'static str> {
        let (&tag, r) = b.split_first().ok_or("truncated")?;
        let (&l0, mut r) = r.split_first().ok_or("truncated")?;
        let len = if l0 < 0x80 {
            l0 as usize
        } else {
            let n = (l0 & 0x7f) as usize;
            if n == 0 || n > 2 || r.len() < n {
                return Err("bad length");
            }
            let mut len = 0usize;
            for &x in &r[..n] {
                len = (len << 8) | x as usize;
            }
            if len < 0x80 || (n == 2 && len < 0x100) {
                return Err("non-minimal length");
            }
            r = &r[n..];
            len
        };
        if r.len() < len {
            return Err("truncated");
        }
        let hdr = b.len() - r.len();
        Ok((tag, &r[..len], &b[..hdr + len], &r[len..]))
    }

    fn expect(b: &[u8], tag: u8) -> Result<(&[u8], &[u8], &[u8]), &'static str> {
        let (t, content, whole, rest) = tlv(b)?;
        if t != tag {
            return Err("unexpected element");
        }
        Ok((content, whole, rest))
    }

    pub fn parse_cert(der: &[u8]) -> Result<Cert<'_>, &'static str> {
        let (cert, _, rest) = expect(der, 0x30)?;
        if !rest.is_empty() {
            return Err("trailing data");
        }
        let (tbs_c, tbs, r) = expect(cert, 0x30)?;
        let (_, alg, r) = expect(r, 0x30)?;
        let (bits, _, r) = expect(r, 0x03)?;
        if alg != ALG_ECDSA_SHA256 || !r.is_empty() || bits.first() != Some(&0) {
            return Err("not an ecdsa-with-SHA256 certificate");
        }
        let mut t = tbs_c;
        if t.first() == Some(&0xa0) {
            t = tlv(t)?.3; // version
        }
        t = expect(t, 0x02)?.2; // serial
        let (_, sig_alg, r) = expect(t, 0x30)?;
        if sig_alg != ALG_ECDSA_SHA256 {
            return Err("TBS signature algorithm");
        }
        let r = expect(r, 0x30)?.2; // issuer
        let r = expect(r, 0x30)?.2; // validity
        let (subject, _, r) = expect(r, 0x30)?;
        let (spki, _, _) = expect(r, 0x30)?; // content: SPKI_P256_PREFIX excludes the outer SEQUENCE
        let point: [u8; 65] = spki
            .strip_prefix(&super::SPKI_P256_PREFIX[..])
            .and_then(|p| p.try_into().ok())
            .filter(|p: &[u8; 65]| p[0] == 0x04)
            .ok_or("subject key is not P-256")?;
        Ok(Cert { tbs, signature: &bits[1..], subject_point: point, common_names: common_names(subject)? })
    }

    #[cfg(test)]
    pub fn common_names_for_test(name: &[u8]) -> Result<Vec<String>, &'static str> {
        common_names(name)
    }

    fn common_names(mut name: &[u8]) -> Result<Vec<String>, &'static str> {
        let mut out = Vec::new();
        while !name.is_empty() {
            let (mut set, _, rest) = expect(name, 0x31)?;
            name = rest;
            while !set.is_empty() {
                let (atv, _, rest) = expect(set, 0x30)?;
                set = rest;
                let (oid, _, v) = expect(atv, 0x06)?;
                if oid == OID_CN {
                    let (tag, s, _, _) = tlv(v)?;
                    if tag != 0x0c && tag != 0x13 {
                        return Err("CommonName type");
                    }
                    out.push(String::from_utf8(s.to_vec()).map_err(|_| "CommonName not UTF-8")?);
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, KeyPair, PKCS_ECDSA_P256_SHA256};
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, KeyPair as _, ECDSA_P256_SHA256_FIXED_SIGNING};

    const NONCE: [u8; 32] = [0x5a; 32];

    fn point(k: &KeyPair) -> [u8; 65] {
        k.public_key_raw().try_into().unwrap()
    }

    struct Dev {
        ik: KeyPair,
        ik_params: CertificateParams,
        att: KeyPair,
    }

    fn device() -> Dev {
        let ik = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = CertificateParams::default();
        p.distinguished_name = DistinguishedName::new();
        p.distinguished_name.push(DnType::CommonName, "panicor device 0011223344556677");
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        Dev { ik, ik_params: p, att: KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap() }
    }

    fn att_cert(d: &Dev, subject: &KeyPair, cns: &[&str]) -> Vec<u8> {
        let mut p = CertificateParams::default();
        p.distinguished_name = DistinguishedName::new();
        p.distinguished_name.push(DnType::OrganizationName, "panicor");
        for cn in cns {
            p.distinguished_name.push(DnType::CommonName, *cn);
        }
        let issuer = rcgen::Issuer::from_params(&d.ik_params, &d.ik);
        p.signed_by(subject, &issuer).unwrap().der().to_vec()
    }

    fn claim(digest: &[u8; 32], ok: bool) -> String {
        format!(
            r#"{{"type":1,"ver":"1.0.0","idf_ver":"v6.1","secure_ver":1,"part_chip_rev":{{"min":0,"max":99}},"part_digest":{{"type":0,"calc_digest":"{}","digest_validated":{ok},"sign_verified":true}}}}"#,
            hex_str(digest)
        )
    }

    fn token(signer: &KeyPair, nonce: &[u8; 32], app: &[u8; 32], app_ok: bool) -> Vec<u8> {
        let header = r#"{"magic":"44fef7cc","encr_alg":"","sign_alg":"ecdsa_secp256r1_sha256","key_id":"tee_att_key0"}"#;
        let eat = format!(
            r#"{{"auth_challenge":"{}","client_id":262974944,"chip_id":23,"sw_claims":{{"tee":{},"app":{},"bootloader":{}}}}}"#,
            hex_str(nonce),
            claim(&[1; 32], true),
            claim(app, app_ok),
            claim(&[3; 32], true)
        );
        let pk = format!(r#"{{"compressed":"{}"}}"#, hex_str(&compress(&point(signer))));
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &signer.serialize_der(), &rng).unwrap();
        let sig = kp.sign(&rng, format!("{header}{eat}{pk}").as_bytes()).unwrap();
        let s = sig.as_ref();
        let _ = kp.public_key();
        format!(
            r#"{{"header":{header},"eat":{eat},"public_key":{pk},"sign":{{"r":"{}","s":"{}"}}}}"#,
            hex_str(&s[..32]),
            hex_str(&s[32..])
        )
        .into_bytes()
    }

    fn bundle(cert: &[u8], token: &[u8]) -> Vec<u8> {
        let mut b = (cert.len() as u16).to_le_bytes().to_vec();
        b.extend_from_slice(cert);
        b.extend_from_slice(token);
        b
    }

    #[test]
    fn good_token_verifies_and_pins() {
        let d = device();
        let cert = att_cert(&d, &d.att, &["panicor attestation 0011223344556677"]);
        let b = bundle(&cert, &token(&d.att, &NONCE, &[2; 32], true));
        let claims = verify(&b, &point(&d.ik), &NONCE).unwrap();
        assert_eq!(claims.app.digest, [2; 32]);
        assert_eq!(claims.tee.digest, [1; 32]);
        let pinned = check(&claims, &Expected::default()).unwrap();
        assert_eq!(pinned, Expected { bootloader: Some([3; 32]), tee: Some([1; 32]), app: Some([2; 32]) });
        assert_eq!(check(&claims, &pinned).unwrap(), pinned);
        let other = Expected { app: Some([9; 32]), ..pinned };
        assert!(check(&claims, &other).unwrap_err().contains("another app"));
    }

    #[test]
    fn refusals() {
        let d = device();
        let good_cert = att_cert(&d, &d.att, &["panicor attestation 0011223344556677"]);
        let tok = token(&d.att, &NONCE, &[2; 32], true);
        let ik = point(&d.ik);

        // certificate by another device key
        let other = device();
        let foreign = att_cert(&other, &d.att, &["panicor attestation 0011223344556677"]);
        assert!(verify(&bundle(&foreign, &tok), &ik, &NONCE).unwrap_err().contains("not signed by the device key"));
        // the epoch certificate (or any other name) is no attestation certificate
        let epoch = att_cert(&d, &d.att, &["panicor epoch 0011223344556677"]);
        assert!(verify(&bundle(&epoch, &tok), &ik, &NONCE).unwrap_err().contains("not an attestation"));
        // token signed by another key than the certified one
        let rogue = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let rogue_tok = token(&rogue, &NONCE, &[2; 32], true);
        assert!(verify(&bundle(&good_cert, &rogue_tok), &ik, &NONCE).unwrap_err().contains("key differs"));
        // replayed token (other challenge)
        assert!(verify(&bundle(&good_cert, &tok), &ik, &[0; 32]).unwrap_err().contains("challenge"));
        // a changed claim breaks the signature
        let mut changed = tok.clone();
        let s = String::from_utf8(changed.clone()).unwrap().replacen(&hex_str(&[2; 32]), &hex_str(&[4; 32]), 1);
        changed = s.into_bytes();
        assert!(verify(&bundle(&good_cert, &changed), &ik, &NONCE).unwrap_err().contains("signature"));
        // the device reports a failed digest check
        let bad = token(&d.att, &NONCE, &[2; 32], false);
        let claims = verify(&bundle(&good_cert, &bad), &ik, &NONCE).unwrap();
        assert!(check(&claims, &Expected::default()).unwrap_err().contains("failed its digest"));
        // malformed bundles
        assert!(split_bundle(&[]).is_err());
        assert!(split_bundle(&[5, 0, 1, 2]).is_err());
    }

    #[test]
    fn names_with_two_common_names() {
        // Name { SET { CN "panicor epoch 1" }, SET { CN "panicor attestation 1" } }
        fn rdn(cn: &str) -> Vec<u8> {
            let mut atv = vec![0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, cn.len() as u8];
            atv.extend_from_slice(cn.as_bytes());
            let mut seq = vec![0x30, atv.len() as u8];
            seq.extend(atv);
            let mut set = vec![0x31, seq.len() as u8];
            set.extend(seq);
            set
        }
        let mut name = rdn("panicor epoch 1");
        name.extend(rdn("panicor attestation 1"));
        let cns = der::common_names_for_test(&name).unwrap();
        assert_eq!(cns, ["panicor epoch 1", "panicor attestation 1"]);
        // verify() accepts exactly one CN with the attestation prefix: this would fail
        assert!(!matches!(cns.as_slice(), [cn] if cn.starts_with(CN_ATTEST)));
    }

    #[test]
    fn image_digest_of_an_esp_image() {
        // header: magic, 1 segment, …, hash_appended at 23
        let mut img = vec![0u8; 24];
        img[0] = 0xE9;
        img[1] = 1;
        img[23] = 1;
        img.extend_from_slice(&[0x00, 0x00, 0x80, 0x40, 5, 0, 0, 0]); // load addr, len 5
        img.extend_from_slice(&[1, 2, 3, 4, 5]);
        let end = (img.len() + 1).div_ceil(16) * 16;
        img.resize(end, 0);
        let d = ring::digest::digest(&ring::digest::SHA256, &img);
        img.extend_from_slice(d.as_ref());
        img.extend_from_slice(&[0xff; 100]); // padding / signature block
        assert_eq!(image_digest(&img).unwrap().as_slice(), d.as_ref());
        let mut broken = img.clone();
        broken[40] ^= 1;
        assert!(image_digest(&broken).is_none());
        assert!(image_digest(&img[..40]).is_none());
    }
}
