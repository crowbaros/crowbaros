// SPDX-License-Identifier: MIT

use super::*;
use rustls::client::ResolvesClientCert;
use rustls::{ClientConnection, ServerConnection, SupportedProtocolVersion};
use std::fs;

#[test]
fn identity_is_private_stable_and_never_replaced_after_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_generate(dir.path()).unwrap();
    let second = Identity::load_or_generate(dir.path()).unwrap();
    assert_eq!(identity.fingerprint, second.fingerprint);
    assert!(valid_fingerprint(&identity.fingerprint));
    let path = dir.path().join(IDENTITY_FILE);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(Identity::load_or_generate(dir.path()).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        Identity::load_or_generate(dir.path()).unwrap().fingerprint,
        identity.fingerprint
    );
    fs::write(&path, b"invalid").unwrap();
    assert!(Identity::load_or_generate(dir.path()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"invalid");
}

fn handshake(server: &Identity, client: ClientConfig) -> Result<Option<String>, Error> {
    let mut peer = ClientConnection::new(Arc::new(client), "localhost".try_into().unwrap())?;
    let mut local = ServerConnection::new(Arc::new(server.server_config().unwrap()))?;
    for _ in 0..8 {
        let mut from_client = Vec::new();
        peer.write_tls(&mut from_client).unwrap();
        local.read_tls(&mut from_client.as_slice()).unwrap();
        local.process_new_packets()?;
        let mut from_server = Vec::new();
        local.write_tls(&mut from_server).unwrap();
        peer.read_tls(&mut from_server.as_slice()).unwrap();
        peer.process_new_packets()?;
        if !local.is_handshaking() && !peer.is_handshaking() {
            return Ok(local
                .peer_certificates()
                .and_then(|chain| chain.first())
                .map(|der| fingerprint(der)));
        }
    }
    panic!("TLS handshake did not complete");
}

fn client_for(version: &'static SupportedProtocolVersion, server: &Identity) -> ClientConfig {
    ClientConfig::builder_with_provider(Arc::clone(&PROVIDER))
        .with_protocol_versions(&[version])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(server.fingerprint.clone())))
        .with_no_client_auth()
}

#[test]
fn an_optional_identity_must_prove_possession_for_both_tls_versions() {
    let dir = tempfile::tempdir().unwrap();
    let server = Identity::load_or_generate(&dir.path().join("server")).unwrap();
    let client = Identity::load_or_generate(&dir.path().join("client")).unwrap();
    let wrong = client.pinned_client_config(&client.fingerprint).unwrap();
    assert!(handshake(&server, wrong).is_err());
    let pinned = client.pinned_client_config(&server.fingerprint.to_lowercase()).unwrap();
    assert_eq!(handshake(&server, pinned).unwrap().as_ref(), Some(&client.fingerprint));

    let original = client.key.resolve(&[], &[]).unwrap();
    let other = server.key.resolve(&[], &[]).unwrap();
    let forged = CertifiedKey::new(original.cert.clone(), Arc::clone(&other.key));
    for version in [&rustls::version::TLS12, &rustls::version::TLS13] {
        assert_eq!(handshake(&server, client_for(version, &server)).unwrap(), None);
        let mut valid = client_for(version, &server);
        valid.client_auth_cert_resolver = client.key.clone();
        assert_eq!(handshake(&server, valid).unwrap().as_ref(), Some(&client.fingerprint));
        let mut invalid = client_for(version, &server);
        invalid.client_auth_cert_resolver = Arc::new(SingleCertAndKey::from(forged.clone()));
        assert!(handshake(&server, invalid).is_err());
        let impostor = Identity {
            key: Arc::new(SingleCertAndKey::from(forged.clone())),
            fingerprint: client.fingerprint.clone(),
        };
        assert!(handshake(&impostor, client_for(version, &client)).is_err());
    }
}
