//! The work behind the file window.
//!
//! SFTP runs as one more channel on the connection of the session, so it has
//! that login and that host key check and no other. The requests and the local
//! disk are handled on a thread of their own: neither the window nor the
//! terminal waits for them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh::Connection;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use transfer::{
    Cancel, Error, Existing, Listing, Progress, Removal, Sftp, destination_in, remote_path,
};

/// How long the end of a session waits for transfers to clean up after them.
const CLEAN_UP: Duration = Duration::from_secs(5);
/// Progress redraws the window at most this often.
const REDRAW: Duration = Duration::from_millis(100);

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Where a file window asks the session for SFTP.
pub type Opener = mpsc::UnboundedSender<Link>;

/// One file window, as the session side sees it.
pub struct Link {
    pub commands: mpsc::UnboundedReceiver<Command>,
    pub replies: std::sync::mpsc::Sender<Reply>,
}

#[derive(Clone, Debug)]
pub enum Transfer {
    Download {
        /// The full path on the server.
        remote: Vec<u8>,
        /// The name it gets inside `folder`.
        name: Vec<u8>,
        folder: PathBuf,
    },
    Upload {
        source: PathBuf,
        /// The directory on the server.
        directory: Vec<u8>,
    },
}

impl Transfer {
    /// The local file a download writes.
    pub fn local(&self) -> Option<PathBuf> {
        match self {
            Self::Download { name, folder, .. } => destination_in(folder, name).ok(),
            Self::Upload { source, .. } => Some(source.clone()),
        }
    }

    /// The file on the server.
    pub fn remote(&self) -> Option<Vec<u8>> {
        match self {
            Self::Download { remote, .. } => Some(remote.clone()),
            Self::Upload { source, directory } => remote_path(directory, &name_of(source)?).ok(),
        }
    }
}

/// The name of a local file, as the server gets it.
#[cfg(unix)]
fn name_of(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    Some(path.file_name()?.as_bytes().to_vec())
}

#[cfg(not(unix))]
fn name_of(path: &Path) -> Option<Vec<u8>> {
    Some(path.file_name()?.to_str()?.as_bytes().to_vec())
}

/// What one transfer shares with the window.
#[derive(Clone, Debug, Default)]
pub struct Job {
    pub id: u64,
    pub cancel: Cancel,
    pub progress: Arc<Mutex<Option<Progress>>>,
}

impl Job {
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        Self {
            id: COUNTER.fetch_add(1, Ordering::Relaxed),
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub enum Command {
    /// An empty path is the directory the server starts in.
    List {
        number: u64,
        path: Vec<u8>,
    },
    Transfer {
        job: Job,
        what: Transfer,
        existing: Existing,
    },
    Rename {
        path: Vec<u8>,
        name: Vec<u8>,
    },
    /// Look up what removing this would remove; nothing changes.
    Look {
        path: Vec<u8>,
    },
    /// Only after the user has agreed to it.
    Remove(Removal),
}

#[derive(Debug)]
pub enum Reply {
    /// SFTP is open. `folder` is where downloads go unless changed.
    Ready {
        folder: String,
    },
    Listed {
        number: u64,
        result: Result<(Vec<u8>, Listing), Error>,
    },
    Transferred {
        job: u64,
        result: Result<(), Error>,
    },
    /// A rename or removal ended.
    Changed(Result<(), Error>),
    Looked(Result<Removal, Error>),
    /// SFTP could not be opened.
    Failed(Error),
}

#[derive(Clone)]
struct Replies {
    sender: std::sync::mpsc::Sender<Reply>,
    wake: Wake,
}

impl Replies {
    fn send(&self, reply: Reply) {
        let _ = self.sender.send(reply);
        (self.wake)();
    }
}

/// The session's side: opens a channel for every file window that asks.
pub(crate) struct Service {
    links: mpsc::UnboundedReceiver<Link>,
    stop: watch::Sender<bool>,
    ended: Vec<oneshot::Receiver<()>>,
}

impl Service {
    pub(crate) fn new(links: mpsc::UnboundedReceiver<Link>) -> Self {
        Self {
            links,
            stop: watch::Sender::new(false),
            ended: Vec::new(),
        }
    }

    /// Serve file windows. Never returns; drop the future to stop.
    pub(crate) async fn serve(&mut self, connection: &Connection, wake: &Wake) {
        while let Some(link) = self.links.recv().await {
            let replies = Replies {
                sender: link.replies,
                wake: wake.clone(),
            };
            match connection.subsystem("sftp").await {
                Ok(stream) => {
                    let (done, ended) = oneshot::channel();
                    let (commands, stop) = (link.commands, self.stop.subscribe());
                    std::thread::spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build();
                        match runtime {
                            Ok(runtime) => runtime.block_on(async {
                                match Sftp::over(stream).await {
                                    Ok(sftp) => work(sftp, commands, replies, stop).await,
                                    Err(error) => replies.send(Reply::Failed(error)),
                                }
                            }),
                            Err(error) => replies.send(Reply::Failed(error.into())),
                        }
                        let _ = done.send(());
                    });
                    self.ended.push(ended);
                }
                Err(error) => replies.send(Reply::Failed(Error::Open(error))),
            }
        }
        std::future::pending::<()>().await;
    }

    /// Cancel what runs and give it a moment to remove its partial files,
    /// before the connection is closed.
    pub(crate) async fn finish(self) {
        self.stop.send_replace(true);
        let ended = self.ended;
        let _ = tokio::time::timeout(CLEAN_UP, async {
            for worker in ended {
                let _ = worker.await;
            }
        })
        .await;
    }
}

/// Resolves when the session is ending.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn work(
    sftp: Sftp,
    mut commands: mpsc::UnboundedReceiver<Command>,
    replies: Replies,
    mut stop: watch::Receiver<bool>,
) {
    let sftp = Arc::new(sftp);
    replies.send(Reply::Ready {
        folder: download_folder(),
    });
    // Transfers go one after the other; looking around goes on beside them.
    let (queue, waiting) = mpsc::unbounded_channel();
    let transfers = tokio::spawn(transfers(
        sftp.clone(),
        waiting,
        replies.clone(),
        stop.clone(),
    ));
    let mut others = JoinSet::new();
    loop {
        let command = tokio::select! {
            command = commands.recv() => command,
            () = stopped(&mut stop) => None,
        };
        let Some(command) = command else { break };
        if let Command::Transfer {
            job,
            what,
            existing,
        } = command
        {
            let _ = queue.send((job, what, existing));
            continue;
        }
        let (sftp, replies) = (sftp.clone(), replies.clone());
        others.spawn(async move {
            let reply = match command {
                Command::List { number, path } => Reply::Listed {
                    number,
                    result: list(&sftp, path).await,
                },
                Command::Rename { path, name } => {
                    Reply::Changed(sftp.rename(&path, &name).await.map(drop))
                }
                Command::Look { path } => Reply::Looked(sftp.removal(&path).await),
                Command::Remove(removal) => Reply::Changed(sftp.remove(removal).await),
                Command::Transfer { .. } => return,
            };
            replies.send(reply);
        });
    }
    // The window cancels its own transfers when it goes.
    drop(queue);
    let _ = transfers.await;
    // Removing a partial file does not make the transfer wait. Let it be sent,
    // then wait for an answer to something sent after it.
    tokio::task::yield_now().await;
    let _ = tokio::time::timeout(CLEAN_UP, sftp.home()).await;
}

async fn transfers(
    sftp: Arc<Sftp>,
    mut waiting: mpsc::UnboundedReceiver<(Job, Transfer, Existing)>,
    replies: Replies,
    mut stop: watch::Receiver<bool>,
) {
    while let Some((job, what, existing)) = waiting.recv().await {
        if *stop.borrow() {
            job.cancel.cancel();
        }
        let run = run(&sftp, &job, what, existing, &replies.wake);
        tokio::pin!(run);
        let result = tokio::select! {
            result = &mut run => result,
            () = stopped(&mut stop) => {
                job.cancel.cancel();
                run.await
            }
        };
        replies.send(Reply::Transferred {
            job: job.id,
            result,
        });
    }
}

async fn run(
    sftp: &Sftp,
    job: &Job,
    what: Transfer,
    existing: Existing,
    wake: &Wake,
) -> Result<(), Error> {
    let mut drawn = Instant::now();
    let progress = |progress: Progress| {
        if let Ok(mut shared) = job.progress.lock() {
            *shared = Some(progress);
        }
        if drawn.elapsed() >= REDRAW {
            drawn = Instant::now();
            wake();
        }
    };
    let cancel = &job.cancel;
    match what {
        Transfer::Download {
            remote,
            name,
            folder,
        } => {
            let to = destination_in(&folder, &name)?;
            sftp.download(&remote, &to, existing, cancel, progress)
                .await?;
        }
        Transfer::Upload { source, directory } => {
            let name = name_of(&source).ok_or(Error::UnsafeName)?;
            let to = remote_path(&directory, &name)?;
            sftp.upload(&source, &to, existing, cancel, progress)
                .await?;
        }
    }
    Ok(())
}

async fn list(sftp: &Sftp, path: Vec<u8>) -> Result<(Vec<u8>, Listing), Error> {
    let path = if path.is_empty() {
        sftp.home().await?
    } else {
        path
    };
    let listing = sftp.list(&path).await?;
    Ok((path, listing))
}

/// The downloads folder of this user, or the home folder without one.
fn download_folder() -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let downloads = home.join("Downloads");
    let folder = if downloads.is_dir() { downloads } else { home };
    folder.display().to_string()
}
