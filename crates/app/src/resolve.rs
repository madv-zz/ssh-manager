//! From what was asked and the SSH configuration to the steps of a connection.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use hostlist::ssh_config::{Config, Context, Settings, expand_home};
use ssh::{KeepAlive, Policy, Security};

use crate::cli::{Target, destination_of};
use crate::console_session;
use crate::date;
use crate::lang::fill;
use crate::prefs::Language;
use crate::profiles::{self, HostProfile, Shown};
use crate::storage::{Exception, StoredKey, StoredPassword};
use crate::tunnels::{self, Configured};

const MAX_JUMPS: usize = 8;

/// The user's surroundings; tests use their own.
#[derive(Clone, Debug)]
pub struct Environment {
    pub home: PathBuf,
    pub local_user: String,
    /// The value of `SSH_AUTH_SOCK`.
    pub agent: Option<String>,
    /// For the messages of a connection.
    pub language: Language,
    /// Host keys remembered by this program, besides the files of the user.
    pub known_hosts: String,
    /// Keys from the vault.
    pub keys: Vec<StoredKey>,
    pub passwords: Vec<StoredPassword>,
    pub exceptions: Vec<Exception>,
    pub vnc_exceptions: Vec<Exception>,
    /// Defaults from the vault for what a host leaves open.
    pub profiles: Vec<HostProfile>,
    /// How the destination was picked.
    pub shown: Shown,
    /// The user chose to have `~/.ssh/config` used.
    pub read_ssh_config: bool,
}

impl Environment {
    /// The SSH configuration to read; a file that does not exist when the
    /// user did not choose it.
    pub fn ssh_config_file(&self) -> PathBuf {
        if self.read_ssh_config {
            self.home.join(".ssh").join("config")
        } else {
            PathBuf::new()
        }
    }

    pub fn of_this_user() -> Self {
        let variable = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let (home, user) = if cfg!(windows) {
            ("USERPROFILE", "USERNAME")
        } else {
            ("HOME", "USER")
        };
        Self {
            home: variable(home).unwrap_or_default().into(),
            local_user: variable(user).unwrap_or_default(),
            agent: variable("SSH_AUTH_SOCK"),
            language: Language::of_this_system(),
            known_hosts: String::new(),
            keys: Vec::new(),
            passwords: Vec::new(),
            exceptions: Vec::new(),
            vnc_exceptions: Vec::new(),
            profiles: Vec::new(),
            shown: Shown::default(),
            read_ssh_config: false,
        }
    }
}

/// One server on the way.
#[derive(Debug)]
pub struct Hop {
    /// As named by the user or in `ProxyJump`.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_files: Vec<PathBuf>,
    pub identities_only: bool,
    /// Vault keys tried before and after the identity files.
    pub keys_first: Vec<StoredKey>,
    pub keys_after: Vec<StoredKey>,
    /// The stored password for this host and user.
    pub password: Option<StoredPassword>,
    /// Without a password for this port: the other port there is one for.
    pub password_elsewhere: Option<u16>,
    /// Old algorithms that are asked for without a valid exception.
    pub needs_exception: Vec<String>,
    /// Where the SSH agent listens, if it may be used.
    pub agent: Option<String>,
    pub security: Security,
    pub keepalive: KeepAlive,
    /// Content of the `known_hosts` files, and the name to look up in it.
    pub known_hosts: String,
    pub known_as: (String, u16),
}

#[derive(Debug)]
pub struct Plan {
    /// Jump hosts first, the destination last.
    pub hops: Vec<Hop>,
    /// Reaches the first hop instead of a TCP connection.
    pub proxy_command: Option<String>,
    /// Options in the configuration that this program does not apply.
    pub unused: Vec<String>,
    /// The forwards of the destination; none is started by itself.
    pub forwards: Vec<Configured>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Problem {
    /// Commands from the configuration that need a yes before going on.
    Approval(Vec<String>),
    Invalid(String),
}

/// Work out the connection. Only commands in `approved` are ever run.
pub fn plan(
    target: &Target,
    environment: &Environment,
    approved: &HashSet<String>,
) -> Result<Plan, Problem> {
    plan_refusing(target, environment, approved, &HashSet::new())
}

/// Like [`plan`], after the user turned down `refused`: a `Match exec` block
/// with such a command is left out. A refused proxy command is still asked
/// for, as there is no way around it.
pub fn plan_refusing(
    target: &Target,
    environment: &Environment,
    approved: &HashSet<String>,
    refused: &HashSet<String>,
) -> Result<Plan, Problem> {
    let pending = RefCell::new(Vec::new());
    let exec = |command: &str| {
        if approved.contains(command) {
            Some(run_check(command))
        } else if refused.contains(command) {
            None
        } else {
            let mut pending = pending.borrow_mut();
            if !pending.iter().any(|p| p == command) {
                pending.push(command.to_owned());
            }
            None
        }
    };
    let config = Config {
        file: environment.ssh_config_file(),
        context: Context {
            home: environment.home.clone(),
            local_user: environment.local_user.clone(),
        },
        exec: &exec,
    };

    // A list names SSH servers. It must not open a serial line or telnet.
    if target.listed.is_some() && console_session::address(&target.host).is_some() {
        let texts = environment.language.texts();
        return Err(Problem::Invalid(texts.listed_not_ssh.to_owned()));
    }
    let mut hops = Vec::new();
    let proxy = add(&config, environment, target, &mut hops, 0)?;
    let proxy = proxy
        .map(|command| command_line(&command, &hops[0], environment.language))
        .transpose()?;

    let settings = config.lookup(&target.host, target.user.as_deref(), target.port);
    let forwards = tunnels::configured(&settings);
    let notes = settings.notes;
    let mut pending = pending.into_inner();
    if let Some(command) = &proxy
        && !approved.contains(command)
    {
        pending.push(command.clone());
    }
    if !pending.is_empty() {
        return Err(Problem::Approval(pending));
    }
    let mut unused: Vec<String> = Vec::new();
    for note in notes {
        let name = note.text.split([' ', '\t', '=']).next().unwrap_or_default();
        if !unused.iter().any(|u| u.eq_ignore_ascii_case(name)) {
            unused.push(name.to_owned());
        }
    }
    Ok(Plan {
        forwards,
        unused,
        hops,
        proxy_command: proxy,
    })
}

/// Add the jump hosts of `target` and then `target` itself. Returns the proxy
/// command that reaches the first hop.
fn add(
    config: &Config<'_>,
    environment: &Environment,
    target: &Target,
    hops: &mut Vec<Hop>,
    depth: usize,
) -> Result<Option<String>, Problem> {
    if depth > MAX_JUMPS {
        let texts = environment.language.texts();
        return Err(Problem::Invalid(texts.too_many_jumps.to_owned()));
    }
    let settings = config.lookup(&target.host, target.user.as_deref(), target.port);
    let mut proxy = settings.proxy_command.clone().filter(|c| c != "none");
    // The jump host of a list takes the place of the configured way there.
    let listed = target.listed.as_ref().and_then(|l| l.jump.clone());
    if listed.is_some() {
        proxy = None;
    }
    if listed
        .as_ref()
        .is_some_and(|j| j.split(',').count() > MAX_JUMPS)
    {
        let texts = environment.language.texts();
        return Err(Problem::Invalid(texts.too_many_jumps.to_owned()));
    }
    let configured = settings.proxy_jump.clone().filter(|j| j != "none");
    if let Some(jumps) = listed.or(configured) {
        for (index, jump) in jumps.split(',').enumerate() {
            let jump = jump_target(jump).ok_or_else(|| {
                let texts = environment.language.texts();
                Problem::Invalid(fill(texts.bad_jump, &[&format!("{jump:?}")]))
            })?;
            if index == 0 {
                // The first one is reached the way its own settings say.
                proxy = add(config, environment, &jump, hops, depth + 1)?;
            } else {
                let settings = config.lookup(&jump.host, jump.user.as_deref(), jump.port);
                hops.push(hop(environment, &jump, &settings, None)?);
            }
        }
        hops.push(hop(
            environment,
            target,
            &settings,
            shown(environment, depth),
        )?);
        return Ok(proxy);
    }
    hops.push(hop(
        environment,
        target,
        &settings,
        shown(environment, depth),
    )?);
    Ok(proxy)
}

/// Only the destination was picked from the list; jump hosts were not.
fn shown(environment: &Environment, depth: usize) -> Option<&Shown> {
    (depth == 0).then_some(&environment.shown)
}

/// `[user@]host[:port]`, with brackets around an IPv6 address with a port.
pub(crate) fn jump_target(text: &str) -> Option<Target> {
    destination_of(text.trim().trim_start_matches("ssh://"))
}

fn hop(
    environment: &Environment,
    target: &Target,
    settings: &Settings,
    shown: Option<&Shown>,
) -> Result<Hop, Problem> {
    let host = settings
        .host_name
        .clone()
        .unwrap_or_else(|| target.host.clone());
    let port = settings.port.unwrap_or(22);
    // What the configuration leaves open, a profile may fill in.
    let (name, listed_tag) = shown.map_or(("", ""), |s| (&s.name, &s.tag));
    let profile_tag = settings
        .tag
        .as_deref()
        .filter(|tag| !tag.is_empty())
        .unwrap_or(listed_tag);
    let known = [name, &target.host, &host];
    let defaults = profiles::defaults(&environment.profiles, &known, profile_tag);
    let user = settings
        .user
        .clone()
        .or_else(|| defaults.user.map(str::to_owned))
        .unwrap_or_else(|| environment.local_user.clone());
    let home = &environment.home;
    let path = |text: &str| expand(text, environment, &host, &user);

    let identity_files: Vec<PathBuf> = if let Some(key) = &target.key {
        vec![key.clone()]
    } else if settings.identity_files.is_empty() {
        ["id_ed25519", "id_ecdsa", "id_rsa"]
            .iter()
            .map(|name| home.join(".ssh").join(name))
            .filter(|path| path.is_file())
            .collect()
    } else {
        settings.identity_files.iter().map(|f| path(f)).collect()
    };
    let agent = agent_address(
        settings.identity_agent.as_deref(),
        environment.agent.as_deref(),
        cfg!(windows),
    )
    .map(|socket| match settings.identity_agent.as_deref() {
        // Only a path written in the configuration has `%` fields and `~`.
        None | Some("SSH_AUTH_SOCK") => socket,
        Some(_) => path(&socket).to_string_lossy().into_owned(),
    });

    let files = known_hosts_files(environment, &host, &user, settings);
    let known_as = match &settings.host_key_alias {
        // An alias is looked up as written, whatever the port.
        Some(alias) => (alias.clone(), 22),
        None => (host.clone(), port),
    };

    let tag = settings.tag.clone().unwrap_or_default();
    let mut keys_first = keys_for(&environment.keys, &target.host, &tag);
    let mut keys_after: Vec<StoredKey> = environment
        .keys
        .iter()
        .filter(|key| key.hosts.trim().is_empty())
        .cloned()
        .collect();
    // The key of a profile only when the host and the configuration name none.
    if target.key.is_none()
        && settings.identity_files.is_empty()
        && let Some(wanted) = defaults.key
        && let Some(key) = environment.keys.iter().find(|key| key.name == wanted)
        && !keys_first.contains(key)
    {
        keys_after.retain(|other| other != key);
        keys_first.push(key.clone());
    }
    let excepted = excepted(environment, &target.host, &tag);
    let mut configured = security(settings);
    // What a list names counts as if configured: nothing without an exception.
    if let Some(listed) = &target.listed {
        configured
            .allow_old
            .extend(listed.allow_old.iter().cloned());
    }
    let named = named(&environment.exceptions, &target.host, &tag);
    let (security, needs_exception) = allowed(configured, excepted, named);
    let (password, password_elsewhere) =
        password_for(&environment.passwords, &target.host, &tag, &user, port);
    Ok(Hop {
        name: target.host.clone(),
        host,
        port,
        password,
        password_elsewhere,
        user,
        identity_files,
        identities_only: settings.identities_only.unwrap_or(false) || target.key.is_some(),
        agent,
        security,
        needs_exception,
        keepalive: KeepAlive::configured(
            settings.server_alive_interval,
            settings.server_alive_count_max,
        ),
        known_hosts: known_hosts(&files, environment.language)? + &environment.known_hosts,
        known_as,
        keys_first,
        keys_after,
    })
}

/// Stands for `PuTTY`'s agent, which has no socket to name.
pub const PAGEANT: &str = "pageant";

/// The agent to use. On Windows, where `SSH_AUTH_SOCK` is usually not set,
/// Pageant is asked when nothing else is named.
pub fn agent_address(
    configured: Option<&str>,
    environment: Option<&str>,
    windows: bool,
) -> Option<String> {
    match configured {
        Some("none") => None,
        Some("SSH_AUTH_SOCK") | None => environment
            .map(str::to_owned)
            .or_else(|| windows.then(|| PAGEANT.to_owned())),
        Some(socket) => Some(socket.to_owned()),
    }
}

/// A file name from the configuration with its `%` fields filled in.
fn expand(text: &str, environment: &Environment, host: &str, user: &str) -> PathBuf {
    let home = &environment.home;
    let text = text
        .replace("%d", &home.to_string_lossy())
        .replace("%h", host)
        .replace("%r", user)
        .replace("%u", &environment.local_user);
    PathBuf::from(expand_home(&text, home))
}

fn known_hosts_files(
    environment: &Environment,
    host: &str,
    user: &str,
    settings: &Settings,
) -> Vec<PathBuf> {
    if settings.known_hosts_files.is_empty() {
        ["known_hosts", "known_hosts2"]
            .iter()
            .map(|name| environment.home.join(".ssh").join(name))
            .collect()
    } else {
        settings
            .known_hosts_files
            .iter()
            .map(|file| expand(file, environment, host, user))
            .collect()
    }
}

/// Every `known_hosts` file that a connection to one of `hosts` could read:
/// those of each host here, and of each host the SSH configuration names, as
/// an alias may lead to the same machine. No command is run for this.
pub fn every_known_hosts_file(environment: &Environment, hosts: &[&str]) -> Vec<PathBuf> {
    let exec = |_: &str| None;
    let config = Config {
        file: environment.ssh_config_file(),
        context: Context {
            home: environment.home.clone(),
            local_user: environment.local_user.clone(),
        },
        exec: &exec,
    };
    let mut files = known_hosts_files(environment, "", "", &Settings::default());
    let mut add = |name: &str, settings: &Settings| {
        let host = settings.host_name.as_deref().unwrap_or(name);
        let user = settings.user.as_deref().unwrap_or(&environment.local_user);
        for file in known_hosts_files(environment, host, user, settings) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
    };
    for (name, _, settings) in config.hosts() {
        add(&name, &settings);
    }
    for host in hosts {
        add(host, &config.lookup(host, None, None));
    }
    files
}

/// Old algorithms the user's own configuration names for this host.
fn security(settings: &Settings) -> Security {
    let lists = [
        &settings.kex_algorithms,
        &settings.host_key_algorithms,
        &settings.ciphers,
        &settings.macs,
        &settings.public_key_algorithms,
    ];
    let allow_old = lists
        .into_iter()
        .flatten()
        // A list starting with `-` removes algorithms.
        .filter(|list| !list.starts_with('-'))
        .flat_map(|list| list.trim_start_matches(['+', '^']).split(','))
        .map(str::to_owned)
        .collect();
    Security {
        policy: Policy::Strict,
        allow_old,
    }
}

/// Whether an exception that has not ended names this host.
pub fn excepted(environment: &Environment, host: &str, tag: &str) -> bool {
    current(&environment.exceptions, host, tag)
}

/// The same for the VNC password, which has a list of its own.
pub fn vnc_excepted(environment: &Environment, host: &str, tag: &str) -> bool {
    current(&environment.vnc_exceptions, host, tag)
}

/// An exception for some algorithms only does not count.
fn current(exceptions: &[Exception], host: &str, tag: &str) -> bool {
    valid(exceptions, host, tag).any(|e| e.algorithms.is_empty())
}

/// The old algorithms that exceptions for this host name.
fn named(exceptions: &[Exception], host: &str, tag: &str) -> Vec<String> {
    valid(exceptions, host, tag)
        .flat_map(|e| e.algorithms.iter().cloned())
        .filter(|name| ssh::is_old(name))
        .collect()
}

fn valid<'a>(
    exceptions: &'a [Exception],
    host: &'a str,
    tag: &'a str,
) -> impl Iterator<Item = &'a Exception> {
    let today = date::date(date::now());
    exceptions
        .iter()
        .filter(move |e| names(&e.hosts, host, tag) && date::is_date(&e.until) && e.until >= today)
}

/// Old algorithms only with an exception. With one that names none and nothing
/// named in the configuration, all old ones are offered; else only what the
/// exceptions cover.
fn allowed(
    mut configured: Security,
    excepted: bool,
    named: Vec<String>,
) -> (Security, Vec<String>) {
    let mut asked: Vec<String> = configured
        .allow_old
        .iter()
        .filter(|name| ssh::is_old(name))
        .cloned()
        .collect();
    asked.sort();
    asked.dedup();
    match (excepted, asked.is_empty()) {
        (true, false) => {
            configured.allow_old.extend(named);
            (configured, Vec::new())
        }
        (true, true) => (Policy::Legacy.into(), Vec::new()),
        (false, _) => {
            asked.retain(|name| !named.contains(name));
            let mut security = Security::from(Policy::Strict);
            security.allow_old = named;
            (security, asked)
        }
    }
}

/// The password for this port, or else the other port there is one for.
fn password_for(
    stored: &[StoredPassword],
    host: &str,
    tag: &str,
    user: &str,
    port: u16,
) -> (Option<StoredPassword>, Option<u16>) {
    let mut fitting = stored
        .iter()
        .filter(|p| names(&p.hosts, host, tag) && (p.user.is_empty() || p.user == user));
    let found = fitting
        .clone()
        .find(|p| p.port == Some(port))
        .or_else(|| fitting.clone().find(|p| p.port.is_none()));
    let elsewhere = match found {
        Some(_) => None,
        None => fitting.find_map(|p| p.port),
    };
    (found.cloned(), elsewhere)
}

/// Whether a list of patterns names this host, by its name or, written as
/// `tag:pattern`, by its tag. An empty list names none.
pub(crate) fn names(patterns: &str, host: &str, tag: &str) -> bool {
    let patterns = || patterns.split([' ', ',']).filter(|p| !p.is_empty());
    let by_name = patterns().filter(|p| !p.starts_with("tag:"));
    let by_tag = patterns().filter_map(|p| p.strip_prefix("tag:"));
    hostlist::matches_list(by_name, host)
        || (!tag.is_empty() && hostlist::matches_list(by_tag, tag))
}

/// The keys that name this host.
fn keys_for(keys: &[StoredKey], host: &str, tag: &str) -> Vec<StoredKey> {
    let named = |key: &&StoredKey| names(&key.hosts, host, tag);
    keys.iter().filter(named).cloned().collect()
}

fn known_hosts(files: &[PathBuf], language: Language) -> Result<String, Problem> {
    let mut text = String::new();
    for file in files {
        let content = read_known_hosts(file).map_err(|_| {
            let name = file.display().to_string();
            Problem::Invalid(fill(language.texts().known_hosts_unreadable, &[&name]))
        })?;
        text.push_str(&content);
        text.push('\n');
    }
    Ok(text)
}

/// A file that is not there holds nothing; one that cannot be read is an error.
/// A byte that is not UTF-8, as in a comment, spoils only its own line.
pub fn read_known_hosts(file: &Path) -> std::io::Result<String> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// Fill in `%h`, `%n`, `%p` and `%r`. Names that a shell would read as more than a
/// name are refused.
fn command_line(command: &str, hop: &Hop, language: Language) -> Result<String, Problem> {
    let plain = |text: &str| {
        !text.starts_with('-')
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || "._-:@%+,".contains(c))
    };
    if !plain(&hop.host) || !plain(&hop.user) {
        let texts = language.texts();
        return Err(Problem::Invalid(texts.unsafe_name.to_owned()));
    }
    let mut out = String::new();
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('h') => out.push_str(&hop.host),
            Some('n') if plain(&hop.name) => out.push_str(&hop.name),
            Some('n') => {
                let texts = language.texts();
                return Err(Problem::Invalid(texts.unsafe_name.to_owned()));
            }
            Some('p') => out.push_str(&hop.port.to_string()),
            Some('r') => out.push_str(&hop.user),
            Some('%') | None => out.push('%'),
            Some(other) => out.extend(['%', other]),
        }
    }
    Ok(out)
}

/// The shell that runs commands from the configuration.
pub fn shell(command: &str) -> (&'static str, [&str; 2]) {
    if cfg!(windows) {
        ("cmd", ["/C", command])
    } else {
        ("/bin/sh", ["-c", command])
    }
}

/// Without this a console program we start opens a window of its own when we
/// have no console ourselves.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run_check(command: &str) -> bool {
    let (program, args) = shell(command);
    let mut check = std::process::Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut check, CREATE_NO_WINDOW);
    check
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[test]
    fn a_remembered_password_stays_with_its_port() {
        let entry = |port| StoredPassword {
            hosts: "sw1".to_owned(),
            user: "ann".to_owned(),
            password: Default::default(),
            port,
        };
        let find = |stored: &[StoredPassword], port| {
            let (found, elsewhere) = password_for(stored, "sw1", "", "ann", port);
            (found.map(|p| p.port), elsewhere)
        };
        let kept = [entry(Some(22))];
        assert_eq!(find(&kept, 22), (Some(Some(22)), None));
        assert_eq!(find(&kept, 2222), (None, Some(22)));
        // Typed in by hand: for any port, but one for this port goes first.
        let both = [entry(None), entry(Some(22))];
        assert_eq!(find(&both, 22), (Some(Some(22)), None));
        assert_eq!(find(&both, 2222), (Some(None), None));
    }
}
