//! Reading PuTTY's registry on a real Windows. Only on the throw-away machine
//! of the checks: it writes into the registry of the current user.
#![cfg(windows)]

use std::process::Command;

use ssh_manager::resolve::Environment;

fn add(key: &str, name: &str, value: &str) {
    let key = format!(r"HKCU\Software\SimonTatham\PuTTY\{key}");
    let status = Command::new("reg")
        .args(["add", &key, "/v", name, "/t", "REG_SZ", "/d", value, "/f"])
        .status()
        .expect("reg");
    assert!(status.success());
}

#[test]
fn sessions_and_host_keys_are_read_from_the_registry() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        return;
    }
    add(r"Sessions\lab%20switch", "HostName", "switch.example.com");
    add(r"Sessions\lab%20switch", "Protocol", "ssh");
    add(
        "SshHostKeys",
        "ssh-ed25519@2202:localhost",
        "0x79bf5fee9a43b3b7a9d314bfe884c0af22581b29815ef81a0aaf7147d0110109,0x79af08909920cf0061af372eb7f3bb08b566077ff270fdfc86217906b29d09e7",
    );
    let environment = Environment {
        home: std::env::temp_dir(),
        local_user: "test".to_owned(),
        agent: None,
        language: ssh_manager::prefs::Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: false,
    };
    let found = ssh_manager::putty_local::read(&environment).expect("read");
    assert!(found.sessions.iter().any(|s| s.name == "lab switch"));
    assert_eq!(found.host_keys.len(), 1, "{:?}", found.skipped);
}
