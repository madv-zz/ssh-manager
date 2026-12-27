//! Tunnels through a connection.
//!
//! A [`Tunnel`] runs in its own task on the current tokio runtime. Stopping or
//! dropping it closes its listener and the connections that go through it.
//! It also ends when the SSH connection does; [`Tunnel::status`] tells.

mod remote;
mod socks;
mod spec;
mod status;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::{Connection, Error};

pub use remote::{RemoteListen, remote};
pub(crate) use remote::{Remotes, incoming};
pub use socks::socks;
pub use spec::{Forward, SpecError};
use status::Report;
pub use status::{Failure, State, Status};

/// Most connections one tunnel carries at the same time. Further ones wait.
pub const MAX_CONNECTIONS: usize = 64;
/// How long the other side may take to open a connection.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How often a tunnel looks whether its connection is still there.
const CHECK_EVERY: Duration = Duration::from_millis(500);

/// Where a tunnel listens on this computer. A bare port number means the
/// loopback interface; anything else has to be asked for with an address.
#[derive(Debug, Clone, Copy)]
pub struct Listen(SocketAddr);

impl From<u16> for Listen {
    fn from(port: u16) -> Self {
        Self(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    }
}

impl From<SocketAddr> for Listen {
    fn from(address: SocketAddr) -> Self {
        Self(address)
    }
}

/// A running tunnel.
#[derive(Debug)]
#[must_use = "dropping a tunnel stops it"]
pub struct Tunnel {
    local: Option<SocketAddr>,
    port: u16,
    stop: oneshot::Sender<()>,
    status: watch::Receiver<Status>,
    task: JoinHandle<()>,
}

impl Tunnel {
    /// The port listened on, here or on the server.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The address listened on, for a tunnel that listens on this computer.
    pub fn local_address(&self) -> Option<SocketAddr> {
        self.local
    }

    /// What it is doing now.
    pub fn status(&self) -> Status {
        *self.status.borrow()
    }

    /// Follow the status. The last one stays readable after the tunnel is
    /// gone.
    pub fn watch(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// Stop, and wait until the listener and the connections are gone.
    pub async fn stop(self) {
        drop(self.stop);
        // The task only fails by panicking, and then it is gone as well.
        let _ = self.task.await;
    }
}

/// Forward connections made to `listen` to `host` and `port`, as seen from the
/// server.
pub async fn local(
    connection: Arc<Connection>,
    listen: impl Into<Listen>,
    host: &str,
    port: u16,
) -> Result<Tunnel, Error> {
    let host: Arc<str> = host.into();
    let watched = connection.clone();
    listener(listen.into(), watched, move |stream, peer| {
        let connection = connection.clone();
        let host = host.clone();
        async move {
            match open(&connection, &host, port, peer).await {
                Ok(channel) => {
                    pipe(stream, channel).await;
                    None
                }
                Err(error) => Some(Failure::from(&error)),
            }
        }
    })
    .await
}

/// Listen here and hand every accepted connection to `serve`, which says why
/// it could not be carried, if it could not.
async fn listener<F, S>(
    listen: Listen,
    connection: Arc<Connection>,
    serve: F,
) -> Result<Tunnel, Error>
where
    F: Fn(TcpStream, SocketAddr) -> S + Send + 'static,
    S: Future<Output = Option<Failure>> + Send + 'static,
{
    let listener = TcpListener::bind(listen.0).await.map_err(io_error)?;
    let address = listener.local_addr().map_err(io_error)?;
    let (stop, mut stopped) = oneshot::channel();
    let (report, status) = Report::new();
    let task = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        let mut check = tokio::time::interval(CHECK_EVERY);
        let end = loop {
            tokio::select! {
                _ = &mut stopped => break State::Stopped,
                _ = check.tick() => {
                    if connection.handle.is_closed() {
                        break State::ConnectionLost;
                    }
                }
                Some(done) = connections.join_next() => {
                    report.ended(connections.len(), done.unwrap_or(Some(Failure::Other)));
                }
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    match accepted {
                        Ok((stream, peer)) => {
                            connections.spawn(serve(stream, peer));
                            report.accepted(connections.len());
                        }
                        // Out of file descriptors, for example. Do not spin.
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
            }
        };
        drop(listener);
        connections.shutdown().await;
        report.over(end);
    });
    Ok(Tunnel {
        local: Some(address),
        port: address.port(),
        stop,
        status,
        task,
    })
}

/// Ask the server to connect to `host` and `port` for the client at `peer`.
async fn open(
    connection: &Connection,
    host: &str,
    port: u16,
    peer: SocketAddr,
) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>, Error> {
    let channel = tokio::time::timeout(
        OPEN_TIMEOUT,
        connection.handle.channel_open_direct_tcpip(
            host,
            u32::from(port),
            peer.ip().to_string(),
            u32::from(peer.port()),
        ),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    Ok(channel.into_stream())
}

/// Copy both ways until both sides are done.
async fn pipe(mut near: TcpStream, mut far: impl AsyncRead + AsyncWrite + Unpin) {
    // A connection that breaks ends the copying; there is nobody to tell.
    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
}

fn io_error(error: std::io::Error) -> Error {
    Error::Protocol(error.into())
}
