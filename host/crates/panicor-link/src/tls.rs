//! TLS 1.3 configuration with CA chain validation plus leaf-certificate pinning on both sides.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring as provider, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::WebPkiClientVerifier;
use rustls::sign::{CertifiedKey, SigningKey, SingleCertAndKey};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, RootCertStore,
    ServerConfig, SignatureScheme,
};

/// DNS name carried in every device certificate.
pub const DEVICE_SERVER_NAME: &str = "device.panicor.invalid";

/// The only signature scheme used in panicor.
const SCHEMES: [SignatureScheme; 1] = [SignatureScheme::ECDSA_NISTP256_SHA256];

/// ring provider restricted to the suites and groups in docs/protocol.md.
pub fn crypto_provider() -> Arc<CryptoProvider> {
    let base = provider::default_provider();
    Arc::new(CryptoProvider {
        cipher_suites: vec![
            provider::cipher_suite::TLS13_AES_128_GCM_SHA256,
            provider::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups: vec![provider::kx_group::X25519],
        ..base
    })
}

/// A private key file (PKCS#8 DER) as a signer. Other signers (e.g. a TPM-held host key) plug
/// into [`Identity::key`] directly.
pub fn file_signer(key: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
    crypto_provider().key_provider.load_private_key(key)
}

/// Key material of one side of the session.
pub struct Identity {
    pub ca: CertificateDer<'static>,
    pub cert: CertificateDer<'static>,
    /// Signs this side's handshake; the private key itself may live outside the process.
    pub key: Arc<dyn SigningKey>,
    /// SHA-256 of the peer's leaf certificate DER.
    pub peer_pin: [u8; 32],
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity").field("peer_pin", &panicor_proto::to_hex(&self.peer_pin)).finish()
    }
}

impl Identity {
    /// CA, certificate and a private key file.
    pub fn load(ca: &Path, cert: &Path, key: &Path, peer_pin: [u8; 32]) -> Result<Self, String> {
        let der = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
        Ok(Self {
            ca: CertificateDer::from_pem_file(ca).map_err(|e| format!("{}: {e}", ca.display()))?,
            cert: CertificateDer::from_pem_file(cert).map_err(|e| format!("{}: {e}", cert.display()))?,
            key: file_signer(der).map_err(|e| format!("{}: {e}", key.display()))?,
            peer_pin,
        })
    }

    /// Own certificate plus signer, refused if the signer's public key is not the certificate's.
    fn certified(&self) -> Result<Arc<SingleCertAndKey>, Error> {
        let ck = CertifiedKey::new(vec![self.cert.clone()], self.key.clone());
        ck.keys_match()?;
        Ok(Arc::new(SingleCertAndKey::from(ck)))
    }
}

fn roots(ca: &CertificateDer<'static>) -> Result<Arc<RootCertStore>, Error> {
    let mut roots = RootCertStore::empty();
    roots.add(ca.clone())?;
    Ok(Arc::new(roots))
}

fn check_pin(end_entity: &CertificateDer<'_>, pin: &[u8; 32]) -> Result<(), Error> {
    if &crate::fingerprint(end_entity) != pin {
        return Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure));
    }
    Ok(())
}

fn require_scheme(dss: &DigitallySignedStruct) -> Result<(), Error> {
    if !SCHEMES.contains(&dss.scheme) {
        return Err(Error::PeerMisbehaved(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme));
    }
    Ok(())
}

/// Host side: chain to the project CA and leaf equal to the pinned device certificate.
#[derive(Debug)]
pub struct PinnedServerVerifier {
    inner: Arc<WebPkiServerVerifier>,
    pin: [u8; 32],
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        check_pin(end_entity, &self.pin)?;
        self.inner.verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(rustls::PeerIncompatible::Tls12NotOffered))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        require_scheme(dss)?;
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
}

/// Device side (used by the simulator): chain to the CA and leaf equal to the pinned host cert.
#[derive(Debug)]
pub struct PinnedClientVerifier {
    inner: Arc<dyn ClientCertVerifier>,
    pin: [u8; 32],
}

impl ClientCertVerifier for PinnedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.inner.root_hint_subjects()
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        check_pin(end_entity, &self.pin)?;
        self.inner.verify_client_cert(end_entity, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::PeerIncompatible(rustls::PeerIncompatible::Tls12NotOffered))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        require_scheme(dss)?;
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
}

/// rustls client configuration for the host daemon.
pub fn client_config(id: &Identity) -> Result<Arc<ClientConfig>, Error> {
    let provider = crypto_provider();
    let inner = WebPkiServerVerifier::builder_with_provider(roots(&id.ca)?, provider.clone())
        .build()
        .map_err(|e| Error::General(e.to_string()))?;
    let verifier = Arc::new(PinnedServerVerifier { inner, pin: id.peer_pin });
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_cert_resolver(id.certified()?);
    // Every session must do a full handshake with both certificates checked.
    cfg.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(cfg))
}

/// rustls server configuration (device role, used by the simulator).
pub fn server_config(id: &Identity) -> Result<Arc<ServerConfig>, Error> {
    let provider = crypto_provider();
    let inner = WebPkiClientVerifier::builder_with_provider(roots(&id.ca)?, provider.clone())
        .build()
        .map_err(|e| Error::General(e.to_string()))?;
    let verifier = Arc::new(PinnedClientVerifier { inner, pin: id.peer_pin });
    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(id.certified()?);
    cfg.send_tls13_tickets = 0;
    Ok(Arc::new(cfg))
}

pub fn device_server_name() -> ServerName<'static> {
    ServerName::try_from(DEVICE_SERVER_NAME).expect("valid DNS name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25519_is_the_only_group() {
        let groups: Vec<_> = crypto_provider().kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(groups, vec![rustls::NamedGroup::X25519]);
    }
}
