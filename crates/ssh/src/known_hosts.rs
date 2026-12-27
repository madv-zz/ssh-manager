//! Reading `known_hosts`. The file is never written.

use aws_lc_rs::hmac;
use base64ct::{Base64, Encoding};
use russh::keys::{Algorithm, PublicKey};

/// What the file says about the key a server presents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    Trusted,
    /// Nothing is recorded for this host; the user has to decide.
    Unknown,
    /// Another key is recorded for this host. Never accept it silently.
    Changed,
    /// The key was explicitly revoked.
    Revoked,
}

/// The entries of one host.
#[derive(Debug, Default)]
pub struct Recorded {
    keys: Vec<PublicKey>,
    revoked: Vec<PublicKey>,
}

impl Recorded {
    /// Collect what `text` (the content of `known_hosts`) records for a host.
    pub fn find(text: &str, host: &str, port: u16) -> Self {
        let host = host.to_ascii_lowercase();
        let name = if port == 22 {
            host
        } else {
            format!("[{host}]:{port}")
        };
        let mut recorded = Self::default();
        for line in text.lines() {
            let mut fields = line.split_ascii_whitespace();
            let Some(mut hosts) = fields.next() else {
                continue;
            };
            let mut revoked = false;
            if hosts.starts_with('@') {
                // Certificate authorities are not supported yet.
                if hosts != "@revoked" {
                    continue;
                }
                revoked = true;
                let Some(next) = fields.next() else { continue };
                hosts = next;
            }
            let (Some(kind), Some(data)) = (fields.next(), fields.next()) else {
                continue;
            };
            if hosts.starts_with('#') || !matches(hosts, &name) {
                continue;
            }
            // A line that cannot be read says nothing about other lines.
            let Ok(key) = PublicKey::from_openssh(&format!("{kind} {data}")) else {
                continue;
            };
            if revoked {
                recorded.revoked.push(key);
            } else {
                recorded.keys.push(key);
            }
        }
        recorded
    }

    pub fn judge(&self, presented: &PublicKey) -> Verdict {
        let same = |key: &PublicKey| key.key_data() == presented.key_data();
        if self.revoked.iter().any(same) {
            Verdict::Revoked
        } else if self.keys.iter().any(same) {
            Verdict::Trusted
        } else if self.keys.is_empty() {
            Verdict::Unknown
        } else {
            Verdict::Changed
        }
    }

    /// The key types on record, to ask the server for one of those first.
    pub fn algorithms(&self) -> Vec<Algorithm> {
        self.keys.iter().map(PublicKey::algorithm).collect()
    }
}

/// Whether the host field of a line applies to `name`.
fn matches(field: &str, name: &str) -> bool {
    if let Some(hashed) = field.strip_prefix("|1|") {
        return hashed_match(hashed, name);
    }
    let mut found = false;
    for pattern in field.split(',') {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, pattern),
        };
        if wildcard(pattern.to_ascii_lowercase().as_bytes(), name.as_bytes()) {
            if negated {
                return false;
            }
            found = true;
        }
    }
    found
}

/// OpenSSH's hashed host names: HMAC-SHA-1 of the name, keyed with a salt.
fn hashed_match(hashed: &str, name: &str) -> bool {
    let Some((salt, hash)) = hashed.split_once('|') else {
        return false;
    };
    let (Ok(salt), Ok(hash)) = (Base64::decode_vec(salt), Base64::decode_vec(hash)) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    hmac::verify(&key, name.as_bytes(), &hash).is_ok()
}

/// `*` and `?` as in OpenSSH host patterns. Linear, without backtracking blow-up.
fn wildcard(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = star {
            p = at + 1;
            t = from + 1;
            star = Some((at, from + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

#[cfg(test)]
mod tests {
    use super::wildcard;

    #[test]
    fn wildcards() {
        let is = |p: &str, t: &str| wildcard(p.as_bytes(), t.as_bytes());
        assert!(is("*.example.com", "a.example.com"));
        assert!(is("sw-??", "sw-01"));
        assert!(is("*a*b", "xxaxxab"));
        assert!(!is("sw-?", "sw-01"));
        assert!(!is("*.example.com", "example.com"));
        assert!(!is("", "a"));
    }
}
