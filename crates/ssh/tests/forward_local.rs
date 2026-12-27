//! Local forwarding against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

mod support;
mod tunnel;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use ssh::forward::{self, MAX_CONNECTIONS};
use support::Server;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tunnel::{closed, echo, logged_in, pattern, ping, round_trip, soon};

/// 4C.1: data goes both ways, also much of it, and the end of it is passed on.
#[tokio::test]
async fn a_local_forward_carries_data_both_ways() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward::local(connection, 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    let address = tunnel.local_address().expect("address");
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST, "loopback by default");

    let data = pattern(3 << 20);
    let stream = TcpStream::connect(address).await.expect("connect");
    assert_eq!(round_trip(stream, &data).await, data);
    assert!(server.log().contains("direct-tcpip"), "{}", server.log());
    tunnel.stop().await;
}

#[tokio::test]
async fn another_address_is_used_only_when_asked_for() {
    let server = Server::start("", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let everywhere = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
    let tunnel = forward::local(connection, everywhere, "127.0.0.1", 9)
        .await
        .expect("tunnel");
    assert!(
        tunnel
            .local_address()
            .expect("address")
            .ip()
            .is_unspecified()
    );
}

/// Stopping closes the listener and what goes through it, and frees the
/// connection.
#[tokio::test]
async fn stopping_closes_the_listener_and_its_connections() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward::local(connection.clone(), 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    let port = tunnel.port();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("in");
    ping(&mut stream).await;

    soon(tunnel.stop()).await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert!(closed(&mut stream).await);
    let connection = Arc::into_inner(connection).expect("no tunnel holds it");
    connection.close().await.expect("close");
}

#[tokio::test]
async fn dropping_stops_too() {
    let server = Server::start("", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let tunnel = forward::local(connection, 0, "127.0.0.1", 9)
        .await
        .expect("tunnel");
    let port = tunnel.port();
    drop(tunnel);
    soon(async {
        while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn an_unreachable_target_closes_the_client() {
    let server = Server::start("AllowTcpForwarding no", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward::local(connection, 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("in");
    assert!(closed(&mut stream).await);
}

#[tokio::test]
async fn a_taken_port_is_an_error() {
    let server = Server::start("", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let out = forward::local(connection, server.port, "127.0.0.1", 9).await;
    assert!(out.is_err());
}

/// The connection after the last allowed one waits until a place is free.
#[tokio::test]
async fn the_number_of_connections_is_limited() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward::local(connection, 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    let mut open = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .expect("in");
        ping(&mut stream).await;
        open.push(stream);
    }
    let mut extra = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("waits in the backlog");
    tokio::io::AsyncWriteExt::write_all(&mut extra, b"late")
        .await
        .expect("write");
    let mut back = [0; 4];
    let early = tokio::time::timeout(Duration::from_secs(1), extra.read_exact(&mut back)).await;
    assert!(early.is_err(), "served beyond the limit");
    open.pop();
    soon(extra.read_exact(&mut back)).await.expect("served now");
    assert_eq!(&back, b"late");
}
