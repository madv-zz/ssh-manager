//! Reaching a made-up VNC server through a real OpenSSH server (Linux only),
//! and directly.
#![cfg(target_os = "linux")]

mod server;
#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::time::Duration;

use server::{pixels, rect, update, welcome};
use ssh::{Connection, Policy};
use support::{Server, user};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use vnc::{Address, Error, Event, Options, Route, connect};

/// A VNC server that shows one red pixel to everyone who connects.
async fn desktop() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            welcome(&mut stream, 1, 1).await;
            let mut message = update(1);
            rect(&mut message, [0, 0, 1, 1], 0);
            message.extend(pixels(1, [255, 0, 0]));
            stream.write_all(&message).await.expect("send");
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
    port
}

async fn red(route: Route<'_>, port: u16) {
    let address = Address {
        host: "127.0.0.1".to_owned(),
        port,
    };
    let work = async {
        let (mut reader, writer) = connect(route, &address, &Options::default())
            .await
            .expect("connect");
        assert!(matches!(reader.next().await, Ok(Event::Updated { .. })));
        assert_eq!(reader.screen().rgba(), [255, 0, 0, 255]);
        writer.close().await.expect("close");
    };
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("in time");
}

#[tokio::test]
async fn the_screen_comes_through_the_tunnel() {
    let sshd = Server::start("", ("ed25519", 0));
    let mut connection = Connection::open("127.0.0.1", sshd.port, Policy::Strict, sshd.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), sshd.user_key("ed25519", 0))
        .await
        .expect("login");
    red(Route::Tunnel(&connection), desktop().await).await;
    assert!(sshd.log().contains("direct-tcpip"), "{}", sshd.log());

    // Nothing listens there: an error, and no other way is tried.
    let unused = Address {
        host: "127.0.0.1".to_owned(),
        port: 1,
    };
    let result = connect(Route::Tunnel(&connection), &unused, &Options::default()).await;
    assert!(matches!(result.err(), Some(Error::Tunnel(_))));
}

#[tokio::test]
async fn a_direct_connection_has_to_be_asked_for() {
    red(Route::Direct, desktop().await).await;
    assert_eq!(Address::default().host, "localhost");
    assert_eq!(Address::default().port, 5900);
}
