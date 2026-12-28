//! Remembered host keys can be seen and removed. All names are made up.

use std::fs;
use std::path::{Path, PathBuf};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh::keygen::{self, KeyType};
use ssh::keys::{HashAlg, PublicKey};
use ssh_manager::cli::Target;
use ssh_manager::host_keys;
use ssh_manager::resolve::Environment;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-known-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("home/.ssh")).expect("dirs");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// A new public key as `known_hosts` writes it, and its fingerprint.
fn key() -> (String, String) {
    let made = keygen::generate(KeyType::Ed25519, "test").expect("key");
    let public = PublicKey::from_openssh(&made.public).expect("public");
    let mut fields = made.public.split(' ');
    let written = format!(
        "{} {}",
        fields.next().expect("kind"),
        fields.next().expect("data")
    );
    (written, public.fingerprint(HashAlg::Sha256).to_string())
}

fn vault(dir: &Path, known_hosts: &str) -> String {
    let password = secret();
    let mut storage = Storage::create(&dir.join("data"), &password).expect("create");
    known_hosts.clone_into(&mut storage.data.known_hosts);
    storage.save(Default::default()).expect("save");
    password
}

/// A window with the vault open and the remembered keys shown.
fn window(dir: &Path, password: &str) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(|_: &Target, _| unreachable!("no connection")));
    workspace.use_data(dir.join("data"));
    workspace.sidebar.environment = Some(Environment {
        home: dir.join("home"),
        read_ssh_config: true,
        ..Environment::of_this_user()
    });
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 900.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.state_mut().ask_profile = false;
    harness.state_mut().keys.open = true;
    harness.run();
    harness.get_by_label("Remembered host keys").click();
    harness.run();
    harness
}

fn remembered(harness: &Harness<'_, Workspace>) -> String {
    harness
        .state()
        .storage
        .as_ref()
        .expect("open")
        .data
        .known_hosts
        .clone()
}

/// Click the first button with this label.
fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness
        .get_all_by_label(label)
        .next()
        .expect("button")
        .click();
    harness.run();
}

#[test]
fn a_key_is_removed_only_after_a_yes_that_names_the_host() {
    let dir = Dir::new("remove");
    let (first, fingerprint) = key();
    let (second, other) = key();
    let kept = format!("[two.example.com]:2222 {second}\n");
    let password = vault(&dir.0, &format!("one.example.com {first}\n{kept}"));
    let mut harness = window(&dir.0, &password);
    harness.get_by_label(&fingerprint);
    harness.get_by_label(&other);

    click(&mut harness, "Remove");
    harness.get_by_label("Remove the remembered host key of one.example.com?");
    harness.get_by_label("The next connection shows the key of the server and asks again.");
    click(&mut harness, "Cancel");
    assert!(remembered(&harness).contains("one.example.com"));
    assert!(harness.query_by_label("Remove this host key").is_none());

    click(&mut harness, "Remove");
    click(&mut harness, "Remove this host key");
    assert_eq!(remembered(&harness), kept);
    assert!(harness.query_by_label(&fingerprint).is_none());

    // Stored, and nothing is trusted in its place.
    drop(harness);
    let storage = Storage::open(&dir.0.join("data"), &password).expect("open");
    assert_eq!(storage.data.known_hosts, kept);
    assert!(
        storage
            .data
            .log
            .iter()
            .any(|e| e.what == "host key removed: one.example.com")
    );
}

#[test]
fn says_when_the_key_is_in_a_file_of_the_user_and_leaves_the_file() {
    let dir = Dir::new("file");
    let (first, _) = key();
    let (second, _) = key();
    let file = dir.0.join("home").join(".ssh").join("known_hosts");
    let content = format!("one.example.com {first}\nsw.example.com {first}\n");
    fs::write(&file, &content).expect("write");
    let password = vault(
        &dir.0,
        &format!("one.example.com {first}\nsw.example.com {second}\n"),
    );
    let mut harness = window(&dir.0, &password);
    let shown = file.display();

    click(&mut harness, "Remove");
    harness.get_by_label(&format!(
        "The same key is in {shown}. The program does not change that file, so the key stays trusted."
    ));
    assert!(harness.query_by_label_contains("asks again").is_none());
    click(&mut harness, "Remove this host key");

    click(&mut harness, "Remove");
    harness.get_by_label(&format!(
        "{shown} holds another key for this host. The program does not change that file, so a different key stays refused."
    ));
    click(&mut harness, "Remove this host key");
    assert_eq!(remembered(&harness), "");
    assert_eq!(fs::read_to_string(&file).expect("read"), content);
}

#[test]
fn says_when_another_key_of_the_host_stays() {
    let (first, _) = key();
    let (second, _) = key();
    let mut text = format!("one {first}\nunreadable ssh-ed25519 x\none {second}\none {first}\n");
    let list = host_keys::remembered(&text);
    assert_eq!(list.len(), 3, "each line once");
    assert_eq!(list[1].fingerprint, "");
    assert!(host_keys::stays(&text, &list[0], None).others);
    host_keys::forget(&mut text, &list[0].line);
    assert_eq!(text, format!("unreadable ssh-ed25519 x\none {second}\n"));
    let list = host_keys::remembered(&text);
    assert!(!host_keys::stays(&text, &list[1], None).others);
}
