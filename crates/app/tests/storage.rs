//! The data directory and the first screen.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use egui::{Key, ThemePreference};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::prefs::{Language, Prefs, Profile};
use ssh_manager::screen_lock::ScreenLock;
use ssh_manager::session::Session;
use ssh_manager::storage::{Appearance, Certificate, Exception, Storage};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

/// Made for this run, so that no password is written in the source.
static PASSWORD: LazyLock<String> = LazyLock::new(secret);

/// A new random text every time.
fn secret() -> String {
    format!("{:?}", &vault::new_key_file().expect("random")[..16])
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-data-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 1H.1 and 1H.2: everything is in the data directory, and only language and
/// theme are readable.
#[test]
fn settings_and_host_keys_are_stored_encrypted() {
    let dir = Dir::new("store");
    let data = dir.0.join("data");
    assert!(!Storage::exists(&data));
    let mut storage = Storage::create(&data, &PASSWORD).expect("create");
    storage.data.known_hosts = "secret-host.example.com ssh-ed25519 AAAA\n".to_owned();
    storage.data.profile = Some(Profile::Putty.name().to_owned());
    let prefs = Prefs {
        language: Language::Dutch,
        theme: ThemePreference::Light,
        ..Prefs::default()
    };
    storage.save(prefs).expect("save");
    drop(storage);

    let mut names: Vec<String> = fs::read_dir(&data)
        .expect("dir")
        .map(|e| e.expect("entry").file_name().into_string().expect("name"))
        .collect();
    names.sort();
    assert_eq!(names, ["appearance.toml", "vault", "vault.lock"]);
    for name in names {
        let bytes = fs::read(data.join(name)).expect("read");
        assert!(!bytes.windows(11).any(|w| w == b"secret-host"));
    }
    let appearance = Appearance::read(&data);
    assert_eq!(appearance.language.as_deref(), Some("nl"));
    assert_eq!(appearance.theme.as_deref(), Some("light"));

    let storage = Storage::open(&data, &PASSWORD).expect("open");
    assert_eq!(storage.data.profile(), Some(Profile::Putty));
    assert!(storage.data.known_hosts.starts_with("secret-host"));
}

fn workspace(data: &Dir) -> Harness<'static, Workspace> {
    let mut workspace = Workspace::new(Box::new(|_: &Target, _| {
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
    workspace.use_data(data.0.clone());
    Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

fn type_into(harness: &mut Harness<'_, Workspace>, text: &str) {
    harness.event(egui::Event::Text(text.to_owned()));
    harness.run();
}

#[test]
fn a_vault_is_made_once_and_opened_later() {
    let dir = Dir::new("gate");
    let mut harness = workspace(&dir);
    harness.run();
    harness.get_by_label("Make a vault");
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Tab);
    harness.run();
    type_into(&mut harness, &secret());
    harness.get_by_label("Create").click();
    harness.run();
    harness.get_by_label("The two passwords differ.");
    assert!(!Storage::exists(&dir.0));

    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Tab);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.get_by_label("Create").click();
    harness.run();
    assert!(harness.state().gate.is_none());
    // Nothing chosen yet, so it is asked, and the answer is kept.
    harness.get_by_label("Linux").click();
    harness.run();
    drop(harness);

    let mut harness = workspace(&dir);
    harness.run();
    harness.get_by_label("Open the vault");
    type_into(&mut harness, &secret());
    harness.get_by_label("Open").click();
    harness.run();
    harness.get_by_label("Wrong password.");
    drop(harness);

    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().gate.is_none());
    assert_eq!(harness.state().prefs.profile, Profile::Linux);
    assert!(!harness.state().ask_profile);
}

#[test]
fn going_on_without_storing_writes_nothing() {
    let dir = Dir::new("without");
    let mut harness = workspace(&dir);
    harness.run();
    harness.get_by_label("Continue without storing").click();
    harness.run();
    assert!(harness.state().gate.is_none() && harness.state().storage.is_none());
    assert!(!dir.0.exists());

    // Escape does the same, also while the password field has the keyboard.
    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, "abc");
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.state().gate.is_none());
}

/// 1H.3 and 1H.4: keys made in the window are stored in the vault.
#[test]
fn a_key_is_made_and_kept() {
    let dir = Dir::new("keys");
    Storage::create(&dir.0, &PASSWORD)
        .expect("create")
        .save(Prefs::default())
        .expect("save");
    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Enter);
    harness.run();
    harness.state_mut().ask_profile = false;
    harness.state_mut().keys.open = true;
    harness.run();
    // Without a name nothing is made.
    harness.get_by_label("Generate").click();
    harness.run();
    harness.get_by_label("Give the key a name that is not used yet.");
    harness.get_by_label("Name");
    harness.state_mut().keys.set_name("work");
    harness.get_by_label("Generate").click();
    harness.run();
    drop(harness);
    let storage = Storage::open(&dir.0, &PASSWORD).expect("open");
    assert_eq!(storage.data.keys.len(), 1);
    assert_eq!(storage.data.keys[0].name, "work");
    assert!(storage.data.keys[0].public.starts_with("ssh-ed25519 "));
}

/// 1H.7 and 1H.8
#[test]
fn the_log_has_no_secrets_and_favourites_are_kept() {
    let dir = Dir::new("log");
    let mut storage = Storage::create(&dir.0, &PASSWORD).expect("create");
    storage.data.note("session opened: a@b\nforged line");
    storage.data.favourites = vec!["core".to_owned()];
    for name in ["a", "b", "a"] {
        storage.data.used(name);
    }
    assert_eq!(storage.data.recent, ["a", "b"]);
    let path = storage.export_log().expect("export");
    // For its user only, also when written again.
    assert_eq!(storage.export_log().expect("again"), path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("export")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let text = fs::read_to_string(path).expect("read");
    assert!(text.starts_with(sessionlog::EXPORT_HEADER));
    assert_eq!(text.lines().count(), 2);
    assert!(
        text.ends_with("\tsession opened: a@b forged line\n"),
        "{text}"
    );
    assert!(!text.contains(PASSWORD.as_str()));
    let other = secret();
    storage
        .change_password(&PASSWORD, &other, None, false)
        .expect("change");
    drop(storage);
    let storage = Storage::open(&dir.0, &other).expect("open");
    assert_eq!(storage.data.favourites, ["core"]);
    assert_eq!(storage.data.log.len(), 1);
}

/// 1I.1: idle locks; the password opens it again.
#[test]
fn the_vault_locks_when_idle() {
    let dir = Dir::new("lock");
    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Tab);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.get_by_label("Create").click();
    harness.run();
    assert!(harness.state().storage.is_some());
    harness.state_mut().lock_after = std::time::Duration::from_millis(200);
    std::thread::sleep(std::time::Duration::from_millis(300));
    harness.run_steps(2);
    assert!(harness.state().storage.is_none() && harness.state().gate.is_some());
    // No way around this screen.
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert!(harness.state().gate.is_some());
    assert!(harness.query_by_label("Continue without storing").is_none());
    assert!(harness.query_by_label("Restore a backup").is_none());
    harness.state_mut().lock_after = std::time::Duration::from_secs(900);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().storage.is_some());
}

/// 1I.2: locking the screen locks the vault, also with time to spare.
#[test]
fn the_vault_locks_with_the_screen() {
    let dir = Dir::new("screen");
    let mut harness = workspace(&dir);
    let locked = Arc::new(AtomicBool::new(false));
    let state = locked.clone();
    harness.state_mut().screen_lock = Some(ScreenLock::new(
        move || Some(state.load(Ordering::SeqCst)),
        Duration::from_millis(5),
        || {},
    ));
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Tab);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.get_by_label("Create").click();
    harness.run();
    std::thread::sleep(Duration::from_millis(50));
    harness.run_steps(2);
    assert!(
        harness.state().storage.is_some(),
        "the screen is not locked"
    );
    locked.store(true, Ordering::SeqCst);
    let end = Instant::now() + Duration::from_secs(10);
    while harness.state().storage.is_some() {
        assert!(Instant::now() < end, "not locked");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    assert!(harness.state().gate.is_some());
}

/// 1I.3: not on the same drive.
#[cfg(target_os = "linux")]
#[test]
fn a_key_file_must_be_elsewhere() {
    let dir = Dir::new("factor");
    let mut storage = Storage::create(&dir.0, &PASSWORD).expect("create");
    let beside = dir.0.join("key");
    assert!(matches!(
        storage.make_key_file(&beside),
        Err(ssh_manager::storage::Error::SameDrive)
    ));
    // Shared memory is another file system than the temporary directory.
    let elsewhere = Dir(PathBuf::from(format!(
        "/dev/shm/factor-{}",
        std::process::id()
    )));
    fs::create_dir_all(&elsewhere.0).expect("dir");
    let file = elsewhere.0.join("key");
    storage.make_key_file(&file).expect("make");
    assert!(storage.make_key_file(&file).is_err(), "never overwritten");
    storage
        .change_password(&PASSWORD, &PASSWORD, Some(&file), false)
        .expect("use");
    drop(storage);
    assert!(Storage::wants_key_file(&dir.0));
    assert!(Storage::open(&dir.0, &PASSWORD).is_err());
    Storage::open_with(&dir.0, &PASSWORD, Some(&file)).expect("with file");
}

/// 1I.6
#[test]
fn a_backup_can_be_put_back() {
    let dir = Dir::new("backup");
    let data = dir.0.join("data");
    let mut storage = Storage::create(&data, &PASSWORD).expect("create");
    storage.data.known_hosts = "old".to_owned();
    storage.save(Prefs::default()).expect("save");
    let copy = dir.0.join("copy");
    storage.backup(&copy).expect("backup");
    assert!(storage.backup(&copy).is_err(), "never overwritten");
    storage.data.known_hosts = "new".to_owned();
    storage.save(Prefs::default()).expect("save");
    drop(storage);

    assert!(Storage::restore(&data, &copy, &secret(), None).is_err());
    assert_eq!(
        Storage::open(&data, &PASSWORD)
            .expect("kept")
            .data
            .known_hosts,
        "new"
    );
    Storage::restore(&data, &copy, &PASSWORD, None).expect("restore");
    assert_eq!(
        Storage::open(&data, &PASSWORD)
            .expect("old")
            .data
            .known_hosts,
        "old"
    );
    assert_eq!(replaced(&data), 1);
    Storage::restore(&data, &copy, &PASSWORD, None).expect("again");
    assert_eq!(replaced(&data), 2);
    let open = Storage::open(&data, &PASSWORD).expect("open");
    assert!(
        Storage::restore(&data, &copy, &PASSWORD, None).is_err(),
        "in use"
    );
    drop(open);
    assert!(!dir.0.join("copy.lock").exists());
}

fn replaced(data: &std::path::Path) -> usize {
    fs::read_dir(data)
        .expect("dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".replaced"))
        .count()
}

/// 2D.1 and 2D.2
#[test]
fn commands_have_fields_and_are_kept() {
    use ssh_manager::snippets::{fields, filled};
    use ssh_manager::storage::Snippet;
    let text = "interface {{port}}\n description {{who}}\n# {{port}} {{}} {{open";
    assert_eq!(fields(text), ["port", "who"]);
    let values = [("port", "ge0/0/1"), ("who", "{{port}}\nreboot")];
    assert_eq!(
        filled(text, &values),
        "interface ge0/0/1\n description {{port}}reboot\n# ge0/0/1 {{}} {{open"
    );

    let dir = Dir::new("snippets");
    let mut storage = Storage::create(&dir.0, &PASSWORD).expect("create");
    storage.data.snippets.push(Snippet {
        name: "look".to_owned(),
        text: text.to_owned(),
    });
    storage.save(Prefs::default()).expect("save");
    drop(storage);
    let storage = Storage::open(&dir.0, &PASSWORD).expect("open");
    assert_eq!(storage.data.snippets.len(), 1);
}

/// 3B.5: a new vault logs every host; only named hosts are logged, and the log
/// is closed with the tab.
#[test]
fn sessions_of_named_hosts_are_logged() {
    use ssh_manager::logging::SessionLog;
    let dir = Dir::new("sessionlog");
    let mut storage = Storage::create(&dir.0, &PASSWORD).expect("create");
    assert_eq!(storage.data.log_hosts, "*");
    storage.data.log_hosts = String::new();
    assert!(SessionLog::start(&mut storage, "core", "").is_none());
    assert!(storage.data.log_key.is_empty());
    storage.data.log_hosts = "core* tag:edge".to_owned();
    assert!(SessionLog::start(&mut storage, "other", "").is_none());
    let mut log = SessionLog::start(&mut storage, "core1", "")
        .expect("named")
        .expect("open");
    log.write(b"display version\r\n").expect("write");
    drop(log);
    assert_eq!(storage.data.log_key.len(), 64);
    let files: Vec<_> = fs::read_dir(dir.0.join("logs"))
        .expect("logs")
        .filter_map(Result::ok)
        .collect();
    assert_eq!(files.len(), 1);
    let bytes = fs::read(files[0].path()).expect("read");
    assert!(!bytes.windows(7).any(|w| w == b"display"), "readable");
}

/// The exception lists and certificates of the screens survive a save.
#[test]
fn what_screens_add_to_the_vault_is_kept() {
    let dir = Dir::new("screens");
    let data = dir.0.join("data");
    let mut storage = Storage::create(&data, &PASSWORD).expect("create");
    let exception = |hosts: &str| Exception {
        hosts: hosts.to_owned(),
        reason: "old box".to_owned(),
        until: "2999-01-01".to_owned(),
        ..Default::default()
    };
    let certificate = Certificate {
        host: "win.example.com:3389".to_owned(),
        fingerprint: "SHA256:00".to_owned(),
    };
    storage
        .data
        .vnc_exceptions
        .push(exception("vnc.example.com"));
    storage.data.ntlm.push(exception("win.example.com"));
    storage.data.certificates.push(certificate.clone());
    storage.save(Prefs::default()).expect("save");
    drop(storage);

    let kept = Storage::open(&data, &PASSWORD).expect("open").data;
    assert_eq!(kept.vnc_exceptions, [exception("vnc.example.com")]);
    assert_eq!(kept.ntlm, [exception("win.example.com")]);
    assert_eq!(kept.certificates, [certificate]);
}

/// A vault of before exceptions named algorithms still opens, with the old
/// meaning.
#[test]
fn an_older_exception_names_no_algorithms() {
    let old = "hosts = \"box\"\nreason = \"old\"\nuntil = \"2999-01-01\"\n";
    let exception: Exception = toml::from_str(old).expect("read");
    assert_eq!(exception.hosts, "box");
    assert!(exception.algorithms.is_empty());
}

/// A save that fails just before locking loses nothing.
#[test]
fn what_could_not_be_saved_survives_locking() {
    let dir = Dir::new("unsaved");
    Storage::create(&dir.0, &PASSWORD)
        .expect("create")
        .save(Prefs::default())
        .expect("save");
    let mut harness = workspace(&dir);
    harness.run();
    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Enter);
    harness.run();
    // A folder where the new file goes: saving fails.
    let blocker = dir.0.join("vault.new");
    fs::create_dir(&blocker).expect("block");
    harness.state_mut().ask_profile = false;
    harness.state_mut().keys.open = true;
    harness.run();
    harness.state_mut().keys.set_name("just-made");
    harness.get_by_label("Generate").click();
    harness.run();
    harness.state_mut().lock();
    harness.run();

    type_into(&mut harness, &PASSWORD);
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().storage.is_none(), "not before it is saved");

    fs::remove_dir(&blocker).expect("unblock");
    harness.get_by_label("Open").click();
    harness.run();
    let storage = harness.state().storage.as_ref().expect("open");
    assert_eq!(storage.data.keys[0].name, "just-made");
    // And it is in the file, not only in memory.
    drop(harness);
    let storage = Storage::open(&dir.0, &PASSWORD).expect("open");
    assert_eq!(storage.data.keys.len(), 1);
}
