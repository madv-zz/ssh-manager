//! The list of files of one release. It is what gets signed.
//!
//! ```text
//! ssh-manager-update 1
//! version 0.2.0
//! released 1800000000
//! file linux-x86_64 123456 <sha-256> ssh-manager-linux-x86_64 ssh-manager
//! ```
//!
//! One line per file: platform, size, hash, name of the release asset and name
//! next to the program. The first line keeps this apart from anything else
//! signed with the same key.

use std::fmt::Write as _;

use crate::version::number;
use crate::{Error, Version};

const HEADER: &str = "ssh-manager-update 1";
/// Room for far more lines than a release has.
pub const MAX_MANIFEST: usize = 16 * 1024;
const MAX_FILES: usize = 16;
/// The largest single file; the program itself may be 20 MB.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    LinuxX86_64,
    WindowsX86_64,
    /// The build with every part (feature `full`); it never takes the basic
    /// files, nor the basic build these.
    LinuxX86_64Full,
    WindowsX86_64Full,
}

impl Platform {
    /// What this program was built for, if releases exist for it.
    pub fn current() -> Option<Self> {
        let full = cfg!(feature = "full");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(if full {
                Self::LinuxX86_64Full
            } else {
                Self::LinuxX86_64
            })
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some(if full {
                Self::WindowsX86_64Full
            } else {
                Self::WindowsX86_64
            })
        } else {
            None
        }
    }

    pub const ALL: [Self; 4] = [
        Self::LinuxX86_64,
        Self::WindowsX86_64,
        Self::LinuxX86_64Full,
        Self::WindowsX86_64Full,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::WindowsX86_64 => "windows-x86_64",
            Self::LinuxX86_64Full => "linux-x86_64-full",
            Self::WindowsX86_64Full => "windows-x86_64-full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == text)
    }

    /// The name of the program itself.
    pub fn program(self) -> &'static str {
        match self {
            Self::LinuxX86_64 | Self::LinuxX86_64Full => "ssh-manager",
            Self::WindowsX86_64 | Self::WindowsX86_64Full => "ssh-manager.exe",
        }
    }

    /// Whether an update may write this file next to the program: the program
    /// or one of the libraries of the cryptographic module, never anything else
    /// a user may keep there.
    fn may_install(self, name: &str) -> bool {
        name == self.program()
            || (matches!(self, Self::WindowsX86_64 | Self::WindowsX86_64Full)
                && name.starts_with("aws_lc_fips_")
                && name.ends_with(".dll"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub platform: Platform,
    pub size: u64,
    pub sha256: [u8; 32],
    /// Name of the file in the release.
    pub asset: String,
    /// Name next to the program.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// Seconds since 1970.
    pub released: u64,
    pub files: Vec<File>,
}

/// A plain file name: no directories, no hidden files, nothing a shell or a
/// URL reads differently.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['.', '-'])
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// Exactly 64 lower case hexadecimal characters.
pub(crate) fn unhex(text: &str) -> Option<[u8; 32]> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0; 32];
    if text.len() != 64 {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(bytes)
}

impl Manifest {
    /// Strict: an unknown line or field is an error. Only call this on text
    /// whose signature has been checked.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_MANIFEST {
            return Err(Error::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Malformed)?;
        let text = text.strip_suffix('\n').ok_or(Error::Malformed)?;
        let mut lines = text.split('\n');
        let mut line = |key: &str| lines.next()?.strip_prefix(key);
        if line(HEADER) != Some("") {
            return Err(Error::Malformed);
        }
        let version = line("version ")
            .and_then(Version::parse)
            .ok_or(Error::Malformed)?;
        let released = line("released ").and_then(number).ok_or(Error::Malformed)?;
        let files = lines
            .map(|line| file(line).ok_or(Error::Malformed))
            .collect::<Result<Vec<_>, _>>()?;
        let manifest = Manifest {
            version,
            released,
            files,
        };
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), Error> {
        if self.files.is_empty() || self.files.len() > MAX_FILES {
            return Err(Error::Malformed);
        }
        for (i, file) in self.files.iter().enumerate() {
            let twice = self.files[..i].iter().any(|other| {
                other.asset == file.asset
                    || (other.platform == file.platform && other.name == file.name)
            });
            let program = self
                .files
                .iter()
                .any(|f| f.platform == file.platform && f.name == f.platform.program());
            if twice
                || !program
                || !plain_name(&file.asset)
                || !plain_name(&file.name)
                || !file.platform.may_install(&file.name)
            {
                return Err(Error::Malformed);
            }
            if file.size == 0 || file.size > MAX_FILE {
                return Err(Error::TooLarge);
            }
        }
        Ok(())
    }

    /// The text to sign. Fails for anything [`Manifest::parse`] would refuse.
    pub fn to_text(&self) -> Result<String, Error> {
        self.check()?;
        let mut text = format!(
            "{HEADER}\nversion {}\nreleased {}\n",
            self.version, self.released
        );
        for f in &self.files {
            let _ = writeln!(
                text,
                "file {} {} {} {} {}",
                f.platform.name(),
                f.size,
                hex(&f.sha256),
                f.asset,
                f.name
            );
        }
        if text.len() > MAX_MANIFEST {
            return Err(Error::TooLarge);
        }
        Ok(text)
    }
}

fn file(line: &str) -> Option<File> {
    let mut words = line.strip_prefix("file ")?.split(' ');
    let file = File {
        platform: Platform::parse(words.next()?)?,
        size: number(words.next()?)?,
        sha256: unhex(words.next()?)?,
        asset: words.next()?.to_owned(),
        name: words.next()?.to_owned(),
    };
    words.next().is_none().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[&str]) -> String {
        let mut all = format!("{HEADER}\nversion 1.2.3\nreleased 1800000000\n");
        lines.iter().for_each(|l| all += &format!("{l}\n"));
        all
    }

    fn line(platform: &str, size: &str, asset: &str, name: &str) -> String {
        format!("file {platform} {size} {} {asset} {name}", "ab".repeat(32))
    }

    fn good() -> String {
        line(
            "linux-x86_64",
            "5",
            "ssh-manager-linux-x86_64",
            "ssh-manager",
        )
    }

    fn parse(lines: &[&str]) -> Result<Manifest, Error> {
        Manifest::parse(text(lines).as_bytes())
    }

    #[test]
    fn the_full_build_has_files_of_its_own() {
        let basic = line("linux-x86_64", "5", "a", "ssh-manager");
        let full = line("linux-x86_64-full", "5", "b", "ssh-manager");
        let read = Manifest::parse(text(&[&basic, &full]).as_bytes()).expect("both");
        assert_eq!(read.files[0].platform, Platform::LinuxX86_64);
        assert_eq!(read.files[1].platform, Platform::LinuxX86_64Full);
        for platform in Platform::ALL {
            assert_eq!(Platform::parse(platform.name()), Some(platform));
        }
        if let Some(ours) = Platform::current() {
            assert_eq!(ours.name().ends_with("-full"), cfg!(feature = "full"));
        }
    }

    #[test]
    fn reads_back_what_it_writes() {
        let windows = line("windows-x86_64", "7", "a.exe", "ssh-manager.exe");
        let dll = line(
            "windows-x86_64",
            "9",
            "aws_lc_fips_0_14_6_crypto.dll",
            "aws_lc_fips_0_14_6_crypto.dll",
        );
        let written = text(&[&good(), &windows, &dll]);
        let manifest = Manifest::parse(written.as_bytes()).unwrap();
        assert_eq!(manifest.version, Version(1, 2, 3));
        assert_eq!(manifest.files.len(), 3);
        assert_eq!(manifest.to_text().unwrap(), written);
    }

    #[test]
    fn refuses_names_that_could_hurt() {
        for name in [
            "../ssh-manager",
            "data",
            "vault.dll",
            "ssh-manager.exe",
            "/bin/sh",
            "aws_lc_fips_x.dll",
        ] {
            let bad = line("linux-x86_64", "5", "asset", name);
            assert_eq!(parse(&[&good(), &bad]), Err(Error::Malformed), "{name}");
        }
        for asset in ["../x", ".hidden", "-o", "a/b", "a%2fb", "a?b", "x."] {
            let bad = line("linux-x86_64", "5", asset, "ssh-manager");
            assert_eq!(parse(&[&bad]), Err(Error::Malformed), "{asset}");
        }
    }

    #[test]
    fn refuses_anything_unexpected() {
        let good = good();
        let dll = line("windows-x86_64", "1", "d.dll", "aws_lc_fips_a.dll");
        for bad in [
            vec![],
            vec![good.as_str(), good.as_str()],
            // Libraries without a program.
            vec![good.as_str(), dll.as_str()],
            vec!["extra 1"],
            vec![""],
        ] {
            assert_eq!(parse(&bad), Err(Error::Malformed), "{bad:?}");
        }
        assert_eq!(parse(&[&format!("{good} more")]), Err(Error::Malformed));
        for size in ["0", "67108865"] {
            let bad = line("linux-x86_64", size, "a", "ssh-manager");
            assert_eq!(parse(&[&bad]), Err(Error::TooLarge), "{size}");
        }
        let whole = text(&[&good]);
        for bad in [
            whole.replace("update 1", "update 2"),
            whole.replace('\n', "\r\n"),
            whole.trim_end().to_owned(),
            whole.replace("released 1800000000", "released -1"),
            whole.replace("abab", "ABAB"),
        ] {
            assert_eq!(
                Manifest::parse(bad.as_bytes()),
                Err(Error::Malformed),
                "{bad:?}"
            );
        }
        assert_eq!(
            Manifest::parse(&[b'a'; MAX_MANIFEST + 1]),
            Err(Error::TooLarge)
        );
    }
}
