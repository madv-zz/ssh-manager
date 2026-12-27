//! The client against a small telnet server in the same process.

use console::telnet;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SE: u8 = 240;
const SB: u8 = 250;
const WILL: u8 = 251;
const DO: u8 = 253;
const DONT: u8 = 254;
const IAC: u8 = 255;

async fn server() -> (TcpListener, u16) {
    let listener = TcpListener::bind(("localhost", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

async fn expect(socket: &mut TcpStream, wanted: &[u8]) {
    let mut got = vec![0; wanted.len()];
    socket.read_exact(&mut got).await.unwrap();
    assert_eq!(got, wanted);
}

#[tokio::test]
async fn a_session_from_negotiation_to_the_end() {
    let (listener, port) = server().await;
    let served = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        #[rustfmt::skip]
        socket
            .write_all(&[IAC, DO, 24, IAC, DO, 31, IAC, WILL, 1, IAC, WILL, 3, IAC, WILL, 5])
            .await
            .unwrap();
        #[rustfmt::skip]
        expect(&mut socket, &[
            IAC, WILL, 24,
            IAC, WILL, 31, IAC, SB, 31, 0, 80, 0, 24, IAC, SE,
            IAC, DO, 1,
            IAC, DO, 3,
            IAC, DONT, 5,
        ])
        .await;
        socket.write_all(&[IAC, SB, 24, 1, IAC, SE]).await.unwrap();
        let mut answer = vec![IAC, SB, 24, 0];
        answer.extend(b"XTERM-256COLOR");
        answer.extend([IAC, SE]);
        expect(&mut socket, &answer).await;
        socket.write_all(b"login: ").await.unwrap();
        expect(&mut socket, b"guest\r\0").await;
        #[rustfmt::skip]
        expect(&mut socket, &[IAC, SB, 31, 0, 132, 0, 43, IAC, SE]).await;
    });
    let (mut reader, writer) = telnet::connect("localhost", port, 80, 24).await.unwrap();
    assert_eq!(reader.read().await.unwrap(), b"login: ");
    assert!(writer.server_echoes());
    writer.write(b"guest\r").await.unwrap();
    writer.resize(132, 43).await.unwrap();
    served.await.unwrap();
    assert_eq!(reader.read().await, None);
}

#[tokio::test]
async fn a_server_that_only_asks_and_never_reads_is_cut_off() {
    // A tiny pipe, so that unread answers pile up at once.
    let (ours, theirs) = tokio::io::duplex(64);
    let (mut unread, mut asking) = tokio::io::split(theirs);
    let flood = tokio::spawn(async move {
        let request = [IAC, DO, 99].repeat(1000);
        while asking.write_all(&request).await.is_ok() {}
    });
    let (mut reader, _writer) = telnet::start(ours, 80, 24);
    assert_eq!(reader.read().await, None);
    flood.abort();
    let mut first = [0; 3];
    unread.read_exact(&mut first).await.unwrap();
    assert_eq!(first, [IAC, 252, 99]);
}

#[tokio::test]
async fn nobody_listening_is_an_error() {
    let (listener, port) = server().await;
    drop(listener);
    assert!(telnet::connect("localhost", port, 80, 24).await.is_err());
}
