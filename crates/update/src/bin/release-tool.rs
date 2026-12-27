//! Signs a release. Used by the release workflow and by hand;
//! not part of the program.
//!
//! The private key is read from the environment variable
//! `RELEASE_SIGNING_KEY`, never from the command line.

use std::path::Path;
use std::process::ExitCode;

use update::{File, MANIFEST, Manifest, Platform, PublicKey, SigningKey, Version};

const USAGE: &str = "usage: release-tool public-key
       release-tool manifest DIR VERSION RELEASED PLATFORM:ASSET:NAME...
       release-tool sign FILE";

fn signing_key() -> Result<SigningKey, String> {
    let pem = std::env::var("RELEASE_SIGNING_KEY").unwrap_or_default();
    if pem.trim().is_empty() {
        return Err("RELEASE_SIGNING_KEY is not set (docs/releasing.md)".to_owned());
    }
    SigningKey::from_pem(pem.as_bytes()).map_err(|e| e.to_string())
}

fn built_in() -> Result<PublicKey, String> {
    PublicKey::built_in()
        .ok_or_else(|| "crates/update/release-key.pub holds no key (docs/releasing.md)".to_owned())
}

fn manifest(dir: &str, version: &str, released: &str, files: &[String]) -> Result<(), String> {
    let dir = Path::new(dir);
    let version = Version::parse(version).ok_or("not a version")?;
    let released = released.parse().map_err(|_| "not a time")?;
    let files = files
        .iter()
        .map(|spec| {
            let mut parts = spec.split(':');
            let platform = parts.next().and_then(Platform::parse).ok_or(USAGE)?;
            let asset = parts.next().ok_or(USAGE)?.to_owned();
            let name = parts.next().ok_or(USAGE)?.to_owned();
            let bytes = std::fs::read(dir.join(&asset)).map_err(|e| format!("{asset}: {e}"))?;
            let mut sha256 = [0; 32];
            sha256.copy_from_slice(
                aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &bytes).as_ref(),
            );
            Ok(File {
                platform,
                size: bytes.len() as u64,
                sha256,
                asset,
                name,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let text = Manifest {
        version,
        released,
        files,
    }
    .to_text()
    .map_err(|e| e.to_string())?;
    std::fs::write(dir.join(MANIFEST), text).map_err(|e| e.to_string())
}

/// Writes `FILE.sig`, only with the key this source tree expects.
fn sign(path: &str, key: &SigningKey, expected: PublicKey) -> Result<(), String> {
    if key.public() != expected {
        return Err("the signing key does not belong to release-key.pub".to_owned());
    }
    let message = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let signature = key.sign(&message);
    if !expected.verifies(&message, &signature) {
        return Err("the new signature does not verify".to_owned());
    }
    std::fs::write(format!("{path}.sig"), signature).map_err(|e| e.to_string())
}

fn run(args: &[String]) -> Result<(), String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["public-key"] => {
            println!("{}", signing_key()?.public());
            Ok(())
        }
        ["manifest", dir, version, released, _, ..] => manifest(dir, version, released, &args[4..]),
        // The committed key is checked first: without it nothing is signed.
        ["sign", file] => {
            let expected = built_in()?;
            sign(file, &signing_key()?, expected)
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("release-tool: {error}");
            ExitCode::FAILURE
        }
    }
}
