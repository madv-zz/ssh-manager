//! Profiles: what they fill in, what goes before them, and their window. All
//! names are made up; passwords are made at run time.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::Key;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use linesender::Vendor;
use ssh_manager::cli::{Listed, Target};
use ssh_manager::imported::SavedHost;
use ssh_manager::prefs::Language;
use ssh_manager::profiles::{HostProfile, Shown};
use ssh_manager::resolve::{Environment, Plan, plan};
use ssh_manager::review::{host_items, warn_profiles};
use ssh_manager::session::{Event, Session};
use ssh_manager::sidebar::from_ssh_config;
use ssh_manager::storage::{Storage, StoredKey, StoredPassword};
use ssh_manager::workspace::Workspace;
use tokio::sync::{mpsc, watch};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, config: &str) -> Self {
        let path = std::env::temp_dir().join(format!("app-profiles-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("home/.ssh")).expect("dirs");
        fs::write(path.join("home/.ssh/config"), config).expect("config");
        Self(path)
    }

    fn environment(&self) -> Environment {
        Environment {
            home: self.0.join("home"),
            local_user: "me".to_owned(),
            read_ssh_config: true,
            ..Environment::of_this_user()
        }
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

fn profile(name: &str, hosts: &str, user: &str, key: &str, device: &str) -> HostProfile {
    HostProfile {
        name: name.to_owned(),
        hosts: hosts.to_owned(),
        user: user.to_owned(),
        key: key.to_owned(),
        device: device.to_owned(),
        ..HostProfile::default()
    }
}

fn key(name: &str, hosts: &str) -> StoredKey {
    StoredKey {
        name: name.to_owned(),
        hosts: hosts.to_owned(),
        ..StoredKey::default()
    }
}

fn names(keys: &[StoredKey]) -> Vec<&str> {
    keys.iter().map(|k| k.name.as_str()).collect()
}

fn planned(environment: &Environment, target: &Target) -> Plan {
    plan(target, environment, &HashSet::new()).expect("plan")
}

fn to(host: &str) -> Target {
    Target {
        host: host.to_owned(),
        ..Target::default()
    }
}

#[test]
fn a_profile_fills_in_only_what_is_left_open() {
    let dir = Dir::new(
        "precedence",
        "Host sw-conf\n    User configured\n    IdentityFile ~/own\n",
    );
    let mut environment = dir.environment();
    environment.keys = vec![key("lab", ""), key("spare", ""), key("named", "sw-*")];
    environment.profiles = vec![
        profile("first", "sw-*", "admin", "", ""),
        profile("second", "*", "other", "lab", ""),
    ];

    let hop = planned(&environment, &to("sw-1")).hops.pop().expect("hop");
    assert_eq!(hop.user, "admin", "the first profile that has it");
    assert_eq!(names(&hop.keys_first), ["named", "lab"]);
    assert_eq!(names(&hop.keys_after), ["spare"], "not offered twice");

    let typed = Target {
        user: Some("typed".to_owned()),
        key: Some(dir.0.join("given")),
        ..to("sw-1")
    };
    let hop = planned(&environment, &typed).hops.pop().expect("hop");
    assert_eq!(hop.user, "typed");
    assert_eq!(names(&hop.keys_first), ["named"]);

    let hop = planned(&environment, &to("sw-conf"))
        .hops
        .pop()
        .expect("hop");
    assert_eq!(hop.user, "configured");
    assert_eq!(names(&hop.keys_first), ["named"]);
    assert_eq!(names(&hop.keys_after), ["lab", "spare"]);

    environment.profiles = vec![profile("none", "router*", "admin", "lab", "")];
    let hop = planned(&environment, &to("sw-1")).hops.pop().expect("hop");
    assert_eq!(hop.user, "me");
    assert_eq!(names(&hop.keys_first), ["named"]);
}

#[test]
fn the_name_the_address_and_the_tag_count_also_for_a_jump_host() {
    let dir = Dir::new(
        "names",
        "Host edge\n    HostName 192.0.2.7\n    ProxyJump jump-1\nHost tagged\n    Tag core\n",
    );
    let mut environment = dir.environment();
    let mut by_tag = profile("tag", "", "by-tag", "", "");
    by_tag.tag = "co*".to_owned();
    environment.profiles = vec![
        profile("jump", "jump-*", "hopper", "", ""),
        profile("address", "192.0.2.*", "by-address", "", ""),
        profile("name", "old?core", "by-name", "", ""),
        by_tag,
    ];
    let plan = planned(&environment, &to("edge"));
    let users: Vec<&str> = plan.hops.iter().map(|h| h.user.as_str()).collect();
    assert_eq!(users, ["hopper", "by-address"]);
    let user = |environment: &Environment, host: &str| {
        let mut plan = planned(environment, &to(host));
        plan.hops.pop().expect("hop").user
    };
    assert_eq!(user(&environment, "tagged"), "by-tag");

    // A host of a list is connected by its address but picked by its name.
    environment.shown = Shown {
        name: "old core".to_owned(),
        tag: String::new(),
    };
    assert_eq!(user(&environment, "core.example.com"), "by-name");
    environment.shown = Shown {
        name: "x".to_owned(),
        tag: "core".to_owned(),
    };
    assert_eq!(user(&environment, "core.example.com"), "by-tag");
    // What the list says for the user goes first.
    let listed = Target {
        user: Some("from-list".to_owned()),
        listed: Some(Listed::default()),
        ..to("core.example.com")
    };
    let hop = planned(&environment, &listed).hops.pop().expect("hop");
    assert_eq!(hop.user, "from-list");
}

#[test]
fn a_profile_does_not_weaken_anything() {
    let dir = Dir::new("security", "");
    let mut environment = dir.environment();
    let before = planned(&environment, &to("sw-1")).hops.pop().expect("hop");
    environment.profiles = vec![profile("p", "sw-*", "admin", "", "Cisco")];
    environment.passwords = vec![StoredPassword {
        port: None,
        hosts: "router".to_owned(),
        user: "admin".to_owned(),
        password: secret().into(),
    }];
    let hop = planned(&environment, &to("sw-1")).hops.pop().expect("hop");
    assert!(hop.password.is_none(), "passwords keep to their hosts");
    assert_eq!(hop.security.allow_old, before.security.allow_old);
    assert!(hop.needs_exception.is_empty());
    assert_eq!((hop.host, hop.port), (before.host, before.port));
}

type Seen = Rc<RefCell<Vec<(Vec<HostProfile>, Shown)>>>;

/// A window with the vault open; sessions end at once.
fn window(dir: &Path, password: &str) -> (Harness<'static, Workspace>, Seen) {
    let seen = Seen::default();
    let made = seen.clone();
    let mut workspace = Workspace::new(Box::new(move |_: &Target, extras| {
        made.borrow_mut().push((extras.profiles, extras.shown));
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
    let environment = Environment {
        home: dir.join("home"),
        read_ssh_config: true,
        ..Environment::of_this_user()
    };
    workspace.sidebar.hosts = from_ssh_config(&environment);
    workspace.sidebar.environment = Some(environment);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 800.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    harness.run();
    harness.event(egui::Event::Text(password.to_owned()));
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    harness.state_mut().ask_profile = false;
    harness.run();
    (harness, seen)
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Open a host from the list, with the keyboard.
fn connect(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.run();
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
}

fn enter(harness: &mut Harness<'_, Workspace>, field: &str, text: &str) {
    harness
        .get_by_role_and_label(Role::TextInput, field)
        .click();
    harness.run();
    harness.key_press(Key::End);
    harness.event(egui::Event::Text(text.to_owned()));
    harness.run();
}

fn kept(harness: &Harness<'_, Workspace>) -> Vec<HostProfile> {
    let storage = harness.state().storage.as_ref().expect("open");
    storage.data.profiles.clone()
}

#[test]
fn profiles_are_added_changed_ordered_and_removed() {
    let dir = Dir::new("window", "Host sw-1\nHost sw-2\nHost router\n");
    let password = secret();
    let mut storage = Storage::create(&dir.0.join("data"), &password).expect("create");
    storage.data.keys = vec![key("lab", "")];
    storage.save(Default::default()).expect("save");
    drop(storage);
    let (mut harness, _) = window(&dir.0, &password);
    click(&mut harness, "Tools");
    click(&mut harness, "Profiles");
    harness.get_by_label("No profiles yet.");

    enter(&mut harness, "Profile name", "switches");
    harness.get_by_label("Matches 0 hosts in the list.");
    enter(&mut harness, "Host patterns", "sw-*");
    harness.get_by_label("Matches 2 hosts in the list.");
    enter(&mut harness, "User name", "admin");
    click(&mut harness, "Add");
    enter(&mut harness, "Profile name", "rest");
    enter(&mut harness, "Host patterns", "*");
    harness.get_by_label("Matches 3 hosts in the list.");
    click(&mut harness, "Add");
    let all = kept(&harness);
    assert_eq!(
        all,
        [
            profile("switches", "sw-*", "admin", "", ""),
            profile("rest", "*", "", "", ""),
        ]
    );

    let second_up = harness.get_all_by_label("Move up").nth(1).expect("row");
    second_up.click();
    harness.run();
    assert_eq!(kept(&harness)[0].name, "rest");

    let change = harness.get_all_by_label("Change").nth(1).expect("row");
    change.click();
    harness.run();
    enter(&mut harness, "Profile name", " 2");
    click(&mut harness, "Save profile");
    assert_eq!(kept(&harness)[1].name, "switches 2");

    let delete = harness.get_all_by_label("Delete").next().expect("row");
    delete.click();
    harness.run();
    assert_eq!(kept(&harness).len(), 2, "asks first");
    click(&mut harness, "Really delete");
    let all = kept(&harness);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].name, "switches 2");
    // And it is in the vault file.
    drop(harness);
    let storage = Storage::open(&dir.0.join("data"), &password).expect("open");
    assert_eq!(storage.data.profiles, all);
}

#[test]
fn an_imported_host_gets_its_profile_by_name_also_when_restored() {
    let dir = Dir::new("imported", "");
    let password = secret();
    let mut storage = Storage::create(&dir.0.join("data"), &password).expect("create");
    storage.data.imported = vec![SavedHost {
        name: "old core".to_owned(),
        address: "core.example.com".to_owned(),
        ..SavedHost::default()
    }];
    storage.data.profiles = vec![profile("core", "old?core", "admin", "", "Juniper")];
    storage.save(Default::default()).expect("save");
    drop(storage);
    let shown = Shown {
        name: "old core".to_owned(),
        tag: String::new(),
    };

    let (mut harness, seen) = window(&dir.0, &password);
    connect(&mut harness, "old core");
    assert_eq!(harness.state().tabs[0].view.lines.vendor, Vendor::Juniper);
    assert_eq!(seen.borrow()[0].1, shown);
    assert_eq!(seen.borrow()[0].0.len(), 1);
    // A new session in the ended tab gets the same.
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(seen.borrow()[1].1, shown);
    harness.state_mut().lock();
    drop(harness);

    let (harness, _) = window(&dir.0, &password);
    let tab = &harness.state().tabs[0];
    assert_eq!(tab.view.lines.vendor, Vendor::Juniper);
    assert_eq!(tab.view.saved.shown, shown);
}

#[test]
fn a_tag_that_says_the_device_goes_before_the_profile() {
    let dir = Dir::new("device", "Host sw-1\n    Tag vrp\n");
    let password = secret();
    let mut storage = Storage::create(&dir.0.join("data"), &password).expect("create");
    storage.data.profiles = vec![profile("all", "*", "", "", "Cisco")];
    storage.save(Default::default()).expect("save");
    drop(storage);
    let (mut harness, _) = window(&dir.0, &password);
    harness.state_mut().open(to("sw-1"), "");
    harness.state_mut().open(to("sw-2"), "");
    harness.run();
    let vendors: Vec<Vendor> = harness
        .state()
        .tabs
        .iter()
        .map(|t| t.view.lines.vendor)
        .collect();
    assert_eq!(vendors, [Vendor::Huawei, Vendor::Cisco]);
}

/// A shared list chooses names and tags, and with that a profile: the review
/// says so, "accept all" leaves it, and the user's device type goes first.
#[test]
fn a_shared_list_says_which_profile_it_picks_and_does_not_outdo_its_device() {
    let dir = Dir::new("shared", "");
    let password = secret();
    let mut storage = Storage::create(&dir.0.join("data"), &password).expect("create");
    storage.data.profiles = vec![profile("switches", "sw-*", "alice", "lab", "Cisco")];
    storage.save(Default::default()).expect("save");
    drop(storage);
    let host = |id: &str, name: &str| sync::Host {
        id: id.to_owned(),
        name: name.to_owned(),
        address: format!("{name}.example.com"),
        port: 22,
        tags: vec!["vrp".to_owned()],
        ..sync::Host::default()
    };
    let hosts = vec![host("1", "sw-1"), host("2", "router")];
    let list = sync::List::new(sync::Access::Everyone, hosts).expect("list");
    let file = dir.0.join("hosts.toml");
    fs::write(&file, list.to_toml().expect("toml")).expect("write");

    let (mut harness, _) = window(&dir.0, &password);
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
    harness.get_by_label("Warning: profile switches: user alice, key lab");
    // Only the host no profile picks up goes in bulk.
    click(&mut harness, "Accept all without warnings (1)");
    let first = harness.get_all_by_label("Accept").next().expect("Accept");
    first.click();
    harness.run();
    click(&mut harness, "Apply: 2 accepted, 0 rejected");
    harness.state_mut().shared.open = false;
    harness.run();

    for (name, vendor) in [("sw-1", Vendor::Cisco), ("router", Vendor::Huawei)] {
        connect(&mut harness, name);
        let state = harness.state();
        assert_eq!(state.tabs[state.active].view.lines.vendor, vendor, "{name}");
        // Closed again, so that no terminal holds the keyboard.
        click(&mut harness, "x");
    }
}

/// A jump host named by a shared list is matched by its address, so the review
/// says which profile it would get and "accept all" leaves the change.
#[test]
fn a_shared_list_says_which_profile_its_jump_hosts_get() {
    let profiles = [profile("switches", "sw-*", "alice", "lab", "")];
    let host = |jump: &str| sync::Host {
        id: "1".to_owned(),
        name: "router".to_owned(),
        address: "router.example.com".to_owned(),
        port: 22,
        jump: Some(jump.to_owned()),
        ..sync::Host::default()
    };
    let texts = Language::English.texts();
    let warned = |jump: &str| {
        let changes = [sync::Change {
            old: None,
            new: Some(host(jump)),
            warnings: Vec::new(),
        }];
        let mut items = host_items(&changes, texts);
        warn_profiles(&mut items, &changes, &profiles, texts);
        items.pop().expect("item").warnings
    };
    assert_eq!(
        warned("sw-1.example.com"),
        ["profile switches for jump host sw-1.example.com: user alice, key lab"]
    );
    // The user the list names goes first; the key is still the profile's.
    assert_eq!(
        warned("gate.example.com,bob@sw-2.example.com:2200"),
        ["profile switches for jump host sw-2.example.com: key lab"]
    );
    assert!(warned("gate.example.com").is_empty());
}
