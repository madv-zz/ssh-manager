//! A shared list from a git repository. git does the protocol of git; the SSH
//! connection is made here, so that keys stay in this program and the same
//! rules as for a session apply: the key types allowed, the known host keys,
//! the jump hosts.
//!
//! git starts this program in place of `ssh`. That copy only hands the bytes
//! through to the program the user works in, over the loopback interface, and
//! proves who it is with a secret from its environment. The private key is
//! never written out, put on a command line or given to another program.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use sync::{Cancel, Edit, GitSource, List, Remote, Source, Ssh};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::cli::Target;
use crate::resolve::Environment;
use crate::session::{Report, connect_chain};

/// `port:secret` of the program that waits for the connection.
const RELAY: &str = "SSH_MANAGER_GIT_RELAY";
const MAX_LINE: usize = 4096;
/// For the secret: git's own relay sends it as soon as it is connected.
const WAIT: Duration = Duration::from_secs(3);
/// Connections that have not shown the secret yet; any program on this
/// computer can open one.
const UNPROVEN: usize = 8;
/// What the server may send in one operation, as much as git may keep on disk.
/// git holds what is sent in memory too, an endless list of branches included.
const MAX_SERVER: u64 = 64 * 1024 * 1024;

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

/// `current`, the path of this program, as something git can start. Linux
/// reports a program whose file was replaced while it runs, by an update, as
/// `… (deleted)`; what runs stays reachable through `/proc`.
pub fn runnable(current: PathBuf) -> PathBuf {
    let replaced = cfg!(target_os = "linux")
        && current
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(b" (deleted)")
        && !current.exists();
    if replaced {
        format!("/proc/{}/exe", std::process::id()).into()
    } else {
        current
    }
}

/// Fetch the list at `address`. `program` is this program, which git starts in
/// place of `ssh`; `scratch` an existing directory for temporary files.
///
/// Nothing is asked: the host key has to be known and a key has to be in the
/// vault, the agent or the SSH configuration, without a passphrase to type.
///
/// `cancel` stops it: when this returns, git and what it started have ended,
/// the SSH connection is closed, its keys are dropped and nothing is left in
/// `scratch`.
pub fn fetch(
    address: &str,
    environment: &Environment,
    program: &Path,
    scratch: &Path,
    cancel: &Cancel,
) -> Result<List, Failure> {
    through(
        address,
        environment,
        program,
        scratch,
        cancel,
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
    cancel: &Cancel,
) -> Result<List, Failure> {
    let (user, edits) = (user.to_owned(), edits.to_vec());
    through(
        address,
        environment,
        program,
        scratch,
        cancel,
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
    cancel: &Cancel,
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
    let done = runtime.block_on(async {
        // Every question is dropped, which answers it with no.
        let (events, mut asked) = mpsc::channel(8);
        tokio::spawn(async move { while asked.recv().await.is_some() {} });
        let report = Report::new(events);
        let mut chain = tokio::select! {
            () = stopped(cancel) => return Err(sync::Error::Cancelled.into()),
            chain = connect_chain(&target, environment, &report) => {
                chain.map_err(Failure::Connection)?
            }
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let secret = secret()?;
        let setting = format!("{}:{secret}", listener.local_addr()?.port());
        let ssh = Ssh {
            program: program.to_owned(),
            environment: vec![(RELAY.into(), setting.into())],
        };
        let source = GitSource::new(remote, ssh, scratch).cancelled_by(cancel.clone());
        // A thread of our own: it is joined after the runtime is gone.
        let (finished, mut ended) = oneshot::channel::<()>();
        let working = thread::Builder::new()
            .name("git".to_owned())
            .spawn(move || {
                let _finished = finished;
                work(&source)
            })?;
        let (checked, mut calls) = mpsc::channel(4);
        tokio::spawn(guard(listener, secret, allowed, checked));
        let received = Arc::new(AtomicU64::new(0));
        let serve = async {
            loop {
                tokio::select! {
                    _ = &mut ended => break,
                    Some((local, command)) = calls.recv() => {
                        let Some(connection) = chain.last() else { continue };
                        // Without a channel git sees the end of the connection.
                        if let Ok(remote) = connection.exec_stream(&command).await {
                            let received = Arc::clone(&received);
                            tokio::spawn(async move {
                                carry(local, remote, &received, MAX_SERVER).await;
                            });
                        }
                    }
                }
            }
        };
        // Stopped, nothing on this runtime runs again: nothing more reaches
        // the server, and dropping the runtime closes the connections.
        tokio::select! {
            biased;
            () = stopped(cancel) => {}
            () = serve => {
                while let Some(connection) = chain.pop() {
                    let _ = connection.close().await;
                }
            }
        }
        Ok::<_, Failure>((working, received))
    });
    // Not waiting for a name that is still being looked up.
    runtime.shutdown_background();
    let (working, received) = done?;
    let list = working
        .join()
        .map_err(|_| Failure::Git(sync::Error::Git("git stopped".to_owned())))?;
    if list.is_err() && !cancel.cancelled() && received.load(Ordering::Relaxed) > MAX_SERVER {
        return Err(sync::Error::TooLarge.into());
    }
    Ok(list?)
}

/// Ready once `cancel` was used.
async fn stopped(cancel: &Cancel) {
    while !cancel.cancelled() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Hand the bytes through both ways. When the server has sent more than `most`,
/// counted in `received`, both ends are closed.
async fn carry(
    local: impl AsyncRead + AsyncWrite,
    remote: impl AsyncRead + AsyncWrite,
    received: &AtomicU64,
    most: u64,
) {
    let (mut from_git, mut to_git) = tokio::io::split(local);
    let (mut from_server, mut to_server) = tokio::io::split(remote);
    let up = async {
        let _ = tokio::io::copy(&mut from_git, &mut to_server).await;
        let _ = to_server.shutdown().await;
    };
    // True when cut off.
    let down = async {
        let mut buffer = vec![0; 16 * 1024];
        loop {
            let read = match from_server.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            let before = received.fetch_add(read as u64, Ordering::Relaxed);
            if before.saturating_add(read as u64) > most {
                return true;
            }
            if to_git.write_all(&buffer[..read]).await.is_err() {
                break;
            }
        }
        let _ = to_git.shutdown().await;
        false
    };
    tokio::pin!(up, down);
    tokio::select! {
        cut = &mut down => if !cut { up.await },
        () = &mut up => { down.await; }
    }
}

/// 256 random bits in hexadecimal.
fn secret() -> Result<String, Failure> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Failure::Git(sync::Error::Git("no random numbers".to_owned())))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Take connections for as long as the runtime lives. Only so many may wait
/// for their secret: the oldest one makes room, so that others on this computer
/// cannot keep git out by holding connections open.
async fn guard(
    listener: TcpListener,
    secret: String,
    allowed: Vec<String>,
    checked: mpsc::Sender<(tokio::net::TcpStream, String)>,
) {
    let mut waiting = VecDeque::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Out of file handles, for one: that may pass.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        waiting.retain(|task: &JoinHandle<()>| !task.is_finished());
        if waiting.len() >= UNPROVEN
            && let Some(oldest) = waiting.pop_front()
        {
            oldest.abort();
        }
        let task = check(stream, secret.clone(), allowed.clone(), checked.clone());
        waiting.push_back(tokio::spawn(task));
    }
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
    use std::sync::atomic::AtomicU64;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{accepted, carry, guard, runnable};

    #[cfg(target_os = "linux")]
    #[test]
    fn a_replaced_program_can_still_be_started() {
        let program = runnable("/nowhere/ssh-manager (deleted)".into());
        assert_eq!(
            std::fs::canonicalize(program).ok(),
            std::env::current_exe().ok()
        );
        let as_it_is = std::path::PathBuf::from("/nowhere/ssh-manager");
        assert_eq!(runnable(as_it_is.clone()), as_it_is);
    }

    #[tokio::test]
    async fn idle_connections_do_not_pile_up() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("listen");
        let address = listener.local_addr().expect("address");
        let allowed = vec!["git-upload-pack '/lists'".to_owned()];
        let (checked, mut calls) = tokio::sync::mpsc::channel(4);
        tokio::spawn(guard(listener, "s3".to_owned(), allowed, checked));
        let connect = || tokio::net::TcpStream::connect(address);
        let mut idle = Vec::new();
        for _ in 0..20 {
            idle.push(connect().await.expect("connect"));
        }
        let mut real = connect().await.expect("connect");
        real.write_all(b"s3 git-upload-pack '/lists'\n")
            .await
            .expect("write");
        let soon = std::time::Duration::from_secs(1);
        let call = tokio::time::timeout(soon, calls.recv()).await;
        assert!(call.expect("in time").is_some());
        // Closed well before the time for the secret is over.
        let first = tokio::time::timeout(soon, idle[0].read_u8()).await;
        assert!(first.expect("closed").is_err());
    }

    #[tokio::test]
    async fn a_server_that_sends_too_much_is_cut_off() {
        let (local, mut git) = tokio::io::duplex(1024);
        let (remote, mut server) = tokio::io::duplex(1024);
        let endless =
            tokio::spawn(async move { while server.write_all(&[0; 512]).await.is_ok() {} });
        let received = AtomicU64::new(0);
        let mut got = Vec::new();
        let both = async {
            tokio::join!(
                carry(local, remote, &received, 100_000),
                git.read_to_end(&mut got)
            )
        };
        let limit = std::time::Duration::from_secs(10);
        let (_, read) = tokio::time::timeout(limit, both).await.expect("cut off");
        read.expect("read");
        endless.await.expect("server");
        assert!(got.len() <= 100_000, "{}", got.len());
    }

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
