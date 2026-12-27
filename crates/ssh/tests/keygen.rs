use std::fs;
use std::io::Write;
use std::process::Command;

use ssh::keygen::{KeyError, KeyType, generate, import, read_stored};

fn keygen_reads(private: &str, name: &str) -> String {
    let path = std::env::temp_dir().join(format!("keygen-{}-{name}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&path)
        .and_then(|mut file| file.write_all(private.as_bytes()))
        .expect("write");
    let out = Command::new("ssh-keygen")
        .args(["-y", "-P", "", "-f"])
        .arg(&path)
        .output()
        .expect("ssh-keygen");
    let _ = fs::remove_file(&path);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf-8")
}

/// 1H.3 and 1H.4
#[test]
fn openssh_reads_every_new_key() {
    for (index, kind) in KeyType::ALL.into_iter().enumerate() {
        let made = generate(kind, "me\nrm -rf").expect("generate");
        let expected = keygen_reads(&made.private, &index.to_string());
        let bare = |line: &str| line.split(' ').take(2).collect::<Vec<_>>().join(" ");
        assert_eq!(bare(&made.public), bare(expected.trim()), "{}", kind.name());
        assert!(!made.public.contains('\n'));
        assert!(read_stored(&made.private).is_some());
        let again = import(&made.private, None, "copy").expect("import");
        assert_eq!(bare(&again.public), bare(&made.public));
    }
}

#[test]
fn an_encrypted_key_needs_its_passphrase() {
    let path = std::env::temp_dir().join(format!("keygen-{}-locked", std::process::id()));
    let _ = fs::remove_file(&path);
    let phrase = format!("phrase-{}", std::process::id());
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", &phrase, "-f"])
        .arg(&path)
        .status()
        .expect("ssh-keygen");
    assert!(status.success());
    let text = fs::read_to_string(&path).expect("read");
    let _ = fs::remove_file(&path);
    assert!(matches!(
        import(&text, None, ""),
        Err(KeyError::NeedsPassphrase)
    ));
    assert!(matches!(
        import(&text, Some("wrong"), ""),
        Err(KeyError::Unreadable)
    ));
    assert!(import(&text, Some(&phrase), "").is_ok());
    assert!(matches!(
        import("not a key", None, ""),
        Err(KeyError::Unreadable)
    ));
}
