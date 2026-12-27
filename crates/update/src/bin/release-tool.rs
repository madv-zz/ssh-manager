//! Signs a release and checks one. Used by the release workflow and by hand;
//! not part of the program.
//!
//! The private key is read from the environment variable
//! `RELEASE_SIGNING_KEY`, never from the command line.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use aws_lc_rs::digest::{SHA256, digest};
use update::{Error, File, Folder, MANIFEST, Manifest, Platform, PublicKey};
use update::{Running, SIGNATURE, SigningKey, Version, check};

const USAGE: &str = "usage: release-tool public-key
       release-tool manifest DIR VERSION RELEASED PLATFORM:ASSET:NAME...
       release-tool sign FILE
       release-tool verify DIR KEYFILE";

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
            sha256.copy_from_slice(digest(&SHA256, &bytes).as_ref());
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

/// `SHA256SUMS` must be signed and name every file in the folder with its
/// hash, the signatures aside.
fn sums(dir: &Path, key: PublicKey) -> Result<(), String> {
    let read = |name: &str| std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"));
    let list = read("SHA256SUMS")?;
    if !key.verifies(&list, &read("SHA256SUMS.sig")?) {
        return Err(format!("SHA256SUMS: {}", Error::Signature));
    }
    let list = String::from_utf8(list).map_err(|_| "SHA256SUMS is not text")?;
    let mut listed = BTreeSet::new();
    for line in list.lines() {
        let (hash, name) = line
            .split_once("  ")
            .ok_or("SHA256SUMS: not a line of it")?;
        // Only files in this folder.
        if Path::new(name).file_name() != Some(name.as_ref()) {
            return Err(format!("SHA256SUMS: not a plain file name: {name}"));
        }
        if hex_sha256(&read(name)?) != hash {
            return Err(format!("{name}: not the file in SHA256SUMS"));
        }
        listed.insert(name.to_owned());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let name = name.to_string_lossy();
        let aside = ["SHA256SUMS", "SHA256SUMS.sig", SIGNATURE].contains(&&*name);
        if !aside && !listed.contains(&*name) {
            return Err(format!("{name}: not in SHA256SUMS"));
        }
    }
    if !listed.contains(MANIFEST) {
        return Err(format!("SHA256SUMS does not name {MANIFEST}"));
    }
    println!("SHA256SUMS: signature and {} files verified", listed.len());
    Ok(())
}

fn hex_sha256(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every platform in the manifest, read the way the program does it.
fn verify(dir: &str, key: PublicKey) -> Result<(), String> {
    sums(Path::new(dir), key)?;
    let folder = Folder(dir.into());
    let mut found = 0;
    for platform in [Platform::LinuxX86_64, Platform::WindowsX86_64] {
        let running = Running {
            version: Version(0, 0, 0),
            platform,
            highest_seen: None,
        };
        match check(&folder, key, running) {
            Ok(offer) => {
                let update = offer.download(&folder).map_err(|e| e.to_string())?;
                println!("{}: version {} verified", platform.name(), update.version);
                found += 1;
            }
            Err(Error::Unsupported) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    if found == 0 {
        return Err(format!("no files in {MANIFEST} or {SIGNATURE}"));
    }
    Ok(())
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
        ["verify", dir, keyfile] => {
            let text = std::fs::read_to_string(keyfile).map_err(|e| e.to_string())?;
            let key = PublicKey::from_file(&text).ok_or("no key in that file")?;
            verify(dir, key)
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
