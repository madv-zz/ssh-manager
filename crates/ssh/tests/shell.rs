//! Interactive shell and host key records, against a real server (Linux only).
#![cfg(target_os = "linux")]

mod support;

use std::process::Command;
use std::time::Duration;

use ssh::known_hosts::{Recorded, Verdict};
use ssh::{Connection, Error, HostCheck, Policy, ShellReader};
use support::{Server, user};

async fn until(reader: &mut ShellReader, seen: &mut String, wanted: &str) {
    let wait = async {
        while !seen.contains(wanted) {
            let data = reader.read().await.expect("shell ended early");
            seen.push_str(&String::from_utf8_lossy(&data));
        }
    };
    let out = tokio::time::timeout(Duration::from_secs(10), wait).await;
    assert!(out.is_ok(), "no {wanted:?} in {seen:?}");
}

/// 1A.4 and 1A.6: a shell that gets our input and our window size.
#[tokio::test]
async fn a_shell_receives_input_and_the_window_size() {
    let server = Server::start("", ("ed25519", 0));
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    connection
        .login_with_key(&user(), server.user_key("ed25519", 0))
        .await
        .expect("login");
    let (mut reader, writer) = connection.shell(91, 27).await.expect("shell");
    let mut seen = String::new();
    writer.write(b"stty size\r").await.expect("write");
    until(&mut reader, &mut seen, "27 91").await;
    writer.resize(100, 40).await.expect("resize");
    writer.write(b"stty size\r").await.expect("write");
    until(&mut reader, &mut seen, "40 100").await;
    writer.write(b"exit\r").await.expect("write");
    let ended = async { while reader.read().await.is_some() {} };
    tokio::time::timeout(Duration::from_secs(10), ended)
        .await
        .expect("the shell ends");
}

/// 1A.5: the reading of `known_hosts` agrees with `ssh-keygen`.
#[test]
fn known_hosts_is_read_like_openssh_does() {
    let server = Server::start("", ("ed25519", 0));
    let other = Server::start("", ("ecdsa", 256));
    let key = server.host_public_key();
    let line = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
    let judge = |text: &str, host: &str, port| Recorded::find(text, host, port).judge(&key);

    assert_eq!(judge("", "sw1.example.com", 22), Verdict::Unknown);
    let plain = format!("# comment\nsw1.example.com,192.0.2.1 {line}");
    assert_eq!(judge(&plain, "SW1.example.com", 22), Verdict::Trusted);
    assert_eq!(judge(&plain, "192.0.2.1", 22), Verdict::Trusted);
    assert_eq!(judge(&plain, "sw1.example.com", 2222), Verdict::Unknown);
    let with_port = format!("[sw1.example.com]:2222 {line}");
    assert_eq!(judge(&with_port, "sw1.example.com", 2222), Verdict::Trusted);
    let wild = format!("*.example.com,!sw9.example.com {line}");
    assert_eq!(judge(&wild, "sw1.example.com", 22), Verdict::Trusted);
    assert_eq!(judge(&wild, "sw9.example.com", 22), Verdict::Unknown);
    let revoked = format!("{plain}@revoked * {line}");
    assert_eq!(judge(&revoked, "sw1.example.com", 22), Verdict::Revoked);
    let elsewhere = std::fs::read_to_string(other.dir.join("host.pub")).expect("key");
    let changed = format!("garbage\nsw1.example.com {elsewhere}");
    assert_eq!(judge(&changed, "sw1.example.com", 22), Verdict::Changed);

    // Hashed names, produced by OpenSSH itself.
    let file = server.dir.join("known_hosts");
    std::fs::write(&file, &plain).expect("write");
    let hashed = Command::new("ssh-keygen")
        .args(["-H", "-f"])
        .arg(&file)
        .output()
        .expect("ssh-keygen");
    assert!(hashed.status.success());
    let text = std::fs::read_to_string(&file).expect("read");
    assert!(text.contains("|1|") && !text.contains("sw1"), "{text}");
    assert_eq!(judge(&text, "sw1.example.com", 22), Verdict::Trusted);
    assert_eq!(judge(&text, "sw2.example.com", 22), Verdict::Unknown);
}

/// A host recorded with one key type is asked for that type, so that a server
/// with several keys is not reported as changed.
#[tokio::test]
async fn asks_the_server_for_the_recorded_key_type() {
    let server = Server::start("HostKey {dir}/host\nHostKey {dir}/host2", ("ed25519", 0));
    let second = std::fs::read_to_string(server.dir.join("host2.pub")).expect("key");
    let text = format!("[127.0.0.1]:{} {second}", server.port);
    let recorded = Recorded::find(&text, "127.0.0.1", server.port);
    let prefer = recorded.algorithms();
    let check = HostCheck::new(move |key| recorded.judge(key) == Verdict::Trusted);

    // Without the preference the server would present its Ed25519 key.
    let without = Recorded::find(&text, "127.0.0.1", server.port);
    let plain = HostCheck::new(move |key| without.judge(key) == Verdict::Trusted);
    let out = Connection::open("127.0.0.1", server.port, Policy::Strict, plain).await;
    assert!(matches!(out, Err(Error::HostKeyRefused)));

    Connection::open(
        "127.0.0.1",
        server.port,
        Policy::Strict,
        check.prefer(prefer),
    )
    .await
    .expect("the recorded key is presented");
}

/// Waiting for the user must not count as a slow server: this decision takes
/// longer than the connection timeout of twenty seconds.
#[tokio::test]
async fn a_slow_decision_is_not_a_timeout() {
    let server = Server::start("", ("ed25519", 0));
    let expected = server.host_public_key();
    let slow = HostCheck::asking(move |key| {
        let same = key.key_data() == expected.key_data();
        async move {
            tokio::time::sleep(Duration::from_secs(22)).await;
            same
        }
    });
    let out = Connection::open("127.0.0.1", server.port, Policy::Strict, slow).await;
    assert!(out.is_ok(), "{:?}", out.err());
}
