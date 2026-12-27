//! The command line.

use std::path::PathBuf;

pub const USAGE: &str = "usage: ssh-manager
       ssh-manager connect USER@HOST [-p PORT] -i KEYFILE
       ssh-manager show FILE
       ssh-manager --version";

#[derive(Debug, Eq, PartialEq)]
pub enum Command {
    Version,
    /// An empty window.
    Open,
    /// Show recorded terminal output.
    Show(PathBuf),
    Connect(Target),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub user: String,
    pub host: String,
    pub port: u16,
    pub key: PathBuf,
}

pub fn parse(args: &[String]) -> Option<Command> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => Some(Command::Open),
        ["--version"] => Some(Command::Version),
        ["show", file] => Some(Command::Show(file.into())),
        ["connect", destination, options @ ..] => connect(destination, options),
        _ => None,
    }
}

fn connect(destination: &str, options: &[&str]) -> Option<Command> {
    let (user, host) = destination.rsplit_once('@')?;
    if user.is_empty() || host.is_empty() {
        return None;
    }
    let (mut port, mut key) = (22, None);
    let mut options = options.iter();
    while let Some(&option) = options.next() {
        match (option, options.next()) {
            ("-p", Some(value)) => port = value.parse().ok().filter(|&p| p != 0)?,
            ("-i", Some(value)) => key = Some(PathBuf::from(value)),
            _ => return None,
        }
    }
    Some(Command::Connect(Target {
        user: user.to_owned(),
        host: host.to_owned(),
        port,
        key: key?,
    }))
}
