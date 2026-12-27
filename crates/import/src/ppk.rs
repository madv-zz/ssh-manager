//! A look at a `.ppk` key file before it is read. Reading and decrypting is
//! done by the SSH library; this refuses files that would make it use
//! excessive memory or time, and tells whether a passphrase is needed.

/// The first characters of every `.ppk` file.
pub const HEADER: &str = "PuTTY-User-Key-File-";
/// Keys are a few kilobytes; an RSA key of 16384 bits is under 16.
pub const MAX_KEY_FILE: usize = 64 * 1024;
/// `PuTTY` uses 8 MiB unless told otherwise. In KiB.
pub const MAX_MEMORY: u32 = 256 * 1024;
/// Memory in KiB times passes: the measure of the time it takes. `PuTTY`
/// picks passes for a tenth of a second; this allows a few seconds.
pub const MAX_WORK: u64 = 4 * 1024 * 1024;
pub const MAX_PARALLELISM: u32 = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    TooLarge,
    NotThisFormat,
    /// Asks for more memory or time than allowed.
    TooExpensive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    /// 2 or 3.
    pub version: u8,
    pub encrypted: bool,
    /// Argon2 memory in KiB times passes, 0 without Argon2.
    pub work: u64,
}

/// Lines are taken apart the way the SSH library does it, so that both see the
/// same values. Anything it could read in two ways is refused.
pub fn inspect(text: &str) -> Result<Info, Refused> {
    if text.len() > MAX_KEY_FILE {
        return Err(Refused::TooLarge);
    }
    let mut lines = text.lines();
    let version = match lines.next().and_then(|line| line.strip_prefix(HEADER)) {
        Some(rest) if rest.starts_with("2: ") => 2,
        Some(rest) if rest.starts_with("3: ") => 3,
        _ => return Err(Refused::NotThisFormat),
    };
    let mut seen: Vec<&str> = Vec::new();
    let mut encrypted = false;
    let (mut memory, mut passes, mut parallelism) = (None, None, None);
    while let Some(line) = lines.next() {
        let (name, value) = line.split_once(": ").ok_or(Refused::NotThisFormat)?;
        if seen.contains(&name) {
            return Err(Refused::NotThisFormat);
        }
        let number = || value.parse::<u32>().map_err(|_| Refused::NotThisFormat);
        match name {
            "Public-Lines" | "Private-Lines" => {
                for _ in 0..number()? {
                    lines.next().ok_or(Refused::NotThisFormat)?;
                }
            }
            "Encryption" => {
                encrypted = match value {
                    "none" => false,
                    "aes256-cbc" => true,
                    _ => return Err(Refused::NotThisFormat),
                }
            }
            "Argon2-Memory" => memory = Some(number()?),
            "Argon2-Passes" => passes = Some(number()?),
            "Argon2-Parallelism" => parallelism = Some(number()?),
            "Comment" | "Private-MAC" | "Key-Derivation" | "Argon2-Salt" => {}
            _ => return Err(Refused::NotThisFormat),
        }
        seen.push(name);
    }
    let work = u64::from(memory.unwrap_or(0)) * u64::from(passes.unwrap_or(0));
    if memory.is_some_and(|m| m > MAX_MEMORY)
        || parallelism.is_some_and(|p| p > MAX_PARALLELISM)
        || work > MAX_WORK
        // Passes without memory, or the other way round, would go unchecked.
        || passes.is_some_and(|p| u64::from(p) > MAX_WORK / 8)
    {
        return Err(Refused::TooExpensive);
    }
    Ok(Info {
        version,
        encrypted,
        work,
    })
}
