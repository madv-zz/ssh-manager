//! Ed25519 signatures, from the FIPS module.

use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::pki_types::pem::PemObject as _;

use crate::Error;
use crate::manifest::unhex;

/// The key releases are checked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    /// The key built into this program, from `release-key.pub`. `None` until
    /// the maintainer has added one: then every update is refused.
    pub fn built_in() -> Option<Self> {
        Self::from_file(include_str!("../release-key.pub"))
    }

    /// The one line that is not a comment, as 64 hexadecimal characters.
    pub fn from_file(text: &str) -> Option<Self> {
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'));
        let key = unhex(lines.next()?)?;
        lines.next().is_none().then_some(PublicKey(key))
    }

    pub(crate) fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        UnparsedPublicKey::new(&ED25519, self.0)
            .verify(message, signature)
            .map_err(|_| Error::Signature)
    }

    /// Check a signature over a file such as `SHA256SUMS`.
    pub fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        self.verify(message, signature).is_ok()
    }
}

/// The private key, only used when a release is made.
pub struct SigningKey(Ed25519KeyPair);

impl SigningKey {
    /// A PKCS#8 key in PEM form, as `openssl genpkey -algorithm ed25519`
    /// writes it. The error never repeats anything of the key.
    pub fn from_pem(pem: &[u8]) -> Result<Self, Error> {
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem).map_err(|_| Error::Key)?;
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(der.secret_pkcs8_der())
            .map(SigningKey)
            .map_err(|_| Error::Key)
    }

    pub fn public(&self) -> PublicKey {
        let mut key = [0; 32];
        // An Ed25519 public key is always 32 bytes.
        key.copy_from_slice(self.0.public_key().as_ref());
        PublicKey(key)
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.0.sign(message).as_ref().to_vec()
    }
}

impl std::fmt::Display for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::manifest::hex(&self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_signature_is_refused() {
        let key = || {
            let pair = Ed25519KeyPair::generate().unwrap();
            SigningKey(pair)
        };
        let (ours, other) = (key(), key());
        let signature = ours.sign(b"list");
        assert!(ours.public().verifies(b"list", &signature));
        assert!(!ours.public().verifies(b"lisT", &signature));
        assert!(!ours.public().verifies(b"list", &signature[..63]));
        assert!(!other.public().verifies(b"list", &signature));
    }

    #[test]
    fn key_file() {
        let hex = "0f".repeat(32);
        let key = PublicKey::from_file(&format!("# c\n\n{hex}\n")).unwrap();
        assert_eq!(key.to_string(), hex);
        for bad in ["", "# only a comment\n", "0f0f", &format!("{hex}\n{hex}\n")] {
            assert_eq!(PublicKey::from_file(bad), None, "{bad:?}");
        }
    }
}
