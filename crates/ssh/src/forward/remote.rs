//! Remote forwarding: the server listens, the connections come to us.
//!
//! The server opens a channel for each connection. Only channels for a forward
//! that was asked for are accepted, and only the target named here is reached.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use russh::client::{ChannelOpenHandle, Msg};
use russh::{Channel, ChannelOpenFailure};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use super::{
    CHECK_EVERY, Failure, MAX_CONNECTIONS, OPEN_TIMEOUT, Report, State, Tunnel, io_error, pipe,
};
use crate::{Connection, Error};

/// Where a tunnel listens on the server. A bare port number means the
/// server's loopback interface; anything else has to be asked for. The server
/// may still restrict it (`GatewayPorts`).
#[derive(Debug, Clone)]
pub struct RemoteListen {
    address: String,
    port: u16,
}

impl From<u16> for RemoteListen {
    fn from(port: u16) -> Self {
        Self::from(("localhost", port))
    }
}

impl From<(&str, u16)> for RemoteListen {
    fn from((address, port): (&str, u16)) -> Self {
        Self {
            address: address.to_owned(),
            port,
        }
    }
}

type Incoming = (Channel<Msg>, ChannelOpenHandle);

struct Forward {
    id: u64,
    address: String,
    /// Zero while the server still has to choose.
    port: u16,
    to: mpsc::Sender<Incoming>,
}

#[derive(Default)]
struct Table {
    forwards: Vec<Forward>,
    last_id: u64,
}

/// The forwards of one connection.
#[derive(Clone, Default)]
pub(crate) struct Remotes {
    table: Arc<Mutex<Table>>,
    /// One request at a time, so at most one port is still unknown.
    asking: Arc<tokio::sync::Mutex<()>>,
}

impl Remotes {
    fn table(&self) -> MutexGuard<'_, Table> {
        // Nothing panics while holding it, and the list stays usable anyway.
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find(&self, address: &str, port: u32) -> Option<mpsc::Sender<Incoming>> {
        let port = u16::try_from(port).ok().filter(|&port| port != 0)?;
        let table = self.table();
        let on = |wanted: u16| {
            table
                .forwards
                .iter()
                .find(|f| f.port == wanted && f.address == address)
        };
        on(port).or_else(|| on(0)).map(|f| f.to.clone())
    }
}

/// A forward on record, removed when dropped.
struct Entry {
    remotes: Remotes,
    id: u64,
}

impl Entry {
    fn new(remotes: &Remotes, listen: &RemoteListen, to: mpsc::Sender<Incoming>) -> Self {
        let mut table = remotes.table();
        table.last_id += 1;
        let id = table.last_id;
        table.forwards.push(Forward {
            id,
            address: listen.address.clone(),
            port: listen.port,
            to,
        });
        Self {
            remotes: remotes.clone(),
            id,
        }
    }

    fn set_port(&self, port: u16) {
        for forward in &mut self.remotes.table().forwards {
            if forward.id == self.id {
                forward.port = port;
            }
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.remotes.table().forwards.retain(|f| f.id != self.id);
    }
}

/// A channel the server opened. It runs on the connection's own task, so this
/// only hands it over. Dropping `reply` refuses the channel.
pub(crate) async fn incoming(
    remotes: &Remotes,
    address: &str,
    port: u32,
    channel: Channel<Msg>,
    reply: ChannelOpenHandle,
) {
    let Some(to) = remotes.find(address, port) else {
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        return;
    };
    if let Err(full) = to.try_send((channel, reply)) {
        let (_, reply) = full.into_inner();
        reply.reject(ChannelOpenFailure::ResourceShortage).await;
    }
}

/// Have the server listen on `listen` and forward what arrives there to `host`
/// and `port`, as seen from this computer. With port 0 the server chooses one.
pub async fn remote(
    connection: Arc<Connection>,
    listen: impl Into<RemoteListen>,
    host: &str,
    port: u16,
) -> Result<Tunnel, Error> {
    let mut listen = listen.into();
    let (to, arrivals) = mpsc::channel(MAX_CONNECTIONS);
    let entry = {
        let _one = connection.remotes.asking.lock().await;
        // On record before asking: a connection may arrive right away.
        let entry = Entry::new(&connection.remotes, &listen, to);
        let chosen = tokio::time::timeout(
            OPEN_TIMEOUT,
            connection
                .handle
                .tcpip_forward(listen.address.as_str(), u32::from(listen.port)),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        if listen.port == 0 {
            listen.port = u16::try_from(chosen)
                .ok()
                .filter(|&port| port != 0)
                .ok_or(russh::Error::RequestDenied)?;
            entry.set_port(listen.port);
        }
        entry
    };
    let (stop, stopped) = oneshot::channel();
    let port_there = listen.port;
    let target: Arc<(String, u16)> = Arc::new((host.to_owned(), port));
    let (report, status) = Report::new();
    let task = tokio::spawn(serve(
        connection, listen, target, entry, arrivals, stopped, report,
    ));
    Ok(Tunnel {
        local: None,
        port: port_there,
        stop,
        status,
        task,
    })
}

async fn serve(
    connection: Arc<Connection>,
    listen: RemoteListen,
    target: Arc<(String, u16)>,
    entry: Entry,
    mut arrivals: mpsc::Receiver<Incoming>,
    mut stopped: oneshot::Receiver<()>,
    report: Report,
) {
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
            arrival = arrivals.recv() => {
                let Some((channel, reply)) = arrival else { break State::ConnectionLost };
                if connections.len() < MAX_CONNECTIONS {
                    connections.spawn(carry(target.clone(), channel, reply));
                    report.accepted(connections.len());
                } else {
                    report.accepted(connections.len());
                    report.ended(connections.len(), Some(Failure::Full));
                    reply.reject(ChannelOpenFailure::ResourceShortage).await;
                }
            }
        }
    };
    drop(entry);
    drop(arrivals);
    connections.shutdown().await;
    // Fails when the connection is gone, and then so is the listener.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        connection
            .handle
            .cancel_tcpip_forward(listen.address, u32::from(listen.port)),
    )
    .await;
    report.over(end);
}

/// Join one channel to the local target.
async fn carry(
    target: Arc<(String, u16)>,
    channel: Channel<Msg>,
    reply: ChannelOpenHandle,
) -> Option<Failure> {
    let connect = TcpStream::connect((target.0.as_str(), target.1));
    let connected = tokio::time::timeout(OPEN_TIMEOUT, connect)
        .await
        .map_err(|_| Error::Timeout)
        .and_then(|out| out.map_err(io_error));
    match connected {
        Ok(stream) => {
            reply.accept().await;
            pipe(stream, channel.into_stream()).await;
            None
        }
        Err(error) => {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            Some(match error {
                Error::Timeout => Failure::Timeout,
                _ => Failure::Unreachable,
            })
        }
    }
}
