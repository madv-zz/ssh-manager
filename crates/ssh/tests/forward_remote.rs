//! Remote forwarding, against a real OpenSSH server and against a server of
//! our own that misbehaves (Linux only).
#![cfg(target_os = "linux")]

mod support;
mod tunnel;

use std::sync::Arc;

use russh::keys::load_secret_key;
use russh::server::{self, Auth, Session};
use russh::{Channel, ChannelOpenFailure};
use ssh::forward;
use ssh::{Connection, HostCheck, Policy};
use support::{Server, user};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tunnel::{closed, echo, logged_in, pattern, ping, round_trip, soon};

/// 4C.2: what arrives on the server comes out at the local service.
#[tokio::test]
async fn a_remote_forward_carries_data_both_ways() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    // Port 0: the server chooses, so two of these cannot collide.
    let tunnel = forward::remote(connection, 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    assert_ne!(tunnel.port(), 0);
    assert_eq!(tunnel.local_address(), None);

    let data = pattern(3 << 20);
    let stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("connect to the server's side");
    assert_eq!(round_trip(stream, &data).await, data);
    tunnel.stop().await;
}

#[tokio::test]
async fn each_forward_reaches_its_own_target() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let other = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let other_port = other.local_addr().expect("address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = other.accept().await {
            let _ = stream.write_all(b"other").await;
        }
    });
    let connection = logged_in(&server).await;
    let first = forward::remote(connection.clone(), 0, "127.0.0.1", service.port())
        .await
        .expect("first");
    let second = forward::remote(connection, 0, "127.0.0.1", other_port)
        .await
        .expect("second");

    let mut stream = TcpStream::connect(("127.0.0.1", second.port()))
        .await
        .expect("second");
    let mut back = Vec::new();
    soon(stream.read_to_end(&mut back)).await.expect("read");
    assert_eq!(back, b"other");
    let mut stream = TcpStream::connect(("127.0.0.1", first.port()))
        .await
        .expect("first");
    ping(&mut stream).await;
}

/// A forward on a port below the range the kernel hands out by itself. Once
/// the server lets such a port go, no other test is given it, so whether
/// something still answers there says whether the listener is gone.
async fn forward_on_a_port_of_our_own(connection: &Arc<Connection>, to: u16) -> forward::Tunnel {
    let range = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").expect("range");
    let first: u16 = range
        .split_whitespace()
        .next()
        .and_then(|first| first.parse().ok())
        .expect("first ephemeral port");
    // Another run on this computer starts elsewhere.
    let offset = u16::try_from(std::process::id() % 5000).expect("small");
    for port in (1025..first - offset).rev().take(100) {
        if let Ok(tunnel) = forward::remote(connection.clone(), port, "127.0.0.1", to).await {
            return tunnel;
        }
    }
    panic!("no free port below the ephemeral range");
}

#[tokio::test]
async fn stopping_closes_the_servers_listener() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let connection = logged_in(&server).await;
    let tunnel = forward_on_a_port_of_our_own(&connection, service.port()).await;
    let port = tunnel.port();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("in");
    ping(&mut stream).await;

    soon(tunnel.stop()).await;
    assert!(
        TcpStream::connect(("127.0.0.1", port)).await.is_err(),
        "{}",
        server.log()
    );
    assert!(closed(&mut stream).await);
    let connection = Arc::into_inner(connection).expect("no tunnel holds it");
    connection.close().await.expect("close");
}

#[tokio::test]
async fn a_refused_request_is_an_error() {
    let server = Server::start("AllowTcpForwarding no", ("ed25519", 0));
    let connection = logged_in(&server).await;
    let out = forward::remote(connection, 0, "127.0.0.1", 9).await;
    assert!(out.is_err());
}

#[tokio::test]
async fn an_unreachable_local_service_closes_the_client() {
    let server = Server::start("", ("ed25519", 0));
    // Nothing listens there, and unlike a port that was just free it is never
    // given to another test.
    let port = 1;
    let connection = logged_in(&server).await;
    let tunnel = forward::remote(connection, 0, "127.0.0.1", port)
        .await
        .expect("tunnel");
    let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("in");
    assert!(closed(&mut stream).await);
}

/// The port the misbehaving server says it listens on.
const GIVEN: u32 = 4022;

/// Accepts any login and any forward, and then lets the test open whatever
/// forwarded channels it likes.
struct Rogue(mpsc::Sender<server::Handle>);

impl server::Handler for Rogue {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn tcpip_forward(
        &mut self,
        _address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        *port = GIVEN;
        let _ = self.0.send(session.handle()).await;
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        _port: u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let _ = self.0.send(session.handle()).await;
        Ok(true)
    }
}

/// A connection to a rogue server, and the server's handle on it, which
/// arrives with the first request.
async fn rogue(keys: &Server) -> (Arc<Connection>, mpsc::Receiver<server::Handle>) {
    // Made at run time by the test server's helper.
    let client_key = keys.user_key("ed25519", 0);
    let host_key = load_secret_key(keys.dir.join("host"), None).expect("host key");
    let mut config = server::Config::default();
    config.keys.push(host_key);
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let (requests, handles) = mpsc::channel(8);
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let session = server::run_stream(config, stream, Rogue(requests))
            .await
            .expect("handshake");
        let _ = session.await;
    });
    let expected = keys.host_public_key();
    let check = HostCheck::new(move |key| key.key_data() == expected.key_data());
    let mut connection = Connection::open("127.0.0.1", port, Policy::Strict, check)
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), client_key)
        .await
        .expect("login");
    (Arc::new(connection), handles)
}

async fn open(server: &server::Handle, address: &str, port: u32) -> Result<(), ChannelOpenFailure> {
    let out: Result<Channel<server::Msg>, russh::Error> =
        soon(server.channel_open_forwarded_tcpip(address, port, "192.0.2.1", 5000)).await;
    match out {
        Ok(_) => Ok(()),
        Err(russh::Error::ChannelOpenFailure(reason)) => Err(reason),
        Err(other) => panic!("{other:?}"),
    }
}

/// A server may not open channels that nobody asked for.
#[tokio::test]
async fn only_requested_forwards_are_accepted() {
    let keys = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let (connection, mut handles) = rogue(&keys).await;
    let tunnel = forward::remote(connection.clone(), 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    assert_eq!(u32::from(tunnel.port()), GIVEN);
    let server = soon(handles.recv()).await.expect("handle");

    assert_eq!(open(&server, "localhost", GIVEN).await, Ok(()));
    let refused = Err(ChannelOpenFailure::AdministrativelyProhibited);
    assert_eq!(open(&server, "localhost", GIVEN + 1).await, refused);
    assert_eq!(open(&server, "0.0.0.0", GIVEN).await, refused);
    assert_eq!(open(&server, "localhost", 0).await, refused);
    assert_eq!(open(&server, "localhost", GIVEN + 0x1_0000).await, refused);

    soon(tunnel.stop()).await;
    assert_eq!(open(&server, "localhost", GIVEN).await, refused);
    drop(connection);
}

#[tokio::test]
async fn a_server_cannot_open_more_than_the_limit() {
    let keys = Server::start("", ("ed25519", 0));
    let service = echo().await;
    let (connection, mut handles) = rogue(&keys).await;
    let tunnel = forward::remote(connection, 0, "127.0.0.1", service.port())
        .await
        .expect("tunnel");
    let server = soon(handles.recv()).await.expect("handle");
    let mut open_channels = Vec::new();
    for _ in 0..forward::MAX_CONNECTIONS {
        let channel =
            soon(server.channel_open_forwarded_tcpip("localhost", GIVEN, "192.0.2.1", 5000)).await;
        open_channels.push(channel.expect("within the limit"));
    }
    assert_eq!(
        open(&server, "localhost", GIVEN).await,
        Err(ChannelOpenFailure::ResourceShortage)
    );
    let mut watch = tunnel.watch();
    let full = soon(watch.wait_for(|status| status.failed == 1))
        .await
        .expect("status");
    assert_eq!(full.last_failure, Some(forward::Failure::Full));
    assert_eq!(full.open, forward::MAX_CONNECTIONS);
}
