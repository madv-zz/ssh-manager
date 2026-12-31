//! Host keys another program had accepted. Taking one over means connecting to
//! that host without asking, so each is compared with what is on record first,
//! and one that differs from a record is never added.

use std::collections::HashMap;
use std::path::PathBuf;

use import::hostkeys::HostKey;
use ssh::keys::{HashAlg, PublicKey};
use ssh::known_hosts::{Recorded, Verdict};

use crate::resolve::{Environment, every_known_hosts_file, read_known_hosts};

/// What is already on record about an offered key.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Standing {
    /// Nothing is recorded for this host: the only kind that can be added.
    New,
    /// This key is recorded already.
    Known,
    /// Another key is recorded for this host, or the source holds two.
    Conflict,
    Revoked,
}

#[derive(Clone, Debug)]
pub struct Offered {
    /// The host as `known_hosts` writes it: `name` or `[name]:port`.
    pub listed: String,
    host: String,
    port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    /// The line to remember, with its newline.
    pub line: String,
    key: PublicKey,
    pub standing: Standing,
}

impl Offered {
    /// Judge again against `text`, which may have gained keys since.
    pub fn still_new(&self, text: &str) -> bool {
        self.standing == Standing::New
            && Recorded::find(text, &self.host, self.port).judge(&self.key) == Verdict::Unknown
    }
}

/// The offered keys with their standing, and the names of those the SSH
/// library cannot read. Reads files: not for the thread that draws.
/// A `known_hosts` file that cannot be read is an error: it may hold another
/// key for a host, so no key can be called new.
pub fn judge(
    keys: &[HostKey],
    environment: &Environment,
) -> Result<(Vec<Offered>, Vec<String>), PathBuf> {
    let hosts: Vec<&str> = {
        let mut hosts: Vec<&str> = keys.iter().map(|k| k.host.as_str()).collect();
        hosts.sort_unstable();
        hosts.dedup();
        hosts
    };
    let files = if keys.is_empty() {
        Vec::new()
    } else {
        every_known_hosts_file(environment, &hosts)
    };
    let mut texts = Vec::new();
    for file in &files {
        texts.push(read_known_hosts(file).map_err(|_| file.clone())?);
    }
    texts.push(environment.known_hosts.clone());

    let mut offered: Vec<Offered> = Vec::new();
    let mut unreadable = Vec::new();
    // Where each host, port and type was first seen.
    let mut seen: HashMap<(String, u16, String), usize> = HashMap::new();
    for HostKey { host, port, blob } in keys {
        let listed = if *port == 22 {
            host.clone()
        } else {
            format!("[{host}]:{port}")
        };
        let read = PublicKey::from_bytes(blob)
            .ok()
            .and_then(|key| Some((key.to_openssh().ok()?, key)));
        let Some((written, key)) = read else {
            unreadable.push(listed);
            continue;
        };
        let mut standing = Standing::New;
        for text in &texts {
            let found = match Recorded::find(text, host, *port).judge(&key) {
                Verdict::Unknown => Standing::New,
                Verdict::Trusted => Standing::Known,
                Verdict::Changed => Standing::Conflict,
                Verdict::Revoked => Standing::Revoked,
            };
            // A file that has this key outweighs one that has another.
            standing = match (standing, found) {
                (Standing::Revoked, _) | (_, Standing::Revoked) => Standing::Revoked,
                (Standing::Known, _) | (_, Standing::Known) => Standing::Known,
                (a, b) => a.max(b),
            };
        }
        let algorithm = key.algorithm().as_str().to_owned();
        match seen.get(&(host.clone(), *port, algorithm.clone())) {
            Some(&first) if offered[first].key.key_data() == key.key_data() => continue,
            // Which of the two is right cannot be told: neither is taken.
            Some(&first) => {
                if offered[first].standing == Standing::New {
                    offered[first].standing = Standing::Conflict;
                }
                if standing == Standing::New {
                    standing = Standing::Conflict;
                }
            }
            None => {
                seen.insert((host.clone(), *port, algorithm.clone()), offered.len());
            }
        }
        offered.push(Offered {
            line: format!("{listed} {written}\n"),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            listed,
            host: host.clone(),
            port: *port,
            algorithm,
            key,
            standing,
        });
    }
    Ok((offered, unreadable))
}

/// A host key the vault remembers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Remembered {
    /// The host as `known_hosts` writes it: `name` or `[name]:port`.
    pub listed: String,
    /// Empty, as is the fingerprint, when the key cannot be read.
    pub algorithm: String,
    pub fingerprint: String,
    /// The line it is remembered as, without its newline.
    pub line: String,
}

/// The keys of `text`, the remembered `known_hosts` lines, each once.
pub fn remembered(text: &str) -> Vec<Remembered> {
    let mut found: Vec<Remembered> = Vec::new();
    for line in text.lines() {
        let Some((listed, key)) = read_line(line) else {
            continue;
        };
        if found.iter().any(|r| r.line == line) {
            continue;
        }
        let (algorithm, fingerprint) = key.map_or_else(Default::default, |key| {
            (
                key.algorithm().as_str().to_owned(),
                key.fingerprint(HashAlg::Sha256).to_string(),
            )
        });
        found.push(Remembered {
            listed: listed.to_owned(),
            algorithm,
            fingerprint,
            line: line.to_owned(),
        });
    }
    found
}

fn read_line(line: &str) -> Option<(&str, Option<PublicKey>)> {
    let mut fields = line.split_ascii_whitespace();
    let listed = fields.next().filter(|f| !f.starts_with('#'))?;
    let key = fields
        .next()
        .zip(fields.next())
        .and_then(|(kind, data)| PublicKey::from_openssh(&format!("{kind} {data}")).ok());
    Some((listed, key))
}

/// Forget one remembered line; the others stay as they are.
pub fn forget(text: &mut String, line: &str) {
    *text = text
        .split_inclusive('\n')
        .filter(|kept| kept.trim_end_matches(['\r', '\n']) != line)
        .collect();
}

/// What stays after forgetting a key, so that the user can be told.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stays {
    /// Another key is remembered for the same host.
    pub others: bool,
    /// `known_hosts` files that hold this very key.
    pub same: Vec<PathBuf>,
    /// Files that hold another key for the host.
    pub other: Vec<PathBuf>,
}

/// Look in the vault and in the user's `known_hosts` files, which are only
/// read.
pub fn stays(text: &str, entry: &Remembered, environment: Option<&Environment>) -> Stays {
    let mut stays = Stays {
        others: remembered(text)
            .iter()
            .any(|r| r.listed == entry.listed && r.line != entry.line),
        ..Stays::default()
    };
    let (host, port) = entry
        .listed
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .and_then(|(host, port)| Some((host, port.parse().ok()?)))
        .unwrap_or((&entry.listed, 22));
    let (Some(environment), Some((_, Some(key)))) = (environment, read_line(&entry.line)) else {
        return stays;
    };
    for file in every_known_hosts_file(environment, &[host]) {
        let Ok(content) = read_known_hosts(&file) else {
            continue;
        };
        match Recorded::find(&content, host, port).judge(&key) {
            Verdict::Trusted => stays.same.push(file),
            Verdict::Changed => stays.other.push(file),
            Verdict::Unknown | Verdict::Revoked => {}
        }
    }
    stays
}
