//! Host keys another program had accepted. Taking one over means connecting to
//! that host without asking, so each is compared with what is on record first,
//! and one that differs from a record is never added.

use std::collections::HashMap;
use std::fs;

use import::hostkeys::HostKey;
use ssh::keys::{HashAlg, PublicKey};
use ssh::known_hosts::{Recorded, Verdict};

use crate::resolve::{Environment, every_known_hosts_file};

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
pub fn judge(keys: &[HostKey], environment: &Environment) -> (Vec<Offered>, Vec<String>) {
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
    let mut texts: Vec<String> = files
        .iter()
        .filter_map(|file| fs::read_to_string(file).ok())
        .collect();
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
    (offered, unreadable)
}
