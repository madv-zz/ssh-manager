//! Tunnels through a connection.
//!
//! A [`Tunnel`] runs in its own task on the current tokio runtime. Stopping or
//! dropping it closes its listener and the connections that go through it.

mod remote;
mod socks;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};

use crate::{Connection, Error};

pub use remote::{RemoteListen, remote};
pub(crate) use remote::{Remotes, incoming};
pub use socks::socks;

/// Most connections one tunnel carries at the same time. Further ones wait.
pub const MAX_CONNECTIONS: usize = 64;
/// How long the other side may take to open a connection.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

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
    listener(listen.into(), move |stream, peer| {
        let connection = connection.clone();
        let host = host.clone();
        async move {
            if let Ok(channel) = open(&connection, &host, port, peer).await {
                pipe(stream, channel).await;
            }
        }
    })
    .await
}

/// Listen here and hand every accepted connection to `serve`.
async fn listener<F, S>(listen: Listen, serve: F) -> Result<Tunnel, Error>
where
    F: Fn(TcpStream, SocketAddr) -> S + Send + 'static,
    S: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(listen.0).await.map_err(io_error)?;
    let address = listener.local_addr().map_err(io_error)?;
    let (stop, mut stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut stopped => break,
                Some(_) = connections.join_next() => {}
                accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    match accepted {
                        Ok((stream, peer)) => {
                            connections.spawn(serve(stream, peer));
                        }
                        // Out of file descriptors, for example. Do not spin.
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
            }
        }
        drop(listener);
        connections.shutdown().await;
    });
    Ok(Tunnel {
        local: Some(address),
        port: address.port(),
        stop,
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
