//! The crypto provider for rustls: ring, with exactly what docs/protocol.md allows.
//!
//! Put together here from rustls' ring parts. rustls deprecated its ready-made ring provider
//! (`default_provider`, 0.23.48) because ring has no post-quantum key exchange; panicor's
//! protocol uses X25519 only, and ring stays the host's only crypto library.

use std::sync::Arc;

use rustls::crypto::{ring as suite, CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, WebPkiSupportedAlgorithms};
use rustls::pki_types::PrivateKeyDer;
use rustls::sign::SigningKey;
use rustls::{Error, SignatureScheme};
use zeroize::Zeroizing;

/// The only signature scheme used in panicor: P-256 with SHA-256.
pub const SCHEMES: [SignatureScheme; 1] = [SignatureScheme::ECDSA_NISTP256_SHA256];

/// Handshake signatures and certificate chains: the same single algorithm.
static SIGNATURES: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[webpki::ring::ECDSA_P256_SHA256],
    mapping: &[(SignatureScheme::ECDSA_NISTP256_SHA256, &[webpki::ring::ECDSA_P256_SHA256])],
};

#[derive(Debug)]
struct Ring;

impl SecureRandom for Ring {
    fn fill(&self, buf: &mut [u8]) -> Result<(), GetRandomFailed> {
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), buf).map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for Ring {
    /// P-256 keys only. The DER is wiped from memory, also when it is refused.
    fn load_private_key(&self, der: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        let key = suite::sign::any_ecdsa_type(&Zeroizing::new(der))?;
        if key.choose_scheme(&SCHEMES).is_none() {
            return Err(Error::General("not a P-256 key".into()));
        }
        Ok(key)
    }
}

/// ring provider restricted to the suites, group and signatures in docs/protocol.md.
pub fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        cipher_suites: vec![
            suite::cipher_suite::TLS13_AES_128_GCM_SHA256,
            suite::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups: vec![suite::kx_group::X25519],
        signature_verification_algorithms: SIGNATURES,
        secure_random: &Ring,
        key_provider: &Ring,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{KeyPair, SignatureAlgorithm, PKCS_ECDSA_P256_SHA256, PKCS_ECDSA_P384_SHA384, PKCS_ED25519};
    use rustls::{CipherSuite, NamedGroup};

    #[test]
    fn only_what_the_protocol_allows() {
        let p = crypto_provider();
        let groups: Vec<_> = p.kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(groups, [NamedGroup::X25519]);
        let suites: Vec<_> = p.cipher_suites.iter().map(|s| s.suite()).collect();
        assert_eq!(suites, [CipherSuite::TLS13_AES_128_GCM_SHA256, CipherSuite::TLS13_CHACHA20_POLY1305_SHA256]);
        let sigs = p.signature_verification_algorithms;
        assert_eq!(sigs.supported_schemes(), SCHEMES);
        assert_eq!(sigs.all.len(), 1, "certificates: the same algorithm only");
    }

    #[test]
    fn only_p256_keys_are_loaded() {
        let load = |alg: &'static SignatureAlgorithm| {
            let der = KeyPair::generate_for(alg).unwrap().serialize_der();
            crypto_provider().key_provider.load_private_key(PrivateKeyDer::Pkcs8(der.into()))
        };
        assert!(load(&PKCS_ECDSA_P256_SHA256).unwrap().choose_scheme(&SCHEMES).is_some());
        assert!(load(&PKCS_ECDSA_P384_SHA384).is_err());
        assert!(load(&PKCS_ED25519).is_err());
    }

    #[test]
    fn random_bytes_come_from_the_system() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        crypto_provider().secure_random.fill(&mut a).unwrap();
        crypto_provider().secure_random.fill(&mut b).unwrap();
        assert!(a != [0; 32] && a != b);
    }
}
