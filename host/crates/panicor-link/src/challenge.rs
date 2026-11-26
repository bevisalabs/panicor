//! EK challenge while armed (PLAN.md C17): proof, during the session, that the epoch key that
//! authenticated the TLS handshake is still answering (a device swapped in mid-session or logic
//! that only relays session keys cannot sign).

use panicor_proto::app::CHALLENGE_DOMAIN;
use ring::signature::{self, UnparsedPublicKey};

/// A fresh random challenge.
pub fn new_challenge() -> [u8; 32] {
    let mut c = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut c).expect("system RNG");
    c
}

/// The signed message: `CHALLENGE_DOMAIN ‖ challenge` (ECDSA P-256 over its SHA-256).
pub fn message(challenge: &[u8; 32]) -> Vec<u8> {
    [CHALLENGE_DOMAIN, &challenge[..]].concat()
}

/// Check a RESPONSE (DER ECDSA signature) against the epoch key's uncompressed point.
pub fn verify(ek_point: &[u8; 65], challenge: &[u8; 32], der_sig: &[u8]) -> bool {
    UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, ek_point)
        .verify(&message(challenge), der_sig)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    #[test]
    fn sign_and_verify() {
        let rng = ring::rand::SystemRandom::new();
        let pk8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pk8.as_ref(), &rng).unwrap();
        let point: [u8; 65] = kp.public_key().as_ref().try_into().unwrap();
        let c = new_challenge();
        let sig = kp.sign(&rng, &message(&c)).unwrap();
        assert!(verify(&point, &c, sig.as_ref()));
        let mut other = c;
        other[0] ^= 1;
        assert!(!verify(&point, &other, sig.as_ref()));
    }
}
