//! A shared list from a git repository on a real OpenSSH server, with a key
//! from the vault.
#![cfg(all(unix, feature = "git"))]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh::keygen::{self, KeyType};
use ssh_manager::git_source::{Failure, fetch, publish};
use ssh_manager::lang::{ENGLISH, fill};
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::storage::{Storage, StoredKey};
use ssh_manager::workspace::Workspace;
use support::Server;
use sync::{Cancel, Edit, Error, List};

const LIST: &str = "version = 1\npublish = \"everyone\"\n\n[[host]]\nid = \"r1\"\nname = \"core\"\naddress = \"r1.example.com\"\n";

fn git(directory: &Path, arguments: &[&str]) -> String {
    let done = Command::new("git")
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
        .args(arguments)
        .output()
        .expect("git");
    assert!(done.status.success(), "{arguments:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

struct Setup {
    server: Server,
    environment: Environment,
    address: String,
    scratch: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let server = Server::start("", ("ed25519", 256));
        let dir = server.dir.clone();
        let copy = dir.join("copy");
        let scratch = dir.join("scratch");
        fs::create_dir_all(&copy).expect("dir");
        fs::create_dir_all(&scratch).expect("dir");
        fs::create_dir_all(dir.join("home")).expect("dir");
        git(&copy, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(copy.join("hosts.toml"), LIST).expect("write");
        git(&copy, &["add", "-A"]);
        git(&copy, &["commit", "--quiet", "-m", "start"]);
        git(&dir, &["clone", "--quiet", "--bare", "copy", "lists"]);

        let key = keygen::generate(KeyType::EcdsaP256, "test").expect("key");
        fs::write(dir.join("authorized_keys"), format!("{}\n", key.public)).expect("write");
        let host_key = fs::read_to_string(dir.join("host.pub")).expect("host key");
        let user = std::env::var("USER").unwrap_or_else(|_| whoami());
        let address = format!(
            "ssh://{user}@127.0.0.1:{}{}",
            server.port,
            dir.join("lists").display()
        );
        let mut environment = Environment::of_this_user();
        environment.read_ssh_config = true;
        environment.home = dir.join("home");
        environment.agent = None;
        environment.language = Language::English;
        environment.known_hosts = format!("[127.0.0.1]:{} {host_key}", server.port);
        environment.keys = vec![StoredKey {
            name: "lists".to_owned(),
            private: key.private.to_string().into(),
            public: key.public.clone(),
            hosts: "127.0.0.1".to_owned(),
        }];
        Self {
            server,
            environment,
            address,
            scratch,
        }
    }

    fn fetch(&self) -> Result<List, Failure> {
        fetch(
            &self.address,
            &self.environment,
            program(),
            &self.scratch,
            &Cancel::default(),
        )
    }
}

fn whoami() -> String {
    let done = Command::new("id").arg("-un").output().expect("id");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

fn program() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ssh-manager"))
}

/// A repository that an earlier, stopped run left in the data directory.
#[test]
fn a_start_removes_what_git_left_behind() {
    let data = std::env::temp_dir().join(format!("ssh-manager-left-{}", std::process::id()));
    let mut ended = Command::new("true").spawn().expect("true");
    let left = data.join(format!("git-{}-0-1", ended.id()));
    ended.wait().expect("wait");
    fs::create_dir_all(left.join("repository")).expect("dir");
    let mut workspace = Workspace::new(Box::new(|_, _| unreachable!("nothing is opened")));
    workspace.use_data(data.clone());
    let gone = !left.exists();
    let _ = fs::remove_dir_all(&data);
    assert!(gone);
}

#[test]
fn fetch_and_publish_with_a_key_from_the_vault() {
    let setup = Setup::new();
    let list = setup.fetch().expect("fetch");
    let host = list.get("r1").expect("host").clone();

    let mut renamed = host.clone();
    renamed.name = "edge".to_owned();
    let edit = Edit {
        before: Some(host),
        after: Some(renamed),
    };
    let published = publish(
        &setup.address,
        &setup.environment,
        program(),
        &setup.scratch,
        "alice",
        &[edit],
        &Cancel::default(),
    )
    .expect("publish");
    assert_eq!(setup.fetch().expect("fetch"), published);
    let lists = setup.server.dir.join("lists");
    assert_eq!(git(&lists, &["log", "-1", "--format=%an"]), "alice");
    assert_eq!(fs::read_dir(&setup.scratch).expect("scratch").count(), 0);
}

#[test]
fn an_unknown_host_key_is_not_taken() {
    let mut setup = Setup::new();
    setup.environment.known_hosts = String::new();
    let failure = setup.fetch().expect_err("unknown host");
    let Failure::Connection(why) = failure else {
        panic!("{failure:?}");
    };
    assert!(why.contains("host key"), "{why}");
}

#[test]
fn without_a_key_there_is_no_fetch() {
    let mut setup = Setup::new();
    setup.environment.keys.clear();
    assert!(matches!(setup.fetch(), Err(Failure::Connection(_))));
}

/// On this server every command of the key first runs `script`.
fn forced(setup: &Setup, script: &str) {
    let dir = &setup.server.dir;
    let path = dir.join("forced.sh");
    let marks = dir.display();
    fs::write(&path, format!("cd '{marks}' || exit 1\n{script}\n")).expect("script");
    let keys = dir.join("authorized_keys");
    let key = fs::read_to_string(&keys).expect("keys");
    let line = format!("command=\"sh {}\" {key}", path.display());
    fs::write(keys, line).expect("keys");
}

/// Says that it started, and that the connection to it was closed.
const HANG: &str = "touch started\ncat >/dev/null\ntouch closed";

fn appears(file: &Path) -> bool {
    let started = Instant::now();
    while !file.exists() && started.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(10));
    }
    file.exists()
}

/// The command lines of the processes that work in `directory` or name it.
fn working_in(directory: &Path) -> Vec<String> {
    let processes = fs::read_dir("/proc").expect("proc").flatten();
    processes
        .filter(|process| {
            // As text: a removed directory is shown as `… (deleted)`.
            fs::read_link(process.path().join("cwd")).is_ok_and(|current| {
                current
                    .to_string_lossy()
                    .starts_with(&*directory.to_string_lossy())
            })
        })
        .map(|process| {
            let line = fs::read(process.path().join("cmdline")).unwrap_or_default();
            String::from_utf8_lossy(&line).replace('\0', " ")
        })
        .filter(|line| !line.is_empty())
        .collect()
}

/// Cancel `work` once `started` is true, and give what it returned.
fn cancel_when(
    started: &Path,
    work: impl FnOnce(Cancel) -> Result<List, Failure> + Send + 'static,
) -> Failure {
    let cancel = Cancel::default();
    let given = cancel.clone();
    let (send, done) = mpsc::channel();
    thread::spawn(move || send.send(work(given)));
    assert!(appears(started), "never got there");
    cancel.cancel();
    let done = done.recv_timeout(Duration::from_secs(3)).expect("stopped");
    done.expect_err("cancelled")
}

#[test]
fn a_cancelled_fetch_closes_the_connection_and_leaves_nothing() {
    let setup = Setup::new();
    forced(&setup, HANG);
    let dir = setup.server.dir.clone();
    let (address, environment, scratch) = (
        setup.address.clone(),
        setup.environment.clone(),
        setup.scratch.clone(),
    );
    let failure = cancel_when(&dir.join("started"), move |cancel| {
        fetch(&address, &environment, program(), &scratch, &cancel)
    });
    assert!(
        matches!(failure, Failure::Git(Error::Cancelled)),
        "{failure:?}"
    );
    assert_eq!(fs::read_dir(&setup.scratch).expect("scratch").count(), 0);
    let left = working_in(&setup.scratch);
    assert!(left.is_empty(), "still running: {left:?}");
    assert!(appears(&dir.join("closed")), "the connection stays open");
}

#[test]
fn a_cancelled_publish_does_not_reach_the_server_afterwards() {
    let setup = Setup::new();
    let host = setup
        .fetch()
        .expect("fetch")
        .get("r1")
        .expect("host")
        .clone();
    // The push would go on after two seconds, if it still could.
    forced(
        &setup,
        "case $SSH_ORIGINAL_COMMAND in git-receive-pack*) touch started; sleep 2 ;; esac\n\
         exec sh -c \"$SSH_ORIGINAL_COMMAND\"",
    );
    let lists = setup.server.dir.join("lists");
    let before = git(&lists, &["rev-parse", "main"]);
    let mut renamed = host.clone();
    renamed.name = "edge".to_owned();
    let edit = Edit {
        before: Some(host),
        after: Some(renamed),
    };
    let (address, environment, scratch) = (
        setup.address.clone(),
        setup.environment.clone(),
        setup.scratch.clone(),
    );
    let failure = cancel_when(&setup.server.dir.join("started"), move |cancel| {
        publish(
            &address,
            &environment,
            program(),
            &scratch,
            "alice",
            &[edit],
            &cancel,
        )
    });
    assert!(
        matches!(failure, Failure::Git(Error::Unconfirmed)),
        "{failure:?}"
    );
    thread::sleep(Duration::from_secs(3));
    assert_eq!(git(&lists, &["rev-parse", "main"]), before);
}

/// A server that accepts and says nothing: cancelled before git starts.
#[test]
fn a_fetch_is_cancelled_while_it_connects() {
    let setup = Setup::new();
    let silent = TcpListener::bind(("127.0.0.1", 0)).expect("listen");
    let port = silent.local_addr().expect("address").port();
    let accepted = setup.server.dir.join("accepted");
    let seen = accepted.clone();
    let server = thread::spawn(move || {
        let (mut stream, _) = silent.accept().expect("accept");
        fs::write(seen, "").expect("mark");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        // Until the other side closes.
        stream.read_to_end(&mut Vec::new()).is_ok()
    });
    let mut environment = setup.environment.clone();
    environment.known_hosts = String::new();
    let scratch = setup.scratch.clone();
    let failure = cancel_when(&accepted, move |cancel| {
        let address = format!("ssh://test@127.0.0.1:{port}/lists");
        fetch(&address, &environment, program(), &scratch, &cancel)
    });
    assert!(
        matches!(failure, Failure::Git(Error::Cancelled)),
        "{failure:?}"
    );
    assert!(server.join().expect("server"), "the connection stays open");
}

/// Made for this run, so that no password is written in the source.
static PASSWORD: LazyLock<String> =
    LazyLock::new(|| format!("{:?}", &vault::new_key_file().expect("random")[..16]));

/// The program with an open vault, fetching from a server that hangs.
fn fetching_in_the_window(setup: &Setup) -> (Harness<'static, Workspace>, PathBuf) {
    forced(setup, HANG);
    let data = setup.server.dir.join("data");
    let mut storage = Storage::create(&data, &PASSWORD).expect("create");
    storage
        .data
        .known_hosts
        .clone_from(&setup.environment.known_hosts);
    storage.data.keys.clone_from(&setup.environment.keys);
    let mut workspace = Workspace::new(Box::new(|_, _| unreachable!("nothing is opened")));
    workspace.prefs.language = Language::English;
    workspace.use_data(data.clone());
    workspace.gate = None;
    workspace.ask_profile = false;
    storage.save(workspace.prefs).expect("save");
    workspace.storage = Some(storage);
    workspace.shared.open = true;
    workspace.shared.program = Some(program().to_owned());
    workspace.shared.set_path(&setup.address);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 800.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.get_by_label(ENGLISH.shared_fetch).click();
    harness.run();
    assert!(harness.state().shared.fetching());
    assert!(
        appears(&setup.server.dir.join("started")),
        "never got there"
    );
    let at_work = fs::read_dir(&data).expect("data").flatten();
    let scratch = at_work
        .map(|entry| entry.path())
        .find(|path| path.is_dir() && path.join("repository").is_dir());
    (harness, scratch.expect("a temporary repository"))
}

/// Stopped and gone by the time the call that stopped it returns.
fn all_gone(setup: &Setup, scratch: &Path) {
    let left = working_in(scratch);
    assert!(left.is_empty(), "still running: {left:?}");
    assert!(!scratch.exists(), "the temporary repository stays");
    assert!(
        appears(&setup.server.dir.join("closed")),
        "the connection stays open"
    );
}

#[test]
fn locking_stops_a_running_fetch() {
    let setup = Setup::new();
    let (mut harness, scratch) = fetching_in_the_window(&setup);
    harness.state_mut().lock();
    all_gone(&setup, &scratch);
}

#[test]
fn wiping_waits_for_a_running_fetch_to_stop() {
    let setup = Setup::new();
    let (mut harness, scratch) = fetching_in_the_window(&setup);
    harness.state_mut().shared.open = true;
    harness.state_mut().wipe.open = true;
    harness.state_mut().wipe.typed = ENGLISH.wipe_phrase.to_owned();
    harness.run();
    harness.get_by_label(ENGLISH.wipe_now).click();
    // One frame: what is checked holds as soon as the wipe is done.
    harness.step();
    let report = harness.state().wipe.report.as_ref().expect("wiped");
    assert_eq!(report.failed, []);
    all_gone(&setup, &scratch);
}

#[test]
fn closing_the_window_stops_a_running_fetch() {
    let setup = Setup::new();
    let (mut harness, scratch) = fetching_in_the_window(&setup);
    harness.state_mut().shared = Default::default();
    all_gone(&setup, &scratch);
}

/// A name that only the SSH configuration knows works when, and only when, the
/// user chose to have the configuration used.
#[test]
fn the_window_uses_the_ssh_configuration_only_when_the_user_does() {
    let setup = Setup::new();
    let user = std::env::var("USER").unwrap_or_else(|_| whoami());
    fs::create_dir_all(setup.environment.home.join(".ssh")).expect("dir");
    fs::write(
        setup.environment.home.join(".ssh/config"),
        format!(
            "Host lists-alias\n  HostName 127.0.0.1\n  Port {}\n",
            setup.server.port
        ),
    )
    .expect("write");
    let lists = setup.server.dir.join("lists");
    let address = format!("ssh://{user}@lists-alias{}", lists.display());
    for used in [false, true] {
        let data = setup.server.dir.join(format!("data-{used}"));
        let mut storage = Storage::create(&data, &PASSWORD).expect("create");
        storage
            .data
            .known_hosts
            .clone_from(&setup.environment.known_hosts);
        storage.data.keys.clone_from(&setup.environment.keys);
        storage.data.keys[0].hosts = "lists-alias".to_owned();
        let mut workspace = Workspace::new(Box::new(|_, _| unreachable!("nothing is opened")));
        workspace.use_data(data);
        workspace.prefs.language = Language::English;
        workspace.gate = None;
        workspace.ask_profile = false;
        workspace.storage = Some(storage);
        workspace.sidebar.environment = Some(setup.environment.clone());
        workspace.set_ssh_config(used);
        workspace.shared.open = true;
        workspace.shared.program = Some(program().to_owned());
        workspace.shared.set_path(&address);
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1100.0, 800.0))
            .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
        harness.run();
        harness.get_by_label(ENGLISH.shared_fetch).click();
        harness.run();
        let until = Instant::now() + Duration::from_secs(20);
        while harness.state().shared.fetching() {
            assert!(Instant::now() < until, "never fetched");
            std::thread::sleep(Duration::from_millis(10));
            harness.run();
        }
        harness.run();
        let hint = harness.query_by_label_contains(ENGLISH.shared_no_config);
        assert_eq!(hint.is_some(), !used);
        let label = fill(ENGLISH.shared_accepted, &["0"]);
        let accepted = harness.query_by_label(&label);
        assert_eq!(accepted.is_some(), used);
    }
}
