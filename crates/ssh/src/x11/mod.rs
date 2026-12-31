//! X11 forwarding: programs on the server show their windows here.
//!
//! It is off unless a shell is started with [`Connection::shell_with_x11`].
//! The server only gets a random cookie made for that shell. Each channel it
//! opens has to present that cookie, which is then replaced by the real one of
//! the local X server. A program on the server that gets through has the same
//! access to the local display as a local program (`ssh -Y`).

mod local;
mod setup;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use zeroize::Zeroizing;

use aws_lc_rs::{constant_time, rand};
use russh::client::{ChannelOpenHandle, Msg};
use russh::{Channel, ChannelMsg, ChannelOpenFailure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, watch};
use tokio::time::Instant;

use crate::{Connection, Error, ShellReader, ShellWriter, shell};
use setup::{COOKIE, LENGTH, PROTOCOL, Setup};

pub use local::{Cookie, Display, Local};

/// Most X11 connections one SSH connection carries at the same time. Further
/// ones are refused.
pub const MAX_CONNECTIONS: usize = 64;
/// How long a new channel may take to send its setup packet.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the server and the local X server may take to answer.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// What to forward to.
#[derive(Debug)]
pub struct Settings {
    pub local: Local,
    /// Refuse new X11 connections after this long; open ones stay.
    pub accept_for: Option<Duration>,
}

impl From<Local> for Settings {
    fn from(local: Local) -> Self {
        Self {
            local,
            accept_for: None,
        }
    }
}

struct Entry {
    id: u64,
    /// The cookie the server was given.
    fake: [u8; COOKIE],
    local: Local,
    until: Option<Instant>,
    /// Dropped with the entry, which ends its connections.
    stop: watch::Sender<()>,
}

impl Entry {
    fn open(&self) -> bool {
        self.until.is_none_or(|until| Instant::now() < until)
    }
}

#[derive(Default)]
struct Table {
    entries: Vec<Entry>,
    last_id: u64,
}

/// The X11 forwardings of one connection.
#[derive(Clone)]
pub(crate) struct Forwards {
    table: Arc<Mutex<Table>>,
    slots: Arc<Semaphore>,
}

impl Default for Forwards {
    fn default() -> Self {
        Self {
            table: Arc::default(),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
        }
    }
}

impl Forwards {
    fn table(&self) -> MutexGuard<'_, Table> {
        // Nothing panics while holding it, and the list stays usable anyway.
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, fake: [u8; COOKIE], settings: Settings) -> Forwarding {
        let mut table = self.table();
        table.last_id += 1;
        let id = table.last_id;
        table.entries.push(Entry {
            id,
            fake,
            local: settings.local,
            until: settings.accept_for.map(|time| Instant::now() + time),
            stop: watch::Sender::new(()),
        });
        Forwarding {
            forwards: self.clone(),
            id,
        }
    }

    /// The local server for a channel that presented `cookie`, the packet to
    /// send there, and the signal that ends the connection.
    fn admit(&self, setup: &Setup) -> Option<(Display, Zeroizing<Vec<u8>>, watch::Receiver<()>)> {
        let table = self.table();
        let entry = table.entries.iter().find(|entry| {
            entry.open()
                && constant_time::verify_slices_are_equal(&entry.fake, &setup.cookie).is_ok()
        })?;
        let real = entry.local.cookie.as_ref().map(|cookie| &*cookie.0);
        Some((
            entry.local.display.clone(),
            setup.with(real),
            entry.stop.subscribe(),
        ))
    }
}

/// X11 forwarding for one shell. Dropping it refuses further connections and
/// ends the open ones.
#[must_use = "dropping it stops the forwarding"]
pub struct Forwarding {
    forwards: Forwards,
    id: u64,
}

impl Drop for Forwarding {
    fn drop(&mut self) {
        self.forwards.table().entries.retain(|e| e.id != self.id);
    }
}

/// A channel the server opened. It runs on the connection's own task, so this
/// only starts another one. Dropping `reply` refuses the channel.
pub(crate) async fn incoming(forwards: &Forwards, channel: Channel<Msg>, reply: ChannelOpenHandle) {
    if !forwards.table().entries.iter().any(Entry::open) {
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        return;
    }
    let Ok(slot) = forwards.slots.clone().try_acquire_owned() else {
        reply.reject(ChannelOpenFailure::ResourceShortage).await;
        return;
    };
    reply.accept().await;
    let forwards = forwards.clone();
    tokio::spawn(async move {
        serve(&forwards, channel).await;
        drop(slot);
    });
}

/// Check the cookie, then copy between the channel and the local server.
/// Returning closes the channel.
async fn serve(forwards: &Forwards, channel: Channel<Msg>) {
    let mut remote = channel.into_stream();
    let read = async {
        let mut packet = [0; LENGTH];
        // Twelve bytes first: a shorter packet is turned down at once.
        remote.read_exact(&mut packet[..12]).await.ok()?;
        if !Setup::announces(&packet) {
            return None;
        }
        remote.read_exact(&mut packet[12..]).await.ok()?;
        Setup::parse(&packet)
    };
    let Ok(Some(setup)) = tokio::time::timeout(SETUP_TIMEOUT, read).await else {
        return;
    };
    let Some((display, first, mut stopped)) = forwards.admit(&setup) else {
        return;
    };
    let copy = async {
        let mut local = tokio::time::timeout(OPEN_TIMEOUT, display.connect())
            .await
            .map_err(std::io::Error::from)??;
        local.write_all(&first).await?;
        tokio::io::copy_bidirectional(&mut remote, &mut local).await
    };
    tokio::select! {
        // A connection that breaks ends the copying; there is nobody to tell.
        _ = copy => {}
        // Nothing is sent on it: this is the forwarding being dropped.
        _ = stopped.changed() => {}
    }
}

impl Connection {
    /// Like [`Connection::shell`], with X11 forwarding. The forwarding is
    /// `None` when the server refuses it; the shell works all the same.
    pub async fn shell_with_x11(
        &self,
        columns: u32,
        rows: u32,
        settings: impl Into<Settings>,
    ) -> Result<(ShellReader, ShellWriter, Option<Forwarding>), Error> {
        let settings = settings.into();
        let mut fake = [0; COOKIE];
        rand::fill(&mut fake).map_err(|_| Error::Protocol(russh::Error::RequestDenied))?;
        let hex: String = fake.iter().map(|byte| format!("{byte:02x}")).collect();
        let screen = settings.local.display.screen();

        let mut channel = shell::terminal(&self.handle, columns, rows).await?;
        let ask = async {
            // The answer for the terminal comes first.
            if !answer(&mut channel).await? {
                return Err(Error::Protocol(russh::Error::RequestDenied));
            }
            // On record before asking: a channel may arrive right away.
            let forwarding = self.x11.add(fake, settings);
            channel
                .request_x11(true, false, PROTOCOL, hex, screen)
                .await?;
            Ok(answer(&mut channel).await?.then_some(forwarding))
        };
        let forwarding = tokio::time::timeout(OPEN_TIMEOUT, ask)
            .await
            .map_err(|_| Error::Timeout)??;
        let (reader, writer) = shell::start(channel).await?;
        Ok((reader, writer, forwarding))
    }
}

/// Whether the server agreed to the last request on this channel.
async fn answer(channel: &mut Channel<Msg>) -> Result<bool, Error> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(true),
            Some(ChannelMsg::Failure) => return Ok(false),
            Some(ChannelMsg::Close) | None => {
                return Err(Error::Protocol(russh::Error::RequestDenied));
            }
            Some(_) => {}
        }
    }
}
