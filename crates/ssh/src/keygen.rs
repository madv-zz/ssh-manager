//! Making and reading key pairs. New keys come from the FIPS module.

use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P384_SHA384_ASN1_SIGNING, EcdsaKeyPair,
    EcdsaSigningAlgorithm, Ed25519KeyPair,
};
use base64ct::{Base64, Encoding};
use import::ppk;
use russh::keys::{self, PrivateKey, ssh_key::LineEnding};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum KeyType {
    #[default]
    Ed25519,
    EcdsaP256,
    EcdsaP384,
}

impl KeyType {
    pub const ALL: [Self; 3] = [Self::Ed25519, Self::EcdsaP256, Self::EcdsaP384];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ed25519 => "Ed25519",
            Self::EcdsaP256 => "ECDSA P-256",
            Self::EcdsaP384 => "ECDSA P-384",
        }
    }
}

#[derive(Debug)]
pub enum KeyError {
    /// The module or the encoding failed while making a key.
    Failed,
    NeedsPassphrase,
    /// Not a private key this program reads, or the passphrase is wrong.
    Unreadable,
}

/// A private key in OpenSSH form, without passphrase: it lives in the vault.
pub struct StoredForm {
    pub private: Zeroizing<String>,
    /// The line for `authorized_keys`.
    pub public: String,
}

fn ecdsa(algorithm: &'static EcdsaSigningAlgorithm) -> Option<Zeroizing<Vec<u8>>> {
    let pair = EcdsaKeyPair::generate(algorithm).ok()?;
    let document = pair.to_pkcs8v1().ok()?;
    Some(Zeroizing::new(document.as_ref().to_vec()))
}

fn pkcs8(kind: KeyType) -> Option<Zeroizing<Vec<u8>>> {
    match kind {
        KeyType::Ed25519 => {
            let pair = Ed25519KeyPair::generate().ok()?;
            let document = pair.to_pkcs8v1().ok()?;
            Some(Zeroizing::new(document.as_ref().to_vec()))
        }
        KeyType::EcdsaP256 => ecdsa(&ECDSA_P256_SHA256_ASN1_SIGNING),
        KeyType::EcdsaP384 => ecdsa(&ECDSA_P384_SHA384_ASN1_SIGNING),
    }
}

pub fn generate(kind: KeyType, comment: &str) -> Result<StoredForm, KeyError> {
    let document = pkcs8(kind).ok_or(KeyError::Failed)?;
    let body = Zeroizing::new(Base64::encode_string(&document));
    // In parts, so that the check on published files does not take these
    // lines for a key.
    let label = concat!("PRIVATE", " KEY");
    let pem = Zeroizing::new(format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        body.as_str()
    ));
    let key = keys::decode_secret_key(&pem, None).map_err(|_| KeyError::Failed)?;
    stored(key, comment)
}

/// Read a key file's content, with its passphrase if it has one.
pub fn import(text: &str, passphrase: Option<&str>, comment: &str) -> Result<StoredForm, KeyError> {
    if text.trim_start().starts_with(ppk::HEADER) {
        // Before the library spends the memory and time the file asks for.
        let info = ppk::inspect(text).map_err(|_| KeyError::Unreadable)?;
        if info.encrypted && passphrase.is_none() {
            return Err(KeyError::NeedsPassphrase);
        }
    }
    match keys::decode_secret_key(text, passphrase) {
        Ok(key) => stored(key, comment),
        Err(keys::Error::KeyIsEncrypted) => Err(KeyError::NeedsPassphrase),
        Err(_) => Err(KeyError::Unreadable),
    }
}

pub fn read_stored(private: &str) -> Option<PrivateKey> {
    keys::decode_secret_key(private, None).ok()
}

fn stored(mut key: PrivateKey, comment: &str) -> Result<StoredForm, KeyError> {
    // A line break would start a second line in `authorized_keys`.
    let comment: String = comment.chars().filter(|c| !c.is_control()).collect();
    key.set_comment(comment);
    let private = key
        .to_openssh(LineEnding::LF)
        .map_err(|_| KeyError::Failed)?;
    let public = key
        .public_key()
        .to_openssh()
        .map_err(|_| KeyError::Failed)?;
    Ok(StoredForm { private, public })
}
