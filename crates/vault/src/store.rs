//! The encrypted file: AES-256-GCM, with the content key wrapped under a key
//! from the master password (PBKDF2-HMAC-SHA-256).

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::{pbkdf2, rand};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::format::{self, DEFAULT_ITERATIONS, KEY, PASSWORD, Problem, SALT, Slot, WRAPPED};

/// Shortest master password, in characters.
pub const MIN_PASSWORD: usize = 15;
/// Far more than hosts, keys and settings need.
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// No message holds anything from inside a vault.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Format(Problem),
    /// Also when the part that belongs to the password was changed.
    WrongPassword,
    /// The content does not match its check value.
    Damaged,
    PasswordTooShort,
    /// Another instance of the program has this vault open.
    InUse,
    AlreadyExists,
    Crypto,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot use the vault file: {error}"),
            Self::Format(Problem::NotAVault) => f.write_str("this is not a vault file"),
            Self::Format(Problem::Newer) => f.write_str("the vault is from a newer version"),
            Self::Format(Problem::Damaged) | Self::Damaged => f.write_str("the vault is damaged"),
            Self::WrongPassword => f.write_str("wrong password"),
            Self::PasswordTooShort => {
                write!(f, "use at least {MIN_PASSWORD} characters")
            }
            Self::InUse => f.write_str("the vault is open in another window"),
            Self::AlreadyExists => f.write_str("there is a vault already"),
            Self::Crypto => f.write_str("the cryptographic module failed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Key = Zeroizing<[u8; KEY]>;

/// An open vault. It keeps keys, not the password.
pub struct Vault {
    path: PathBuf,
    key: Key,
    slots: Vec<Slot>,
    /// The wrapping key of each slot, in the same order.
    slot_keys: Vec<Key>,
    recovered: bool,
    /// Held as long as the vault is open.
    _lock: File,
}

struct Opened {
    key: Key,
    slots: Vec<Slot>,
    slot_keys: Vec<Key>,
    content: Zeroizing<Vec<u8>>,
}

impl Vault {
    /// Make a new, empty vault. An existing file is never replaced.
    pub fn create(path: &Path, password: &str) -> Result<Self, Error> {
        crate::require_fips().map_err(|_| Error::Crypto)?;
        let password = normalised(password);
        check_length(&password)?;
        let lock = lock(path)?;
        if path.try_exists()? || beside(path, ".new").try_exists()? {
            return Err(Error::AlreadyExists);
        }
        let key = random_key()?;
        let (slot, slot_key) = password_slot(&password, &key)?;
        let vault = Self {
            path: path.to_owned(),
            key,
            slots: vec![slot],
            slot_keys: vec![slot_key],
            recovered: false,
            _lock: lock,
        };
        vault.save(&[])?;
        Ok(vault)
    }

    /// Open a vault and return what is in it. If saving was interrupted and
    /// the file is missing or broken, the copy written beside it is put in its
    /// place; see [`Vault::recovered`].
    pub fn open(path: &Path, password: &str) -> Result<(Self, Zeroizing<Vec<u8>>), Error> {
        crate::require_fips().map_err(|_| Error::Crypto)?;
        let password = normalised(password);
        let lock = lock(path)?;
        let mut recovered = false;
        let opened = match read(path).and_then(|bytes| unseal(&bytes, &password)) {
            Ok(opened) => opened,
            Err(error) if broken(&error) => {
                let new = beside(path, ".new");
                let Ok(opened) = read(&new).and_then(|bytes| unseal(&bytes, &password)) else {
                    return Err(error);
                };
                // Make it the vault before anything can remove it.
                if path.try_exists()? {
                    fs::rename(path, beside(path, ".damaged"))?;
                }
                fs::rename(&new, path)?;
                sync_directory(path);
                recovered = true;
                opened
            }
            Err(error) => return Err(error),
        };
        let vault = Self {
            path: path.to_owned(),
            key: opened.key,
            slots: opened.slots,
            slot_keys: opened.slot_keys,
            recovered,
            _lock: lock,
        };
        Ok((vault, opened.content))
    }

    /// The content came from an interrupted save; it may be another version
    /// than the user expects.
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    /// Replace the content. An interrupted save leaves the old or the new
    /// content, never a mix.
    pub fn save(&self, content: &[u8]) -> Result<(), Error> {
        let bytes = seal(&self.key, &self.slots, &self.slot_keys, content)?;
        replace(&self.path, &bytes)?;
        Ok(())
    }

    /// Set another master password. The content key is replaced too, so that
    /// an old copy and the old password do not open later versions.
    pub fn change_password(&mut self, password: &str, content: &[u8]) -> Result<(), Error> {
        let password = normalised(password);
        check_length(&password)?;
        let key = random_key()?;
        let mut slots = Vec::with_capacity(self.slots.len());
        let mut slot_keys = Vec::with_capacity(self.slots.len());
        for (slot, slot_key) in self.slots.iter().zip(&self.slot_keys) {
            let (slot, slot_key) = if slot.kind == PASSWORD {
                password_slot(&password, &key)?
            } else {
                let again = wrap(slot_key, &key, slot.kind, slot.version, &slot.parameters)?;
                (again, slot_key.clone())
            };
            slots.push(slot);
            slot_keys.push(slot_key);
        }
        replace(&self.path, &seal(&key, &slots, &slot_keys, content)?)?;
        (self.key, self.slots, self.slot_keys) = (key, slots, slot_keys);
        Ok(())
    }
}

/// The same password typed on another system must give the same bytes.
fn normalised(password: &str) -> Zeroizing<String> {
    Zeroizing::new(password.nfc().collect())
}

/// Errors after which a copy beside the file is worth a try.
fn broken(error: &Error) -> bool {
    match error {
        Error::Io(error) => error.kind() == io::ErrorKind::NotFound,
        Error::Format(problem) => *problem != Problem::Newer,
        Error::Damaged => true,
        _ => false,
    }
}

fn seal(key: &Key, slots: &[Slot], slot_keys: &[Key], content: &[u8]) -> Result<Vec<u8>, Error> {
    let header = format::header(slots);
    let length = slot_keys.len() * KEY + content.len() + format::TAG;
    let mut sealed = Zeroizing::new(Vec::with_capacity(length));
    for slot_key in slot_keys {
        sealed.extend_from_slice(slot_key.as_ref());
    }
    sealed.extend_from_slice(content);
    let nonce = cipher(key)?
        .seal_in_place_append_tag(Aad::from(header.as_slice()), &mut *sealed)
        .map_err(|_| Error::Crypto)?;
    let mut bytes = header;
    bytes.extend_from_slice(nonce.as_ref());
    bytes.extend_from_slice(&sealed);
    Ok(bytes)
}

fn unseal(bytes: &[u8], password: &str) -> Result<Opened, Error> {
    let file = format::parse(bytes).map_err(Error::Format)?;
    let key = file
        .slots
        .iter()
        .find_map(|slot| unwrap_password(password, slot))
        .ok_or_else(|| {
            // A way of opening that this version does not know.
            if file.slots.iter().all(|slot| slot.password().is_none()) {
                Error::Format(Problem::Newer)
            } else {
                Error::WrongPassword
            }
        })?;
    let mut plain = Zeroizing::new(file.sealed.to_vec());
    let length = cipher(&key)?
        .open_in_place(Nonce::from(&file.nonce), Aad::from(file.header), &mut plain)
        .map_err(|_| Error::Damaged)?
        .len();
    let keys = file.slots.len() * KEY;
    let content = plain.get(keys..length).ok_or(Error::Damaged)?;
    let slot_keys = plain[..keys]
        .as_chunks::<KEY>()
        .0
        .iter()
        .map(|chunk| Zeroizing::new(*chunk))
        .collect();
    Ok(Opened {
        key,
        slot_keys,
        content: Zeroizing::new(content.to_vec()),
        slots: file.slots,
    })
}

fn check_length(password: &str) -> Result<(), Error> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Error::PasswordTooShort);
    }
    Ok(())
}

fn cipher(key: &Key) -> Result<RandomizedNonceKey, Error> {
    RandomizedNonceKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| Error::Crypto)
}

fn derive(password: &str, salt: &[u8; SALT], iterations: u32) -> Key {
    let mut key = Key::default();
    let iterations = NonZeroU32::new(iterations).unwrap_or(NonZeroU32::MIN);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        salt,
        password.as_bytes(),
        key.as_mut(),
    );
    key
}

fn random_key() -> Result<Key, Error> {
    let mut key = Key::default();
    rand::fill(key.as_mut()).map_err(|_| Error::Crypto)?;
    Ok(key)
}

/// Put the content key under a wrapping key.
fn wrap(
    wrapping: &Key,
    content_key: &Key,
    kind: u8,
    version: u8,
    parameters: &[u8],
) -> Result<Slot, Error> {
    let mut wrapped = Zeroizing::new(Vec::with_capacity(WRAPPED));
    wrapped.extend_from_slice(content_key.as_ref());
    let bound = Slot::bound(kind, version, parameters);
    let nonce = cipher(wrapping)?
        .seal_in_place_append_tag(Aad::from(bound.as_slice()), &mut *wrapped)
        .map_err(|_| Error::Crypto)?;
    Ok(Slot {
        kind,
        version,
        parameters: parameters.to_vec(),
        nonce: *nonce.as_ref(),
        wrapped: <[u8; WRAPPED]>::try_from(wrapped.as_slice()).map_err(|_| Error::Crypto)?,
    })
}

fn password_slot(password: &str, content_key: &Key) -> Result<(Slot, Key), Error> {
    let salt: [u8; SALT] = rand::generate(&rand::SystemRandom::new())
        .map_err(|_| Error::Crypto)?
        .expose();
    let wrapping = derive(password, &salt, DEFAULT_ITERATIONS);
    let parameters = Slot::password_parameters(DEFAULT_ITERATIONS, &salt);
    let slot = wrap(&wrapping, content_key, PASSWORD, 1, &parameters)?;
    Ok((slot, wrapping))
}

fn unwrap_password(password: &str, slot: &Slot) -> Option<Key> {
    let (iterations, salt) = slot.password()?;
    unwrap_with(&derive(password, &salt, iterations), slot)
}

fn unwrap_with(wrapping: &Key, slot: &Slot) -> Option<Key> {
    let bound = Slot::bound(slot.kind, slot.version, &slot.parameters);
    let mut wrapped = Zeroizing::new(slot.wrapped.to_vec());
    let plain = cipher(wrapping)
        .ok()?
        .open_in_place(
            Nonce::from(&slot.nonce),
            Aad::from(bound.as_slice()),
            &mut wrapped,
        )
        .ok()?;
    let mut key = Key::default();
    (plain.len() == KEY).then(|| {
        key.copy_from_slice(plain);
        key
    })
}

/// `path` with something added to the file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// New files are readable by their owner only.
fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

fn lock(path: &Path) -> Result<File, Error> {
    let file = private()
        .create(true)
        .truncate(false)
        .open(beside(path, ".lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::InUse),
        // Some file systems cannot lock; the vault must still open there.
        Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => Ok(file),
        Err(TryLockError::Error(error)) => Err(Error::Io(error)),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error::Format(Problem::Damaged));
    }
    Ok(bytes)
}

/// Write beside the file, make sure it is on the disk, then rename over it.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = beside(path, ".new");
    match fs::remove_file(&new) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = private().create_new(true).open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, path)?;
    sync_directory(path);
    Ok(())
}

/// The rename itself has to reach the disk too. The new file is in place
/// already, so a file system that cannot do this is not a failed save.
fn sync_directory(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A password made for this run, so that none is written in the source.
    fn password() -> String {
        let random = rand::generate::<[u8; 16]>(&rand::SystemRandom::new());
        random
            .expect("random")
            .expose()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// A later version adds another way in; this one must keep it working.
    #[test]
    fn a_new_password_means_a_new_key_and_keeps_other_slots() {
        let dir = std::env::temp_dir().join(format!("vault-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("vault");

        let (first, second) = (password(), password());
        let mut vault = Vault::create(&path, &first).expect("create");
        let other_key = random_key().expect("key");
        let other = wrap(&other_key, &vault.key, 9, 1, b"its own parameters").expect("wrap");
        vault.slots.push(other);
        vault.slot_keys.push(other_key.clone());
        vault.save(b"content").expect("save");
        drop(vault);

        let (mut vault, content) = Vault::open(&path, &first).expect("open");
        let old_key = vault.key.clone();
        vault.change_password(&second, &content).expect("change");
        drop(vault);

        let (vault, content) = Vault::open(&path, &second).expect("open");
        assert_eq!(content.as_slice(), b"content");
        assert_ne!(*vault.key, *old_key, "an old copy gives away nothing new");
        assert_eq!(vault.slots.len(), 2);
        let through_other = unwrap_with(&other_key, &vault.slots[1]).expect("still opens");
        assert_eq!(*through_other, *vault.key);
        drop(vault);
        let _ = fs::remove_dir_all(&dir);
    }
}
