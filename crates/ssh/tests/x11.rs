//! X11 forwarding against a real OpenSSH server (Linux only). The X server is
//! a socket of this test, so what it receives can be looked at.
#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use ssh::x11::{Cookie, Display, Local, MAX_CONNECTIONS, Settings};
use ssh::{Connection, Policy, ShellReader, ShellWriter};
use support::{Server, user};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UnixListener};

const REAL: [u8; 16] = [0xa5; 16];
/// The server writes what it would give to `xauth` into a file instead.
const OPTIONS: &str = "X11Forwarding yes\nXAuthLocation {dir}/xauth";

async fn connect(options: &str) -> (Server, Connection) {
    let server = Server::start(options, ("ed25519", 0));
    let script = server.dir.join("xauth");
    fs::write(
        &script,
        format!("#!/bin/sh\ncat >>{}/given\n", server.dir.display()),
    )
    .expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).expect("mode");
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    (server, connection)
}

fn x_server(server: &Server) -> (UnixListener, Settings) {
    let path = server.dir.join("x");
    let listener = UnixListener::bind(&path).expect("socket");
    let local = Local {
        display: Display::socket(path),
        cookie: Some(Cookie::from(REAL)),
    };
    (listener, local.into())
}

/// Ask the shell for its display and give the TCP port behind it.
async fn display_port(reader: &mut ShellReader, writer: &ShellWriter) -> Option<u16> {
    // The echo of the command does not contain the markers themselves.
    writer
        .write(b"echo A\"\"T$DISPLAY=E\"\"ND\r")
        .await
        .expect("write");
    let mut seen = String::new();
    let wait = async {
        loop {
            let data = reader.read().await.expect("shell ended early");
            seen.push_str(&String::from_utf8_lossy(&data));
            if let Some((shown, _)) = seen
                .split_once("AT")
                .and_then(|(_, r)| r.split_once("=END"))
            {
                return shown.to_owned();
            }
        }
    };
    let shown = tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("an answer");
    if shown.is_empty() {
        return None;
    }
    let number = shown.split_once(':').expect("display").1;
    let number: u16 = number
        .split('.')
        .next()
        .expect("number")
        .parse()
        .expect("number");
    Some(6000 + number)
}

/// The cookie the server got, which is what its programs present.
fn given(server: &Server) -> [u8; 16] {
    let text = fs::read_to_string(server.dir.join("given")).expect("xauth input");
    let line = text.lines().find(|l| l.starts_with("add ")).expect("add");
    let hex = line.split_whitespace().last().expect("cookie");
    assert_eq!(hex.len(), 32, "{line}");
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
}

fn setup(cookie: &[u8; 16]) -> Vec<u8> {
    let mut packet = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
    packet.extend_from_slice(b"MIT-MAGIC-COOKIE-1\0\0");
    packet.extend_from_slice(cookie);
    packet
}

/// A program on the server: connect to the display and send `first`.
async fn program(port: u16, first: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("display");
    stream.write_all(first).await.expect("setup");
    stream
}

/// The connection is closed, without anything sent back.
async fn closed(mut stream: TcpStream, within: Duration) {
    let mut answer = Vec::new();
    // A reset is a close as well.
    let _ = tokio::time::timeout(within, stream.read_to_end(&mut answer))
        .await
        .expect("closed in time");
    assert_eq!(answer, b"");
}

async fn nothing_arrived(x: &UnixListener) {
    let out = tokio::time::timeout(Duration::from_millis(200), x.accept()).await;
    assert!(out.is_err(), "the local X server was reached");
}

const SOON: Duration = Duration::from_secs(5);

/// The test servers share the X display numbers of this computer, and two
/// picking one at the same moment make one of them refuse.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 6B.1: the local server gets the real cookie, the server never does.
#[tokio::test]
async fn forwards_with_the_cookie_replaced() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (server, connection) = connect(OPTIONS).await;
    let (x, settings) = x_server(&server);
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, settings)
        .await
        .expect("shell");
    let forwarding = forwarding.expect("the server agrees");
    let port = display_port(&mut reader, &writer).await.expect("DISPLAY");
    let fake = given(&server);
    assert_ne!(fake, REAL);

    let mut far = program(port, &[setup(&fake).as_slice(), b"request"].concat()).await;
    let (mut near, _) = tokio::time::timeout(SOON, x.accept())
        .await
        .expect("in time")
        .expect("accept");
    let mut received = vec![0; 48 + 7];
    near.read_exact(&mut received).await.expect("read");
    assert_eq!(received, [setup(&REAL).as_slice(), b"request"].concat());
    near.write_all(b"reply").await.expect("write");
    let mut reply = [0; 5];
    far.read_exact(&mut reply).await.expect("read");
    assert_eq!(&reply, b"reply");

    // Dropping the forwarding ends the open connection and refuses new ones,
    // even while the shell and the server's listener are still there.
    drop(forwarding);
    closed(far, SOON).await;
    let late = program(port, &setup(&fake)).await;
    closed(late, SOON).await;
    nothing_arrived(&x).await;
}

#[tokio::test]
async fn refuses_a_wrong_cookie_and_a_wrong_packet() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (server, connection) = connect(OPTIONS).await;
    let (x, settings) = x_server(&server);
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, settings)
        .await
        .expect("shell");
    let _forwarding = forwarding.expect("the server agrees");
    let port = display_port(&mut reader, &writer).await.expect("DISPLAY");
    let mut wrong = given(&server);
    wrong[15] ^= 1;

    // Not even the real cookie opens the way.
    for cookie in [wrong, REAL] {
        closed(program(port, &setup(&cookie)).await, SOON).await;
    }
    // A packet that asks for no authorisation is closed at its header.
    let none = [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    closed(program(port, &none).await, SOON).await;
    nothing_arrived(&x).await;
}

#[tokio::test]
async fn limits_the_waiting_time_and_the_number_of_connections() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (server, connection) = connect(OPTIONS).await;
    let (x, settings) = x_server(&server);
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, settings)
        .await
        .expect("shell");
    let _forwarding = forwarding.expect("the server agrees");
    let port = display_port(&mut reader, &writer).await.expect("DISPLAY");

    let started = Instant::now();
    let mut idle = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        idle.push(program(port, b"l").await);
    }
    // One too many is turned down at once, well before the setup time is over.
    closed(program(port, b"l").await, SOON).await;
    assert!(started.elapsed() < Duration::from_secs(9));
    // And the silent ones are dropped when their time is over.
    for stream in idle {
        closed(stream, Duration::from_secs(20)).await;
    }
    assert!(started.elapsed() >= Duration::from_secs(9));
    nothing_arrived(&x).await;
}

#[tokio::test]
async fn stops_accepting_after_the_given_time() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (server, connection) = connect(OPTIONS).await;
    let (x, mut settings) = x_server(&server);
    settings.accept_for = Some(Duration::from_secs(3));
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, settings)
        .await
        .expect("shell");
    let _forwarding = forwarding.expect("the server agrees");
    let port = display_port(&mut reader, &writer).await.expect("DISPLAY");
    let fake = given(&server);

    let _far = program(port, &setup(&fake)).await;
    tokio::time::timeout(SOON, x.accept())
        .await
        .expect("in time")
        .expect("accept");
    tokio::time::sleep(Duration::from_secs(4)).await;
    closed(program(port, &setup(&fake)).await, SOON).await;
    nothing_arrived(&x).await;
}

#[tokio::test]
async fn is_off_unless_asked_and_a_refusal_leaves_the_shell() {
    let _one = ONE_AT_A_TIME.lock().await;
    let (_server, connection) = connect(OPTIONS).await;
    let (mut reader, writer) = connection.shell(80, 24).await.expect("shell");
    assert_eq!(display_port(&mut reader, &writer).await, None);

    let (server, connection) = connect("X11Forwarding no").await;
    let (_x, settings) = x_server(&server);
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, settings)
        .await
        .expect("shell");
    assert!(forwarding.is_none());
    assert_eq!(display_port(&mut reader, &writer).await, None);
}

/// The proof with real programs: `Xvfb` with a cookie, the server's own
/// `xauth`, and `xwd` taking a picture of the screen through the connection.
#[tokio::test]
#[ignore = "needs Xvfb, xauth and xwd, as in the e2e image"]
async fn a_real_x_program_reaches_a_real_x_server() {
    let _one = ONE_AT_A_TIME.lock().await;
    use std::process::{Command, Stdio};

    let server = Server::start("X11Forwarding yes", ("ed25519", 0));
    let authority = server.dir.join("authority");
    let cookie = "00112233445566778899aabbccddeeff";
    let added = Command::new("xauth")
        .arg("-f")
        .arg(&authority)
        .args(["add", &format!("{}/unix:77", hostname()), ".", cookie])
        .status()
        .expect("xauth");
    assert!(added.success());
    let mut xvfb = Command::new("Xvfb")
        .args([":77", "-nolisten", "tcp", "-auth"])
        .arg(&authority)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("Xvfb");
    let started = Instant::now();
    while !fs::exists("/tmp/.X11-unix/X77").expect("socket") {
        assert!(started.elapsed() < SOON, "Xvfb did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let file = fs::read(&authority).expect("authority");
    let local = Local {
        display: Display::parse(":77").expect("display"),
        cookie: Cookie::from_authority(&file, 77, &hostname()),
    };
    assert!(local.cookie.is_some(), "read what xauth wrote");
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    let (mut reader, writer, forwarding) = connection
        .shell_with_x11(80, 24, local)
        .await
        .expect("shell");
    let _forwarding = forwarding.expect("the server agrees");
    writer
        .write(b"xwd -root -silent | wc -c | sed 's/^/size=/'; echo do''ne\r")
        .await
        .expect("write");
    let mut seen = String::new();
    let wait = async {
        while !seen.contains("done\r") {
            let data = reader.read().await.expect("shell ended early");
            seen.push_str(&String::from_utf8_lossy(&data));
        }
    };
    let out = tokio::time::timeout(Duration::from_secs(20), wait).await;
    let _ = xvfb.kill();
    let _ = xvfb.wait();
    assert!(out.is_ok(), "{seen}");
    let size: usize = seen
        .rsplit_once("size=")
        .and_then(|(_, r)| r.split_whitespace().next()?.parse().ok())
        .expect("size");
    // A whole screen, not an error message.
    assert!(size > 100_000, "{seen}");
}

fn hostname() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .expect("hostname")
        .trim_end()
        .to_owned()
}
