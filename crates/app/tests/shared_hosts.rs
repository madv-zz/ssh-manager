//! Accepted hosts of shared lists: shown in the host list and connected to as
//! the list says, never more than that. All names and addresses are made up;
//! passwords are made at run time.

#[cfg(unix)]
#[path = "../../ssh/tests/support/mod.rs"]
mod ssh_support;

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::{Listed, Target};
use ssh_manager::prefs::Language;
use ssh_manager::resolve::{Environment, Plan, Problem, plan};
use ssh_manager::session::Session;
use ssh_manager::storage::{Exception, Storage};
use ssh_manager::workspace::Workspace;
use sync::{Host, List};
use tokio::sync::{mpsc, watch};

/// A new random text every time, so that no password is in the source.
fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-hosts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("dir");
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Opened = Rc<RefCell<Vec<Target>>>;

fn workspace(data: &Path, password: &str) -> (Harness<'static, Workspace>, Opened) {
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
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 800.0))
        // A scroll animation can need more than the four frames of the default.
        .with_max_steps(32)
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert!(harness.state().gate.is_none());
    harness.state_mut().ask_profile = false;
    harness.run();
    (harness, opened)
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

fn host(id: &str, name: &str) -> Host {
    Host {
        id: id.to_owned(),
        name: name.to_owned(),
        address: format!("{name}.example.com"),
        port: 22,
        ..Host::default()
    }
}

#[test]
fn accepted_hosts_are_listed_and_connected_to() {
    let dir = Dir::new("list");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let mut beta = host("2", "beta");
    beta.port = 2222;
    beta.user = Some("admin".to_owned());
    beta.jump = Some("admin@gate.example.com:2200".to_owned());
    beta.allow_old = vec!["ssh-rsa".to_owned()];
    beta.folder = Some("core".to_owned());
    beta.tags = vec!["lab-prod".to_owned()];
    let list = List::new(sync::Access::Everyone, vec![host("1", "alpha"), beta]).expect("list");
    let file = dir.0.join("hosts.toml");
    fs::write(&file, list.to_toml().expect("toml")).expect("write");

    let (mut harness, _) = workspace(&data, &password);
    harness.state_mut().shared.open = true;
    harness
        .state_mut()
        .shared
        .set_path(file.to_str().expect("path"));
    harness.run();
    harness.get_by_label("Fetch").click();
    harness.step();
    let until = Instant::now() + Duration::from_secs(20);
    while harness.state().shared.fetching() {
        assert!(Instant::now() < until, "never fetched");
        std::thread::sleep(Duration::from_millis(10));
        harness.step();
    }
    harness.run();
    // Nothing is listed before it is accepted.
    assert!(harness.state().sidebar.hosts.is_empty());
    for nth in 0..2 {
        harness
            .get_all_by_label("Accept")
            .nth(nth)
            .expect("Accept")
            .click();
        harness.run();
    }
    click(&mut harness, "Apply: 2 accepted, 0 rejected");
    let names = |harness: &Harness<'_, Workspace>| -> Vec<(String, String)> {
        let hosts = harness.state().sidebar.hosts.iter();
        hosts.map(|h| (h.folder.clone(), h.name.clone())).collect()
    };
    let expected = [
        ("shared".to_owned(), "alpha".to_owned()),
        ("core".to_owned(), "beta".to_owned()),
    ];
    assert_eq!(names(&harness), expected);

    // The list in a folder of its own, above the folders it has.
    let type_folder = |harness: &mut Harness<'_, Workspace>, text: &str| {
        harness.get_by_label("Folder in the host list").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text(text.to_owned()));
        harness.run();
    };
    type_folder(&mut harness, "team");
    let folders: Vec<String> = names(&harness).into_iter().map(|n| n.0).collect();
    assert_eq!(folders, ["team", "team / core"]);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.key_press(egui::Key::Backspace);
    harness.run();
    assert_eq!(names(&harness), expected);

    // Still there after a restart, without the file.
    drop(harness);
    fs::remove_file(&file).expect("remove");
    let (mut harness, opened) = workspace(&data, &password);
    assert_eq!(names(&harness), expected);
    harness.get_by_label("beta").focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    let target = opened.borrow().last().expect("opened").clone();
    assert_eq!(target.host, "beta.example.com");
    assert_eq!(target.user.as_deref(), Some("admin"));
    assert_eq!(target.port, Some(2222));
    assert_eq!(
        target.listed,
        Some(Listed {
            jump: Some("admin@gate.example.com:2200".to_owned()),
            allow_old: vec!["ssh-rsa".to_owned()],
        })
    );
    assert!(harness.state().tabs[0].production);
    assert_eq!(harness.state().sidebar.recent, ["beta"]);

    // Forgetting asks first, then its hosts are gone.
    harness.state_mut().shared.open = true;
    harness.run();
    click(&mut harness, "Forget this list and its hosts");
    assert_eq!(names(&harness), expected);
    click(&mut harness, "Really delete");
    assert!(harness.state().sidebar.hosts.is_empty());

    harness.state_mut().lock();
    assert!(harness.state().sidebar.hosts.is_empty());
}

fn environment(dir: &Dir, config: &str) -> Environment {
    let home = dir.0.join("home");
    fs::create_dir_all(home.join(".ssh")).expect("home");
    fs::write(home.join(".ssh/config"), config).expect("config");
    Environment {
        home,
        local_user: "me".to_owned(),
        agent: None,
        language: Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    }
}

fn listed(host: &str, jump: Option<&str>, allow_old: &[&str]) -> Target {
    Target {
        host: host.to_owned(),
        listed: Some(Listed {
            jump: jump.map(str::to_owned),
            allow_old: allow_old.iter().map(|&a| a.to_owned()).collect(),
        }),
        ..Target::default()
    }
}

fn planned(target: &Target, environment: &Environment) -> Result<Plan, Problem> {
    plan(target, environment, &HashSet::new())
}

fn hops(plan: &Plan) -> Vec<(String, u16, String)> {
    let hops = plan.hops.iter();
    hops.map(|h| (h.host.clone(), h.port, h.user.clone()))
        .collect()
}

#[test]
fn the_jump_host_of_the_list_is_the_way_there() {
    let dir = Dir::new("jump");
    // The configuration would reach the address with a command or another way.
    let environment = environment(
        &dir,
        "Host far.example.com\n ProxyCommand run-me\nHost other.example.com\n ProxyJump elsewhere\n",
    );
    for address in ["far.example.com", "other.example.com"] {
        let target = listed(address, Some("a@one.example.com,two.example.com:2200"), &[]);
        let plan = planned(&target, &environment).expect("plan");
        // No command is asked about, let alone run.
        assert_eq!(plan.proxy_command, None);
        assert_eq!(
            hops(&plan),
            [
                ("one.example.com".to_owned(), 22, "a".to_owned()),
                ("two.example.com".to_owned(), 2200, "me".to_owned()),
                (address.to_owned(), 22, "me".to_owned()),
            ]
        );
    }
    // The user's own command for a jump host is still asked about first.
    let target = listed("x.example.com", Some("far.example.com"), &[]);
    let asked = planned(&target, &environment).expect_err("asks");
    assert_eq!(asked, Problem::Approval(vec!["run-me".to_owned()]));
}

#[test]
fn a_way_that_cannot_be_followed_is_refused() {
    let dir = Dir::new("refuse");
    let environment = environment(&dir, "");
    let invalid = |target: Target| match planned(&target, &environment) {
        Err(Problem::Invalid(why)) => why,
        other => panic!("not refused: {other:?}"),
    };
    let long = ["a.example.com"; 9].join(",");
    let why = invalid(listed("x.example.com", Some(&long), &[]));
    assert!(why.contains("Too many jump hosts"), "{why}");
    let why = invalid(listed("x.example.com", Some("-oProxyCommand=x"), &[]));
    assert!(why.contains("ProxyJump"), "{why}");
    let why = invalid(listed("serial:ttyS0", None, &[]));
    assert!(why.contains("not for SSH"), "{why}");
}

#[test]
fn a_list_allows_no_old_algorithms_by_itself() {
    let dir = Dir::new("old");
    let mut environment = environment(&dir, "");
    let target = listed(
        "old.example.com",
        Some("gate.example.com"),
        &["ssh-rsa", "3des-cbc"],
    );
    let plan = planned(&target, &environment).expect("plan");
    let last = plan.hops.last().expect("hop");
    assert!(!last.needs_exception.is_empty());
    assert_eq!(last.security, ssh::Security::from(ssh::Policy::Strict));
    // What the host needs says nothing about the way there.
    assert!(plan.hops[0].needs_exception.is_empty());

    // An exception of the user, not yet over: only what is named.
    environment.exceptions = vec![Exception {
        hosts: "old.example.com".to_owned(),
        reason: "old switch".to_owned(),
        until: "9999-12-31".to_owned(),
        ..Default::default()
    }];
    let plan = planned(&target, &environment).expect("plan");
    let last = plan.hops.last().expect("hop");
    assert!(last.needs_exception.is_empty());
    assert_eq!(last.security.policy, ssh::Policy::Strict);
    assert_eq!(last.security.allow_old, ["ssh-rsa", "3des-cbc"]);
    assert_eq!(
        plan.hops[0].security,
        ssh::Security::from(ssh::Policy::Strict)
    );
}

/// #196: each server on the way gets the keepalive configured for it.
#[test]
fn the_configured_keepalive_reaches_each_hop() {
    let dir = Dir::new("alive");
    let environment = environment(
        &dir,
        "Host far.example.com\n ProxyJump near.example.com\n ServerAliveInterval 5\n ServerAliveCountMax 2\n",
    );
    let target = Target {
        host: "far.example.com".to_owned(),
        ..Target::default()
    };
    let plan = planned(&target, &environment).expect("plan");
    assert_eq!(plan.hops[0].keepalive, ssh::KeepAlive::default());
    assert_eq!(
        plan.hops[1].keepalive,
        ssh::KeepAlive::configured(Some(5), Some(2))
    );
    assert!(plan.unused.is_empty());
}

#[cfg(not(feature = "git"))]
#[test]
fn a_build_without_git_says_so_for_a_repository() {
    let dir = Dir::new("nogit");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let (mut harness, _) = workspace(&data, &password);
    harness.state_mut().shared.open = true;
    harness
        .state_mut()
        .shared
        .set_path("git@git.example.com:team/lists.git");
    harness.run();
    harness.get_by_label("Fetch").click();
    harness.step();
    let until = Instant::now() + Duration::from_secs(20);
    while harness.state().shared.fetching() {
        assert!(Instant::now() < until, "never fetched");
        std::thread::sleep(Duration::from_millis(10));
        harness.step();
    }
    harness.run();
    harness.get_by_label("This is the basic build; git is in the full download.");
}

#[cfg(unix)]
#[test]
fn a_list_is_fetched_over_sftp() {
    let server = ssh_support::Server::start("Subsystem sftp internal-sftp", ("ed25519", 0));
    server.user_key("ed25519", 0);
    let home = server.dir.join("home");
    fs::create_dir_all(home.join(".ssh")).expect("directory");
    let config = format!(
        "Host files\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n \
         UserKnownHostsFile {}\n HostKeyAlias {}\n",
        server.port,
        server.dir.join("user-ed25519-0").display(),
        server.dir.join("known").display(),
        "files",
    );
    fs::write(home.join(".ssh/config"), config).expect("config");
    let key = server.host_public_key().to_openssh().expect("key");
    fs::write(server.dir.join("known"), format!("files {key}\n")).expect("known");
    let list = List::new(sync::Access::Everyone, vec![host("1", "alpha")]).expect("list");
    let file = server.dir.join("hosts.toml");
    fs::write(&file, list.to_toml().expect("toml")).expect("write");

    let dir = Dir::new("sftp-list");
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let (mut harness, _) = workspace(&data, &password);
    harness.state_mut().sidebar.environment = Some(Environment {
        home,
        local_user: ssh_support::user(),
        agent: None,
        language: Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords: Vec::new(),
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    });
    harness.state_mut().prefs.ssh_config = true;
    harness.state_mut().shared.open = true;
    let address = format!("sftp://files{}", file.display());
    harness.state_mut().shared.set_path(&address);
    harness.run();
    harness.get_by_label("Fetch").click();
    harness.step();
    let until = Instant::now() + Duration::from_secs(20);
    while harness.state().shared.fetching() {
        assert!(Instant::now() < until, "never fetched");
        std::thread::sleep(Duration::from_millis(10));
        harness.step();
    }
    harness.run();
    harness.get_by_label("Accept");
}
