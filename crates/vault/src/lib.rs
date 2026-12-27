//! Cryptography used by the application.

pub mod format;
mod store;

pub use store::{Error, MIN_PASSWORD, Vault, new_key_file, restore, wants_key_file};

/// The cryptographic module is not running in FIPS mode.
#[derive(Debug)]
pub struct NotFips;

/// Refuse to continue unless the FIPS module is active. There is no fallback.
pub fn require_fips() -> Result<(), NotFips> {
    aws_lc_rs::try_fips_mode().map_err(|_| NotFips)
}
