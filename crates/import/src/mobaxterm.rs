//! `MobaXterm`: `.mxtsessions` exports, and the bookmark sections of its
//! `MobaXterm.ini`, which have the same form. Only those sections are read.
//!
//! The vendor does not describe the format. The field order follows what
//! others worked out from real files. SSH and telnet are read; serial
//! sessions are reported as not supported, because their fields are not known
//! well enough.

use crate::{Dropped, Error, Import, Reason, Session, Target, text};

/// Characters the format cannot hold as they are.
const ESCAPES: [(&str, &str); 5] = [
    ("__PTVIRG__", ";"),
    ("__DBLQUO__", "\""),
    ("__PIPE__", "|"),
    ("__DIEZE__", "#"),
    ("__PERCENT__", "%"),
];

pub fn mxtsessions(bytes: &[u8]) -> Result<Import, Error> {
    let content = text::decode_file(bytes)?;
    let mut import = Import::default();
    let mut found = false;
    let mut inside = false;
    let mut folder = String::new();
    for line in content.lines() {
        if let Some(section) = line.trim().strip_prefix('[') {
            inside = section.starts_with("Bookmarks");
            found |= inside;
            folder.clear();
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        match name.trim() {
            _ if !inside => {}
            "SubRep" => folder = text::folder(value),
            "ImgNum" => {}
            name => import.add(name, read(name, &folder, value))?,
        }
    }
    if found {
        Ok(import)
    } else {
        Err(Error::NotThisFormat)
    }
}

/// The value is `prefix#icon#type%field%field...#terminal settings#...`.
fn read(name: &str, folder: &str, value: &str) -> Result<Session, Reason> {
    let settings = value.split('#').nth(2).ok_or(Reason::Invalid)?;
    let fields: Vec<&str> = settings.split('%').collect();
    let get = |at: usize| {
        let mut field = fields.get(at).copied().unwrap_or("").trim().to_owned();
        for (from, to) in ESCAPES {
            if field.contains(from) {
                field = field.replace(from, to);
            }
        }
        field
    };
    // -1 and empty both mean not set.
    let set = |at: usize| !matches!(get(at).as_str(), "" | "0" | "-1");
    let ssh = match get(0).as_str() {
        "0" => true,
        "1" => false,
        _ => return Err(Reason::Unsupported),
    };
    let host = text::host(&get(1))?;
    let port = text::port(&get(2))?;
    let user = text::user(&get(3))?;
    let mut key = None;
    let mut dropped = Vec::new();
    let target = if ssh {
        let bad_key;
        (key, bad_key) = text::key(&get(14));
        if set(7) {
            dropped.push(Dropped::Command);
        }
        if set(8) {
            dropped.push(Dropped::JumpHost);
        }
        if set(20) {
            dropped.push(Dropped::Proxy);
        }
        if bad_key {
            dropped.push(Dropped::Key);
        }
        Target::Ssh { host, port }
    } else {
        Target::Telnet { host, port }
    };
    Ok(Session {
        name: text::name(name),
        folder: folder.to_owned(),
        target,
        user,
        key,
        dropped,
    })
}
