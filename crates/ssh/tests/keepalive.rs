//! A connection that is lost without notice, against a real OpenSSH server
//! (Linux only).
#![cfg(target_os = "linux")]

mod support;
mod tunnel;

use std::sync::Arc;
use std::time::Duration;

use ssh::forward::{Forward, State};
use ssh::{Connection, KeepAlive, Options, Policy};
use support::{Server, user};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tunnel::soon;

const QUICK: KeepAlive = KeepAlive {
    interval: Some(Duration::from_secs(1)),
    count: 2,
};

/// A relay to the server that can go silent: both sockets stay open and are
/// still read, but nothing is passed on, as behind a lost route.
async fn relay(to: u16) -> (u16, watch::Sender<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let (silent, muted) = watch::channel(false);
    tokio::spawn(async move {
        let (near, _) = listener.accept().await.expect("accept");
        let far = TcpStream::connect(("127.0.0.1", to)).await.expect("server");
        let (near_in, near_out) = near.into_split();
        let (far_in, far_out) = far.into_split();
        tokio::join!(
            pass(near_in, far_out, muted.clone()),
            pass(far_in, near_out, muted)
        );
    });
    (port, silent)
}

async fn pass(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    muted: watch::Receiver<bool>,
) {
    let mut buffer = [0; 4096];
    while let Ok(length @ 1..) = from.read(&mut buffer).await {
        if !*muted.borrow() && to.write_all(&buffer[..length]).await.is_err() {
            break;
        }
    }
    // Stay silent rather than closing.
    std::future::pending::<()>().await;
}

async fn through(server: &Server, port: u16) -> Arc<Connection> {
    let options = Options {
        security: Policy::Strict.into(),
        keepalive: QUICK,
    };
    let mut connection = Connection::open("127.0.0.1", port, options, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    Arc::new(connection)
}

/// #196: a server that goes silent ends the shell and the tunnels.
#[tokio::test]
async fn a_silent_server_is_noticed() {
    let server = Server::start("", ("ed25519", 0));
    let (port, silent) = relay(server.port).await;
    let connection = through(&server, port).await;
    let (mut reader, _writer) = connection.shell(80, 24).await.expect("shell");
    let remote = Forward::parse_remote("0 127.0.0.1:9").expect("remote");
    let tunnel = remote.start(connection).await.expect("start");

    silent.send(true).expect("relay");
    soon(async { while reader.read().await.is_some() {} }).await;
    let mut status = tunnel.watch();
    let status = soon(status.wait_for(|status| status.state != State::Active)).await;
    assert_eq!(status.expect("status").state, State::ConnectionLost);
}

/// A server that stops answering during the login is given up on.
#[tokio::test]
async fn a_login_that_gets_no_answer_ends() {
    let server = Server::start("", ("ed25519", 0));
    let (port, silent) = relay(server.port).await;
    let mut connection = Connection::open("127.0.0.1", port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection.limit_login(Duration::from_secs(1));
    silent.send(true).expect("relay");
    let key = server.user_key("ed25519", 0);
    let outcome = soon(connection.login_with_key(&user(), key)).await;
    assert!(matches!(outcome, Err(ssh::Error::Timeout)), "{outcome:?}");
}

/// A server that only has nothing to say keeps its connection.
#[tokio::test]
async fn a_quiet_server_stays_connected() {
    let server = Server::start("", ("ed25519", 0));
    let (port, _silent) = relay(server.port).await;
    let connection = through(&server, port).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let out = connection.run("echo here").await.expect("still there");
    assert_eq!(out, b"here\n");
}
