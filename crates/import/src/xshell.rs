//! Xshell: one `.xsh` file per session, folders as directories. An exported
//! `.xts` file is a zip of these and has to be unpacked first.
//!
//! Only the settings named here are looked at; everything else in the file,
//! including stored passwords, is passed over. Serial sessions are reported
//! as not supported: the file holds numbers whose meaning is not documented.

use crate::{Dropped, Error, Import, Reason, Session, Target, text};

#[derive(Default)]
struct Settings<'a> {
    protocol: &'a str,
    host: &'a str,
    port: &'a str,
    user: &'a str,
    key: &'a str,
    forwards: &'a str,
    command: &'a str,
    proxy: &'a str,
}

/// `path` is where the file is below the sessions directory, such as
/// `Lab/switch.xsh`. It gives the folder and the name.
pub fn xsh(path: &str, bytes: &[u8]) -> Result<Import, Error> {
    let content = text::decode_file(bytes)?;
    let mut settings = Settings::default();
    let mut section = "";
    let mut found = false;
    for line in content.lines() {
        if let Some(rest) = line.trim().strip_prefix('[') {
            section = rest.strip_suffix(']').unwrap_or("");
            found |= section == "CONNECTION";
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let slot = match (section, name.trim()) {
            ("CONNECTION", "Protocol") => &mut settings.protocol,
            ("CONNECTION", "Host") => &mut settings.host,
            ("CONNECTION", "Port") => &mut settings.port,
            ("CONNECTION:AUTHENTICATION", "UserName") => &mut settings.user,
            ("CONNECTION:AUTHENTICATION", "UserKey") => &mut settings.key,
            ("CONNECTION:SSH", "FwdReqCount") => &mut settings.forwards,
            ("CONNECTION:SSH", "RemoteCommand") => &mut settings.command,
            ("CONNECTION:PROXY", "Proxy") => &mut settings.proxy,
            _ => continue,
        };
        *slot = value.trim();
    }
    if !found {
        return Err(Error::NotThisFormat);
    }
    let (folder, file) = path.rsplit_once(['\\', '/']).unwrap_or(("", path));
    let stem = file
        .rsplit_once('.')
        .filter(|(_, extension)| extension.eq_ignore_ascii_case("xsh"))
        .map_or(file, |(stem, _)| stem);
    let mut import = Import::default();
    import.add(stem, read(stem, folder, &settings))?;
    Ok(import)
}

fn read(name: &str, folder: &str, settings: &Settings) -> Result<Session, Reason> {
    let ssh = if settings.protocol.eq_ignore_ascii_case("SSH") {
        true
    } else if settings.protocol.eq_ignore_ascii_case("TELNET") {
        false
    } else {
        return Err(Reason::Unsupported);
    };
    let host = text::host(settings.host)?;
    let port = text::port(settings.port)?;
    let mut key = None;
    let mut dropped = Vec::new();
    if !settings.proxy.is_empty() {
        dropped.push(Dropped::Proxy);
    }
    let target = if ssh {
        let bad_key;
        (key, bad_key) = text::key(settings.key);
        if !matches!(settings.forwards, "" | "0") {
            dropped.push(Dropped::Forwarding);
        }
        if !settings.command.is_empty() {
            dropped.push(Dropped::Command);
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
        folder: text::folder(folder),
        target,
        user: text::user(settings.user)?,
        key,
        dropped,
    })
}
