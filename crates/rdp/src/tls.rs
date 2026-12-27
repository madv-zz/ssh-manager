//! TLS with the FIPS provider and a pinned server certificate.

use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use x509_cert::der::Decode as _;

use crate::{Error, Fingerprint};

/// Accepts exactly the pinned certificate, whoever signed it and whatever
/// name it carries. The server must still prove that it holds the key.
#[derive(Debug)]
struct Pin {
    expected: Option<Fingerprint>,
    seen: Mutex<Option<Fingerprint>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let seen = Fingerprint::of(end_entity);
        if let Ok(mut slot) = self.seen.lock() {
            *slot = Some(seen);
        }
        if self.expected == Some(seen) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The encrypted stream and the server's public key, which CredSSP binds the
/// login to.
pub(crate) async fn upgrade(
    tcp: TcpStream,
    host: &str,
    pin: Option<Fingerprint>,
) -> Result<(TlsStream<TcpStream>, Vec<u8>), Error> {
    let provider = Arc::new(rustls::crypto::default_fips_provider());
    let verifier = Arc::new(Pin {
        expected: pin,
        seen: Mutex::new(None),
        provider: Arc::clone(&provider),
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Tls)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&verifier) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    // CredSSP does not allow a resumed session.
    config.resumption = rustls::client::Resumption::disabled();
    if !config.fips() {
        return Err(Error::Tls);
    }
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::Address)?;
    let stream = match TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
    {
        Ok(stream) => stream,
        Err(error) => {
            let seen = verifier.seen.lock().ok().and_then(|slot| *slot);
            return Err(match seen {
                Some(seen) if pin.is_none() => Error::UnknownCertificate(seen),
                Some(seen) if pin != Some(seen) => Error::CertificateChanged(seen),
                _ => match error.kind() {
                    std::io::ErrorKind::InvalidData => Error::Tls,
                    _ => error.into(),
                },
            });
        }
    };
    let certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(<[_]>::first)
        .ok_or(Error::Tls)?;
    let public_key = x509_cert::Certificate::from_der(certificate)
        .ok()
        .and_then(|certificate| {
            certificate
                .tbs_certificate()
                .subject_public_key_info()
                .subject_public_key
                .as_bytes()
                .map(<[u8]>::to_vec)
        })
        .ok_or(Error::Tls)?;
    Ok((stream, public_key))
}
