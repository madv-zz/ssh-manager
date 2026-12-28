//! Against a real OpenSSH server (Linux only).
#![cfg(target_os = "linux")]

mod support;

use std::process::Command;

use ssh::{Connection, Error, Policy};
use support::{Server, user};

const ED25519: (&str, u32) = ("ed25519", 0);

async fn login(server: &Server, kind: &str, size: u32) -> Result<Vec<u8>, Error> {
    let key = server.user_key(kind, size);
    let mut connection =
        Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust()).await?;
    connection.login_with_key(&user(), key).await?;
    connection.run("echo hello").await
}

/// 0C.1: the test server itself works with the OpenSSH client.
#[test]
fn openssh_client_can_log_in() {
    let server = Server::start("", ED25519);
    server.user_key("ed25519", 0);
    let out = Command::new("ssh")
        .args(["-F", "/dev/null", "-o", "StrictHostKeyChecking=no"])
        .args(["-o", "UserKnownHostsFile=/dev/null", "-o", "BatchMode=yes"])
        .args(["-p", &server.port.to_string(), "-i"])
        .arg(server.dir.join("user-ed25519-0"))
        .args([&format!("{}@127.0.0.1", user()), "echo hello"])
        .output()
        .expect("ssh");
    assert_eq!(out.stdout, b"hello\n", "{}", server.log());
}

#[tokio::test]
async fn logs_in_with_an_ecdsa_key() {
    let server = Server::start("", ED25519);
    for size in [256, 384] {
        let out = login(&server, "ecdsa", size).await;
        assert_eq!(out.expect("ecdsa"), b"hello\n", "{}", server.log());
    }
}

#[tokio::test]
async fn logs_in_with_an_ed25519_key() {
    let server = Server::start("", ED25519);
    let out = login(&server, "ed25519", 0).await;
    assert_eq!(out.expect("ed25519"), b"hello\n", "{}", server.log());
    // The marker the untrusted-host test looks for does appear on a real login.
    assert!(
        server.log().contains("userauth-request"),
        "{}",
        server.log()
    );
}

#[tokio::test]
async fn logs_in_with_an_rsa_key_using_sha2() {
    let server = Server::start("", ("rsa", 3072));
    let out = login(&server, "rsa", 3072).await;
    assert_eq!(out.expect("rsa"), b"hello\n", "{}", server.log());
    // The signature the server received, not merely what was proposed.
    assert!(
        server.log().contains("pkalg rsa-sha2-512"),
        "{}",
        server.log()
    );
}

#[tokio::test]
async fn a_short_rsa_key_is_refused_by_the_strict_policy() {
    let server = Server::start("", ED25519);
    let out = login(&server, "rsa", 2048).await;
    assert!(matches!(out, Err(Error::WeakKey)), "{out:?}");
}

#[tokio::test]
async fn a_short_rsa_host_key_is_refused_by_the_strict_policy() {
    let server = Server::start("", ("rsa", 2048));
    let out = login(&server, "ed25519", 0).await;
    assert!(matches!(out, Err(Error::ShortHostKey(2048))), "{out:?}");
}

#[tokio::test]
async fn an_untrusted_host_key_stops_before_logging_in() {
    let server = Server::start("", ED25519);
    let out = Connection::open(
        "127.0.0.1",
        server.port,
        Policy::Strict,
        ssh::HostCheck::new(|_| false),
    )
    .await;
    assert!(matches!(out, Err(Error::HostKeyRefused)));
    assert!(
        !server.log().contains("userauth-request"),
        "{}",
        server.log()
    );
}

#[tokio::test]
async fn an_unknown_user_key_is_refused() {
    let server = Server::start("", ED25519);
    let other = Server::start("", ED25519);
    let key = other.user_key("ed25519", 0);
    let mut connection = Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    let out = connection.login_with_key(&user(), key).await;
    assert!(matches!(out, Err(Error::AuthRefused)), "{out:?}");
}

/// The FIPS module stays active when the SSH library is linked in.
#[test]
fn fips_mode_holds_with_the_ssh_library() {
    vault::require_fips().expect("FIPS mode");
}

/// 0C.5
#[tokio::test]
async fn connects_through_a_jump_host() {
    let jump = Server::start("", ED25519);
    let target = Server::start("", ED25519);
    let mut first = Connection::open("127.0.0.1", jump.port, Policy::Strict, jump.trust())
        .await
        .expect("jump host");
    first
        .login_with_key(&user(), jump.user_key("ed25519", 0))
        .await
        .expect("jump login");
    let mut second = first
        .jump("127.0.0.1", target.port, Policy::Strict, target.trust())
        .await
        .expect("through jump");
    second
        .login_with_key(&user(), target.user_key("ed25519", 0))
        .await
        .expect("target login");
    assert_eq!(second.run("echo far").await.expect("run"), b"far\n");
    assert!(jump.log().contains("direct-tcpip"), "{}", jump.log());
}

/// 0D.1: the probe program against the test server, with a known_hosts file.
#[test]
fn the_probe_program_runs_one_command_and_needs_a_known_host() {
    let server = Server::start("", ED25519);
    server.user_key("ed25519", 0);
    let known = server.dir.join("known_hosts");
    let probe = || {
        Command::new(env!("CARGO"))
            .args([
                "run",
                "--quiet",
                "--locked",
                "--offline",
                "--example",
                "probe",
                "--",
            ])
            .args(["127.0.0.1", &server.port.to_string(), &user()])
            .arg(&known)
            .arg(server.dir.join("user-ed25519-0"))
            .arg("echo probed")
            .output()
            .expect("probe")
    };

    std::fs::write(&known, "").expect("empty known_hosts");
    let refused = probe();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("HostKeyRefused"));
    assert_eq!(std::fs::read(&known).expect("read"), b"", "never written");

    let host_key = std::fs::read_to_string(server.dir.join("host.pub")).expect("key");
    std::fs::write(&known, format!("[127.0.0.1]:{} {host_key}", server.port)).expect("write");
    let out = probe();
    assert_eq!(
        out.stdout,
        b"probed\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn a_p521_host_key_is_accepted_by_the_strict_policy() {
    let server = Server::start("", ("ecdsa", 521));
    let out = login(&server, "ed25519", 0).await;
    assert_eq!(out.expect("p521"), b"hello\n", "{}", server.log());
    assert!(
        server.log().contains("ecdsa-sha2-nistp521"),
        "{}",
        server.log()
    );
}
