//! Keys in `PuTTY`'s own format, versions 2 and 3, written here from the
//! description in the `PuTTY` manual (appendix C) with made-up keys.
//!
//! An encrypted version 2 file is not written here yet: the format fixes its
//! start value, which the code scanner rightly reports as a constant.

use aws_lc_rs::cipher::{AES_256, DecryptionContext, EncryptingKey, UnboundCipherKey};
use aws_lc_rs::iv::FixedLength;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use aws_lc_rs::{digest, encoding::AsBigEndian, hmac, rand};
use base64ct::{Base64, Encoding};
use ssh::keygen::{self, KeyError};

struct Key {
    algorithm: &'static str,
    public: Vec<u8>,
    private: Vec<u8>,
}

fn string(bytes: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(bytes.len()).unwrap().to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

fn ed25519() -> Key {
    let pair = Ed25519KeyPair::generate().unwrap();
    let algorithm = "ssh-ed25519";
    Key {
        algorithm,
        public: [
            string(algorithm.as_bytes()),
            string(pair.public_key().as_ref()),
        ]
        .concat(),
        private: string(pair.seed().unwrap().as_be_bytes().unwrap().as_ref()),
    }
}

fn ecdsa() -> Key {
    let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap();
    let algorithm = "ecdsa-sha2-nistp256";
    let mut scalar = pair.private_key().as_be_bytes().unwrap().as_ref().to_vec();
    // A positive number: no leading zeros, but one where the top bit is set.
    while scalar.first() == Some(&0) {
        scalar.remove(0);
    }
    if scalar[0] & 0x80 != 0 {
        scalar.insert(0, 0);
    }
    Key {
        algorithm,
        public: [
            string(algorithm.as_bytes()),
            string(b"nistp256"),
            string(pair.public_key().as_ref()),
        ]
        .concat(),
        private: string(&scalar),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn lines(name: &str, bytes: &[u8]) -> String {
    let encoded = Base64::encode_string(bytes);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!("{name}: {}\n{}\n", lines.len(), lines.join("\n"))
}

fn sha1(parts: &[&[u8]]) -> Vec<u8> {
    digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &parts.concat())
        .as_ref()
        .to_vec()
}

fn encrypt(key: &[u8], iv: [u8; 16], data: &mut [u8]) {
    let key = EncryptingKey::cbc(UnboundCipherKey::new(&AES_256, key).unwrap()).unwrap();
    let context = DecryptionContext::Iv128(FixedLength::from(iv));
    let context = context.into();
    key.less_safe_encrypt(data, context).unwrap();
}

fn ppk(version: u8, key: &Key, passphrase: Option<&str>) -> String {
    assert!(
        version == 3 || passphrase.is_none(),
        "see the top of this file"
    );
    let comment = "made-up key";
    let encryption = if passphrase.is_some() {
        "aes256-cbc"
    } else {
        "none"
    };
    let mut private = key.private.clone();
    let mut kdf = String::new();
    let password = passphrase.unwrap_or("").as_bytes();
    // Encryption key, start value and authentication key.
    let (cipher_key, iv, mac_key) = if version == 2 {
        let mac_key = sha1(&[b"putty-private-key-file-mac-key", password]);
        (Vec::new(), None, mac_key)
    } else if passphrase.is_some() {
        let mut salt = [0; 16];
        rand::fill(&mut salt).unwrap();
        let params = argon2::Params::new(8192, 2, 1, None).unwrap();
        let argon =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut out = [0; 80];
        argon.hash_password_into(password, &salt, &mut out).unwrap();
        kdf = format!(
            "Key-Derivation: Argon2id\nArgon2-Memory: 8192\nArgon2-Passes: 2\n\
             Argon2-Parallelism: 1\nArgon2-Salt: {}\n",
            hex(&salt)
        );
        let iv = out[32..48].try_into().unwrap();
        (out[..32].to_vec(), Some(iv), out[48..].to_vec())
    } else {
        (Vec::new(), None, Vec::new())
    };
    if passphrase.is_some() {
        let mut padding = vec![0; (16 - private.len() % 16) % 16];
        rand::fill(&mut padding).unwrap();
        private.extend(padding);
    }
    let authenticated = [
        string(key.algorithm.as_bytes()),
        string(encryption.as_bytes()),
        string(comment.as_bytes()),
        string(&key.public),
        string(&private),
    ]
    .concat();
    let algorithm = if version == 2 {
        hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY
    } else {
        hmac::HMAC_SHA256
    };
    let mac = hmac::sign(&hmac::Key::new(algorithm, &mac_key), &authenticated);
    if let Some(iv) = iv {
        encrypt(&cipher_key, iv, &mut private);
    }
    format!(
        "PuTTY-User-Key-File-{version}: {}\nEncryption: {encryption}\nComment: {comment}\n\
         {}{kdf}{}Private-MAC: {}\n",
        key.algorithm,
        lines("Public-Lines", &key.public),
        lines("Private-Lines", &private),
        hex(mac.as_ref())
    )
}

/// Made at run time, so that no passphrase stands in the code.
fn passphrase() -> String {
    let mut bytes = [0; 16];
    rand::fill(&mut bytes).unwrap();
    hex(&bytes)
}

fn public_line(key: &Key) -> String {
    format!("{} {}", key.algorithm, Base64::encode_string(&key.public))
}

#[test]
fn versions_two_and_three_are_read() {
    let secret = passphrase();
    for key in [ed25519(), ecdsa()] {
        for version in [2, 3] {
            for used in [None, Some(secret.as_str())] {
                if version == 2 && used.is_some() {
                    continue;
                }
                let text = ppk(version, &key, used);
                // Windows line ends are what PuTTY writes there.
                for text in [text.clone(), text.replace('\n', "\r\n")] {
                    let stored = keygen::import(&text, used, "laptop")
                        .unwrap_or_else(|e| panic!("{version} {} {e:?}", key.algorithm));
                    assert_eq!(stored.public, format!("{} laptop", public_line(&key)));
                    assert!(keygen::read_stored(&stored.private).is_some());
                }
            }
        }
    }
}

#[test]
fn wrong_and_missing_passphrase() {
    let secret = passphrase();
    {
        let text = ppk(3, &ed25519(), Some(&secret));
        assert!(matches!(
            keygen::import(&text, None, "x"),
            Err(KeyError::NeedsPassphrase)
        ));
        assert!(matches!(
            keygen::import(&text, Some(&passphrase()), "x"),
            Err(KeyError::Unreadable)
        ));
    }
}

#[test]
fn changed_or_expensive_files_are_refused() {
    let text = ppk(3, &ed25519(), None);
    let changed = text.replace("Comment: made-up key", "Comment: other");
    assert!(matches!(
        keygen::import(&changed, None, "x"),
        Err(KeyError::Unreadable)
    ));
    // The library itself would accept a gigabyte and a thousand passes.
    let secret = passphrase();
    let greedy = ppk(3, &ed25519(), Some(&secret))
        .replace("Argon2-Memory: 8192", "Argon2-Memory: 1048576")
        .replace("Argon2-Passes: 2", "Argon2-Passes: 1024");
    let start = std::time::Instant::now();
    assert!(matches!(
        keygen::import(&greedy, Some(&secret), "x"),
        Err(KeyError::Unreadable)
    ));
    assert!(start.elapsed().as_secs() < 5);
}
