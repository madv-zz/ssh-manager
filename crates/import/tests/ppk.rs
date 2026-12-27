//! The check before a key is read. Reading real keys is tested in the `ssh`
//! crate.

use import::ppk::{self, Info, Refused};

fn file(version: u8, encryption: &str, extra: &str) -> String {
    format!(
        "PuTTY-User-Key-File-{version}: ssh-ed25519\nEncryption: {encryption}\n{extra}\
         Public-Lines: 1\nAAAA\nPrivate-Lines: 1\nAAAA\nPrivate-MAC: 00\n"
    )
}

fn argon(memory: u64, passes: u64, parallelism: u64) -> String {
    format!("Argon2-Memory: {memory}\nArgon2-Passes: {passes}\nArgon2-Parallelism: {parallelism}\n")
}

#[test]
fn what_it_tells() {
    assert_eq!(
        ppk::inspect(&file(2, "none", "")),
        Ok(Info {
            version: 2,
            encrypted: false,
            work: 0
        })
    );
    assert_eq!(
        ppk::inspect(&file(3, "aes256-cbc", &argon(8192, 13, 1))),
        Ok(Info {
            version: 3,
            encrypted: true,
            work: 8192 * 13
        })
    );
}

#[test]
fn expensive_files_are_refused() {
    for (memory, passes, parallelism) in [
        (u64::from(ppk::MAX_MEMORY) + 1, 1, 1),
        (8192, 100_000, 1),
        (8192, 1, 17),
        (0, u64::from(u32::MAX), 1),
    ] {
        let text = file(3, "aes256-cbc", &argon(memory, passes, parallelism));
        assert_eq!(ppk::inspect(&text), Err(Refused::TooExpensive), "{text}");
    }
}

#[test]
fn doubtful_files_are_refused() {
    let twice = format!("{}{}", argon(8, 1, 1), argon(8, 1, 1));
    for text in [
        String::new(),
        file(1, "none", ""),
        file(3, "rot13", ""),
        file(3, "none", &twice),
        file(3, "none", "Unknown: 1\n"),
        file(3, "none", "no separator\n"),
        format!(" {}", file(3, "none", "")),
        "PuTTY-User-Key-File-3: ssh-ed25519\nPublic-Lines: 4000000000\n".to_owned(),
    ] {
        assert_eq!(ppk::inspect(&text), Err(Refused::NotThisFormat), "{text}");
    }
    let large = file(3, "none", &"x".repeat(ppk::MAX_KEY_FILE));
    assert_eq!(ppk::inspect(&large), Err(Refused::TooLarge));
}
