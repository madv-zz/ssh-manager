//! The encrypted file: AES-256-GCM, with the content key wrapped under a key
//! from the master password (PBKDF2-HMAC-SHA-256).

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::{hkdf, pbkdf2, rand};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::format::{
    self, DEFAULT_ITERATIONS, KEY, PASSWORD, PASSWORD_AND_FILE, Problem, RECOVERY, SALT, Slot,
    WRAPPED,
};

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
    /// The vault also wants its key file.
    KeyFileNeeded,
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
            Self::KeyFileNeeded => f.write_str("this vault needs its key file"),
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

/// Content for a new key file.
pub fn new_key_file() -> Result<Zeroizing<[u8; 64]>, Error> {
    let random = rand::generate(&rand::SystemRandom::new()).map_err(|_| Error::Crypto)?;
    Ok(Zeroizing::new(random.expose()))
}

/// Whether the vault at `path` asks for a key file, read without opening it.
pub fn wants_key_file(path: &Path) -> bool {
    let Ok(bytes) = read(path).or_else(|_| read(&beside(path, ".new"))) else {
        return false;
    };
    format::parse(&bytes).is_ok_and(|file| file.slots.iter().any(|s| s.kind == PASSWORD_AND_FILE))
}

/// An open vault. It keeps keys, not the password.
pub struct Vault {
    path: PathBuf,
    key: Key,
    slots: Vec<Slot>,
    /// The wrapping key of each slot, in the same order.
    slot_keys: Vec<Key>,
    file: KeyFile,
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

/// The content of the key file, kept to check the password again.
type KeyFile = Option<Zeroizing<Vec<u8>>>;

fn kept(key_file: Option<&[u8]>) -> KeyFile {
    key_file.map(|file| Zeroizing::new(file.to_vec()))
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
        let (slot, slot_key) = password_slot(&password, None, &key)?;
        let vault = Self {
            path: path.to_owned(),
            key,
            slots: vec![slot],
            slot_keys: vec![slot_key],
            file: None,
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
        Self::open_with(path, password, None)
    }

    /// Open with the content of the key file too. `password` may also be the
    /// recovery code, which needs no key file.
    pub fn open_with(
        path: &Path,
        password: &str,
        key_file: Option<&[u8]>,
    ) -> Result<(Self, Zeroizing<Vec<u8>>), Error> {
        crate::require_fips().map_err(|_| Error::Crypto)?;
        let password = normalised(password);
        let lock = lock(path)?;
        let mut recovered = false;
        let opened = match read(path).and_then(|bytes| unseal(&bytes, &password, key_file)) {
            Ok(opened) => opened,
            Err(error) if broken(&error) => {
                let new = beside(path, ".new");
                let Ok(opened) = read(&new).and_then(|bytes| unseal(&bytes, &password, key_file))
                else {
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
        // A key file that no way of opening asks for is not kept: a later
        // change must not start to require it.
        let asks = |slot: &Slot| slot.kind == PASSWORD_AND_FILE;
        let file = kept(key_file.filter(|_| opened.slots.iter().any(asks)));
        let vault = Self {
            path: path.to_owned(),
            key: opened.key,
            slots: opened.slots,
            slot_keys: opened.slot_keys,
            file,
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

    /// Close the vault over content that could not be saved: it is kept
    /// sealed, and can be written later without any password or key.
    pub fn into_unsaved(self, content: &[u8]) -> Result<Unsaved, Error> {
        let bytes = seal(&self.key, &self.slots, &self.slot_keys, content)?;
        Ok(Unsaved {
            path: self.path,
            bytes,
            _lock: self._lock,
        })
    }

    /// Whether opening needs a key file besides the password.
    /// Copy the vault, still encrypted, to a file that does not exist yet.
    pub fn backup(&self, to: &Path) -> Result<(), Error> {
        write_new(to, &read(&self.path)?)?;
        Ok(())
    }

    pub fn uses_key_file(&self) -> bool {
        self.slots.iter().any(|slot| slot.kind == PASSWORD_AND_FILE)
    }

    pub fn has_recovery_code(&self) -> bool {
        self.slots.iter().any(|slot| slot.kind == RECOVERY)
    }

    /// Set the master password, with or without a key file. `current` is the
    /// password in use now, or the recovery code.
    ///
    /// Every way of opening is made anew, so that nothing learnt from an old
    /// copy opens a later version. A vault with a recovery code therefore gets
    /// a new one, which is returned once.
    pub fn change_password(
        &mut self,
        current: &str,
        password: &str,
        key_file: Option<&[u8]>,
        content: &[u8],
    ) -> Result<Option<Zeroizing<String>>, Error> {
        if !self.opens(&normalised(current), |_| true) {
            return Err(Error::WrongPassword);
        }
        self.all_known()?;
        let password = normalised(password);
        check_length(&password)?;
        let code = self.has_recovery_code().then(recovery_code).transpose()?;
        self.rotate(
            content,
            &password,
            key_file,
            code.as_ref().map(|code| code.as_str()),
        )?;
        self.file = kept(key_file);
        Ok(code)
    }

    /// Make a new recovery code, replacing any earlier one. It is returned
    /// once and not kept. It takes the master password: an old copy knows the
    /// key behind it, which is replaced as well.
    pub fn new_recovery_code(
        &mut self,
        password: &str,
        content: &[u8],
    ) -> Result<Zeroizing<String>, Error> {
        let password = normalised(password);
        if !self.opens(&password, |kind| kind != RECOVERY) {
            return Err(Error::WrongPassword);
        }
        self.all_known()?;
        let code = recovery_code()?;
        let file = self.file.clone();
        let file = file.as_ref().map(|file| file.as_slice());
        self.rotate(content, &password, file, Some(&code))?;
        Ok(code)
    }

    /// Refused for a way of opening that only a newer version can make anew.
    fn all_known(&self) -> Result<(), Error> {
        let known = |kind| matches!(kind, PASSWORD | PASSWORD_AND_FILE | RECOVERY);
        if self.slots.iter().all(|slot| known(slot.kind)) {
            Ok(())
        } else {
            Err(Error::Format(Problem::Newer))
        }
    }

    /// Whether `secret` opens one of the slots of a kind that counts.
    fn opens(&self, secret: &str, counts: impl Fn(u8) -> bool) -> bool {
        let code = plain_code(secret);
        let file = self.file.as_ref().map(|file| file.as_slice());
        self.slots
            .iter()
            .filter(|slot| counts(slot.kind))
            .any(|slot| open_slot(slot, secret, code.as_ref(), file).is_some())
    }

    /// Write with a new content key and a new slot for each way of opening:
    /// none of the earlier slot keys is used again.
    fn rotate(
        &mut self,
        content: &[u8],
        password: &str,
        key_file: Option<&[u8]>,
        code: Option<&str>,
    ) -> Result<(), Error> {
        let key = random_key()?;
        let (slot, slot_key) = password_slot(password, key_file, &key)?;
        let (mut slots, mut slot_keys) = (vec![slot], vec![slot_key]);
        if let Some(code) = code {
            let plain = plain_code(code).ok_or(Error::Crypto)?;
            let (slot, slot_key) = secret_slot(RECOVERY, &plain, None, &key)?;
            slots.push(slot);
            slot_keys.push(slot_key);
        }
        replace(&self.path, &seal(&key, &slots, &slot_keys, content)?)?;
        (self.key, self.slots, self.slot_keys) = (key, slots, slot_keys);
        Ok(())
    }
}

/// A sealed version that still has to reach the disk. The vault stays locked
/// against other programs as long as this lives.
pub struct Unsaved {
    path: PathBuf,
    bytes: Vec<u8>,
    _lock: File,
}

impl Unsaved {
    pub fn write(&self) -> Result<(), Error> {
        replace(&self.path, &self.bytes)?;
        Ok(())
    }
}

/// Put a backup in place of the vault at `path`, after it opened with this
/// password. The vault that was there is kept beside it.
pub fn restore(
    path: &Path,
    from: &Path,
    password: &str,
    key_file: Option<&[u8]>,
) -> Result<(), Error> {
    crate::require_fips().map_err(|_| Error::Crypto)?;
    let _lock = lock(path)?;
    let bytes = read(from)?;
    drop(unseal(&bytes, &normalised(password), key_file)?);
    // After an interrupted save the copy beside it may be the only good one.
    for version in [path.to_owned(), beside(path, ".new")] {
        if !version.try_exists()? {
            continue;
        }
        let old = read(&version)?;
        let mut number = 0;
        loop {
            let kept = beside(path, &format!(".replaced{number}"));
            match write_new(&kept, &old) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
                result => break result?,
            }
        }
    }
    replace(path, &bytes)?;
    Ok(())
}

/// Write a file that only the user can read, and see it on the disk.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = private().create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    sync_directory(path);
    Ok(())
}

/// 160 random bits, as 32 characters that cannot be mistaken for each other.
const CODE_CHARACTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn recovery_code() -> Result<Zeroizing<String>, Error> {
    let random: [u8; 32] = rand::generate(&rand::SystemRandom::new())
        .map_err(|_| Error::Crypto)?
        .expose();
    let mut code = Zeroizing::new(String::with_capacity(39));
    for (index, byte) in random.iter().enumerate() {
        if index > 0 && index % 4 == 0 {
            code.push('-');
        }
        code.push(char::from(CODE_CHARACTERS[usize::from(byte % 32)]));
    }
    Ok(code)
}

/// The code without dashes and spaces, with the usual misreadings repaired;
/// `None` when this is not a recovery code.
fn plain_code(typed: &str) -> Option<Zeroizing<String>> {
    let plain: Zeroizing<String> = Zeroizing::new(
        typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            })
            .collect(),
    );
    (plain.len() == 32 && plain.bytes().all(|b| CODE_CHARACTERS.contains(&b))).then_some(plain)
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

/// The content key, if this password, code or key file opens the slot.
fn open_slot(
    slot: &Slot,
    password: &str,
    code: Option<&Zeroizing<String>>,
    key_file: Option<&[u8]>,
) -> Option<Key> {
    let (iterations, salt) = slot.password()?;
    let secret = match slot.kind {
        RECOVERY => code?.as_str(),
        _ => password,
    };
    let mut wrapping = derive(secret, &salt, iterations);
    if slot.kind == PASSWORD_AND_FILE {
        wrapping = with_file(&wrapping, &salt, key_file?)?;
    }
    unwrap_with(&wrapping, slot)
}

fn unseal(bytes: &[u8], password: &str, key_file: Option<&[u8]>) -> Result<Opened, Error> {
    let file = format::parse(bytes).map_err(Error::Format)?;
    let code = plain_code(password);
    let key = file
        .slots
        .iter()
        .find_map(|slot| open_slot(slot, password, code.as_ref(), key_file))
        .ok_or_else(|| {
            let has = |kind| file.slots.iter().any(|slot| slot.kind == kind);
            // A way of opening that this version does not know.
            if file.slots.iter().all(|slot| slot.password().is_none()) {
                Error::Format(Problem::Newer)
            } else if has(PASSWORD_AND_FILE) && !has(PASSWORD) && key_file.is_none() {
                Error::KeyFileNeeded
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

fn password_slot(
    password: &str,
    key_file: Option<&[u8]>,
    content_key: &Key,
) -> Result<(Slot, Key), Error> {
    let kind = if key_file.is_some() {
        PASSWORD_AND_FILE
    } else {
        PASSWORD
    };
    secret_slot(kind, password, key_file, content_key)
}

fn secret_slot(
    kind: u8,
    secret: &str,
    key_file: Option<&[u8]>,
    content_key: &Key,
) -> Result<(Slot, Key), Error> {
    let salt: [u8; SALT] = rand::generate(&rand::SystemRandom::new())
        .map_err(|_| Error::Crypto)?
        .expose();
    let mut wrapping = derive(secret, &salt, DEFAULT_ITERATIONS);
    if let Some(file) = key_file {
        wrapping = with_file(&wrapping, &salt, file).ok_or(Error::Crypto)?;
    }
    let parameters = Slot::password_parameters(DEFAULT_ITERATIONS, &salt);
    let slot = wrap(&wrapping, content_key, kind, 1, &parameters)?;
    Ok((slot, wrapping))
}

/// Both the password and the file are needed for this key.
fn with_file(from_password: &Key, salt: &[u8], file: &[u8]) -> Option<Key> {
    let mut input = Zeroizing::new(from_password.to_vec());
    input.extend_from_slice(file);
    let mut key = Key::default();
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(&input)
        .expand(&[b"ssh-manager password and key file"], hkdf::HKDF_SHA256)
        .ok()?
        .fill(key.as_mut())
        .ok()?;
    Some(key)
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
    // A process being started, by this program too, holds a copy of an open
    // lock until it runs its own program; so a lock just released can look
    // taken for a moment.
    let mut tried = file.try_lock();
    for _ in 0..10 {
        if !matches!(tried, Err(TryLockError::WouldBlock)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        tried = file.try_lock();
    }
    match tried {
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

        // What this version cannot make anew, it does not leave behind with
        // its old key, and does not drop either.
        let (mut vault, content) = Vault::open(&path, &first).expect("open");
        let refused = vault.change_password(&first, &second, None, &content);
        assert!(matches!(refused, Err(Error::Format(Problem::Newer))));
        vault.slots.truncate(1);
        vault.slot_keys.truncate(1);

        let old_key = vault.key.clone();
        let old_slot_key = vault.slot_keys[0].clone();
        vault
            .change_password(&first, &second, None, &content)
            .expect("change");
        drop(vault);

        let (vault, content) = Vault::open(&path, &second).expect("open");
        assert_eq!(content.as_slice(), b"content");
        assert_ne!(*vault.key, *old_key, "an old copy gives away nothing new");
        assert_ne!(*vault.slot_keys[0], *old_slot_key);
        assert!(unwrap_with(&old_slot_key, &vault.slots[0]).is_none());
        drop(vault);
        let _ = fs::remove_dir_all(&dir);
    }
}
