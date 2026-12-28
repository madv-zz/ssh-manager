//! A shared list from a git repository on a real OpenSSH server, with a key
//! from the vault.
#![cfg(all(unix, feature = "git"))]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ssh::keygen::{self, KeyType};
use ssh_manager::git_source::{Failure, fetch, publish};
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::storage::StoredKey;
use ssh_manager::workspace::Workspace;
use support::Server;
use sync::{Edit, List};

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
        environment.home = dir.join("home");
        environment.agent = None;
        environment.language = Language::English;
        environment.known_hosts = format!("[127.0.0.1]:{} {host_key}", server.port);
        environment.keys = vec![StoredKey {
            name: "lists".to_owned(),
            private: key.private.to_string(),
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
        fetch(&self.address, &self.environment, program(), &self.scratch)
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
