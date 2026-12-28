//! What actually goes over the wire, taken from the server's own log.
#![cfg(target_os = "linux")]

mod support;

use ssh::{Connection, Error, Policy, Security};
use support::{Server, user};

const APPROVED: &[&str] = &[
    "ecdh-sha2-nistp256",
    "ecdh-sha2-nistp384",
    "diffie-hellman-group16-sha512",
    "diffie-hellman-group14-sha256",
    "ext-info-c",
    "kex-strict-c-v00@openssh.com",
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "rsa-sha2-512",
    "rsa-sha2-256",
    "aes256-gcm@openssh.com",
    "aes128-gcm@openssh.com",
    "aes256-ctr",
    "aes192-ctr",
    "aes128-ctr",
    "hmac-sha2-512-etm@openssh.com",
    "hmac-sha2-256-etm@openssh.com",
    "hmac-sha2-512",
    "hmac-sha2-256",
    "none",
];

/// Everything the client offered, from the server's debug log.
fn offered(log: &str) -> Vec<String> {
    let mut names = Vec::new();
    let proposal = log
        .split("peer client KEXINIT proposal")
        .nth(1)
        .expect("client proposal in the log");
    for line in proposal.lines().skip(1) {
        let Some((label, list)) = line.trim_start_matches("debug2: ").split_once(": ") else {
            break;
        };
        if label.starts_with("languages") {
            break;
        }
        let list = list.split(" [preauth]").next().unwrap_or_default();
        names.extend(list.split(',').map(str::to_owned));
    }
    names
}

/// 0C.3
#[tokio::test]
async fn the_strict_policy_offers_only_approved_algorithms() {
    let server = Server::start("", ("ed25519", 0));
    Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust())
        .await
        .expect("connect");
    let offered = offered(&server.log());
    for required in [
        "ecdh-sha2-nistp256",
        "kex-strict-c-v00@openssh.com",
        "aes256-ctr",
    ] {
        assert!(
            offered.iter().any(|n| n == required),
            "{required}: {offered:?}"
        );
    }
    for name in &offered {
        assert!(APPROVED.contains(&name.as_str()), "not approved: {name}");
    }
}

/// 0C.4: each old algorithm works as an exception and never without one.
#[tokio::test]
async fn old_algorithms_need_the_legacy_policy() {
    let cases = [
        ("group1", "KexAlgorithms diffie-hellman-group1-sha1"),
        ("group14-sha1", "KexAlgorithms diffie-hellman-group14-sha1"),
        ("aes128-cbc", "Ciphers aes128-cbc"),
        ("aes256-cbc", "Ciphers aes256-cbc"),
        ("3des-cbc", "Ciphers 3des-cbc"),
        ("hmac-sha1", "Ciphers aes128-ctr\nMACs hmac-sha1"),
        (
            "ssh-rsa",
            "HostKeyAlgorithms ssh-rsa\nPubkeyAcceptedAlgorithms +ssh-rsa",
        ),
    ];
    for (name, options) in cases {
        let server = Server::start(options, ("rsa", 3072));
        let strict =
            Connection::open("127.0.0.1", server.port, Policy::Strict, server.trust()).await;
        assert!(
            matches!(strict, Err(Error::Protocol(_))),
            "{name} must not work in strict mode"
        );

        let key = server.user_key("ed25519", 0);
        let mut legacy = Connection::open("127.0.0.1", server.port, Policy::Legacy, server.trust())
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}\n{}", server.log()));
        legacy
            .login_with_key(&user(), key)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}\n{}", server.log()));
        assert_eq!(
            legacy.run("echo old").await.expect(name),
            b"old\n",
            "{name}"
        );
    }
}

/// An exception names algorithms; naming one does not allow the others.
#[tokio::test]
async fn an_exception_allows_only_what_it_names() {
    let server = Server::start("KexAlgorithms diffie-hellman-group1-sha1", ("ed25519", 0));
    let with = |names: &[&str]| Security {
        policy: Policy::Strict,
        allow_old: names.iter().map(|&n| n.to_owned()).collect(),
    };
    let other = with(&["diffie-hellman-group14-sha1", "3des-cbc"]);
    let out = Connection::open("127.0.0.1", server.port, other, server.trust()).await;
    assert!(matches!(out, Err(Error::Protocol(_))));
    let named = with(&["diffie-hellman-group1-sha1"]);
    Connection::open("127.0.0.1", server.port, named, server.trust())
        .await
        .expect("named exception");
}
