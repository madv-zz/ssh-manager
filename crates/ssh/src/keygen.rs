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

/// Most rounds of bcrypt and iterations of PBKDF2 a key file may ask for, far
/// above what programs write. Without a limit a file can keep the computer
/// busy for days.
const MAX_BCRYPT_ROUNDS: u32 = 1024;
const MAX_PBKDF2: u64 = 10_000_000;

/// Whether the key derivation a key file asks for is within reason. To be
/// called before the file is decrypted.
pub fn affordable(text: &str) -> bool {
    if text.trim_start().starts_with(ppk::HEADER) {
        return ppk::inspect(text).is_ok();
    }
    // The lines the library reads: the Base64 ones of the first block.
    let body: String = text
        .lines()
        .skip_while(|line| !line.starts_with("-----BEGIN "))
        .take_while(|line| !line.starts_with("-----END "))
        .filter(|line| {
            line.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/+=".contains(c))
        })
        .collect();
    let Ok(data) = Base64::decode_vec(&body) else {
        return false;
    };
    if data.is_empty() {
        return false;
    }
    match data.strip_prefix(b"openssh-key-v1\0") {
        Some(rest) => bcrypt_affordable(rest).unwrap_or(false),
        None => pkcs8_affordable(&data),
    }
}

/// A length and that many bytes, as SSH writes a string.
fn string<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (length, rest) = data.split_first_chunk::<4>()?;
    let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
    let (found, rest) = rest.split_at_checked(length)?;
    *data = rest;
    Some(found)
}

fn bcrypt_affordable(mut data: &[u8]) -> Option<bool> {
    let _cipher = string(&mut data)?;
    let name = string(&mut data)?;
    let mut options = string(&mut data)?;
    if name != b"bcrypt" {
        return Some(true);
    }
    let _salt = string(&mut options)?;
    let rounds = u32::from_be_bytes(*options.first_chunk::<4>()?);
    Some(rounds <= MAX_BCRYPT_ROUNDS)
}

/// The tag and content of one DER value.
fn der<'a>(data: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (&tag, rest) = data.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let mut length = usize::from(first);
    if first & 0x80 != 0 {
        let count = usize::from(first & 0x7F);
        if count == 0 || count > 4 {
            return None;
        }
        let (bytes, after) = rest.split_at_checked(count)?;
        length = bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b));
        rest = after;
    }
    let (content, rest) = rest.split_at_checked(length)?;
    *data = rest;
    Some((tag, content))
}

fn number(data: &mut &[u8]) -> Option<u64> {
    let (tag, content) = der(data)?;
    let content = content.strip_prefix(&[0]).unwrap_or(content);
    (tag == 0x02 && content.len() <= 8)
        .then(|| content.iter().fold(0, |n, &b| n << 8 | u64::from(b)))
}

/// The costs that follow the name of a derivation: a salt, then numbers.
fn costs(mut data: &[u8], count: usize) -> Option<Vec<u64>> {
    let (tag, mut content) = der(&mut data)?;
    let salt = der(&mut content)?;
    if tag != 0x30 || salt.0 != 0x04 {
        return None;
    }
    (0..count).map(|_| number(&mut content)).collect()
}

/// Encrypted PKCS#8 names its derivation; anything without one has no cost.
fn pkcs8_affordable(data: &[u8]) -> bool {
    const PBKDF2: &[u8] = b"\x06\x09\x2A\x86\x48\x86\xF7\x0D\x01\x05\x0C";
    const SCRYPT: &[u8] = b"\x06\x09\x2B\x06\x01\x04\x01\xDA\x47\x04\x0B";
    (0..data.len()).all(|at| {
        let here = &data[at..];
        if let Some(rest) = here.strip_prefix(PBKDF2) {
            costs(rest, 1).is_some_and(|c| c[0] <= MAX_PBKDF2)
        } else if let Some(rest) = here.strip_prefix(SCRYPT) {
            // Memory is 128 * N * r bytes; time grows with p as well.
            costs(rest, 3).is_some_and(|c| {
                let memory = c[0].saturating_mul(c[1]).saturating_mul(128);
                memory <= 1 << 30 && c[2] <= 16
            })
        } else {
            true
        }
    })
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
    if passphrase.is_some() && !affordable(text) {
        return Err(KeyError::Unreadable);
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

#[cfg(test)]
mod cost_tests {
    use super::affordable;
    use base64ct::{Base64, Encoding};

    fn file(data: &[u8]) -> String {
        // In parts, so that the check on published files sees no key.
        let label = concat!("PRIVATE", " KEY");
        let body = Base64::encode_string(data);
        format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
    }

    fn openssh(rounds: u32) -> String {
        let mut data = b"openssh-key-v1\0".to_vec();
        let mut options = 16u32.to_be_bytes().to_vec();
        options.extend([7; 16]);
        options.extend(rounds.to_be_bytes());
        for part in [&b"aes256-ctr"[..], b"bcrypt", &options] {
            data.extend(u32::try_from(part.len()).unwrap().to_be_bytes());
            data.extend(part);
        }
        file(&data)
    }

    fn pbkdf2(iterations: u32) -> String {
        let mut data = vec![0x06, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 5, 0x0C];
        data.extend([0x30, 16, 0x04, 8, 1, 2, 3, 4, 5, 6, 7, 8, 0x02, 4]);
        data.extend(iterations.to_be_bytes());
        file(&data)
    }

    #[test]
    fn a_key_file_cannot_ask_for_endless_work() {
        assert!(affordable(&openssh(24)));
        assert!(!affordable(&openssh(u32::MAX)));
        assert!(affordable(&pbkdf2(600_000)));
        assert!(!affordable(&pbkdf2(0x7FFF_FFFF)));
        assert!(!affordable("not a key"));
    }
}
