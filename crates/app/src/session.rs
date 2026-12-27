//! One SSH session, running on its own thread.

use std::path::Path;
use std::sync::{Arc, Mutex};

use ssh::keys::{self, PrivateKey};
use ssh::known_hosts::{Recorded, Verdict};
use ssh::{Connection, HostCheck, Policy};
use tokio::sync::{mpsc, oneshot, watch};

use crate::cli::Target;

/// What the session tells the window.
pub enum Event {
    /// An unknown host key: trust it this once?
    HostKey {
        fingerprint: String,
        answer: oneshot::Sender<bool>,
    },
    /// The key file is encrypted.
    Passphrase {
        answer: oneshot::Sender<String>,
    },
    Output(Vec<u8>),
    /// The session is over; the text says why.
    Closed(String),
}

/// The window's end of a session.
pub struct Session {
    pub events: mpsc::Receiver<Event>,
    pub input: mpsc::UnboundedSender<Vec<u8>>,
    /// Columns and rows of the terminal.
    pub size: watch::Sender<(u32, u32)>,
}

impl Session {
    /// Connect in the background. `wake` is called after every event.
    pub fn start(
        target: Target,
        known_hosts: String,
        size: (u32, u32),
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        // Bounded: a flood of output waits for the window instead of piling up.
        let (events_in, events) = mpsc::channel(64);
        let (input, input_out) = mpsc::unbounded_channel();
        let (size, size_out) = watch::channel(size);
        let report = Report {
            events: events_in,
            wake: Arc::new(wake),
        };
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let reason = match runtime {
                Ok(runtime) => runtime.block_on(run(
                    target,
                    &known_hosts,
                    size_out,
                    input_out,
                    report.clone(),
                )),
                Err(error) => Err(error.to_string()),
            };
            let reason = reason.err().unwrap_or_else(|| "Session ended.".to_owned());
            let _ = report.events.blocking_send(Event::Closed(reason));
            (report.wake)();
        });
        Self {
            events,
            input,
            size,
        }
    }
}

#[derive(Clone)]
struct Report {
    events: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Report {
    /// Returns false when the window is gone.
    async fn send(&self, event: Event) -> bool {
        let sent = self.events.send(event).await.is_ok();
        (self.wake)();
        sent
    }
}

async fn run(
    target: Target,
    known_hosts: &str,
    mut size: watch::Receiver<(u32, u32)>,
    mut input: mpsc::UnboundedReceiver<Vec<u8>>,
    report: Report,
) -> Result<(), String> {
    // Read the key first: no point in connecting with an unreadable one.
    let key = load_key(&target.key, &report).await?;

    let recorded = Recorded::find(known_hosts, &target.host, target.port);
    let prefer = recorded.algorithms();
    let refusal = Arc::new(Mutex::new(None));
    let (asker, why) = (report.clone(), refusal.clone());
    let check = HostCheck::asking(move |presented| {
        let verdict = recorded.judge(&presented);
        let (asker, why) = (asker.clone(), why.clone());
        async move {
            let message = match verdict {
                Verdict::Trusted => return true,
                Verdict::Changed => {
                    "The host key differs from the one in known_hosts. Not connecting."
                }
                Verdict::Revoked => "The host key is revoked in known_hosts. Not connecting.",
                Verdict::Unknown => {
                    let (answer, decision) = oneshot::channel();
                    let fingerprint = presented.fingerprint(keys::HashAlg::Sha256).to_string();
                    let question = Event::HostKey {
                        fingerprint,
                        answer,
                    };
                    if asker.send(question).await && decision.await == Ok(true) {
                        return true;
                    }
                    "The host key was not trusted."
                }
            };
            if let Ok(mut why) = why.lock() {
                *why = Some(message);
            }
            false
        }
    })
    .prefer(prefer);

    let explain = |error: ssh::Error| match error {
        ssh::Error::HostKeyRefused => refusal
            .lock()
            .ok()
            .and_then(|why| *why)
            .unwrap_or("The host key was refused.")
            .to_owned(),
        ssh::Error::AuthRefused => "The server did not accept the key.".to_owned(),
        ssh::Error::WeakKey => "This key is too short to use.".to_owned(),
        ssh::Error::Timeout => "The server did not answer in time.".to_owned(),
        ssh::Error::Protocol(error) => format!("Connection failed: {error}"),
    };

    let mut connection = Connection::open(&target.host, target.port, Policy::Strict, check)
        .await
        .map_err(explain)?;
    connection
        .login_with_key(&target.user, key)
        .await
        .map_err(explain)?;
    let (columns, rows) = *size.borrow_and_update();
    let (mut reader, writer) = connection.shell(columns, rows).await.map_err(explain)?;

    // Sending runs beside receiving, so that a busy screen does not hold back
    // a key press such as Ctrl+C.
    let sending = tokio::spawn(async move {
        loop {
            let sent = tokio::select! {
                bytes = input.recv() => match bytes {
                    Some(bytes) => writer.write(&bytes).await,
                    None => break,
                },
                changed = size.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let (columns, rows) = *size.borrow_and_update();
                    writer.resize(columns, rows).await
                }
            };
            if sent.is_err() {
                break;
            }
        }
    });
    while let Some(output) = reader.read().await {
        if !report.send(Event::Output(output)).await {
            break;
        }
    }
    sending.abort();
    Ok(())
}

async fn load_key(path: &Path, report: &Report) -> Result<PrivateKey, String> {
    match keys::load_secret_key(path, None) {
        Ok(key) => Ok(key),
        Err(keys::Error::KeyIsEncrypted) => {
            let (answer, passphrase) = oneshot::channel();
            report.send(Event::Passphrase { answer }).await;
            let passphrase = passphrase
                .await
                .map_err(|_| "No passphrase given.".to_owned())?;
            keys::load_secret_key(path, Some(&passphrase))
                .map_err(|_| "The key file could not be opened with that passphrase.".to_owned())
        }
        Err(error) => Err(format!("The key file could not be read: {error}")),
    }
}
