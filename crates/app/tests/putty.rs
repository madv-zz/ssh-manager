//! Sessions `PuTTY` has stored. All hosts and files are made up.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::imported::Failure;
use ssh_manager::putty_local;
use ssh_manager::resolve::Environment;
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
    let found = putty_local::read(&dir.environment()).expect("read");
    assert_eq!(found.sessions[0].name, "lab switch");
}

/// Sessions as the registry gives them: escaped key names, numbers in decimal.
#[test]
fn registry_entries_become_sessions() {
    let entry = |name: &str, values: &[(&str, &str)]| {
        let values = values
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        (name.to_owned(), values)
    };
    let import = import::putty::stored([
        entry("Default%20Settings", &[("HostName", "d.example.com")]),
        entry(
            "Core%20switch",
            &[("HostName", "c.example.com"), ("PortNumber", "2222")],
        ),
    ])
    .expect("sessions");
    assert_eq!(import.sessions.len(), 1);
    assert_eq!(import.sessions[0].name, "Core switch");
    assert_eq!(
        import.sessions[0].target,
        import::Target::Ssh {
            host: "c.example.com".to_owned(),
            port: Some(2222)
        }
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
    harness.get_by_label("Read PuTTY on this computer").click();
    harness.step();
    wait(&mut harness);
    harness.get_by_label("To be imported: 1. Skipped: 0.");
}
