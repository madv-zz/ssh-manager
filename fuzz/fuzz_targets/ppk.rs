//! `.ppk` key files: the check of the `import` crate and then the reader of the
//! SSH library, as the program uses them.
#![no_main]

use aws_lc_rs::hmac;
use base64ct::{Base64, Encoding};
use libfuzzer_sys::fuzz_target;

/// Argon2 memory in KiB times passes that is still quick enough to fuzz.
const QUICK: u64 = 1024;

fn read(text: &str) {
    if import::ppk::inspect(text).is_ok_and(|info| info.work <= QUICK) {
        let _ = russh::keys::decode_secret_key(text, Some("x"));
    }
}

fn string(bytes: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(bytes.len()).unwrap_or(0).to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

fuzz_target!(|input: (&str, u8, &[u8], &[u8])| {
    let (text, kind, public, private) = input;
    read(text);
    // A file with a correct authentication code, so that the key parts are
    // reached. Anyone can make one for a file without passphrase.
    let algorithm = [
        "ssh-ed25519",
        "ssh-rsa",
        "ecdsa-sha2-nistp256",
        "ecdsa-sha2-nistp384",
        "ecdsa-sha2-nistp521",
    ][usize::from(kind) % 5];
    let public = [string(algorithm.as_bytes()), public.to_vec()].concat();
    let authenticated = [
        string(algorithm.as_bytes()),
        string(b"none"),
        string(b""),
        string(&public),
        string(private),
    ]
    .concat();
    let mac = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, b""), &authenticated);
    let mac: String = mac.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    read(&format!(
        "PuTTY-User-Key-File-3: {algorithm}\nEncryption: none\nComment: \n\
         Public-Lines: 1\n{}\nPrivate-Lines: 1\n{}\nPrivate-MAC: {mac}\n",
        Base64::encode_string(&public),
        Base64::encode_string(private),
    ));
});
