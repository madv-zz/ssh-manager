//! Helpers for the tunnel tests.
#![allow(dead_code, reason = "not every test file uses every helper")]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ssh::{Connection, Policy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::support::{Server, user};

pub async fn logged_in(server: &Server) -> Arc<Connection> {
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    Arc::new(connection)
}

/// A service that sends back what it gets, and closes when the sender is done.
pub async fn echo() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut from, mut to) = stream.split();
                let _ = tokio::io::copy(&mut from, &mut to).await;
                let _ = to.shutdown().await;
            });
        }
    });
    address
}

pub async fn soon<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), what)
        .await
        .expect("in time")
}

/// Send `data`, close the sending side and collect everything that comes back.
pub async fn round_trip(stream: TcpStream, data: &[u8]) -> Vec<u8> {
    let (mut from, mut to) = stream.into_split();
    let mut back = Vec::new();
    let send = async {
        to.write_all(data).await.expect("write");
        to.shutdown().await.expect("shutdown");
    };
    let receive = async { from.read_to_end(&mut back).await.expect("read") };
    soon(async { tokio::join!(send, receive) }).await;
    back
}

/// One message there and back, leaving the connection open.
pub async fn ping(stream: &mut TcpStream) {
    stream.write_all(b"ping").await.expect("write");
    let mut back = [0; 4];
    soon(stream.read_exact(&mut back)).await.expect("read");
    assert_eq!(&back, b"ping");
}

/// Whether the other end closed the connection.
pub async fn closed(stream: &mut TcpStream) -> bool {
    matches!(soon(stream.read(&mut [0; 1])).await, Ok(0) | Err(_))
}

pub fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}
