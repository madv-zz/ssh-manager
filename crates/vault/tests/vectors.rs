use std::num::NonZeroU32;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::pbkdf2;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn the_fips_module_is_active() {
    vault::require_fips().expect("FIPS mode");
}

/// NIST GCM test case 16: AES-256 with additional data.
#[test]
fn aes_256_gcm_matches_the_nist_vector() {
    let key = hex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308");
    let nonce = hex("cafebabefacedbaddecaf888");
    let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
    let plain = hex(concat!(
        "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
        "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39"
    ));
    let expected = hex(concat!(
        "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
        "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
        "76fc6ece0f4e1768cddf8853bb2d551b"
    ));

    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).expect("key"));
    let mut data = plain;
    key.seal_in_place_append_tag(
        Nonce::try_assume_unique_for_key(&nonce).expect("nonce"),
        Aad::from(aad),
        &mut data,
    )
    .expect("seal");
    assert_eq!(data, expected);
}

#[test]
fn pbkdf2_hmac_sha256_matches_the_known_vectors() {
    for (rounds, expected) in [
        (
            1,
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
        ),
        (
            4096,
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
        ),
    ] {
        let mut out = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(rounds).expect("rounds"),
            b"salt",
            b"password",
            &mut out,
        );
        assert_eq!(out.to_vec(), hex(expected), "{rounds} rounds");
    }
}
