//! A shared list from a git repository. git does the protocol of git; the SSH
//! connection is made here, so that keys stay in this program and the same
//! rules as for a session apply: the key types allowed, the known host keys,
//! the jump hosts.
//!
//! git starts this program in place of `ssh`. That copy only hands the bytes
//! through to the program the user works in, over the loopback interface, and
//! proves who it is with a secret from its environment. The private key is
//! never written out, put on a command line or given to another program.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use sync::{Edit, GitSource, List, Remote, Source, Ssh};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::cli::Target;
use crate::resolve::Environment;
use crate::session::{Report, connect_chain};

/// `port:secret` of the program that waits for the connection.
const RELAY: &str = "SSH_MANAGER_GIT_RELAY";
const MAX_LINE: usize = 4096;
const WAIT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum Failure {
    /// Of git or of what the repository holds.
    Git(sync::Error),
    /// The SSH connection; already in the words of the user.
    Connection(String),
}

impl From<sync::Error> for Failure {
    fn from(error: sync::Error) -> Self {
        Self::Git(error)
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Git(error.into())
    }
}

/// Fetch the list at `address`. `program` is this program, which git starts in
/// place of `ssh`; `scratch` an existing directory for temporary files.
///
/// Nothing is asked: the host key has to be known and a key has to be in the
/// vault, the agent or the SSH configuration, without a passphrase to type.
pub fn fetch(
    address: &str,
    environment: &Environment,
    program: &Path,
    scratch: &Path,
) -> Result<List, Failure> {
    through(
        address,
        environment,
        program,
        scratch,
        "git-upload-pack",
        |source| source.fetch(),
    )
}

/// As [`fetch`], and add the edits as one commit; see [`GitSource::publish`].
pub fn publish(
    address: &str,
    environment: &Environment,
    program: &Path,
    scratch: &Path,
    user: &str,
    edits: &[Edit],
) -> Result<List, Failure> {
    let (user, edits) = (user.to_owned(), edits.to_vec());
    through(
        address,
        environment,
        program,
        scratch,
        "git-receive-pack",
        move |source| source.publish(&user, &edits),
    )
}

/// Run `work` with git's connections carried over one SSH connection. The
/// server is only ever asked to read this repository, and to write it when
/// `service` says so.
fn through(
    address: &str,
    environment: &Environment,
    program: &Path,
    scratch: &Path,
    service: &'static str,
    work: impl FnOnce(&GitSource) -> Result<List, sync::Error> + Send + 'static,
) -> Result<List, Failure> {
    let remote = Remote::parse(address)?;
    let allowed: Vec<String> = ["git-upload-pack", service]
        .iter()
        .map(|service| format!("{service} '{}'", remote.path))
        .collect();
    let target = Target {
        host: remote.host_name().to_owned(),
        user: remote.user.clone(),
        port: remote.port,
        ..Target::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        // Every question is dropped, which answers it with no.
        let (events, mut asked) = mpsc::channel(8);
        tokio::spawn(async move { while asked.recv().await.is_some() {} });
        let mut chain = connect_chain(&target, environment, &Report::new(events))
            .await
            .map_err(Failure::Connection)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let secret = secret()?;
        let setting = format!("{}:{secret}", listener.local_addr()?.port());
        let ssh = Ssh {
            program: program.to_owned(),
            environment: vec![(RELAY.into(), setting.into())],
        };
        let source = GitSource::new(remote, ssh, scratch);
        let mut working = tokio::task::spawn_blocking(move || work(&source));
        let (checked, mut calls) = mpsc::channel(4);
        let done = loop {
            tokio::select! {
                done = &mut working => break done,
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    tokio::spawn(check(stream, secret.clone(), allowed.clone(), checked.clone()));
                }
                Some((mut local, command)) = calls.recv() => {
                    let Some(connection) = chain.last() else { continue };
                    // Without a channel git sees the end of the connection.
                    if let Ok(mut remote) = connection.exec_stream(&command).await {
                        tokio::spawn(async move {
                            let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
                        });
                    }
                }
            }
        };
        while let Some(connection) = chain.pop() {
            let _ = connection.close().await;
        }
        let list = done.map_err(|_| Failure::Git(sync::Error::Git("git stopped".to_owned())))?;
        Ok(list?)
    })
}

/// 256 random bits in hexadecimal.
fn secret() -> Result<String, Failure> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Failure::Git(sync::Error::Git("no random numbers".to_owned())))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Read the first line, `secret command`, and pass the stream on when both are
/// right.
async fn check(
    mut stream: tokio::net::TcpStream,
    secret: String,
    allowed: Vec<String>,
    checked: mpsc::Sender<(tokio::net::TcpStream, String)>,
) {
    let line = tokio::time::timeout(WAIT, async {
        let mut line = Vec::new();
        // Byte by byte: what follows belongs to the server.
        while line.len() < MAX_LINE {
            match stream.read_u8().await {
                Ok(b'\n') => return Some(line),
                Ok(byte) => line.push(byte),
                Err(_) => break,
            }
        }
        None
    })
    .await;
    let Ok(Some(line)) = line else { return };
    let Some(command) = accepted(&line, &secret, &allowed) else {
        let _ = stream.shutdown().await;
        return;
    };
    let _ = checked.send((stream, command)).await;
}

fn accepted(line: &[u8], secret: &str, allowed: &[String]) -> Option<String> {
    let (given, command) = std::str::from_utf8(line).ok()?.split_once(' ')?;
    // Every byte is looked at, so that the time says nothing about them.
    let same = given.len() == secret.len()
        && given
            .bytes()
            .zip(secret.bytes())
            .fold(0, |wrong, (a, b)| wrong | (a ^ b))
            == 0;
    (same && allowed.iter().any(|a| a == command)).then(|| command.to_owned())
}

/// When git started this program in place of `ssh`: hand the bytes through and
/// end. `None` when it was not started that way.
pub fn relay() -> Option<ExitCode> {
    let setting = std::env::var(RELAY).ok()?;
    let command = std::env::args().next_back()?;
    if !command.starts_with("git-") {
        return None;
    }
    Some(match hand_through(&setting, &command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    })
}

fn hand_through(setting: &str, command: &str) -> std::io::Result<()> {
    let (port, secret) = setting
        .split_once(':')
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let port: u16 = port.parse().map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.write_all(format!("{secret} {command}\n").as_bytes())?;
    let mut to_server = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let mut out = std::io::stdout().lock();
    let mut buffer = [0; 16 * 1024];
    loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        out.write_all(&buffer[..read])?;
        // git waits for an answer before it says more.
        out.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::accepted;

    #[test]
    fn only_the_secret_and_the_expected_command_pass() {
        let allowed = vec!["git-upload-pack '/lists'".to_owned()];
        let ok = |line: &str| accepted(line.as_bytes(), "s3", &allowed).is_some();
        assert!(ok("s3 git-upload-pack '/lists'"));
        assert!(!ok("s4 git-upload-pack '/lists'"));
        assert!(!ok("s git-upload-pack '/lists'"));
        assert!(!ok(" git-upload-pack '/lists'"));
        assert!(!ok("s3 git-receive-pack '/lists'"));
        assert!(!ok("s3 git-upload-pack '/other'"));
        assert!(!ok("s3 git-upload-pack '/lists'; id"));
    }
}
