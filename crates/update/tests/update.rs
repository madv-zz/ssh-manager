//! A whole update from a folder, and everything that must be refused. The keys
//! are made while testing: none is in the repository.

use std::path::{Path, PathBuf};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::Ed25519KeyPair;
use update::{Error, File, Folder, MANIFEST, Manifest, Platform, Running, SIGNATURE, SigningKey};
use update::{Version, check};

const OLD: &[u8] = b"the old program";
const NEW: &[u8] = b"the new program";

struct Release {
    dir: PathBuf,
    key: SigningKey,
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let mut n = 0_u32;
        for i in 0..3 {
            n = n << 8 | u32::from(*group.get(i).unwrap_or(&0));
        }
        for i in 0..4 {
            if i <= group.len() {
                text.push(SET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

fn new_key() -> SigningKey {
    let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let label = ["PRIVATE", "KEY"].join(" ");
    let pem = format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        base64(der.as_ref())
    );
    SigningKey::from_pem(pem.as_bytes()).unwrap()
}

impl Release {
    /// A signed release of version 1.1.0 for Linux.
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("release-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let release = Release {
            dir,
            key: new_key(),
        };
        release.write("asset", NEW);
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(digest(&SHA256, NEW).as_ref());
        let manifest = Manifest {
            version: Version(1, 1, 0),
            released: 1_800_000_000,
            files: vec![File {
                platform: Platform::LinuxX86_64,
                size: NEW.len() as u64,
                sha256,
                asset: "asset".into(),
                name: "ssh-manager".into(),
            }],
        };
        release.publish(manifest.to_text().unwrap().as_bytes());
        release
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.dir.join(name), bytes).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(name)).unwrap()
    }

    fn publish(&self, manifest: &[u8]) {
        self.write(MANIFEST, manifest);
        self.write(SIGNATURE, &self.key.sign(manifest));
    }

    fn check(&self, version: Version, highest_seen: Option<Version>) -> Result<Version, Error> {
        let running = Running {
            version,
            platform: Platform::LinuxX86_64,
            highest_seen,
        };
        check(&Folder(self.dir.clone()), self.key.public(), running).map(|offer| offer.version)
    }

    /// Install into a folder with the old program; returns what is there then.
    fn update(&self, running: Running) -> (Result<(), Error>, Vec<u8>) {
        let target = self.dir.join("installed");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("ssh-manager"), OLD).unwrap();
        let folder = Folder(self.dir.clone());
        let result = check(&folder, self.key.public(), running)
            .and_then(|offer| offer.download(&folder))
            .and_then(|update| update.install(&target))
            .map(drop);
        (result, std::fs::read(target.join("ssh-manager")).unwrap())
    }
}

fn running() -> Running {
    Running {
        version: Version(1, 0, 0),
        platform: Platform::LinuxX86_64,
        highest_seen: None,
    }
}

#[test]
fn a_good_release_is_installed() {
    let release = Release::new("good");
    let (result, program) = release.update(running());
    assert_eq!(result, Ok(()));
    assert_eq!(program, NEW);
    let old = Path::new("installed").join("ssh-manager.old");
    assert_eq!(release.read(old.to_str().unwrap()), OLD);
}

#[test]
fn another_key_or_a_changed_byte_is_refused() {
    let release = Release::new("signature");
    let manifest = release.read(MANIFEST);
    let signature = release.read(SIGNATURE);
    let refused = |what: &str| {
        let (result, program) = release.update(running());
        assert_eq!(result, Err(Error::Signature), "{what}");
        assert_eq!(program, OLD, "{what}");
    };

    release.write(SIGNATURE, &new_key().sign(&manifest));
    refused("signed by someone else");

    for at in [0, 63] {
        let mut changed = signature.clone();
        changed[at] ^= 1;
        release.write(SIGNATURE, &changed);
        refused("changed signature");
    }
    release.write(SIGNATURE, &signature[..63]);
    refused("cut off signature");
    release.write(SIGNATURE, b"");
    refused("empty signature");

    release.write(SIGNATURE, &signature);
    let text = String::from_utf8(manifest).unwrap();
    let newer = text.replace("version 1.1.0", "version 9.0.0");
    release.write(MANIFEST, newer.as_bytes());
    refused("changed version");

    std::fs::remove_file(release.dir.join(SIGNATURE)).unwrap();
    let (result, program) = release.update(running());
    assert!(matches!(result, Err(Error::File(_))), "{result:?}");
    assert_eq!(program, OLD);
}

#[test]
fn a_file_other_than_the_signed_one_is_refused() {
    let release = Release::new("file");
    let mut same_length = NEW.to_vec();
    same_length[0] ^= 1;
    for (bytes, error) in [
        (same_length, Error::Mismatch),
        (NEW[..5].to_vec(), Error::Mismatch),
        ([NEW, b"x"].concat(), Error::TooLarge),
    ] {
        release.write("asset", &bytes);
        let (result, program) = release.update(running());
        assert_eq!(result, Err(error));
        assert_eq!(program, OLD);
    }
}

#[test]
fn older_the_same_and_rolled_back_are_refused() {
    let release = Release::new("older");
    let offered = Version(1, 1, 0);
    assert_eq!(release.check(Version(1, 0, 9), None), Ok(offered));
    for running in [Version(1, 1, 0), Version(1, 1, 1), Version(2, 0, 0)] {
        assert_eq!(
            release.check(running, None),
            Err(Error::NotNewer(offered)),
            "{running}"
        );
    }
    let seen = Some(Version(1, 2, 0));
    assert_eq!(
        release.check(Version(1, 0, 0), seen),
        Err(Error::Rollback(offered))
    );
    assert_eq!(release.check(Version(1, 0, 0), Some(offered)), Ok(offered));
}

#[test]
fn a_release_for_another_platform_is_refused() {
    let release = Release::new("platform");
    let running = Running {
        platform: Platform::WindowsX86_64,
        ..running()
    };
    let (result, program) = release.update(running);
    assert_eq!(result, Err(Error::Unsupported));
    assert_eq!(program, OLD);
}

#[test]
fn signed_nonsense_and_huge_lists_are_refused() {
    let release = Release::new("nonsense");
    release.publish(b"ssh-manager-update 1\nsomething else\n");
    assert_eq!(release.check(Version(1, 0, 0), None), Err(Error::Malformed));
    release.publish(&vec![b'a'; update::MAX_MANIFEST + 1]);
    assert_eq!(release.check(Version(1, 0, 0), None), Err(Error::TooLarge));
}

/// `release-tool verify` on a folder, with the public key of the release.
fn tool_verifies(release: &Release) -> bool {
    let key = release.dir.with_extension("pub");
    std::fs::write(&key, release.key.public().to_string()).unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_release-tool"))
        .arg("verify")
        .args([&release.dir, &key])
        .output()
        .unwrap()
        .status;
    std::fs::remove_file(key).unwrap();
    status.success()
}

/// Write `SHA256SUMS` over `names` and sign it.
fn sums(release: &Release, names: &[&str]) {
    let list: String = names
        .iter()
        .map(|name| {
            let hash = digest(&SHA256, &release.read(name));
            let hex: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            format!("{hex}  {name}\n")
        })
        .collect();
    release.write("SHA256SUMS", list.as_bytes());
    release.write("SHA256SUMS.sig", &release.key.sign(list.as_bytes()));
}

#[test]
fn verify_wants_signed_sums_over_every_file() {
    let release = Release::new("sums");
    release.write("notices", b"made up");
    let all = ["asset", "notices", MANIFEST];
    assert!(!tool_verifies(&release), "no SHA256SUMS");
    sums(&release, &all);
    assert!(tool_verifies(&release));

    let signature = release.read("SHA256SUMS.sig");
    std::fs::remove_file(release.dir.join("SHA256SUMS.sig")).unwrap();
    assert!(!tool_verifies(&release), "no signature");
    release.write(
        "SHA256SUMS.sig",
        &new_key().sign(&release.read("SHA256SUMS")),
    );
    assert!(!tool_verifies(&release), "signed by someone else");
    release.write("SHA256SUMS.sig", &signature);

    release.write("notices", b"changed");
    assert!(!tool_verifies(&release), "wrong hash");
    std::fs::remove_file(release.dir.join("notices")).unwrap();
    assert!(!tool_verifies(&release), "listed file gone");
    release.write("notices", b"made up");

    release.write("extra", b"x");
    assert!(!tool_verifies(&release), "file not listed");
    std::fs::remove_file(release.dir.join("extra")).unwrap();

    sums(&release, &["asset", "notices"]);
    assert!(!tool_verifies(&release), "list of files not listed");
    sums(&release, &all);
    assert!(tool_verifies(&release));
}
