// SPDX-License-Identifier: MIT

use crate::config::lock_directory;
use crowbar_fs::{ReadError, read_regular_bounded, refuse_symlink_ancestors, write_private_atomic};
use crowbar_protocol::transfer::valid_fingerprint;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, LazyLock};

static PROVIDER: LazyLock<Arc<CryptoProvider>> = LazyLock::new(|| Arc::new(aws_lc_rs::default_provider()));
const IDENTITY_FILE: &str = "identity.json";

#[derive(Debug)]
pub enum IdentityError {
    Io(io::Error),
    Certificate(String),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "Could not access the transfer identity: {error}"),
            Self::Certificate(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for IdentityError {}

impl From<io::Error> for IdentityError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid(error: impl std::fmt::Display) -> IdentityError {
    IdentityError::Certificate(error.to_string())
}

#[derive(Serialize, Deserialize)]
struct StoredIdentity {
    certificate: Vec<u8>,
    key: Vec<u8>,
}

#[derive(Clone)]
pub struct Identity {
    key: Arc<SingleCertAndKey>,
    pub fingerprint: String,
}

impl Identity {
    pub fn load_or_generate(dir: &Path) -> Result<Self, IdentityError> {
        let _lock = lock_directory(dir)?;
        let path = dir.join(IDENTITY_FILE);
        refuse_symlink_ancestors(&path)?;
        let stored: StoredIdentity = match read_regular_bounded(&path, 64 * 1024) {
            Ok(bytes) => {
                if path.metadata()?.permissions().mode() & 0o077 != 0 {
                    return Err(invalid("Transfer identity must be private to the person's account."));
                }
                serde_json::from_slice(&bytes).map_err(invalid)?
            }
            Err(ReadError::NotFound(_)) => {
                let generated = rcgen::generate_simple_self_signed(vec!["crowbaros.local".into()]).map_err(invalid)?;
                let pair = StoredIdentity {
                    certificate: generated.cert.der().to_vec(),
                    key: generated.signing_key.serialize_der(),
                };
                write_private_atomic(&path, &serde_json::to_vec(&pair).map_err(invalid)?)?;
                pair
            }
            Err(error) => return Err(IdentityError::Io(io::Error::other(error))),
        };
        let fingerprint = fingerprint(&stored.certificate);
        let certificate = CertificateDer::from(stored.certificate);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(stored.key));
        let certified = CertifiedKey::from_der(vec![certificate], key, &PROVIDER).map_err(invalid)?;
        Ok(Self {
            key: Arc::new(SingleCertAndKey::from(certified)),
            fingerprint,
        })
    }

    /// Request a client certificate and verify proof of possession when a peer offers one.
    /// Only the fingerprint of the TLS peer certificate can establish persistent trust.
    pub fn server_config(&self) -> Result<ServerConfig, IdentityError> {
        Ok(ServerConfig::builder_with_provider(Arc::clone(&PROVIDER))
            .with_safe_default_protocol_versions()
            .map_err(invalid)?
            .with_client_cert_verifier(Arc::new(PresentedCertificate))
            .with_cert_resolver(self.key.clone()))
    }

    pub fn pinned_client_config(&self, expected: &str) -> Result<ClientConfig, IdentityError> {
        if !valid_fingerprint(expected) {
            return Err(invalid("Invalid SHA-256 fingerprint."));
        }
        Ok(ClientConfig::builder_with_provider(Arc::clone(&PROVIDER))
            .with_safe_default_protocol_versions()
            .map_err(invalid)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(expected.to_owned())))
            .with_client_cert_resolver(self.key.clone()))
    }
}

pub fn fingerprint(certificate_der: &[u8]) -> String {
    format!("{:X}", Sha256::digest(certificate_der))
}

#[derive(Debug)]
struct PresentedCertificate;

impl ClientCertVerifier for PresentedCertificate {
    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        ParsedCertificate::try_from(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, signed, &PROVIDER.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signed, &PROVIDER.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        PROVIDER.signature_verification_algorithms.supported_schemes()
    }
}

#[derive(Debug)]
struct Pinned(String);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if !fingerprint(end_entity.as_ref()).eq_ignore_ascii_case(&self.0) {
            return Err(Error::General("LocalSend peer certificate fingerprint changed.".into()));
        }
        ParsedCertificate::try_from(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        PresentedCertificate.verify_tls12_signature(message, cert, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        PresentedCertificate.verify_tls13_signature(message, cert, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        PresentedCertificate.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests;
