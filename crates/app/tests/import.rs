//! Taking over hosts from other programs. All files and names are made up.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::imported::{self, Failure, SavedHost, Why};
use ssh_manager::session::Session;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// A new random text every time, so that no password is in the source.
fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-import-{}-{name}", std::process::id()));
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
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One `PuTTY` session in a `.reg` file.
fn reg_session(name: &str, values: &[(&str, &str)]) -> String {
    let mut text = format!("[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\{name}]\n");
    for (key, value) in values {
        text.push_str(&format!("\"{key}\"=\"{value}\"\n"));
    }
    text
}

fn reg(sessions: &[String]) -> String {
    format!(
        "Windows Registry Editor Version 5.00\n\n{}",
        sessions.join("\n")
    )
}

fn xsh(host: &str) -> String {
    format!("[CONNECTION]\nProtocol=SSH\nHost={host}\n")
}

type Opened = Rc<RefCell<Vec<Target>>>;

fn workspace(data: &Path) -> (Harness<'static, Workspace>, Opened) {
    let opened = Opened::default();
    let made = opened.clone();
    let mut workspace = Workspace::new(Box::new(move |target: &Target, _| {
        made.borrow_mut().push(target.clone());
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
    let harness = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (harness, opened)
}

fn unlock(harness: &mut Harness<'_, Workspace>, password: &str) {
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().gate.is_none());
    harness.state_mut().ask_profile = false;
    harness.run();
}

/// Open the window, name the file and wait for the thread that reads it.
fn read(harness: &mut Harness<'_, Workspace>, path: &Path) {
    harness.state_mut().import.open = true;
    harness
        .state_mut()
        .import
        .set_path(path.to_str().expect("path"));
    harness.run();
    harness.get_by_label("Show what is in it").click();
    harness.step();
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

fn saved(harness: &Harness<'_, Workspace>) -> Vec<SavedHost> {
    harness
        .state()
        .storage
        .as_ref()
        .expect("open")
        .data
        .imported
        .clone()
}

#[test]
fn shows_first_stores_on_request_and_connects() {
    let dir = Dir::new("flow");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let foreign = secret();
    let export = reg(&[
        reg_session(
            "lab%20switch",
            &[
                ("HostName", "admin@switch.example.com"),
                ("Protocol", "ssh"),
                ("PublicKeyFile", "keys\\\\lab.ppk"),
                // Never taken over, shown nor stored.
                ("ProxyPassword", &foreign),
                ("ProxyTelnetCommand", "run-something"),
                ("ProxyMethod", "5"),
            ],
        ),
        reg_session(
            "desk",
            &[("HostName", "desk.example.com"), ("Protocol", "rdp")],
        ),
        reg_session("odd", &[("HostName", "serial:sda"), ("Protocol", "ssh")]),
    ]);
    let file = dir.file("export.reg", &export);

    let (mut harness, opened) = workspace(&data);
    unlock(&mut harness, &password);
    read(&mut harness, &file);
    harness.get_by_label("To be imported: 1. Skipped: 2.");
    harness.get_by_label("lab switch  —  admin@switch.example.com");
    harness.get_by_label("    not taken over: proxy or proxy command");
    harness.get_by_label("    key file, not opened: keys\\lab.ppk");
    harness.get_by_label("Skipped: desk (kind of session that is not supported)");
    harness.get_by_label("Skipped: odd (no usable address, port or user name)");
    // Looking stores nothing.
    assert!(saved(&harness).is_empty());

    harness.get_by_label("Import 1 hosts").click();
    harness.run();
    harness.get_by_label("Imported: 1.");
    assert_eq!(saved(&harness).len(), 1);

    harness.state_mut().import.open = false;
    harness.run();
    harness.get_by_label("lab switch").focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    let target = opened.borrow()[0].clone();
    assert_eq!(target.host, "switch.example.com");
    assert_eq!(target.user.as_deref(), Some("admin"));
    // The key path of the file is never handed to the session.
    assert_eq!(target.key, None);
    assert_eq!(harness.state().sidebar.recent, ["lab switch"]);

    // The same file again adds nothing.
    read(&mut harness, &file);
    harness.get_by_label("To be imported: 0. Skipped: 3.");
    harness.get_by_label("Skipped: lab switch (a host with this name exists already)");

    // Locked, the hosts are gone from the list; opened again they are back.
    harness.state_mut().lock();
    harness.run();
    assert!(harness.state().sidebar.hosts.is_empty());
    drop(harness);
    for entry in fs::read_dir(&data).expect("data") {
        let bytes = fs::read(entry.expect("entry").path()).expect("read");
        for hidden in ["switch.example.com", foreign.as_str()] {
            assert!(!bytes.windows(hidden.len()).any(|w| w == hidden.as_bytes()));
        }
    }
    let storage = Storage::open(&data, &password).expect("open");
    assert_eq!(storage.data.imported.len(), 1);
    assert!(!format!("{:?}{:?}", storage.data.imported, storage.data.log).contains(&foreign));
    drop(storage);
    let (mut harness, _) = workspace(&data);
    unlock(&mut harness, &password);
    assert_eq!(harness.get_all_by_label("lab switch").count(), 2);
}

#[test]
fn a_file_that_is_no_export_is_refused() {
    let dir = Dir::new("refused");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let (mut harness, _) = workspace(&data);
    unlock(&mut harness, &password);
    read(&mut harness, &dir.file("notes.txt", "nothing to see\n"));
    harness.get_by_label("not a session file that can be read");
    assert!(saved(&harness).is_empty());
}

#[test]
fn never_replaces_a_name_in_use() {
    let dir = Dir::new("names");
    dir.file("a/switch.xsh", &xsh("one.example.com"));
    dir.file("b/switch.xsh", &xsh("two.example.com"));
    dir.file("core.xsh", &xsh("three.example.com"));
    dir.file("readme", "not a session");
    let found = imported::read(&dir.0).expect("read");
    let preview = imported::preview(found, ["core"].into_iter(), &[]);
    let names: Vec<&str> = preview.hosts.iter().map(|p| p.host.name.as_str()).collect();
    assert_eq!(names, ["switch", "b/switch"]);
    let why = |name: &str| preview.skipped.iter().find(|s| s.0 == name).map(|s| s.1);
    assert_eq!(why("core"), Some(Why::NameTaken));
    assert_eq!(why("readme"), Some(Why::UnknownFormat));

    let saved: Vec<SavedHost> = preview.hosts.into_iter().map(|p| p.host).collect();
    let again = imported::preview(
        imported::read(&dir.0).expect("read"),
        ["core"].into_iter(),
        &saved,
    );
    assert!(again.hosts.is_empty(), "{:?}", again.hosts);
}

#[test]
fn telnet_and_serial_become_addresses() {
    let dir = Dir::new("kinds");
    let export = reg(&[
        reg_session(
            "t",
            &[
                ("HostName", "2001:db8::1"),
                ("Protocol", "telnet"),
                ("PortNumber", "99"),
            ],
        ),
        reg_session(
            "s",
            &[
                ("SerialLine", "COM3"),
                ("Protocol", "serial"),
                ("SerialSpeed", "115200"),
            ],
        ),
    ]);
    let found = imported::read(&dir.file("x.reg", &export)).expect("read");
    let preview = imported::preview(found, std::iter::empty(), &[]);
    let addresses: Vec<&str> = preview
        .hosts
        .iter()
        .map(|p| p.host.address.as_str())
        .collect();
    assert_eq!(
        addresses,
        ["telnet://[2001:db8::1]:99", "serial:COM3@115200"]
    );
}

#[test]
fn reading_is_bounded() {
    let dir = Dir::new("bounds");
    let big = dir.file("big.reg", &"x".repeat(import::MAX_FILE + 1));
    assert_eq!(imported::read(&big).err(), Some(Failure::TooLarge));
    let zip = dir.file("all.xts", "PK");
    assert_eq!(imported::read(&zip).err(), Some(Failure::Zipped));
    assert_eq!(
        imported::read(&dir.0.join("absent")).err(),
        Some(Failure::Unreadable)
    );

    let many = Dir::new("many");
    for n in 0..=import::MAX_SESSIONS {
        many.file(&format!("{n}.xsh"), &xsh("h.example.com"));
    }
    assert_eq!(imported::read(&many.0).err(), Some(Failure::TooMany));

    #[cfg(unix)]
    {
        // Neither a link out of the folder nor a device is read.
        let linked = Dir::new("linked");
        std::os::unix::fs::symlink(&dir.0, linked.0.join("out")).expect("link");
        let found = imported::read(&linked.0).expect("read");
        assert!(found.sessions.is_empty());
        assert_eq!(found.skipped, [("out".to_owned(), Why::Link)]);
        assert_eq!(
            imported::read(Path::new("/dev/zero")).err(),
            Some(Failure::Unreadable)
        );
    }
}

/// #283: right-click in the list, and nothing changes before the yes.
#[test]
fn an_imported_host_is_removed_after_a_yes() {
    let dir = std::env::temp_dir().join(format!("host-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Made for this run, so that no password is written in the source.
    let password = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let mut storage = Storage::create(&dir, &password).expect("vault");
    storage.data.imported.push(SavedHost {
        name: "old-box".to_owned(),
        address: "192.0.2.7".to_owned(),
        ..SavedHost::default()
    });
    let mut workspace =
        ssh_manager::workspace::Workspace::new(Box::new(|_, _| unreachable!("no session")));
    workspace.sidebar.set_imported(&storage.data.imported);
    workspace.storage = Some(storage);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(
            |ui, w: &mut ssh_manager::workspace::Workspace| w.ui(ui),
            workspace,
        );
    let imported = |h: &egui_kittest::Harness<'_, ssh_manager::workspace::Workspace>| {
        h.state()
            .storage
            .as_ref()
            .expect("vault")
            .data
            .imported
            .len()
    };
    for (answer, left) in [("Cancel", 1), ("Remove from the list", 0)] {
        harness.run_steps(3);
        harness.get_by_label("old-box").click_secondary();
        harness.run_steps(3);
        harness.get_by_label("Delete").click();
        harness.run_steps(3);
        harness.get_by_label(answer).click();
        harness.run_steps(3);
        assert_eq!(imported(&harness), left);
    }
    assert!(harness.query_by_label("old-box").is_none());
    let _ = std::fs::remove_dir_all(dir);
}
