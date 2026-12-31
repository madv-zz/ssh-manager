//! Sessions and accepted host keys of `PuTTY`. All hosts and files are made up.

mod putty_vectors;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use import::hostkeys::{self, HostKey};
use putty_vectors::VECTORS;
use ssh::keys::{HashAlg, PublicKey};
use ssh_manager::cli::Target;
use ssh_manager::host_keys::{Standing, judge};
use ssh_manager::imported::Failure;
use ssh_manager::lang::ENGLISH;
use ssh_manager::putty_local;
use ssh_manager::resolve::{Environment, PAGEANT, agent_address};
use ssh_manager::session::Session;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-putty-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("dir");
        Self(path)
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(&path, content).expect("write");
        path
    }

    fn environment(&self) -> Environment {
        let mut environment = Environment::of_this_user();
        environment.read_ssh_config = true;
        environment.home = self.0.clone();
        environment.known_hosts = String::new();
        environment
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The stored value of vector `n`, under another name.
fn stored(n: usize, name: &str) -> String {
    let (line, _) = VECTORS[n];
    let value = line.split_once(' ').expect("value").1;
    format!("{name} {value}")
}

fn public(n: usize) -> PublicKey {
    PublicKey::from_openssh(VECTORS[n].1).expect("public key")
}

fn keys(lines: &[String]) -> Vec<HostKey> {
    let found = hostkeys::file(lines.join("\n").as_bytes()).expect("parse");
    assert!(found.skipped.is_empty(), "{:?}", found.skipped);
    found.keys
}

#[test]
fn what_putty_stored_is_the_key_of_the_server() {
    let lines: Vec<String> = VECTORS.iter().map(|v| v.0.to_owned()).collect();
    let found = keys(&lines);
    assert_eq!(found.len(), VECTORS.len());
    for (n, key) in found.iter().enumerate() {
        assert_eq!(key.host, "localhost");
        assert_eq!(usize::from(key.port), 2201 + n);
        assert_eq!(key.blob, public(n).to_bytes().expect("bytes"), "vector {n}");
    }
}

#[test]
fn a_key_that_differs_from_a_record_is_never_offered_as_new() {
    let dir = Dir::new("judge");
    // Another key of the same kind, of another kind, and the same key.
    let user_file = format!(
        "same.example.com {}\nother.example.com {}\n@revoked gone.example.com {}\n",
        VECTORS[1].1, VECTORS[0].1, VECTORS[1].1
    );
    dir.file(".ssh/known_hosts", &user_file);
    // A file only an alias of the configuration names.
    dir.file(
        ".ssh/config",
        "Host lab\n  HostName alias.example.com\n  UserKnownHostsFile ~/.ssh/lab_hosts\n",
    );
    dir.file(
        ".ssh/lab_hosts",
        &format!("alias.example.com {}\n", VECTORS[2].1),
    );
    let mut environment = dir.environment();
    environment.known_hosts = format!("[app.example.com]:2222 {}\n", VECTORS[2].1);
    let offered = keys(&[
        stored(1, "ssh-ed25519@22:same.example.com"),
        stored(1, "ssh-ed25519@22:other.example.com"),
        stored(1, "ssh-ed25519@22:gone.example.com"),
        stored(1, "ssh-ed25519@22:alias.example.com"),
        stored(1, "ssh-ed25519@2222:app.example.com"),
        stored(1, "ssh-ed25519@22:new.example.com"),
        // The same twice is one; two different ones of one kind are neither.
        stored(1, "ssh-ed25519@22:new.example.com"),
        stored(1, "ssh-ed25519@22:twice.example.com"),
        stored(2, "ssh-ed25519@22:twice.example.com"),
    ]);
    let (judged, unreadable) = judge(&offered, &environment).expect("readable");
    assert!(unreadable.is_empty());
    let standing: Vec<(&str, Standing)> = judged
        .iter()
        .map(|k| (k.listed.as_str(), k.standing))
        .collect();
    assert_eq!(
        standing,
        [
            ("same.example.com", Standing::Known),
            ("other.example.com", Standing::Conflict),
            ("gone.example.com", Standing::Revoked),
            ("alias.example.com", Standing::Conflict),
            ("[app.example.com]:2222", Standing::Conflict),
            ("new.example.com", Standing::New),
            ("twice.example.com", Standing::Conflict),
            ("twice.example.com", Standing::Conflict),
        ]
    );
    let new = &judged[5];
    assert_eq!(
        new.fingerprint,
        public(1).fingerprint(HashAlg::Sha256).to_string()
    );
    assert!(new.still_new(""));
    // A key that was recorded in the meantime stops the import.
    assert!(!new.still_new(&format!("new.example.com {}\n", VECTORS[2].1)));
}

#[test]
fn hostile_host_keys_are_refused() {
    let value = VECTORS[1].0.split_once(' ').expect("value").1;
    for name in [
        "ssh-ed25519@22:*.example.com",
        "ssh-ed25519@22:a.example.com,b.example.com",
        "ssh-ed25519@22:!a",
        "ssh-ed25519@22:|1|x|y",
        "ssh-ed25519@22:@revoked",
        "ssh-ed25519@22:%23comment",
        "ssh-ed25519@22:a%20b",
        "ssh-ed25519@22:a%0Ab",
        "ssh-ed25519@22:[a]:2",
        "ssh-ed25519@22:ex\u{e4}mple",
        "ssh-ed25519@0:a",
        "ssh-ed25519@70000:a",
        "ssh-ed25519:a",
        "dss@22:a",
        "rsa@22:a",
    ] {
        let found = hostkeys::file(format!("{name} {value}").as_bytes()).expect("parse");
        assert!(found.keys.is_empty(), "{name}: {:?}", found.keys);
        assert_eq!(found.skipped.len(), 1, "{name}");
    }
    let long = format!("0x{}", "f".repeat(4097));
    for value in [
        "",
        "0x1",
        "0x1,0x2,0x3",
        "1,2",
        "0x,0x1",
        "0xg,0x1",
        &format!("0x1,{long}"),
        // y does not fit the curve.
        &format!("0x1,0x{}", "f".repeat(64)),
    ] {
        let line = format!("ssh-ed25519@22:a {value}");
        let found = hostkeys::file(line.as_bytes()).expect("parse");
        assert!(found.keys.is_empty(), "{value}");
    }
    let wrong_curve = "ecdsa-sha2-nistp256@22:a nistp384,0x1,0x2";
    assert!(
        hostkeys::file(wrong_curve.as_bytes())
            .expect("parse")
            .keys
            .is_empty()
    );
    let many = "x y\n".repeat(import::MAX_SESSIONS + 1);
    assert_eq!(
        hostkeys::file(many.as_bytes()),
        Err(import::Error::TooManySessions)
    );
}

// Windows reads the registry of the user instead, which a test does not touch.
#[cfg(not(windows))]
#[test]
fn reads_putty_of_this_computer() {
    let dir = Dir::new("local");
    assert_eq!(
        putty_local::read(&dir.environment()).err(),
        Some(Failure::NoPutty)
    );
    dir.file(
        ".config/putty/sessions/lab%20switch",
        "HostName=switch.example.com\nProtocol=ssh\n",
    );
    dir.file(".config/putty/sshhostkeys", VECTORS[1].0);
    let found = putty_local::read(&dir.environment()).expect("read");
    assert_eq!(found.sessions[0].name, "lab switch");
    assert_eq!(found.host_keys.len(), 1);
}

#[test]
fn pageant_is_asked_on_windows_when_nothing_else_is_named() {
    assert_eq!(agent_address(None, None, true).as_deref(), Some(PAGEANT));
    assert_eq!(agent_address(None, None, false), None);
    assert_eq!(agent_address(Some("none"), Some("/s"), true), None);
    assert_eq!(agent_address(None, Some("/s"), true).as_deref(), Some("/s"));
    assert_eq!(
        agent_address(Some("SSH_AUTH_SOCK"), None, true).as_deref(),
        Some(PAGEANT)
    );
    assert_eq!(
        agent_address(Some("/other"), Some("/s"), true).as_deref(),
        Some("/other")
    );
}

/// A new random text every time, so that no password is in the source.
fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn workspace(data: &Path, home: Environment) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(move |_: &Target, _| {
        let (_, events) = mpsc::channel(1);
        let (input, _) = mpsc::unbounded_channel();
        let (size, _) = watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: None,
        }
    }));
    workspace.use_data(data.to_owned());
    workspace.import.set_environment(home);
    Harness::builder()
        .with_size(egui::vec2(900.0, 900.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

fn unlock(harness: &mut Harness<'_, Workspace>, password: &str) {
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.state_mut().ask_profile = false;
    harness.run();
}

fn wait(harness: &mut Harness<'_, Workspace>) {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        harness.run();
        if !harness.state().import.reading() {
            break;
        }
        assert!(Instant::now() < until, "never read");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn host_keys_are_shown_and_trusted_only_on_request() {
    let dir = Dir::new("flow");
    let record = format!("conflict.example.com {}\n", VECTORS[2].1);
    let known = dir.file(".ssh/known_hosts", &record);
    let hosts = [
        stored(1, "ssh-ed25519@22:two.example.com"),
        // A second kind of key of the same host.
        stored(4, "ecdsa-sha2-nistp256@22:two.example.com"),
        stored(1, "ssh-ed25519@22:conflict.example.com"),
    ];
    let mut export = String::from(
        "Windows Registry Editor Version 5.00\n\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\SshHostKeys]\n",
    );
    for line in &hosts {
        let (name, value) = line.split_once(' ').expect("parts");
        export.push_str(&format!("\"{name}\"=\"{value}\"\n"));
    }
    let export = dir.file("keys.reg", &export);
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));

    let mut harness = workspace(&data, dir.environment());
    unlock(&mut harness, &password);
    harness.state_mut().import.open = true;
    harness
        .state_mut()
        .import
        .set_path(export.to_str().expect("path"));
    harness.run();
    harness.get_by_label("Show what is in it").click();
    harness.step();
    wait(&mut harness);
    let remembered = |h: &Harness<'_, Workspace>| {
        h.state()
            .storage
            .as_ref()
            .expect("open")
            .data
            .known_hosts
            .clone()
    };
    harness.get_by_label("Host keys PuTTY had accepted: 3. New: 2.");
    harness.get_by_label(
        "conflict.example.com  ssh-ed25519  —  DIFFERS from another key for this host; not taken over",
    );
    harness.get_by_label("two.example.com  ssh-ed25519  —  new");
    let print = public(1).fingerprint(HashAlg::Sha256).to_string();
    assert!(harness.query_all_by_label(&format!("    {print}")).count() >= 1);
    // Looking trusts nothing.
    assert_eq!(remembered(&harness), "");

    harness.get_by_label("Trust 2 host keys").click();
    harness.run();
    harness.get_by_label("Host keys trusted: 2.");
    let text = remembered(&harness);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.lines().all(|l| l.starts_with("two.example.com ")));
    // The user's own file is only read.
    assert_eq!(fs::read_to_string(known).expect("read"), record);
    drop(harness);
    let storage = Storage::open(&data, &password).expect("open");
    assert_eq!(storage.data.known_hosts, text);
}

// Windows reads the registry of the user instead, which a test does not touch.
#[cfg(not(windows))]
#[test]
fn the_button_reads_putty_here() {
    let dir = Dir::new("button");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let mut harness = workspace(&data, dir.environment());
    unlock(&mut harness, &password);
    harness.state_mut().import.open = true;
    harness.run();
    harness.get_by_label("Read PuTTY on this computer").click();
    harness.step();
    wait(&mut harness);
    harness.get_by_label("No PuTTY data found on this computer.");

    dir.file(
        ".putty/sessions/core",
        "HostName=core.example.com\nProtocol=ssh\n",
    );
    dir.file(".putty/sshhostkeys", VECTORS[1].0);
    harness.get_by_label("Read PuTTY on this computer").click();
    harness.step();
    wait(&mut harness);
    harness.get_by_label("To be imported: 1. Skipped: 0.");
    // Hosts and keys are two decisions.
    harness.get_by_label("Import 1 hosts").click();
    harness.run();
    harness.get_by_label("Imported: 1.");
    let data = &harness.state().storage.as_ref().expect("open").data;
    assert_eq!((data.imported.len(), data.known_hosts.as_str()), (1, ""));
    harness.get_by_label("Trust 1 host keys").click();
    harness.run();
    harness.get_by_label("Host keys trusted: 1.");
}

/// `known_hosts` files that only the SSH configuration names count when, and
/// only when, the user chose to have it used.
#[test]
fn separate_known_hosts_files_count_when_the_user_uses_the_configuration() {
    let dir = Dir::new("config-hosts");
    dir.file(
        ".ssh/config",
        "Host *\n  UserKnownHostsFile ~/.ssh/work_hosts\n",
    );
    let record = format!("new.example.com {}\n", VECTORS[2].1);
    dir.file(".ssh/work_hosts", &record);
    let line = stored(1, "ssh-ed25519@22:new.example.com");
    let (name, value) = line.split_once(' ').expect("parts");
    let export = format!(
        "Windows Registry Editor Version 5.00\n\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\SshHostKeys]\n\
         \"{name}\"=\"{value}\"\n"
    );
    let export = dir.file("keys.reg", &export);
    for (read_config, label) in [
        (false, "new.example.com  ssh-ed25519  —  new"),
        (
            true,
            "new.example.com  ssh-ed25519  —  DIFFERS from another key for this host; not taken over",
        ),
    ] {
        let data = dir.0.join(format!("data-{read_config}"));
        let password = secret();
        drop(Storage::create(&data, &password).expect("create"));
        let mut harness = workspace(&data, dir.environment());
        unlock(&mut harness, &password);
        // The window takes the place of the files from the environment above;
        // the choice is the one the menu makes.
        harness.state_mut().set_ssh_config(read_config);
        harness.state_mut().import.open = true;
        harness
            .state_mut()
            .import
            .set_path(export.to_str().expect("path"));
        harness.run();
        harness.get_by_label(ENGLISH.import_read).click();
        harness.run();
        wait(&mut harness);
        harness.get_by_label(label);
        let note = harness.query_by_label(ENGLISH.import_keys_no_config);
        assert_eq!(note.is_some(), !read_config);
    }
}

/// It may hold another key for the host.
#[test]
fn no_key_is_new_when_a_known_hosts_file_cannot_be_read() {
    let dir = Dir::new("unreadable");
    fs::create_dir_all(dir.0.join(".ssh/known_hosts")).expect("a directory in its place");
    let offered = keys(&[stored(1, "ssh-ed25519@22:new.example.com")]);
    assert!(judge(&offered, &dir.environment()).is_err());
}
