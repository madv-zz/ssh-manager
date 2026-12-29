//! Forwards from a configuration line and what they report, against a real
//! OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

mod support;
mod tunnel;

use std::sync::Arc;

use ssh::forward::{Failure, Forward, State, Status};
use ssh::{Connection, Policy};
use support::{Server, user};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::watch;
use tunnel::{closed, echo, logged_in, ping, soon};

async fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    listener.local_addr().expect("address").port()
}

async fn until(status: &mut watch::Receiver<Status>, wanted: impl Fn(&Status) -> bool) -> Status {
    *soon(status.wait_for(|status| wanted(status)))
        .await
        .expect("status")
}

/// #144: the lines of a configuration become tunnels that say what they do.
#[tokio::test]
async fn each_kind_of_line_becomes_a_tunnel_with_status() {
    let server = Server::start("", ("ed25519", 0));
    let service = echo().await.port();
    let connection = logged_in(&server).await;
    let (port, socks) = (free_port().await, free_port().await);
    let local = Forward::parse_local(&format!("{port} 127.0.0.1:{service}")).expect("local");
    let remote = Forward::parse_remote(&format!("0 127.0.0.1:{service}")).expect("remote");
    let dynamic = Forward::parse_dynamic(&socks.to_string()).expect("dynamic");

    for forward in [local, remote] {
        let tunnel = forward.start(connection.clone()).await.expect("start");
        let mut status = tunnel.watch();
        assert_eq!(tunnel.status(), Status::default());
        assert_eq!(tunnel.status().state, State::Active);

        let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .expect("in");
        ping(&mut stream).await;
        let busy = until(&mut status, |s| s.open == 1).await;
        assert_eq!((busy.total, busy.failed), (1, 0));
        drop(stream);
        until(&mut status, |s| s.open == 0).await;

        soon(tunnel.stop()).await;
        assert_eq!(status.borrow().state, State::Stopped);
    }

    // Something that is not SOCKS counts as a failed connection.
    let tunnel = dynamic.start(connection).await.expect("start");
    let mut stream = TcpStream::connect(("127.0.0.1", socks)).await.expect("in");
    stream.write_all(b"GET /").await.expect("write");
    let status = until(&mut tunnel.watch(), |s| s.failed == 1).await;
    assert_eq!(status.last_failure, Some(Failure::BadRequest));
}

#[tokio::test]
async fn says_why_a_connection_failed() {
    let server = Server::start("", ("ed25519", 0));
    let refusing = Server::start("AllowTcpForwarding no", ("ed25519", 0));
    // Bound and never listening: connecting is refused, and no test that runs
    // at the same time can be given this port.
    let reserved = TcpSocket::new_v4().expect("socket");
    reserved
        .bind("127.0.0.1:0".parse().expect("address"))
        .expect("bind");
    let closed_port = reserved.local_addr().expect("address").port();
    for (server, expected) in [
        (&server, Failure::Unreachable),
        (&refusing, Failure::Forbidden),
    ] {
        let connection = logged_in(server).await;
        let forward =
            Forward::parse_local(&format!("{} 127.0.0.1:{closed_port}", free_port().await))
                .expect("spec");
        let tunnel = forward.start(connection).await.expect("start");
        let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
            .await
            .expect("in");
        assert!(closed(&mut stream).await);
        let status = until(&mut tunnel.watch(), |s| s.failed == 1).await;
        assert_eq!(status.last_failure, Some(expected));
    }

    // And the other way round: nothing listens here.
    let other = Server::start("", ("ed25519", 0));
    let connection = logged_in(&other).await;
    let remote = Forward::parse_remote(&format!("0 127.0.0.1:{closed_port}")).expect("spec");
    let tunnel = remote.start(connection).await.expect("start");
    let mut stream = TcpStream::connect(("127.0.0.1", tunnel.port()))
        .await
        .expect("in");
    assert!(closed(&mut stream).await);
    let status = until(&mut tunnel.watch(), |s| s.failed == 1).await;
    assert_eq!(status.last_failure, Some(Failure::Unreachable));
}

/// A tunnel does not keep looking active when the connection is gone.
#[tokio::test]
async fn a_lost_connection_ends_the_tunnels() {
    let server = Server::start("", ("ed25519", 0));
    // A relay between client and server that can be cut.
    let relay = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let through = relay.local_addr().expect("address").port();
    let to = server.port;
    let cable = tokio::spawn(async move {
        let (mut near, _) = relay.accept().await.expect("accept");
        let mut far = TcpStream::connect(("127.0.0.1", to)).await.expect("server");
        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
    });
    let mut connection = Connection::open("127.0.0.1", through, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    let connection = Arc::new(connection);
    let port = free_port().await;
    let local = Forward::parse_local(&format!("{port} 127.0.0.1:9")).expect("local");
    let local = local.start(connection.clone()).await.expect("start");
    let remote = Forward::parse_remote("0 127.0.0.1:9").expect("remote");
    let remote = remote.start(connection).await.expect("start");

    cable.abort();
    for tunnel in [&local, &remote] {
        let status = until(&mut tunnel.watch(), |s| s.state != State::Active).await;
        assert_eq!(status.state, State::ConnectionLost);
    }
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}
