//! The first start: nothing is read before the user chooses it.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use linesender::Vendor;
use ssh_manager::cli::Target;
use ssh_manager::prefs::{Language, Scrollback, TextSize};
use ssh_manager::resolve::Environment;
use ssh_manager::session::Session;
use ssh_manager::sidebar;
use ssh_manager::storage::Appearance;
use ssh_manager::wizard::Step;
use ssh_manager::workspace::{Connect, Workspace};
use tokio::sync::{mpsc, watch};

/// A home with one host in its SSH configuration, and an empty data directory.
fn started(name: &str) -> (std::path::PathBuf, Harness<'static, Workspace>) {
    started_with(name, Box::new(|_, _| -> Session { unreachable!() }))
}

fn started_with(name: &str, connect: Connect) -> (std::path::PathBuf, Harness<'static, Workspace>) {
    let dir = std::env::temp_dir().join(format!("wizard-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".ssh")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join(".ssh/config"), "Host from-config\n").unwrap();
    let environment = Environment {
        home: dir.clone(),
        read_ssh_config: false,
        ..Environment::of_this_user()
    };
    let mut workspace = Workspace::new(connect);
    workspace.use_data(dir.join("data"));
    workspace.start_setup();
    workspace.sidebar.hosts = sidebar::from_ssh_config(&environment);
    workspace.sidebar.environment = Some(environment);
    workspace.prefs.language = Language::English;
    let harness = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
    (dir, harness)
}

fn click(harness: &mut Harness<'static, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

fn names(harness: &Harness<'static, Workspace>) -> Vec<String> {
    let hosts = &harness.state().sidebar.hosts;
    hosts.iter().map(|host| host.name.clone()).collect()
}

/// Up to the question where hosts come from, without a vault.
fn to_hosts(harness: &mut Harness<'static, Workspace>) {
    click(harness, "Next");
    click(harness, "Continue without storing");
    click(harness, "Next");
    assert_eq!(harness.state().wizard.as_ref().unwrap().step, Step::Hosts);
}

#[test]
fn reads_the_ssh_configuration_only_when_ticked() {
    let (dir, mut harness) = started("ticked");
    assert!(names(&harness).is_empty());
    to_hosts(&mut harness);
    click(&mut harness, "Use my SSH configuration (~/.ssh/config)");
    click(&mut harness, "Next");
    assert!(names(&harness).is_empty(), "not before Finish");
    click(&mut harness, "Finish");
    assert!(harness.state().wizard.is_none());
    assert_eq!(names(&harness), ["from-config"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn finishing_without_a_tick_reads_nothing() {
    let (dir, mut harness) = started("unticked");
    to_hosts(&mut harness);
    click(&mut harness, "Next");
    click(&mut harness, "Finish");
    assert!(!harness.state().prefs.ssh_config);
    assert!(names(&harness).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn skipping_reads_nothing() {
    let (dir, mut harness) = started("skipped");
    click(&mut harness, "Skip setup");
    assert!(harness.state().wizard.is_none());
    assert!(harness.state().gate.is_some(), "the vault is still offered");
    assert!(names(&harness).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_choice_is_kept_and_not_asked_again() {
    let mut prefs = ssh_manager::prefs::Prefs::default();
    assert_eq!(Appearance::of(prefs).ssh_config, None);
    prefs.set_up = true;
    prefs.ssh_config = true;
    prefs.text_size = TextSize::Large;
    prefs.scrollback = Scrollback::Longest;
    let mut read = ssh_manager::prefs::Prefs::default();
    Appearance::of(prefs).apply(&mut read);
    assert!(read.set_up && read.ssh_config);
    assert_eq!(read.text_size, TextSize::Large);
    assert_eq!(read.scrollback, Scrollback::Longest);
}

#[test]
fn wipe_all_still_knows_the_settings_file() {
    let dir = std::env::temp_dir().join(format!("wizard-wipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let prefs = ssh_manager::prefs::Prefs {
        set_up: true,
        ..ssh_manager::prefs::Prefs::default()
    };
    let written = toml::to_string(&Appearance::of(prefs)).unwrap();
    std::fs::write(dir.join("appearance.toml"), written).unwrap();
    let listing = ssh_manager::wipe::listing(&dir);
    assert!(listing.damaged.is_empty(), "{:?}", listing.damaged);
    assert!(listing.unknown.is_empty(), "{:?}", listing.unknown);
    assert_eq!(listing.own.len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A host from `ssh-manager connect` waits until the first start is done, and
/// is then treated as the choice made there says.
#[test]
fn a_waiting_tab_starts_only_after_the_first_start_is_done() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    let connect: Connect = Box::new(move |target: &Target, extras| {
        seen.borrow_mut()
            .push((target.host.clone(), extras.read_ssh_config));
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
    });
    let (dir, mut harness) = started_with("waiting", connect);
    std::fs::write(
        dir.join(".ssh/config"),
        "Host live\n  Tag production\nHost box\n  Tag vrp\n",
    )
    .unwrap();
    for host in ["live", "box"] {
        let target = Target {
            host: host.to_owned(),
            ..Target::default()
        };
        // The configuration is not chosen yet, so no tag is known.
        harness.state_mut().open(target, "");
    }
    to_hosts(&mut harness);
    assert!(asked.borrow().is_empty(), "before the choice");
    click(&mut harness, "Use my SSH configuration (~/.ssh/config)");
    click(&mut harness, "Next");
    click(&mut harness, "Finish");
    assert_eq!(
        *asked.borrow(),
        [("live".to_owned(), true), ("box".to_owned(), true)]
    );
    let tabs = &harness.state().tabs;
    assert!(tabs[0].production);
    assert!(!tabs[1].production);
    assert_eq!(tabs[1].view.lines.vendor, Vendor::Huawei);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Opened again from the menu, neither Esc nor skipping changes the choice.
#[test]
fn leaving_the_choice_again_keeps_what_was_chosen() {
    let (dir, mut harness) = started("again");
    to_hosts(&mut harness);
    click(&mut harness, "Use my SSH configuration (~/.ssh/config)");
    click(&mut harness, "Next");
    click(&mut harness, "Finish");
    for escape in [true, false] {
        click(&mut harness, "Tools");
        click(&mut harness, "Choose where hosts come from…");
        assert!(harness.state().wizard.is_some());
        if escape {
            harness.key_press(egui::Key::Escape);
            harness.run();
        } else {
            click(&mut harness, "Skip setup");
        }
        assert!(harness.state().wizard.is_none());
        assert!(harness.state().prefs.ssh_config);
        assert_eq!(names(&harness), ["from-config"]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
