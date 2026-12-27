//! How a VNC server is reached.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use crate::{Error, Options, Reader, Writer, open};

/// Any stream the protocol can run over.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub type BoxedStream = Box<dyn Stream>;

/// Where the VNC server listens. With a tunnel this is seen from the SSH
/// server, so the default is that server's own loopback interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

impl Default for Address {
    fn default() -> Self {
        Self {
            host: "localhost".to_owned(),
            port: 5900,
        }
    }
}

/// The normal way is through SSH. There is no fallback from one to the other.
pub enum Route<'a> {
    /// Through this SSH connection, which has to be logged in. Nothing listens
    /// on this computer.
    Tunnel(&'a ssh::Connection),
    /// Straight over the network, unencrypted: only as an explicit choice.
    Direct,
}

/// Reach the server, log in and ask for the first screen.
pub async fn connect(
    route: Route<'_>,
    address: &Address,
    options: &Options,
) -> Result<(Reader<BoxedStream>, Writer<BoxedStream>), Error> {
    let stream: BoxedStream = match route {
        Route::Tunnel(connection) => Box::new(
            connection
                .direct_stream(&address.host, address.port)
                .await
                .map_err(|error| match error {
                    ssh::Error::Timeout => Error::Timeout,
                    ssh::Error::Protocol(why) => Error::Tunnel(why.to_string()),
                    other => Error::Tunnel(format!("{other:?}")),
                })?,
        ),
        Route::Direct => Box::new(tcp(address, options.timeout).await?),
    };
    open(stream, options).await
}

async fn tcp(address: &Address, timeout: Duration) -> Result<TcpStream, Error> {
    let stream = tokio::time::timeout(
        timeout,
        TcpStream::connect((address.host.as_str(), address.port)),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    // Key presses and pointer moves are tiny and should not wait.
    stream.set_nodelay(true)?;
    Ok(stream)
}
