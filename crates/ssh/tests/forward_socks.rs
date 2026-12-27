//! The SOCKS proxy against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

mod support;
mod tunnel;

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use ssh::forward;
use support::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tunnel::{closed, echo, logged_in, pattern, round_trip, soon};

/// Ask the proxy for `port` on `name`; returns the stream and the reply code.
async fn connect(proxy: u16, name: &str, port: u16) -> (TcpStream, u8) {
    let mut stream = TcpStream::connect(("127.0.0.1", proxy))
        .await
        .expect("proxy");
    stream.write_all(&[5, 1, 0]).await.expect("greeting");
    let mut method = [0; 2];
    soon(stream.read_exact(&mut method)).await.expect("method");
    assert_eq!(method, [5, 0]);
    let mut request = vec![5, 1, 0, 3, u8::try_from(name.len()).expect("short")];
    request.extend_from_slice(name.as_bytes());
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await.expect("request");
    let mut reply = [0; 10];
    soon(stream.read_exact(&mut reply)).await.expect("reply");
    (stream, reply[1])
}

/// 4C.3: the server makes the connection the client asks the proxy for.
#[tokio::test]
async fn a_socks_client_reaches_a_service_through_the_server() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward::socks(connection, 0).await.expect("tunnel");
    let address = tunnel.local_address().expect("address");
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST, "loopback by default");

    // A name, so the server does the lookup.
    let (stream, code) = connect(tunnel.port(), "localhost", service.port()).await;
    assert_eq!(code, 0, "{}", server.log());
    let data = pattern(1 << 20);
    assert_eq!(round_trip(stream, &data).await, data);
    assert!(server.log().contains("direct-tcpip"), "{}", server.log());

    soon(tunnel.stop()).await;
    let proxy = SocketAddr::from((Ipv4Addr::LOCALHOST, address.port()));
    assert!(TcpStream::connect(proxy).await.is_err());
}

#[tokio::test]
async fn an_unreachable_target_is_reported() {
    let server = Server::start("AllowTcpForwarding no", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let tunnel = forward::socks(connection, 0).await.expect("tunnel");
    let (mut stream, code) = connect(tunnel.port(), "localhost", 9).await;
    assert_eq!(code, 1);
    assert!(closed(&mut stream).await);
}

/// A client that says nothing does not keep its place for ever.
#[tokio::test]
async fn a_silent_client_is_dropped() {
    let server = Server::start("", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let tunnel = forward::socks(connection, 0).await.expect("tunnel");
    let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("proxy");
    stream.write_all(&[5]).await.expect("half a greeting");
    let end = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut [0; 1])).await;
    assert!(matches!(end, Ok(Ok(0) | Err(_))), "{end:?}");
}
