//! The layout of a vault file. No cryptography here, so that it can be fuzzed.
//!
//! ```text
//! magic (8)  version (2)  number of slots (1)
//! per slot:  kind (1)  slot version (1)  length (2)
//!            parameters  nonce (12)  wrapped key (48)     <- `length` bytes
//! content:   nonce (12)  ciphertext and tag (the rest)
//! ```
//! Numbers are big endian. Each slot holds the same content key, wrapped with
//! a key belonging to one way of opening the vault. Any one slot is enough, so
//! a second factor goes *into* a slot (a new kind), never into a slot of its
//! own. Slots do not depend on the file version, so they survive a new one.
//!
//! The decrypted content starts with the wrapping key of every slot, in order,
//! so that a new content key can be wrapped again without the other secrets.
//!
//! All slots of version 1 have as parameters iterations (4) and salt (32) for
//! PBKDF2; secrets are UTF-8 in Unicode normalisation form C.
//!
//! | kind | opens with | wrapping key |
//! |---|---|---|
//! | 1 | password | PBKDF2 |
//! | 2 | password and key file | HKDF-SHA-256 over the PBKDF2 output (salt) and the file (input) |
//! | 3 | recovery code | PBKDF2 |

pub const MAGIC: &[u8; 8] = b"SSHMVLT\0";
pub const VERSION: u16 = 1;
pub const SALT: usize = 32;
pub const NONCE: usize = 12;
pub const KEY: usize = 32;
pub const TAG: usize = 16;
pub const WRAPPED: usize = KEY + TAG;
pub const MAX_SLOTS: usize = 8;
/// Fewer than this is refused when reading. Never raise it: existing vaults
/// would no longer open.
pub const MIN_ITERATIONS: u32 = 600_000;
/// What new slots get (the OWASP advice for PBKDF2 with SHA-256).
pub const DEFAULT_ITERATIONS: u32 = 600_000;
/// A changed file must not be able to make opening take forever.
pub const MAX_ITERATIONS: u32 = 10_000_000;
pub const MAX_PARAMETERS: usize = 1024;
pub const PASSWORD: u8 = 1;
pub const PASSWORD_AND_FILE: u8 = 2;
pub const RECOVERY: u8 = 3;
const PASSWORD_PARAMETERS: usize = 4 + SALT;

/// Kinds this version does not know are kept as they are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slot {
    pub kind: u8,
    pub version: u8,
    pub parameters: Vec<u8>,
    pub nonce: [u8; NONCE],
    pub wrapped: [u8; WRAPPED],
}

impl Slot {
    /// What is authenticated together with the wrapped key.
    pub fn bound(kind: u8, version: u8, parameters: &[u8]) -> Vec<u8> {
        let mut out = b"ssh-manager vault slot".to_vec();
        out.extend_from_slice(&[kind, version]);
        out.extend_from_slice(parameters);
        out
    }

    pub fn password_parameters(iterations: u32, salt: &[u8; SALT]) -> Vec<u8> {
        let mut out = iterations.to_be_bytes().to_vec();
        out.extend_from_slice(salt);
        out
    }

    /// Iterations and salt, when this is a slot this version knows.
    pub fn password(&self) -> Option<(u32, [u8; SALT])> {
        if !matches!(self.kind, PASSWORD | PASSWORD_AND_FILE | RECOVERY) || self.version != 1 {
            return None;
        }
        let (iterations, salt) = self.parameters.split_first_chunk::<4>()?;
        Some((u32::from_be_bytes(*iterations), salt.try_into().ok()?))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Problem {
    NotAVault,
    /// Written by a newer version of this program.
    Newer,
    Damaged,
}

#[derive(Debug)]
pub struct File<'a> {
    pub slots: Vec<Slot>,
    /// Everything before the content; authenticated together with it.
    pub header: &'a [u8],
    pub nonce: [u8; NONCE],
    pub sealed: &'a [u8],
}

/// The part of the file before the content.
pub fn header(slots: &[Slot]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.push(u8::try_from(slots.len()).unwrap_or(u8::MAX));
    for slot in slots {
        out.extend_from_slice(&[slot.kind, slot.version]);
        let length = slot.parameters.len() + NONCE + WRAPPED;
        out.extend_from_slice(&u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes());
        out.extend_from_slice(&slot.parameters);
        out.extend_from_slice(&slot.nonce);
        out.extend_from_slice(&slot.wrapped);
    }
    out
}

fn take<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], Problem> {
    let (first, after) = rest.split_first_chunk::<N>().ok_or(Problem::Damaged)?;
    *rest = after;
    Ok(*first)
}

pub fn parse(bytes: &[u8]) -> Result<File<'_>, Problem> {
    let mut rest = bytes.strip_prefix(MAGIC).ok_or(Problem::NotAVault)?;
    match u16::from_be_bytes(take(&mut rest)?) {
        VERSION => {}
        0 => return Err(Problem::Damaged),
        _ => return Err(Problem::Newer),
    }
    let [count] = take(&mut rest)?;
    if count == 0 || usize::from(count) > MAX_SLOTS {
        return Err(Problem::Damaged);
    }
    let mut slots = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let [kind, version] = take(&mut rest)?;
        let length = usize::from(u16::from_be_bytes(take(&mut rest)?));
        let parameters = length
            .checked_sub(NONCE + WRAPPED)
            .filter(|&n| n <= MAX_PARAMETERS && n <= rest.len())
            .ok_or(Problem::Damaged)?;
        let (parameters, after) = rest.split_at(parameters);
        rest = after;
        let slot = Slot {
            kind,
            version,
            parameters: parameters.to_vec(),
            nonce: take(&mut rest)?,
            wrapped: take(&mut rest)?,
        };
        if matches!(kind, PASSWORD | PASSWORD_AND_FILE | RECOVERY) && version == 1 {
            let in_range = slot.parameters.len() == PASSWORD_PARAMETERS
                && slot
                    .password()
                    .is_some_and(|(n, _)| (MIN_ITERATIONS..=MAX_ITERATIONS).contains(&n));
            if !in_range {
                return Err(Problem::Damaged);
            }
        }
        slots.push(slot);
    }
    let header = &bytes[..bytes.len() - rest.len()];
    let nonce = take(&mut rest)?;
    if rest.len() < TAG {
        return Err(Problem::Damaged);
    }
    Ok(File {
        slots,
        header,
        nonce,
        sealed: rest,
    })
}
