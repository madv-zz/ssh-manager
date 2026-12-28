//! Reading OpenSSH client configuration. Nothing is ever written, and no
//! command from the file runs without the caller's approval.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::glob;

/// Includes deeper than this are a loop.
const MAX_DEPTH: usize = 16;
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// One option line that applies to nothing we know, or could not be used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub file: PathBuf,
    pub line: usize,
    pub text: String,
}

/// The settings for one host.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    pub identities_only: Option<bool>,
    pub identity_agent: Option<String>,
    pub tag: Option<String>,
    pub host_key_alias: Option<String>,
    pub known_hosts_files: Vec<String>,
    pub proxy_jump: Option<String>,
    pub proxy_command: Option<String>,
    pub kex_algorithms: Option<String>,
    pub host_key_algorithms: Option<String>,
    pub ciphers: Option<String>,
    pub macs: Option<String>,
    pub public_key_algorithms: Option<String>,
    /// `ServerAliveInterval` in seconds and `ServerAliveCountMax`.
    pub server_alive_interval: Option<u32>,
    pub server_alive_count_max: Option<u32>,
    pub local_forwards: Vec<String>,
    pub remote_forwards: Vec<String>,
    pub dynamic_forwards: Vec<String>,
    /// Options that were not applied.
    pub notes: Vec<Note>,
}

/// Who is asking, for `%` tokens, `~` and `Match user`.
#[derive(Clone, Debug)]
pub struct Context {
    pub home: PathBuf,
    pub local_user: String,
}

/// Where to read and what may run.
pub struct Config<'a> {
    pub file: PathBuf,
    pub context: Context,
    /// Decides whether the command of a `Match exec` may run, and whether it
    /// succeeded. `None` means not allowed: the block then does not apply.
    pub exec: &'a dyn Fn(&str) -> Option<bool>,
}

/// File contents already read.
type Cache = HashMap<PathBuf, Option<Rc<str>>>;

struct Lookup<'a, 'b> {
    cache: &'a mut Cache,
    config: &'a Config<'b>,
    /// The name as typed.
    original: &'a str,
    given_user: Option<&'a str>,
    settings: Settings,
    final_pass: bool,
    wants_final: bool,
}

impl Config<'_> {
    /// The settings for `host`. Values given by the caller come first, like
    /// options on the `ssh` command line.
    pub fn lookup(&self, host: &str, user: Option<&str>, port: Option<u16>) -> Settings {
        self.cached_lookup(host, user, port, &mut Cache::new())
    }

    /// Every named host with its settings and the file that names it.
    pub fn hosts(&self) -> Vec<(String, PathBuf, Settings)> {
        let mut cache = Cache::new();
        self.host_names()
            .into_iter()
            .map(|(name, file)| {
                let settings = self.cached_lookup(&name, None, None, &mut cache);
                (name, file, settings)
            })
            .collect()
    }

    fn cached_lookup(
        &self,
        host: &str,
        user: Option<&str>,
        port: Option<u16>,
        cache: &mut Cache,
    ) -> Settings {
        let mut lookup = Lookup {
            cache,
            config: self,
            original: host,
            given_user: user,
            settings: Settings {
                user: user.map(str::to_owned),
                port,
                ..Settings::default()
            },
            final_pass: false,
            wants_final: false,
        };
        lookup.file(&self.file, true, false, 0);
        if lookup.wants_final {
            // As OpenSSH does: read again, keeping what is already set.
            lookup.final_pass = true;
            lookup.settings.notes.clear();
            lookup.file(&self.file, true, false, 0);
        }
        let mut settings = lookup.settings;
        if let Some(name) = &settings.host_name {
            settings.host_name = Some(name.replace("%h", host).replace("%%", "%"));
        }
        settings
    }

    /// The names that can be offered in a host list: every `Host` pattern
    /// without wildcards, in the order of the files.
    pub fn host_names(&self) -> Vec<(String, PathBuf)> {
        let mut names = Vec::new();
        self.collect(&self.file, 0, &mut names);
        let mut seen = std::collections::HashSet::new();
        names.retain(|(name, _): &(String, PathBuf)| seen.insert(name.clone()));
        names
    }

    fn collect(&self, file: &Path, depth: usize, names: &mut Vec<(String, PathBuf)>) {
        let Some(text) = read(file) else { return };
        for line in text.lines() {
            let Some((keyword, args)) = split(line) else {
                continue;
            };
            if keyword == "host" {
                for name in args {
                    if !name.contains(['*', '?', '!']) {
                        names.push((name, file.to_path_buf()));
                    }
                }
            } else if keyword == "include" && depth < MAX_DEPTH {
                for pattern in args {
                    for included in glob::expand(&self.included(&pattern)) {
                        self.collect(&included, depth + 1, names);
                    }
                }
            }
        }
    }

    /// Relative includes are relative to `~/.ssh`.
    fn included(&self, pattern: &str) -> PathBuf {
        let path = PathBuf::from(expand_home(pattern, &self.context.home));
        if path.is_absolute() {
            path
        } else {
            self.context.home.join(".ssh").join(path)
        }
    }
}

impl Lookup<'_, '_> {
    /// Read one file. `active` says whether lines apply at its start; `never`
    /// that it was included from a block that does not apply.
    fn file(&mut self, path: &Path, mut active: bool, never: bool, depth: usize) {
        let cached = self
            .cache
            .entry(path.to_path_buf())
            .or_insert_with(|| read(path).map(Rc::from));
        let Some(text) = cached.clone() else { return };
        for (index, line) in text.lines().enumerate() {
            let Some((keyword, args)) = split(line) else {
                continue;
            };
            match keyword.as_str() {
                "host" => {
                    active = !never
                        && glob::matches_list(args.iter().map(String::as_str), self.original);
                }
                "match" => active = self.matching(&args) && !never,
                "include" => {
                    if depth >= MAX_DEPTH {
                        self.note(path, index, line);
                        continue;
                    }
                    for pattern in &args {
                        for included in glob::expand(&self.config.included(pattern)) {
                            self.file(&included, active, never || !active, depth + 1);
                        }
                    }
                }
                _ if active && !self.apply(&keyword, &args, line) => {
                    self.note(path, index, line);
                }
                _ => {}
            }
        }
    }

    fn note(&mut self, file: &Path, index: usize, text: &str) {
        self.settings.notes.push(Note {
            file: file.to_path_buf(),
            line: index + 1,
            text: text.trim().to_owned(),
        });
    }

    /// The host name as it stands now.
    fn host(&self) -> String {
        match &self.settings.host_name {
            Some(name) => name.replace("%h", self.original),
            None => self.original.to_owned(),
        }
    }

    fn user(&self) -> &str {
        self.settings
            .user
            .as_deref()
            .or(self.given_user)
            .unwrap_or(&self.config.context.local_user)
    }

    /// All criteria of a `Match` line must hold.
    fn matching(&mut self, args: &[String]) -> bool {
        let mut args = args.iter();
        let mut all = true;
        let mut any = false;
        while let Some(criterion) = args.next() {
            let (negated, name) = match criterion.strip_prefix('!') {
                Some(name) => (true, name),
                None => (false, criterion.as_str()),
            };
            let name = name.to_ascii_lowercase();
            any = true;
            let holds = match name.as_str() {
                "all" => true,
                "final" => {
                    self.wants_final = true;
                    self.final_pass
                }
                "canonical" => self.final_pass,
                _ => {
                    let Some(argument) = args.next() else {
                        return false;
                    };
                    let list = || argument.split(',');
                    match name.as_str() {
                        "host" => glob::matches_list(list(), &self.host()),
                        "originalhost" => glob::matches_list(list(), self.original),
                        "user" => glob::matches_list(list(), self.user()),
                        "localuser" => glob::matches_list(list(), &self.config.context.local_user),
                        "tagged" => {
                            glob::matches_list(list(), self.settings.tag.as_deref().unwrap_or(""))
                        }
                        "exec" => {
                            // Not asked when the answer no longer matters.
                            if !all {
                                continue;
                            }
                            match (self.config.exec)(&self.tokens(argument)) {
                                Some(succeeded) => succeeded,
                                None => return false,
                            }
                        }
                        // Unknown criteria never apply.
                        _ => return false,
                    }
                }
            };
            all &= holds != negated;
        }
        any && all
    }

    fn tokens(&self, text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => out.push('%'),
                Some('h') => out.push_str(&self.host()),
                Some('n') => out.push_str(self.original),
                Some('p') => out.push_str(&self.settings.port.unwrap_or(22).to_string()),
                Some('r') => out.push_str(self.user()),
                Some('u') => out.push_str(&self.config.context.local_user),
                Some('d') => out.push_str(&self.config.context.home.to_string_lossy()),
                // Left as written; OpenSSH would refuse the file.
                Some(other) => out.extend(['%', other]),
                None => out.push('%'),
            }
        }
        out
    }

    /// Store a value if it is the first. Returns false for what is not used.
    fn apply(&mut self, keyword: &str, args: &[String], line: &str) -> bool {
        let Some(first) = args.first() else {
            return false;
        };
        // Commands and forwards are kept as written.
        let rest = || rest_of(line);
        let set = |field: &mut Option<String>, value: String| {
            field.get_or_insert(value);
        };
        let s = &mut self.settings;
        match keyword {
            "hostname" => set(&mut s.host_name, first.clone()),
            "user" => set(&mut s.user, first.clone()),
            "port" => match first.parse::<u16>() {
                Ok(port) if port > 0 => {
                    s.port.get_or_insert(port);
                }
                _ => return false,
            },
            "identityfile" => {
                // The second pass of `Match final` reads lines again.
                if !s.identity_files.contains(first) {
                    s.identity_files.push(first.clone());
                }
            }
            "identitiesonly" => match first.to_ascii_lowercase().as_str() {
                "yes" | "true" => {
                    s.identities_only.get_or_insert(true);
                }
                "no" | "false" => {
                    s.identities_only.get_or_insert(false);
                }
                _ => return false,
            },
            "identityagent" => set(&mut s.identity_agent, first.clone()),
            "tag" => set(&mut s.tag, first.clone()),
            "hostkeyalias" => set(&mut s.host_key_alias, first.clone()),
            "userknownhostsfile" => {
                if s.known_hosts_files.is_empty() {
                    s.known_hosts_files = args.to_vec();
                }
            }
            "proxyjump" => {
                // ProxyJump and ProxyCommand exclude each other; first wins.
                if s.proxy_command.is_none() {
                    set(&mut s.proxy_jump, first.clone());
                }
            }
            "proxycommand" => {
                if s.proxy_jump.is_none() {
                    set(&mut s.proxy_command, rest());
                }
            }
            "serveraliveinterval" => match first.parse() {
                Ok(seconds) => {
                    s.server_alive_interval.get_or_insert(seconds);
                }
                Err(_) => return false,
            },
            "serveralivecountmax" => match first.parse() {
                Ok(count) => {
                    s.server_alive_count_max.get_or_insert(count);
                }
                Err(_) => return false,
            },
            "kexalgorithms" => set(&mut s.kex_algorithms, first.clone()),
            "hostkeyalgorithms" => set(&mut s.host_key_algorithms, first.clone()),
            "ciphers" => set(&mut s.ciphers, first.clone()),
            "macs" => set(&mut s.macs, first.clone()),
            "pubkeyacceptedalgorithms" | "pubkeyacceptedkeytypes" => {
                set(&mut s.public_key_algorithms, first.clone());
            }
            "localforward" => push_once(&mut s.local_forwards, rest()),
            "remoteforward" => push_once(&mut s.remote_forwards, rest()),
            "dynamicforward" => push_once(&mut s.dynamic_forwards, rest()),
            _ => return false,
        }
        true
    }
}

fn push_once(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn read(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn expand_home(path: &str, home: &Path) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest).to_string_lossy().into_owned(),
        None => path.to_owned(),
    }
}

/// Everything after the keyword, as written.
fn rest_of(line: &str) -> String {
    let line = line.trim();
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let rest = line[end..].trim_start();
    rest.strip_prefix('=').unwrap_or(rest).trim().to_owned()
}

/// The keyword in lower case and its arguments. Quotes group words.
fn split(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let keyword = line[..end].to_ascii_lowercase();
    let mut args = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    for c in rest_of(line).chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '#' if !quoted && !started => break,
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    Some((keyword, args))
}
