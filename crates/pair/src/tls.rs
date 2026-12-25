//! Mutual TLS 1.3 with pinned Ed25519 keys, sent as raw public keys (RFC 7250).
//! rustls and ring do the cryptography. This file only says which keys count.

use crate::{Error, Result, opaque};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig,
    SignatureScheme,
    client::{
        AlwaysResolvesClientRawPublicKeys, Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{self, CryptoProvider, verify_tls13_signature_with_raw_key},
    pki_types::{
        CertificateDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime,
    },
    server::{
        AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
    version::TLS13,
};
use std::sync::Arc;
use zeroize::Zeroizing;

/// One protocol name per purpose, so a pairing connection can never carry a
/// draft request.
pub(crate) const PAIR: &[u8] = b"spoke-pair/1";
pub(crate) const DRAFT: &[u8] = b"spoke-draft/1";

/// An Ed25519 public key as DER SubjectPublicKeyInfo.
pub(crate) type Key = [u8; 44];

/// This device's long-term key.
#[derive(Clone)]
pub(crate) struct Identity {
    certified: Arc<CertifiedKey>,
    pub(crate) public: Key,
    /// The private key as it is stored: PKCS#8 in base64.
    secret: Arc<Zeroizing<String>>,
}

impl Identity {
    pub(crate) fn generate() -> Result<Self> {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map(|key| Zeroizing::new(key.as_ref().to_vec()))
            .map_err(|_| Error::Internal)?;
        Self::load(Zeroizing::new(URL_SAFE_NO_PAD.encode(&*key)))
    }

    pub(crate) fn load(secret: Zeroizing<String>) -> Result<Self> {
        let pkcs8 = URL_SAFE_NO_PAD
            .decode(secret.as_bytes())
            .map(Zeroizing::new)
            .map_err(|_| Error::Storage)?;
        let pkcs8 = PrivatePkcs8KeyDer::from(pkcs8.as_slice());
        let key = crypto::ring::sign::any_eddsa_type(&pkcs8).map_err(|_| Error::Storage)?;
        let public: Key = key
            .public_key()
            .and_then(|spki| spki.as_ref().try_into().ok())
            .ok_or(Error::Internal)?;
        let chain = vec![CertificateDer::from(public.to_vec())];
        Ok(Self {
            certified: Arc::new(CertifiedKey::new(chain, key)),
            public,
            secret: Arc::new(secret),
        })
    }

    /// The private key, for the stored record only.
    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Error::Internal)?;
    Ok(bytes)
}

pub(crate) fn sha256(bytes: &[u8]) -> digest::Digest {
    digest::digest(&digest::SHA256, bytes)
}

/// Which public keys may finish a handshake.
struct Allowed {
    /// `None` only for pairing while an invitation is open. The one-time secret
    /// and the typed code decide in that case.
    keys: Option<Vec<Key>>,
    provider: Arc<CryptoProvider>,
}
opaque!(Allowed);

type TlsResult<T> = std::result::Result<T, rustls::Error>;

impl Allowed {
    fn check(&self, key: &CertificateDer<'_>, more: &[CertificateDer<'_>]) -> TlsResult<()> {
        let key = Key::try_from(key.as_ref()).map_err(|_| CertificateError::BadEncoding)?;
        let known = self.keys.as_ref().is_none_or(|keys| keys.contains(&key));
        if known && more.is_empty() {
            Ok(())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> TlsResult<HandshakeSignatureValid> {
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(key.as_ref()),
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }
}

fn no_tls12() -> rustls::Error {
    rustls::Error::General("TLS 1.3 only".into())
}

impl ServerCertVerifier for Allowed {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> TlsResult<ServerCertVerified> {
        self.check(end_entity, intermediates)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> TlsResult<HandshakeSignatureValid> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> TlsResult<HandshakeSignatureValid> {
        self.signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for Allowed {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> TlsResult<ClientCertVerified> {
        self.check(end_entity, intermediates)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> TlsResult<HandshakeSignatureValid> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> TlsResult<HandshakeSignatureValid> {
        self.signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// ring is what the rest of the app already uses for TLS. rustls marks it
/// deprecated because it has no post-quantum key exchange. Moving to another
/// library is a decision for the whole app, not for this crate.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(crypto::ring::default_provider())
}

/// The desktop side. Sessions are never resumed: resumption would skip the key
/// check, so a revoked phone could come back.
pub(crate) fn server(
    identity: &Identity,
    keys: Option<Vec<Key>>,
    protocol: &[u8],
) -> Result<Arc<ServerConfig>> {
    let provider = provider();
    let allowed = Allowed {
        keys,
        provider: Arc::clone(&provider),
    };
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Error::Internal)?
        .with_client_cert_verifier(Arc::new(allowed))
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(
            Arc::clone(&identity.certified),
        )));
    config.alpn_protocols = vec![protocol.to_vec()];
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    config.max_early_data_size = 0;
    Ok(Arc::new(config))
}

/// The phone side, for exactly one desktop.
pub(crate) fn client(
    identity: &Identity,
    desktop: Key,
    protocol: &[u8],
) -> Result<Arc<ClientConfig>> {
    let provider = provider();
    let allowed = Allowed {
        keys: Some(vec![desktop]),
        provider: Arc::clone(&provider),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|_| Error::Internal)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(allowed))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(
            Arc::clone(&identity.certified),
        )));
    config.alpn_protocols = vec![protocol.to_vec()];
    config.resumption = Resumption::disabled();
    config.enable_sni = false;
    config.enable_early_data = false;
    Ok(Arc::new(config))
}
