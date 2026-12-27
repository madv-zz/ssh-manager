//! Which SSH algorithms are offered. Nothing is taken from library defaults.

use std::borrow::Cow;

use russh::keys::{Algorithm, EcdsaCurve, HashAlg};
use russh::{Preferred, cipher, compression, kex, mac};

/// Which algorithms a connection may use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Policy {
    /// NIST-approved algorithms only. The default.
    Strict,
    /// Strict plus old algorithms, for equipment that has nothing better.
    /// Only to be used as a recorded exception.
    Legacy,
}

// The protocol markers are not algorithms; the strict key exchange one is the
// defence against the Terrapin attack and has to stay in every list.
const MARKERS: [kex::Name; 2] = [
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];
const KEX: [kex::Name; 4] = [
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::DH_G16_SHA512,
    kex::DH_G14_SHA256,
];
const OLD_KEX: [kex::Name; 2] = [kex::DH_G14_SHA1, kex::DH_G1_SHA1];

const HOST_KEYS: [Algorithm; 5] = [
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP384,
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
];
/// `ssh-rsa`, which signs with SHA-1.
const OLD_HOST_KEY: Algorithm = Algorithm::Rsa { hash: None };

const CIPHERS: [cipher::Name; 5] = [
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];
const OLD_CIPHERS: [cipher::Name; 4] = [
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
    cipher::TRIPLE_DES_CBC,
];

const MACS: [mac::Name; 4] = [
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
];
const OLD_MACS: [mac::Name; 1] = [mac::HMAC_SHA1];

/// The algorithm lists for a policy, strongest first.
pub fn preferred(policy: Policy) -> Preferred {
    let mut kex = KEX.to_vec();
    let mut keys = HOST_KEYS.to_vec();
    let mut ciphers = CIPHERS.to_vec();
    let mut macs = MACS.to_vec();
    if policy == Policy::Legacy {
        kex.extend(OLD_KEX);
        keys.push(OLD_HOST_KEY);
        ciphers.extend(OLD_CIPHERS);
        macs.extend(OLD_MACS);
    }
    kex.extend(MARKERS);
    Preferred {
        kex: Cow::Owned(kex),
        key: Cow::Owned(keys),
        cipher: Cow::Owned(ciphers),
        mac: Cow::Owned(macs),
        compression: Cow::Borrowed(&[compression::NONE]),
        ..Preferred::DEFAULT
    }
}
