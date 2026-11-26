//! TLS 1.3 configuration (PLAN.md C14).
//!
//! Device certificate chain: `[EK, IK]`. The host pins IK (identity of the die) and EK (epoch:
//! valid until the device is reset). The chain is verified against the project CA if one is
//! configured, otherwise with the pinned IK certificate as the trust anchor; either way the
//! IK name constraint confines the EK certificate to the device's own name.
//!
//! Host certificate: pinned by the device (SHA-256 of the certificate), plus chained to the
//! project CA if the device was given one.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring as provider, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::WebPkiClientVerifier;
use rustls::sign::{CertifiedKey, SigningKey, SingleCertAndKey};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, OtherError, RootCertStore,
    ServerConfig, SignatureScheme,
};

use crate::ids::{cert_key_id, device_name};

/// SNI sent by the host. Not used for verification: the expected name is derived from the
/// pinned identity.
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
    /// Project CA, if used. The peer's certificate must then chain to it.
    pub ca: Option<CertificateDer<'static>>,
    /// Own certificate chain, leaf first.
    pub chain: Vec<CertificateDer<'static>>,
    /// Signs this side's handshake; the private key itself may live outside the process.
    pub key: Arc<dyn SigningKey>,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity").field("ca", &self.ca.is_some()).field("chain", &self.chain.len()).finish()
    }
}

impl Identity {
    /// Host identity from files: certificate, private key and an optional CA.
    pub fn load(ca: Option<&Path>, cert: &Path, key: &Path) -> Result<Self, String> {
        let der = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
        let ca = match ca {
            Some(p) => Some(CertificateDer::from_pem_file(p).map_err(|e| format!("{}: {e}", p.display()))?),
            None => None,
        };
        Ok(Self {
            ca,
            chain: vec![CertificateDer::from_pem_file(cert).map_err(|e| format!("{}: {e}", cert.display()))?],
            key: file_signer(der).map_err(|e| format!("{}: {e}", key.display()))?,
        })
    }

    /// Own chain plus signer, refused if the signer's public key is not the leaf's.
    fn certified(&self) -> Result<Arc<SingleCertAndKey>, Error> {
        let ck = CertifiedKey::new(self.chain.clone(), self.key.clone());
        ck.keys_match()?;
        Ok(Arc::new(SingleCertAndKey::from(ck)))
    }
}

/// What the host expects of the device's epoch key.
#[derive(Debug, Clone)]
pub enum EpochPin {
    /// Normal operation: exactly this EK.
    Expect([u8; 32]),
    /// Enrolment: any EK correctly issued by the pinned IK; the one seen is stored.
    Learn(Arc<Mutex<Option<[u8; 32]>>>),
}

/// The device chain was fine, but its epoch key is not the pinned one: the device was reset
/// (or re-provisioned) since enrolment.
pub struct EpochChanged;

// rustls shows certificate errors with Debug: make that the readable message.
impl fmt::Debug for EpochChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for EpochChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("device epoch key changed: the device was reset since enrolment, re-enrol it")
    }
}

impl std::error::Error for EpochChanged {}

/// The device presented another identity key than the pinned one.
pub struct IdentityMismatch;

// rustls shows certificate errors with Debug: make that the readable message.
impl fmt::Debug for IdentityMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for IdentityMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("device identity key is not the pinned one")
    }
}

impl std::error::Error for IdentityMismatch {}

fn other(e: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(e))))
}

fn single_root(cert: &CertificateDer<'_>) -> Result<Arc<RootCertStore>, Error> {
    let mut roots = RootCertStore::empty();
    roots.add(cert.clone().into_owned())?;
    Ok(Arc::new(roots))
}

fn require_scheme(dss: &DigitallySignedStruct) -> Result<(), Error> {
    if !SCHEMES.contains(&dss.scheme) {
        return Err(Error::PeerMisbehaved(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme));
    }
    Ok(())
}

fn verify_tls13(message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
    require_scheme(dss)?;
    rustls::crypto::verify_tls13_signature(message, cert, dss, &crypto_provider().signature_verification_algorithms)
}

/// Host side: `[EK, IK]` with IK = pinned identity, EK = pinned (or learnt) epoch.
#[derive(Debug)]
pub struct DeviceVerifier {
    ca: Option<Arc<RootCertStore>>,
    identity: [u8; 32],
    epoch: EpochPin,
}

impl DeviceVerifier {
    fn chain(&self, ek: &CertificateDer<'_>, ik: &CertificateDer<'_>, now: UnixTime) -> Result<(), Error> {
        let name = ServerName::try_from(device_name(&self.identity)).map_err(|e| Error::General(e.to_string()))?;
        let provider = crypto_provider();
        // With a project CA: CA -> IK -> EK. Without: the pinned IK is the anchor. Both apply
        // pathLen, the IK name constraint and the serverAuth EKU.
        let (roots, intermediates): (Arc<RootCertStore>, Vec<CertificateDer<'_>>) = match &self.ca {
            Some(ca) => (ca.clone(), vec![ik.clone()]),
            None => (single_root(ik)?, vec![]),
        };
        let v = WebPkiServerVerifier::builder_with_provider(roots, provider)
            .build()
            .map_err(|e| Error::General(e.to_string()))?;
        v.verify_server_cert(ek, &intermediates, &name, &[], now).map(drop)
    }
}

impl ServerCertVerifier for DeviceVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let [ik] = intermediates else {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        };
        if cert_key_id(ik) != Some(self.identity) {
            return Err(other(IdentityMismatch));
        }
        self.chain(end_entity, ik, now)?;
        let ek = cert_key_id(end_entity).ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))?;
        match &self.epoch {
            EpochPin::Expect(e) if *e == ek => {}
            EpochPin::Expect(_) => return Err(other(EpochChanged)),
            EpochPin::Learn(seen) => *seen.lock().unwrap() = Some(ek),
        }
        Ok(ServerCertVerified::assertion())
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
        verify_tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
}

/// Device side (simulator): leaf equal to the pinned host certificate, chained to the CA if
/// the device was given one.
#[derive(Debug)]
pub struct HostVerifier {
    ca: Option<Arc<dyn ClientCertVerifier>>,
    pin: [u8; 32],
}

impl ClientCertVerifier for HostVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        self.ca.as_ref().map(|c| c.root_hint_subjects()).unwrap_or(&[])
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if crate::fingerprint(end_entity) != self.pin {
            return Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure));
        }
        match &self.ca {
            Some(ca) => ca.verify_client_cert(end_entity, intermediates, now),
            None => Ok(ClientCertVerified::assertion()),
        }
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
        verify_tls13(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        SCHEMES.to_vec()
    }
}

/// rustls client configuration for the host (daemon and enrolment).
pub fn client_config(id: &Identity, device_identity: [u8; 32], epoch: EpochPin) -> Result<Arc<ClientConfig>, Error> {
    let provider = crypto_provider();
    let ca = match &id.ca {
        Some(c) => Some(single_root(c)?),
        None => None,
    };
    let verifier = Arc::new(DeviceVerifier { ca, identity: device_identity, epoch });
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
pub fn server_config(id: &Identity, host_pin: [u8; 32]) -> Result<Arc<ServerConfig>, Error> {
    let provider = crypto_provider();
    let ca: Option<Arc<dyn ClientCertVerifier>> = match &id.ca {
        Some(c) => Some(
            WebPkiClientVerifier::builder_with_provider(single_root(c)?, provider.clone())
                .build()
                .map_err(|e| Error::General(e.to_string()))?,
        ),
        None => None,
    };
    let verifier = Arc::new(HostVerifier { ca, pin: host_pin });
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
