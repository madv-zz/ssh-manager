//! The host keys `PuTTY` has accepted: its registry key `SshHostKeys`, the
//! same in a `.reg` export, and `~/.putty/sshhostkeys`.
//!
//! Only parsing. Whether a key may be trusted is for the user and the caller
//! to decide.

use crate::{Error, MAX_SESSIONS, Reason, Skipped, putty, text};

/// The registry path above the values, in lower case.
const KEY: &str = "\\software\\simontatham\\putty\\sshhostkeys";
/// A key of 16384 bits has 4096 hexadecimal digits.
const MAX_HEX: usize = 4096;

/// One accepted key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostKey {
    /// ASCII, in lower case, without brackets.
    pub host: String,
    pub port: u16,
    /// The public key in the wire format of SSH (RFC 4253, 5656, 8709).
    pub blob: Vec<u8>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostKeys {
    pub keys: Vec<HostKey>,
    pub skipped: Vec<Skipped>,
}

impl HostKeys {
    /// One stored key: its name, `type@port:host`, and its numbers.
    ///
    /// # Errors
    /// When there are more entries than [`MAX_SESSIONS`].
    pub fn add(&mut self, name: &str, value: &str) -> Result<(), Error> {
        if self.keys.len() + self.skipped.len() >= MAX_SESSIONS {
            return Err(Error::TooManySessions);
        }
        match read(name, value) {
            Ok(key) => self.keys.push(key),
            Err(reason) => self.skipped.push(Skipped {
                name: text::name(name),
                reason,
            }),
        }
        Ok(())
    }
}

/// The host keys in a `.reg` file; none when it holds only other things.
///
/// # Errors
/// When the file is too large, has too many keys or is not a `.reg` file.
pub fn reg(bytes: &[u8]) -> Result<HostKeys, Error> {
    let content = text::decode_file(bytes)?;
    let mut lines = content.lines().map(str::trim);
    let header = lines.by_ref().find(|line| !line.is_empty()).unwrap_or("");
    if !header.starts_with("Windows Registry Editor") && header != "REGEDIT4" {
        return Err(Error::NotThisFormat);
    }
    let mut found = HostKeys::default();
    let mut inside = false;
    for line in lines {
        if let Some(rest) = line.strip_prefix('[') {
            inside = rest
                .strip_suffix(']')
                .is_some_and(|key| key.to_ascii_lowercase().ends_with(KEY));
        } else if inside && let Some((name, value)) = putty::assignment(line) {
            found.add(&name, &value)?;
        }
    }
    Ok(found)
}

/// `~/.putty/sshhostkeys`: a name and the numbers on each line.
///
/// # Errors
/// When the file is too large or has too many lines.
pub fn file(bytes: &[u8]) -> Result<HostKeys, Error> {
    let content = text::decode_file(bytes)?;
    let mut found = HostKeys::default();
    for line in content.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(' ').unwrap_or((line, ""));
        found.add(name, value)?;
    }
    Ok(found)
}

fn read(name: &str, value: &str) -> Result<HostKey, Reason> {
    let (kind, rest) = name.split_once('@').ok_or(Reason::Invalid)?;
    let (port, host) = rest.split_once(':').ok_or(Reason::Invalid)?;
    let port = text::port(port)?.ok_or(Reason::Invalid)?;
    // The registry writes awkward characters as `%XX`; an IPv6 zone keeps
    // its `%` because no two hexadecimal digits follow it.
    let host = putty::unescape_name(host);
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&host);
    // Nothing that `known_hosts` would read as a pattern, a list or a marker.
    let host = text::host(host)?.to_ascii_lowercase();
    if !host.is_ascii() || host.contains(['[', ']']) {
        return Err(Reason::Invalid);
    }
    let blob = blob(kind, value.trim())?;
    Ok(HostKey { host, port, blob })
}

fn blob(kind: &str, value: &str) -> Result<Vec<u8>, Reason> {
    let mut parts = value.split(',');
    let mut next = || parts.next().ok_or(Reason::Invalid);
    let mut blob = Vec::new();
    match kind {
        "rsa2" => {
            let (e, n) = (number(next()?)?, number(next()?)?);
            put(&mut blob, b"ssh-rsa");
            put_positive(&mut blob, &e);
            put_positive(&mut blob, &n);
        }
        "ssh-ed25519" => {
            let (x, y) = (number(next()?)?, number(next()?)?);
            // RFC 8032: y from its lowest byte, with the lowest bit of x on top.
            let mut point = fixed(&y, 32)?;
            point.reverse();
            let top = point.last_mut().ok_or(Reason::Invalid)?;
            if *top & 0x80 != 0 {
                return Err(Reason::Invalid);
            }
            *top |= x.last().map_or(0, |&low| (low & 1) << 7);
            put(&mut blob, b"ssh-ed25519");
            put(&mut blob, &point);
        }
        "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => {
            let curve = next()?;
            if kind.strip_prefix("ecdsa-sha2-") != Some(curve) {
                return Err(Reason::Invalid);
            }
            let size = match curve {
                "nistp256" => 32,
                "nistp384" => 48,
                _ => 66,
            };
            let mut point = vec![4];
            point.extend(fixed(&number(next()?)?, size)?);
            point.extend(fixed(&number(next()?)?, size)?);
            put(&mut blob, kind.as_bytes());
            put(&mut blob, curve.as_bytes());
            put(&mut blob, &point);
        }
        // SSH-1, DSA, Ed448 and certificates.
        _ => return Err(Reason::Unsupported),
    }
    if parts.next().is_some() {
        return Err(Reason::Invalid);
    }
    Ok(blob)
}

/// `0x…` as bytes, the highest first, without leading zeros.
fn number(text: &str) -> Result<Vec<u8>, Reason> {
    let digits = text.strip_prefix("0x").ok_or(Reason::Invalid)?;
    if digits.is_empty() || digits.len() > MAX_HEX {
        return Err(Reason::Invalid);
    }
    let values: Vec<u8> = digits
        .chars()
        .map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok()))
        .collect::<Option<_>>()
        .ok_or(Reason::Invalid)?;
    let odd = values.len() % 2;
    let mut bytes = values[..odd].to_vec();
    bytes.extend(values[odd..].chunks(2).map(|pair| pair[0] << 4 | pair[1]));
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    Ok(bytes.split_off(zeros))
}

fn fixed(number: &[u8], size: usize) -> Result<Vec<u8>, Reason> {
    let padding = size.checked_sub(number.len()).ok_or(Reason::Invalid)?;
    let mut out = vec![0; padding];
    out.extend_from_slice(number);
    Ok(out)
}

/// A length and the bytes.
fn put(blob: &mut Vec<u8>, bytes: &[u8]) {
    // At most `MAX_HEX` digits or a short name.
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    blob.extend_from_slice(&length.to_be_bytes());
    blob.extend_from_slice(bytes);
}

/// An `mpint`: a zero byte keeps a high bit from meaning a negative number.
fn put_positive(blob: &mut Vec<u8>, number: &[u8]) {
    if number.first().is_some_and(|&b| b & 0x80 != 0) {
        let mut padded = vec![0];
        padded.extend_from_slice(number);
        put(blob, &padded);
    } else {
        put(blob, number);
    }
}
