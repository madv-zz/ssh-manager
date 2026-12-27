//! The same questions to us and to `ssh -G` (Linux only).
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::Command;

use inventory::ssh_config::{Config, Context, Settings};

fn directory(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("config-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".ssh/more.d")).expect("dirs");
    dir
}

fn local_user() -> String {
    let out = Command::new("id").arg("-un").output().expect("id");
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

/// What `ssh -G` says, as lowercase keyword and value pairs.
fn openssh(config: &PathBuf, destination: &str) -> Vec<(String, String)> {
    let out = Command::new("ssh")
        .arg("-G")
        .arg("-F")
        .arg(config)
        .arg(destination)
        .output()
        .expect("ssh");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn compare(ours: &Settings, theirs: &[(String, String)], host: &str) {
    let all = |key: &str| -> Vec<&str> {
        theirs
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    };
    let one = |key: &str| all(key).first().copied();
    let local = local_user();
    assert_eq!(
        Some(ours.host_name.as_deref().unwrap_or(host)),
        one("hostname"),
        "{host} hostname"
    );
    assert_eq!(
        Some(ours.user.as_deref().unwrap_or(&local)),
        one("user"),
        "{host} user"
    );
    assert_eq!(
        Some(ours.port.unwrap_or(22).to_string().as_str()),
        one("port"),
        "{host} port"
    );
    assert_eq!(ours.tag.as_deref(), one("tag"), "{host} tag");
    assert_eq!(
        ours.proxy_jump.as_deref(),
        one("proxyjump"),
        "{host} proxyjump"
    );
    assert_eq!(
        ours.host_key_alias.as_deref(),
        one("hostkeyalias"),
        "{host} alias"
    );
    assert_eq!(
        ours.identities_only.unwrap_or(false),
        one("identitiesonly") == Some("yes"),
        "{host} only"
    );
    if !ours.identity_files.is_empty() {
        assert_eq!(
            ours.identity_files,
            all("identityfile"),
            "{host} identity files"
        );
    }
}

/// 1C.1, 1C.2 and 1C.3.
#[test]
fn agrees_with_openssh() {
    let home = directory("compare");
    let ssh = home.join(".ssh");
    let more = ssh.join("more.d");
    let main = format!(
        r#"# a comment
Host sw-?? !sw-99
    User admin
    Port = 2222
Host *.example.com alias
    HostName %h
    IdentityFile /keys/first
    IdentityFile /keys/second
Host alias
    HostName real.example.com
    HostKeyAlias "the alias"
Match host real.example.com
    User matched-host
Match originalhost alias
    Port 2022
Include {more}/*
Host blocked
    Include {ssh}/inside
Match tagged vrp
    ProxyJump jump.example.com
    IdentitiesOnly yes
Match !host *.lab,*.example.com user root
    Port 2323
Host late
    HostName late.example.net
Match final host late.example.net
    User at-the-end
Host *
    User everyone
    IdentityFile /keys/last
"#,
        more = more.display(),
        ssh = ssh.display(),
    );
    std::fs::write(ssh.join("config"), main).expect("config");
    std::fs::write(
        more.join("10-routers"),
        "Host r1 r2\n  Tag vrp\n  HostName 192.0.2.1\n",
    )
    .expect("a");
    std::fs::write(more.join("20-rest"), "Host r2\n  Tag other\n  Port 830\n").expect("b");
    std::fs::write(more.join(".hidden"), "Host *\n  Port 1\n").expect("hidden");
    // Included from inside a block: its own Host lines only count when the
    // surrounding block does.
    std::fs::write(ssh.join("inside"), "Host *\n  Port 4444\n").expect("inside");

    let config = Config {
        file: ssh.join("config"),
        context: Context {
            home: home.clone(),
            local_user: local_user(),
        },
        exec: &|_| None,
    };
    for destination in [
        "sw-01",
        "sw-99",
        "a.example.com",
        "alias",
        "r1",
        "r2",
        "blocked",
        "other",
        "late",
        "x.lab",
    ] {
        compare(
            &config.lookup(destination, None, None),
            &openssh(&ssh.join("config"), destination),
            destination,
        );
    }
    compare(
        &config.lookup("other", Some("root"), None),
        &openssh(&ssh.join("config"), "root@other"),
        "other",
    );

    let names: Vec<String> = config.host_names().into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["alias", "r1", "r2", "blocked", "late"]);
    let _ = std::fs::remove_dir_all(home);
}
