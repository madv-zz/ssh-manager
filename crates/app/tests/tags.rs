//! The Tag of the SSH configuration counts for hosts that were imported or
//! typed in too. All names are made up.

use std::fs;
use std::path::{Path, PathBuf};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use linesender::Vendor;
use ssh_manager::cli::Target;
use ssh_manager::imported::SavedHost;
use ssh_manager::resolve::Environment;
use ssh_manager::session::{Event, Session};
use ssh_manager::sidebar::from_ssh_config;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-tags-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("home/.ssh")).expect("dirs");
        fs::write(
            path.join("home/.ssh/config"),
            "Host *.example.com\n    Tag vrp-prod\n",
        )
        .expect("config");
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

/// A window with the vault open; sessions end at once.
fn window(dir: &Path, password: &str) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(|_: &Target, _| {
        let (ending, events) = mpsc::channel(1);
        ending
            .try_send(Event::Closed("gone".to_owned()))
            .expect("room");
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
    workspace.use_data(dir.join("data"));
    workspace.sidebar.environment = Some(Environment {
        home: dir.join("home"),
        read_ssh_config: true,
        ..Environment::of_this_user()
    });
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.state_mut().ask_profile = false;
    harness.run();
    harness
}

fn vault(dir: &Path) -> String {
    let password = secret();
    let mut storage = Storage::create(&dir.join("data"), &password).expect("create");
    storage.data.log_hosts = "tag:*-prod".to_owned();
    storage.data.imported = vec![SavedHost {
        name: "old core".to_owned(),
        address: "core.example.com".to_owned(),
        ..SavedHost::default()
    }];
    storage.save(Default::default()).expect("save");
    password
}

fn logs(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir.join("data/logs")) else {
        return 0;
    };
    entries
        .filter(|e| {
            let path = e.as_ref().expect("entry").path();
            path.extension().is_some_and(|x| x == "smlog")
        })
        .count()
}

fn check(harness: &Harness<'_, Workspace>, index: usize) {
    let tab = &harness.state().tabs[index];
    assert!(tab.production, "marked");
    assert_eq!(tab.view.lines.vendor, Vendor::Huawei, "device type");
    assert_eq!(tab.view.saved.tag, "vrp-prod");
    harness.get_by_label_contains("PRODUCTION:");
}

#[test]
fn a_quickly_connected_host_takes_the_tag() {
    let dir = Dir::new("quick");
    let password = vault(&dir.0);
    let mut harness = window(&dir.0, &password);
    let (target, tag) = (
        Target {
            host: "edge.example.com".to_owned(),
            user: Some("admin".to_owned()),
            ..Target::default()
        },
        "",
    );
    harness.state_mut().open(target, tag);
    harness.run();
    check(&harness, 0);
    assert_eq!(logs(&dir.0), 1, "session log");
    // A new session in the same tab is logged too.
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(logs(&dir.0), 2, "session log after connecting again");
}

#[test]
fn an_imported_host_takes_the_tag_also_when_restored() {
    let dir = Dir::new("imported");
    let password = vault(&dir.0);
    let mut harness = window(&dir.0, &password);
    harness.get_by_label("old core").focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    check(&harness, 0);
    assert_eq!(logs(&dir.0), 1, "session log");
    harness.state_mut().lock();
    drop(harness);
    // A layout from before knew no tag for an imported host.
    let mut storage = Storage::open(&dir.0.join("data"), &password).expect("open");
    storage.data.layout.tabs[0].tag.clear();
    storage.save(Default::default()).expect("save");
    drop(storage);
    let harness = window(&dir.0, &password);
    check(&harness, 0);
}

#[test]
fn a_tag_on_an_alias_counts_for_its_address() {
    let dir = Dir::new("alias");
    fs::write(
        dir.0.join("home/.ssh/config"),
        "Host edge\n    HostName 192.0.2.7\n    Tag vrp-prod\n",
    )
    .expect("config");
    let password = vault(&dir.0);
    let mut harness = window(&dir.0, &password);
    let environment = harness.state().sidebar.environment.clone().expect("set");
    harness.state_mut().sidebar.hosts = from_ssh_config(&environment);
    let targets = [
        ("192.0.2.7", Some("admin")),
        ("192.0.2.7", None),
        ("telnet://192.0.2.7:2007", None),
    ];
    for (index, (host, user)) in targets.into_iter().enumerate() {
        let target = Target {
            host: host.to_owned(),
            user: user.map(str::to_owned),
            ..Target::default()
        };
        harness.state_mut().open(target.clone(), "");
        harness.run();
        check(&harness, index);
        // The mark changes nothing about where or how it connects.
        assert_eq!(harness.state().tabs[index].target, Some(target));
        assert_eq!(logs(&dir.0), index + 1, "session log");
    }
}

/// A tab that was opened before the vault, as `connect HOST` does, is logged
/// once its session starts.
#[test]
fn a_tab_that_waited_for_the_vault_is_logged() {
    let dir = Dir::new("waiting");
    let password = vault(&dir.0);
    let mut harness = window(&dir.0, &password);
    harness.state_mut().lock();
    let target = Target {
        host: "edge.example.com".to_owned(),
        ..Target::default()
    };
    harness.state_mut().open(target, "lab-prod");
    harness.run();
    assert!(harness.state().tabs[0].view.session.is_none(), "waits");
    harness.event(egui::Event::Text(password));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().tabs[0].view.session.is_some(), "started");
    assert_eq!(logs(&dir.0), 1, "session log");
}
