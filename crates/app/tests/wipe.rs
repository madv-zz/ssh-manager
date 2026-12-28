//! "Wipe all". Everything here happens inside temporary directories; the
//! program file that gets removed is a stand-in or a copy.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::lang::{DUTCH, ENGLISH};
use ssh_manager::prefs::Prefs;
use ssh_manager::session::Session;
use ssh_manager::storage::{Storage, StoredKey};
#[cfg(unix)]
use ssh_manager::wipe::Why;
use ssh_manager::wipe::{self, Kind, Places, Program, Request};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// Made for this run, so that no password is written in the source.
static PASSWORD: LazyLock<String> = LazyLock::new(secret);

fn secret() -> String {
    format!("{:?}", &vault::new_key_file().expect("random")[..16])
}

/// A directory of this test only, removed afterwards.
struct Dir(PathBuf);

impl Dir {
    fn under(base: &Path, name: &str) -> Self {
        let base = fs::canonicalize(base).expect("base");
        let path = base.join(format!("wipe-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).expect("dir");
        Self(path)
    }

    fn new(name: &str) -> Self {
        Self::under(&std::env::temp_dir(), name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file and link below `directory`, without following links.
fn all(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).into_iter().flatten() {
        let entry = entry.expect("entry");
        if entry.file_type().expect("type").is_dir() {
            found.extend(all(&entry.path()));
        } else {
            found.push(entry.path());
        }
    }
    found.sort();
    found
}

/// A program directory in which everything the program can write has been
/// written, and a backup elsewhere.
struct Installed {
    root: Dir,
    data: PathBuf,
    program: PathBuf,
    backup: PathBuf,
}

fn installed(name: &str) -> Installed {
    let root = Dir::new(name);
    let beside = root.0.join("program");
    let data = beside.join("data");
    let program = beside.join("ssh-manager");
    fs::create_dir(&beside).expect("dir");
    fs::write(&program, "stand-in").expect("program");
    fs::write(beside.join("ssh-manager.old"), "earlier").expect("old");
    let backup = root.0.join("backup");

    let mut storage = Storage::create(&data, &PASSWORD).expect("create");
    let known = |storage: &Storage| {
        let found = wipe::listing(storage.directory());
        assert_eq!(found.unknown, Vec::<PathBuf>::new());
        assert_eq!(found.blocked, []);
        let listed: Vec<_> = found.own.into_iter().map(|(path, _)| path).collect();
        let mut listed_sorted = listed.clone();
        listed_sorted.sort();
        assert_eq!(listed_sorted, all(storage.directory()), "1J.1: all listed");
    };
    known(&storage);
    storage.data.log_key = "11".repeat(32);
    storage.data.keys.push(StoredKey {
        name: "work".to_owned(),
        hosts: "*.example.com".to_owned(),
        public: "ssh-ed25519 AAAA work".to_owned(),
        private: String::new(),
    });
    storage.save(Prefs::default()).expect("save");
    known(&storage);
    storage.backup(&backup).expect("backup");
    storage
        .change_password(&PASSWORD, None, false)
        .expect("change");
    known(&storage);
    storage.new_recovery_code().expect("recovery");
    known(&storage);
    storage.export_log().expect("audit log");
    known(&storage);
    // Session logs, running and exported.
    let key = sessionlog::LogKey::from_bytes(&[0x11; 32]).expect("key");
    let logs = data.join("logs");
    let mut writer = sessionlog::Writer::create(&logs, &key, "host.example.com", 1).expect("log");
    writer.write(2, b"output").expect("write");
    let log = writer.path().to_owned();
    known(&storage);
    writer.finish(3).expect("finish");
    let stem = log.file_stem().expect("stem").to_str().expect("name");
    sessionlog::export(&log, &key, &data.join(format!("{stem}.txt"))).expect("export");
    known(&storage);
    storage.save(Prefs::default()).expect("save");
    drop(storage);
    Storage::restore(&data, &backup, &PASSWORD, None).expect("restore");
    // What an interrupted save and a recovery leave.
    fs::copy(&backup, data.join("vault.new")).expect("new");
    fs::copy(&backup, data.join("vault.damaged")).expect("damaged");
    let storage = Storage::open(&data, &PASSWORD).expect("open");
    known(&storage);
    drop(storage);
    Installed {
        root,
        data,
        program,
        backup,
    }
}

impl Installed {
    fn request(&self, with_backup: bool) -> Request {
        // The backup that was put back was made before it was recorded.
        let data = ssh_manager::storage::Data {
            backups: vec![self.backup.to_str().expect("path").to_owned()],
            ..Default::default()
        };
        Request {
            places: Places {
                data: self.data.clone(),
                program: Some(self.program.clone()),
            },
            outside: if with_backup {
                wipe::outside(&data)
            } else {
                Vec::new()
            },
        }
    }
}

/// 1J.3 and 1J.4
#[test]
fn nothing_of_the_program_remains() {
    let installed = installed("all");
    let report = wipe::destroy(&installed.request(true)).expect("destroy");
    assert_eq!(report.failed, []);
    let removed = if cfg!(windows) {
        Program::AfterExit
    } else {
        Program::Removed
    };
    assert_eq!(report.program, removed);
    assert!(!installed.data.exists());
    assert!(!installed.backup.exists());
    if cfg!(not(windows)) {
        assert_eq!(all(&installed.root.0), Vec::<PathBuf>::new());
    }
}

#[test]
fn backups_stay_unless_asked_for() {
    let installed = installed("kept");
    let before = fs::read(&installed.backup).expect("backup");
    wipe::destroy(&installed.request(false)).expect("destroy");
    assert_eq!(fs::read(&installed.backup).expect("backup"), before);
}

/// A recorded path that holds something else now is not destroyed.
#[test]
fn a_replaced_backup_is_left_alone() {
    let installed = installed("replaced");
    let request = installed.request(true);
    fs::write(&installed.backup, "a letter").expect("replace");
    let report = wipe::destroy(&request).expect("destroy");
    assert_eq!(fs::read(&installed.backup).expect("read"), b"a letter");
    assert_eq!(report.left, std::slice::from_ref(&installed.backup));
}

#[test]
fn unknown_files_stay_and_keep_their_directory() {
    let installed = installed("unknown");
    let foreign = [
        installed.data.join("notes.txt"),
        installed.data.join("vault.bak"),
        installed.data.join("logs").join("other.log"),
        installed.data.join("sub").join("vault"),
        installed.root.0.join("program").join("README"),
    ];
    for path in &foreign {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, "theirs").expect("write");
    }
    let report = wipe::destroy(&installed.request(true)).expect("destroy");
    assert_eq!(report.failed, []);
    for path in &foreign {
        assert_eq!(fs::read(path).expect("still there"), b"theirs");
    }
    if cfg!(not(windows)) {
        let mut expected = foreign.to_vec();
        expected.sort();
        assert_eq!(all(&installed.root.0), expected);
    }
}

#[cfg(unix)]
#[test]
fn links_are_never_followed() {
    use std::os::unix::fs::symlink;
    let installed = installed("links");
    let elsewhere = installed.root.0.join("elsewhere");
    let log_name = format!("{}.smlog", "a".repeat(32));
    fs::create_dir(&elsewhere).expect("dir");
    for name in ["precious", log_name.as_str()] {
        fs::write(elsewhere.join(name), "theirs").expect("write");
    }
    let data = &installed.data;
    fs::remove_dir_all(data.join("logs")).expect("logs");
    symlink(&elsewhere, data.join("logs")).expect("link");
    let _ = fs::remove_file(data.join("audit-log.txt"));
    symlink(elsewhere.join("precious"), data.join("audit-log.txt")).expect("link");
    fs::remove_file(data.join("vault.new")).expect("new");
    fs::hard_link(elsewhere.join("precious"), data.join("vault.new")).expect("hard link");

    let report = wipe::destroy(&installed.request(false)).expect("destroy");
    for name in ["precious", log_name.as_str()] {
        assert_eq!(fs::read(elsewhere.join(name)).expect("read"), b"theirs");
    }
    let mut failed = report.failed.clone();
    failed.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        failed,
        [
            (data.join("audit-log.txt"), Why::Link),
            (data.join("logs"), Why::Link),
            (data.join("vault.new"), Why::Shared),
        ]
    );
    assert_eq!(report.program, Program::Kept);
    assert!(installed.program.exists(), "kept to try again");
    assert!(!data.join("vault").exists(), "the rest is gone");
}

/// The whole data directory is a link: nothing behind it is touched.
#[cfg(unix)]
#[test]
fn a_linked_data_directory_is_left_alone() {
    let installed = installed("linked-data");
    let moved = installed.root.0.join("moved");
    fs::rename(&installed.data, &moved).expect("move");
    std::os::unix::fs::symlink(&moved, &installed.data).expect("link");
    // Empty, and still not ours to remove through a link.
    for log in all(&moved.join("logs")) {
        fs::remove_file(log).expect("log");
    }
    let before = all(&moved);
    let report = wipe::destroy(&installed.request(false)).expect("destroy");
    assert_eq!(report.failed, [(installed.data.clone(), Why::Link)]);
    assert_eq!(report.program, Program::Kept);
    assert_eq!(all(&moved), before);
    assert!(moved.join("logs").is_dir());
    Storage::open(&moved, &PASSWORD).expect("untouched");
}

#[test]
fn nothing_under_dot_ssh_is_touched() {
    let root = Dir::new("ssh");
    let data = root.0.join(".ssh").join("data");
    Storage::create(&data, &PASSWORD).expect("create");
    let report = wipe::destroy(&Request {
        places: Places {
            data: data.clone(),
            program: None,
        },
        outside: Vec::new(),
    })
    .expect("destroy");
    assert_eq!(report.removed, Vec::<PathBuf>::new());
    Storage::open(&data, &PASSWORD).expect("untouched");
}

/// 1J.2: the keys go first, so that an interrupted run already made the content
/// unreadable; and every interrupted run can be finished.
#[test]
fn interrupted_anywhere_and_run_again() {
    for stop_after in 0.. {
        let installed = installed("halfway");
        let request = installed.request(true);
        let vaults = wipe::listing(&installed.data)
            .own
            .iter()
            .filter(|(_, kind)| *kind == Kind::Vault)
            .count();
        let mut steps = 0;
        let mut stopped = false;
        wipe::destroy_while(&request, &mut || {
            stopped = steps == stop_after;
            steps += 1;
            !stopped
        })
        .expect("destroy");
        // The backup and then every vault copy have been overwritten.
        if stop_after > vaults {
            assert!(Storage::open(&installed.data, &PASSWORD).is_err());
            for path in all(&installed.data) {
                let name = path.file_name().expect("name").to_string_lossy();
                if name.starts_with("vault") {
                    let bytes = fs::read(&path).expect("read");
                    assert!(bytes.iter().all(|&b| b == 0), "{name} still has content");
                }
            }
        }
        let report = wipe::destroy(&installed.request(true)).expect("again");
        assert_eq!(report.failed, [], "after {stop_after} steps");
        assert!(!installed.data.exists());
        if stop_after > 0 {
            // Destroyed, or already gone.
            assert!(!installed.backup.exists() || cfg!(windows));
        }
        if !stopped {
            assert!(stop_after > 5, "there were steps to interrupt");
            break;
        }
    }
}

#[cfg(unix)]
#[test]
fn read_only_media() {
    use std::os::unix::fs::PermissionsExt;
    let installed = installed("read-only");
    let beside = installed.root.0.join("program");
    let set = |files: u32, directories: u32| {
        let data = &installed.data;
        for directory in [&beside, data, &data.join("logs")] {
            let mode = fs::Permissions::from_mode(directories);
            fs::set_permissions(directory, mode).expect("directory");
        }
        for file in all(&beside) {
            fs::set_permissions(file, fs::Permissions::from_mode(files)).expect("file");
        }
    };
    let before = all(&installed.root.0);
    set(0o400, 0o500);
    // Root writes anyway, and then this shows nothing.
    let writable = fs::write(beside.join("probe"), "").is_ok();
    let report = wipe::destroy(&installed.request(false));
    set(0o600, 0o700);
    if writable {
        return;
    }
    let report = report.expect("destroy");
    assert!(!report.failed.is_empty());
    assert_eq!(report.program, Program::Kept);
    assert_eq!(report.removed, Vec::<PathBuf>::new());
    assert_eq!(all(&installed.root.0), before);
    let report = wipe::destroy(&installed.request(true)).expect("writable again");
    assert_eq!(report.failed, []);
    assert_eq!(all(&installed.root.0), Vec::<PathBuf>::new());
}

#[test]
fn not_while_another_window_has_the_vault_open() {
    let installed = installed("in-use");
    let storage = Storage::open(&installed.data, &PASSWORD).expect("open");
    let before = all(&installed.root.0);
    assert!(wipe::destroy(&installed.request(true)).is_err());
    assert_eq!(all(&installed.root.0), before);
    drop(storage);
    Storage::open(&installed.data, &PASSWORD).expect("untouched");
}

/// 1J.5
#[test]
fn shows_where_keys_are_used() {
    let mut data = ssh_manager::storage::Data::default();
    for (name, hosts) in [("lab", "*.lab.example.com"), ("any", "")] {
        data.keys.push(StoredKey {
            name: name.to_owned(),
            hosts: hosts.to_owned(),
            ..StoredKey::default()
        });
    }
    data.note("session opened: admin@one.lab.example.com");
    data.note("session opened: @two.example.com");
    data.known_hosts =
        "[three.lab.example.com]:2022 ssh-ed25519 AAAA\n|1|x|y ssh-ed25519 AAAA\n".into();
    let overview = wipe::key_overview(&data);
    assert_eq!(
        overview[0].hosts,
        ["one.lab.example.com", "three.lab.example.com"]
    );
    assert_eq!(
        overview[1].hosts,
        [
            "one.lab.example.com",
            "three.lab.example.com",
            "two.example.com"
        ]
    );
}

#[test]
fn the_terminal_asks_for_the_phrase() {
    let installed = installed("terminal");
    let places = installed.request(false).places;
    let before = all(&installed.root.0);
    for (typed, texts) in [
        ("", &ENGLISH),
        ("yes\n", &ENGLISH),
        ("Destroy Everything\n", &ENGLISH),
        ("destroy everything\n", &DUTCH),
    ] {
        let mut out = Vec::new();
        let done = wipe::command_line(&places, &mut typed.as_bytes(), &mut out, texts);
        assert!(!done.expect("run"));
        assert_eq!(all(&installed.root.0), before);
    }
    let mut out = Vec::new();
    let typed = format!("{}\n", DUTCH.wipe_phrase);
    let done = wipe::command_line(&places, &mut typed.as_bytes(), &mut out, &DUTCH);
    assert!(done.expect("run"));
    assert!(!installed.data.exists());
    let said = String::from_utf8(out).expect("text");
    assert!(said.contains("SSD"), "the limits are stated");
}

fn workspace(installed: &Installed) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(|_, _| {
        let (_, events) = mpsc::channel(8);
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
    workspace.use_data(installed.data.clone());
    assert!(workspace.wipe.program.is_none(), "tests remove no program");
    workspace.wipe.program = Some(installed.program.clone());
    Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

#[test]
fn the_button_works_without_the_password_after_the_phrase() {
    let installed = installed("button");
    let before = all(&installed.root.0);
    let mut harness = workspace(&installed);
    harness.run();
    harness.get_by_label("Wipe all").click();
    harness.run();
    // Not without the phrase.
    harness.state_mut().wipe.typed = "destroy".to_owned();
    harness.run();
    harness.get_by_label("Destroy now").click();
    harness.run();
    assert_eq!(all(&installed.root.0), before);
    harness.state_mut().wipe.typed = ENGLISH.wipe_phrase.to_owned();
    harness.run();
    harness.get_by_label("Destroy now").click();
    harness.run();
    assert!(harness.state().wipe.report.is_some());
    assert!(!installed.data.exists());
    assert!(!installed.program.exists() || cfg!(windows));
    assert!(installed.backup.exists(), "needs the password to be found");
    harness.get_by_label("Close the program");
}
