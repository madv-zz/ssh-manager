//! Cryptography used by the application.

pub mod format;
mod store;

pub use store::{Error, MIN_PASSWORD, Unsaved, Vault, new_key_file, restore, wants_key_file};

/// SHA-256 of `content` in hexadecimal, to know a file again.
pub fn sha256_hex(content: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, content)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The cryptographic module is not running in FIPS mode.
#[derive(Debug)]
pub struct NotFips;

/// Refuse to continue unless the FIPS module is active. There is no fallback.
pub fn require_fips() -> Result<(), NotFips> {
    aws_lc_rs::try_fips_mode().map_err(|_| NotFips)
}
