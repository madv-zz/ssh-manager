//! `PuTTY`: an export of its registry key (`.reg`) and the files in
//! `~/.putty/sessions`.
//!
//! Its "Default Settings" entry is not a session and is left out.

use std::collections::BTreeMap;

use crate::{Dropped, Error, Import, Reason, Session, Target, text};

const DEFAULTS: &str = "Default Settings";
/// The registry path above the session names, in lower case.
const SESSIONS: &str = "\\software\\simontatham\\putty\\sessions\\";

/// Value names in lower case, numbers written out in decimal.
type Values = BTreeMap<String, String>;

/// A `.reg` file as `regedit` or `reg export` writes it.
pub fn reg(bytes: &[u8]) -> Result<Import, Error> {
    let content = text::decode_file(bytes)?;
    let mut lines = content.lines().map(str::trim);
    let header = lines.by_ref().find(|line| !line.is_empty()).unwrap_or("");
    if !header.starts_with("Windows Registry Editor") && header != "REGEDIT4" {
        return Err(Error::NotThisFormat);
    }
    let mut import = Import::default();
    let mut current: Option<(String, Values)> = None;
    for line in lines {
        if let Some(rest) = line.strip_prefix('[') {
            finish(&mut import, current.take())?;
            current = rest
                .strip_suffix(']')
                .and_then(section)
                .map(|name| (name, Values::new()));
        } else if let Some((_, values)) = &mut current
            && let Some((name, value)) = assignment(line)
        {
            values.insert(name.to_ascii_lowercase(), value);
        }
    }
    finish(&mut import, current)?;
    Ok(import)
}

/// One file from `~/.putty/sessions`. `file_name` is its name, which is the
/// session name.
pub fn session_file(file_name: &str, bytes: &[u8]) -> Result<Import, Error> {
    let content = text::decode_file(bytes)?;
    let values: Values = content
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
        .collect();
    if !values.contains_key("hostname") && !values.contains_key("protocol") {
        return Err(Error::NotThisFormat);
    }
    let mut import = Import::default();
    finish(&mut import, Some((unescape_name(file_name), values)))?;
    Ok(import)
}

/// Sessions as read from the registry itself: for each the name of its key and
/// its values, numbers written out in decimal.
///
/// # Errors
/// When there are too many sessions.
pub fn stored<I>(sessions: I) -> Result<Import, Error>
where
    I: IntoIterator<Item = (String, Vec<(String, String)>)>,
{
    let mut import = Import::default();
    for (key, values) in sessions {
        let values = values
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect();
        finish(&mut import, Some((unescape_name(&key), values)))?;
    }
    Ok(import)
}

/// The session name, if the registry key is directly one session.
fn section(key: &str) -> Option<String> {
    let at = key.to_ascii_lowercase().find(SESSIONS)?;
    // Lower casing ASCII keeps every position.
    let name = key.get(at + SESSIONS.len()..)?;
    (!name.is_empty() && !name.contains('\\')).then(|| unescape_name(name))
}

/// `PuTTY` writes awkward bytes in session names as `%XX`.
pub(crate) fn unescape_name(name: &str) -> String {
    let mut bytes = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let hex = |b: u8| char::from(b).to_digit(16);
        match tail {
            [high, low, after @ ..] if first == b'%' => {
                if let (Some(high), Some(low)) = (hex(*high), hex(*low)) {
                    // Two hex digits always fit a byte.
                    bytes.push((high * 16 + low) as u8);
                    rest = after;
                    continue;
                }
            }
            _ => {}
        }
        bytes.push(first);
        rest = tail;
    }
    text::decode(&bytes)
}

/// `"name"="text"` or `"name"=dword:0000001f`. Other value types are not used.
pub(crate) fn assignment(line: &str) -> Option<(String, String)> {
    let (name, rest) = quoted(line)?;
    let rest = rest.strip_prefix('=')?;
    if let Some(hex) = rest.strip_prefix("dword:") {
        let number = u32::from_str_radix(hex, 16).ok()?;
        return Some((name, number.to_string()));
    }
    let (value, _) = quoted(rest)?;
    Some((name, value))
}

/// A string in quotes with `\` before quotes and backslashes, and what follows.
fn quoted(line: &str) -> Option<(String, &str)> {
    let mut chars = line.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, line.get(at + 2..)?)),
            '\\' => out.push(chars.next()?.1),
            _ => out.push(c),
        }
    }
    None
}

fn finish(import: &mut Import, entry: Option<(String, Values)>) -> Result<(), Error> {
    match entry {
        Some((name, values)) if name != DEFAULTS && !values.is_empty() => {
            import.add(&name, read(&name, &values))
        }
        _ => Ok(()),
    }
}

fn read(name: &str, values: &Values) -> Result<Session, Reason> {
    let get = |key: &str| values.get(key).map_or("", |value| value.trim());
    let set = |key: &str| !matches!(get(key), "" | "0");
    let mut user = get("username");
    let mut address = get("hostname");
    // `user@host` in the host field goes before the user field.
    if let Some((before, after)) = address.rsplit_once('@') {
        (user, address) = (before, after);
    }
    let target = match get("protocol") {
        "" | "ssh" => Target::Ssh {
            host: text::host(address)?,
            port: text::port(get("portnumber"))?,
        },
        "telnet" => Target::Telnet {
            host: text::host(address)?,
            port: text::port(get("portnumber"))?,
        },
        "serial" => Target::Serial {
            line: text::serial_line(get("serialline"))?,
            baud: get("serialspeed").parse().ok().filter(|&baud| baud > 0),
        },
        _ => return Err(Reason::Unsupported),
    };
    let (key, bad_key) = text::key(get("publickeyfile"));
    let mut dropped = Vec::new();
    // `ProxyType` is the name older versions used.
    if set("proxymethod") || set("proxytype") {
        dropped.push(Dropped::Proxy);
    }
    if set("portforwardings") {
        dropped.push(Dropped::Forwarding);
    }
    if set("remotecommand") {
        dropped.push(Dropped::Command);
    }
    if bad_key {
        dropped.push(Dropped::Key);
    }
    Ok(Session {
        name: text::name(name),
        folder: String::new(),
        target,
        user: text::user(user)?,
        key,
        dropped,
    })
}
