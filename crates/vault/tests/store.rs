use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

use aws_lc_rs::rand;

use vault::format::{self, Problem};
use vault::{Error, Vault};

const SECRET: &[u8] = b"a-secret-that-must-not-be-seen";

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

static PASSWORD: LazyLock<String> = LazyLock::new(password);

/// A fresh directory that is removed again.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("vault-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("dir");
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("vault")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn made(dir: &Dir) {
    let vault = Vault::create(&dir.file(), &PASSWORD).expect("create");
    vault.save(SECRET).expect("save");
}

fn open(dir: &Dir, password: &str) -> Result<Vec<u8>, Error> {
    Vault::open(&dir.file(), password).map(|(_, content)| content.to_vec())
}

/// 1G.1 and 1G.2
#[test]
fn opens_with_the_password_and_only_with_it() {
    let dir = Dir::new("password");
    made(&dir);
    assert_eq!(open(&dir, &PASSWORD).expect("open"), SECRET);
    assert!(matches!(open(&dir, &password()), Err(Error::WrongPassword)));
    assert!(matches!(
        open(&dir, &password()[..0]),
        Err(Error::WrongPassword)
    ));
    assert!(matches!(
        Vault::create(&dir.file(), &PASSWORD),
        Err(Error::AlreadyExists)
    ));
    let other = Dir::new("short");
    assert!(matches!(
        Vault::create(&other.file(), &password()[..14]),
        Err(Error::PasswordTooShort)
    ));
    assert!(!other.file().exists());
}

#[test]
fn every_save_looks_different_and_the_password_can_change() {
    let dir = Dir::new("change");
    let mut vault = Vault::create(&dir.file(), &PASSWORD).expect("create");
    vault.save(SECRET).expect("save");
    let first = fs::read(dir.file()).expect("read");
    vault.save(SECRET).expect("save");
    assert_ne!(
        first,
        fs::read(dir.file()).expect("read"),
        "a new nonce each time"
    );
    assert!(matches!(
        vault.change_password(&PASSWORD, &password()[..5], None, SECRET),
        Err(Error::PasswordTooShort)
    ));
    let other = password();
    vault
        .change_password(&PASSWORD, &other, None, SECRET)
        .expect("change");
    drop(vault);
    assert!(matches!(open(&dir, &PASSWORD), Err(Error::WrongPassword)));
    assert_eq!(open(&dir, &other).expect("open"), SECRET);
}

#[test]
fn only_one_at_a_time() {
    let dir = Dir::new("lock");
    let vault = Vault::create(&dir.file(), &PASSWORD).expect("create");
    assert!(matches!(open(&dir, &PASSWORD), Err(Error::InUse)));
    drop(vault);
    open(&dir, &PASSWORD).expect("free again");
}

/// 1G.3
#[test]
fn an_interrupted_save_loses_nothing() {
    let dir = Dir::new("atomic");
    made(&dir);
    let new = dir.0.join("vault.new");

    // Stopped while writing: half a new file beside the old one.
    fs::write(&new, b"SSHMVLT\0half").expect("write");
    assert_eq!(open(&dir, &PASSWORD).expect("old content"), SECRET);

    // Stopped between writing and renaming, on a disk that lost the old name.
    fs::rename(dir.file(), &new).expect("rename");
    assert_eq!(open(&dir, &PASSWORD).expect("from the new file"), SECRET);

    // A save that cannot be written leaves the file as it was.
    // The copy has been put in its place.
    let (vault, _) = Vault::open(&dir.file(), &PASSWORD).expect("open");
    fs::create_dir(&new).expect("in the way");
    assert!(matches!(vault.save(b"other"), Err(Error::Io(_))));
    drop(vault);
    fs::remove_dir(&new).expect("remove");
    assert_eq!(open(&dir, &PASSWORD).expect("unchanged"), SECRET);
}

/// 1G.4: a change anywhere is noticed.
#[test]
fn a_changed_file_is_refused() {
    let dir = Dir::new("changed");
    made(&dir);
    let original = fs::read(dir.file()).expect("read");
    let parsed = format::parse(&original).expect("parse");
    let header = parsed.header.len();
    // One byte in every field: magic, version, count, kind, length,
    // iterations, salt, nonce, wrapped key, content nonce, content and check.
    let end = original.len() - 1;
    let fields = [0, 9, 10, 11, 14, 18, 30, 55, 80, header, header + 12, end];
    for at in fields {
        let mut changed = original.clone();
        changed[at] ^= 1;
        fs::write(dir.file(), &changed).expect("write");
        assert!(open(&dir, &PASSWORD).is_err(), "byte {at}");
    }
    for length in [0, 5, 10, header, original.len() - 1] {
        fs::write(dir.file(), &original[..length]).expect("write");
        assert!(open(&dir, &PASSWORD).is_err(), "length {length}");
    }
    let mut newer = original.clone();
    newer[9] = 2;
    assert_eq!(format::parse(&newer).err(), Some(Problem::Newer));
    fs::write(dir.file(), b"something else").expect("write");
    assert!(matches!(
        open(&dir, &PASSWORD),
        Err(Error::Format(Problem::NotAVault))
    ));
}

/// 1G.5: nothing secret is readable on the disk or in a message.
#[test]
fn nothing_secret_is_readable() {
    let dir = Dir::new("leak");
    made(&dir);
    let other = password();
    let wrong = open(&dir, &other).expect_err("wrong");
    let messages = format!("{wrong} {wrong:?}");
    let mut files = 0;
    for entry in fs::read_dir(&dir.0).expect("dir") {
        let bytes = fs::read(entry.expect("entry").path()).expect("read");
        for secret in [SECRET, PASSWORD.as_bytes()] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret));
        }
        files += 1;
    }
    assert_eq!(files, 2, "the vault and its lock, no leftovers");
    assert!(!messages.contains(PASSWORD.as_str()) && !messages.contains(&other));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.file()).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

/// Recovering must not lose the only good copy at the next failed save, also
/// when the file is there but broken.
#[test]
fn a_recovered_copy_becomes_the_vault() {
    let dir = Dir::new("recover");
    made(&dir);
    let new = dir.0.join("vault.new");
    for broken in [None, Some(&b""[..]), Some(b"SSHMVLT\0\x00\x01rubbish")] {
        fs::rename(dir.file(), &new).expect("rename");
        if let Some(broken) = broken {
            fs::write(dir.file(), broken).expect("write");
        }
        let (vault, content) = Vault::open(&dir.file(), &PASSWORD).expect("recover");
        assert!(vault.recovered());
        assert_eq!(content.as_slice(), SECRET);
        assert!(!new.exists());
        fs::create_dir(&new).expect("in the way");
        assert!(vault.save(b"other").is_err());
        drop(vault);
        fs::remove_dir(&new).expect("remove");
        let (vault, content) = Vault::open(&dir.file(), &PASSWORD).expect("still there");
        assert!(!vault.recovered());
        assert_eq!(content.as_slice(), SECRET);
    }
}

/// A password typed as one character or as a letter with an accent.
#[test]
fn the_same_password_in_another_form_opens() {
    let dir = Dir::new("unicode");
    let start = password();
    let accent = |code: u32| char::from_u32(code).expect("character");
    let composed = format!("{start}{}", accent(0xe9));
    let decomposed = format!("{start}e{}", accent(0x301));
    drop(Vault::create(&dir.file(), &composed).expect("create"));
    assert!(open(&dir, &decomposed).is_ok());
}

/// 1I.3: with a key file both are needed.
#[test]
fn a_key_file_is_needed_besides_the_password() {
    let dir = Dir::new("keyfile");
    let mut vault = Vault::create(&dir.file(), &PASSWORD).expect("create");
    let file = password().into_bytes();
    vault
        .change_password(&PASSWORD, &PASSWORD, Some(&file), SECRET)
        .expect("add");
    assert!(vault.uses_key_file());
    drop(vault);
    assert!(matches!(open(&dir, &PASSWORD), Err(Error::KeyFileNeeded)));
    let with = |password: &str, file: &[u8]| {
        Vault::open_with(&dir.file(), password, Some(file)).map(|(_, c)| c.to_vec())
    };
    assert!(with(&PASSWORD, b"another file").is_err());
    assert!(with(&password(), &file).is_err());
    assert_eq!(with(&PASSWORD, &file).expect("both"), SECRET);
}

/// 1I.5: the code opens without password or key file, until replaced.
#[test]
fn the_recovery_code_opens_until_it_is_replaced() {
    let dir = Dir::new("recovery");
    let mut vault = Vault::create(&dir.file(), &PASSWORD).expect("create");
    vault
        .change_password(&PASSWORD, &PASSWORD, Some(b"the file"), SECRET)
        .expect("key file");
    let code = |vault: &mut Vault, password: &str| vault.new_recovery_code(password, SECRET);
    let first = code(&mut vault, &PASSWORD).expect("code");
    assert_eq!(first.len(), 39);
    // Neither a wrong password nor the code itself makes a new one.
    for wrong in [password(), first.to_string()] {
        let refused = code(&mut vault, &wrong);
        assert!(matches!(refused, Err(Error::WrongPassword)));
    }
    // Another password replaces the code.
    let other = password();
    let second = vault
        .change_password(&PASSWORD, &other, None, SECRET)
        .expect("change")
        .expect("a new code");
    assert_ne!(*first, *second);
    drop(vault);
    assert!(matches!(open(&dir, &first), Err(Error::WrongPassword)));
    let typed = second.to_lowercase().replace('-', " ");
    assert_eq!(open(&dir, &typed).expect("recovery"), SECRET);

    // The code also proves who asks, for when the password is forgotten.
    let (mut vault, _) = Vault::open(&dir.file(), &second).expect("open");
    let last = password();
    let third = vault
        .change_password(&second, &last, None, SECRET)
        .expect("change")
        .expect("a new code");
    drop(vault);
    assert!(matches!(open(&dir, &second), Err(Error::WrongPassword)));
    assert!(open(&dir, &third).is_ok());
}

/// After an interrupted save the copy beside the vault may be the good one.
#[test]
fn restoring_a_backup_keeps_an_interrupted_save_too() {
    let dir = Dir::new("restore-new");
    made(&dir);
    let path = dir.0.join("vault");
    let backup = dir.0.join("backup");
    fs::copy(&path, &backup).unwrap();
    fs::copy(&path, dir.0.join("vault.new")).unwrap();
    fs::write(&path, b"broken").unwrap();
    let good = fs::read(dir.0.join("vault.new")).unwrap();
    vault::restore(&path, &backup, &PASSWORD, None).unwrap();
    let kept: Vec<_> = (0..2)
        .filter_map(|n| fs::read(dir.0.join(format!("vault.replaced{n}"))).ok())
        .collect();
    assert!(kept.contains(&good), "the good copy is gone");
}

#[test]
fn a_key_file_the_vault_does_not_ask_for_is_not_required_later() {
    let dir = Dir::new("stray-key-file");
    made(&dir);
    let path = dir.0.join("vault");
    let (mut vault, content) = Vault::open_with(&path, &PASSWORD, Some(b"not asked for")).unwrap();
    vault.new_recovery_code(&PASSWORD, &content).unwrap();
    drop(vault);
    Vault::open(&path, &PASSWORD).expect("still opens without a key file");
}
