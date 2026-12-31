//! NetBox in the window, against a fake server in this process. All names and
//! addresses are made up; tokens and passwords are made at run time.

#[path = "../../netbox/tests/fake/mod.rs"]
mod fake;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::Key;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use fake::{DEVICES, Fake, SITES, body, ok, token};
use linesender::Vendor;
use ssh_manager::cli::Target;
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
        let path = std::env::temp_dir().join(format!("app-netbox-{}-{name}", std::process::id()));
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

/// The devices of the fake server; the test changes them between fetches.
type Devices = Arc<Mutex<Vec<String>>>;

fn device(id: u32, name: &str, address: &str) -> String {
    format!(
        r#"{{"id":{id},"name":"{name}","primary_ip":{{"address":"{address}/24"}},
            "site":{{"id":1,"name":"Harbour"}},"role":{{"name":"Switch"}},"tags":[{{"name":"lab-prod"}}]}}"#
    )
}

fn netbox(devices: &Devices) -> Fake {
    let devices = devices.clone();
    Fake::start(move |path, _, out| {
        let all = match path {
            DEVICES => devices.lock().expect("devices").clone(),
            SITES => vec![r#"{"id":1,"region":null}"#.to_owned()],
            _ => Vec::new(),
        };
        ok(out, "200 OK", &body(all.len(), false, &all));
    })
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
        .with_size(egui::vec2(1100.0, 1000.0))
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

/// A vault and an open window on it.
fn start(name: &str) -> (Dir, String, Harness<'static, Workspace>, Opened) {
    let dir = Dir::new(name);
    let data = dir.0.join("data");
    let password = secret();
    drop(Storage::create(&data, &password).expect("create"));
    let (mut harness, opened) = workspace(&data);
    unlock(&mut harness, &password);
    harness.state_mut().netbox.open = true;
    harness.run();
    (dir, password, harness, opened)
}

fn type_into(harness: &mut Harness<'_, Workspace>, label: &str, text: &str) {
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(text.to_owned()));
    harness.run();
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Open a host from the list.
fn connect(harness: &mut Harness<'_, Workspace>, label: &str) {
    harness.run();
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
}

fn click_nth(harness: &mut Harness<'_, Workspace>, label: &str, nth: usize) {
    harness
        .get_all_by_label(label)
        .nth(nth)
        .expect(label)
        .click();
    harness.run();
}

/// Fill in and save what the fake needs.
fn set_up(harness: &mut Harness<'_, Workspace>, dir: &Dir, fake: &Fake, token: &str) {
    let ca = dir.0.join("ca.pem");
    fs::write(&ca, &fake.ca).expect("ca");
    type_into(harness, "Address", &fake.address);
    type_into(harness, "API token", token);
    type_into(
        harness,
        "Extra CA file (optional)",
        ca.to_str().expect("path"),
    );
    click(harness, "Save");
}

fn set_up_more(
    harness: &mut Harness<'_, Workspace>,
    dir: &Dir,
    fake: &Fake,
    token: &str,
    folder: &str,
) {
    // Each fake has a CA of its own.
    let ca = dir.0.join(format!("{folder}.pem"));
    fs::write(&ca, &fake.ca).expect("ca");
    type_into(harness, "Folder in the host list", folder);
    type_into(harness, "Address", &fake.address);
    type_into(harness, "API token", token);
    type_into(
        harness,
        "Extra CA file (optional)",
        ca.to_str().expect("path"),
    );
    click(harness, "Save");
}

fn fetch(harness: &mut Harness<'_, Workspace>) {
    harness.get_by_label("Fetch").click();
    harness.step();
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        harness.run();
        if !harness.state().netbox.fetching() {
            break;
        }
        assert!(Instant::now() < until, "never answered");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn storage<'a>(harness: &'a Harness<'_, Workspace>) -> &'a Storage {
    harness.state().storage.as_ref().expect("open")
}

fn listed(harness: &Harness<'_, Workspace>) -> Vec<(String, String)> {
    let hosts = &harness.state().sidebar.hosts;
    let netbox = hosts.iter().filter(|h| h.folder == "netbox");
    netbox
        .map(|h| (h.name.clone(), h.address.clone()))
        .collect()
}

fn pair(name: &str, address: &str) -> (String, String) {
    (name.to_owned(), address.to_owned())
}

/// Every byte of every file in the data directory.
fn on_disk(directory: &Path) -> Vec<u8> {
    fs::read_dir(directory)
        .expect("data")
        .flat_map(|entry| fs::read(entry.expect("entry").path()).unwrap_or_default())
        .collect()
}

#[test]
fn shows_every_change_first_and_keeps_the_accepted_list_offline() {
    let devices = Devices::default();
    *devices.lock().expect("devices") = vec![
        device(1, "sw1", "192.0.2.1"),
        device(2, "sw2", "192.0.2.2"),
        device(3, "sw3", "192.0.2.3"),
    ];
    let fake = netbox(&devices);
    let (dir, password, mut harness, opened) = start("flow");
    let token = token();
    set_up(&mut harness, &dir, &fake, &token);
    // Saving connects to nothing.
    assert!(fake.requests.lock().expect("requests").is_empty());
    assert_eq!(storage(&harness).data.netboxes[0].token.0, token);
    let data = dir.0.join("data");
    let holds = |bytes: &[u8]| bytes.windows(token.len()).any(|w| w == token.as_bytes());
    assert!(!holds(&on_disk(&data)));

    fetch(&mut harness);
    assert!(fake.requests.lock().expect("requests")[0].contains(&token));
    harness.get_by_label("New: sw1 (netbox:device:1)");
    harness.get_by_label("    address: 192.0.2.2");
    // Shown, not applied.
    assert!(listed(&harness).is_empty());

    click_nth(&mut harness, "Accept", 0);
    click_nth(&mut harness, "Reject", 1);
    assert!(listed(&harness).is_empty());
    click(&mut harness, "Apply: 1 accepted, 1 rejected");
    assert_eq!(listed(&harness), [pair("sw1", "192.0.2.1")]);
    click(&mut harness, "Accept all without warnings (1)");
    click(&mut harness, "Apply: 1 accepted, 0 rejected");
    harness.get_by_label("No changes.");
    let two = [pair("sw1", "192.0.2.1"), pair("sw3", "192.0.2.3")];
    assert_eq!(listed(&harness), two);

    // The same again: nothing to decide, and what was rejected stays so.
    fetch(&mut harness);
    harness.get_by_label("No changes.");

    // Another address gets a warning and is not part of "accept all".
    *devices.lock().expect("devices") = vec![
        device(1, "sw1", "198.51.100.9"),
        device(2, "sw2", "192.0.2.2"),
    ];
    fetch(&mut harness);
    harness.get_by_label("Changed: sw1 (netbox:device:1)");
    harness.get_by_label("    address: becomes 198.51.100.9");
    harness.get_by_label("Warning: another address or port");
    harness.get_by_label("Removed: sw3 (netbox:device:3)");
    assert_eq!(listed(&harness), two);
    click(&mut harness, "Accept all without warnings (1)");
    click(&mut harness, "Apply: 1 accepted, 0 rejected");
    assert_eq!(listed(&harness), [pair("sw1", "192.0.2.1")]);
    harness.get_by_label("Changed: sw1 (netbox:device:1)");

    let log = &storage(&harness).data.log;
    assert!(
        log.iter()
            .any(|e| e.what == "NetBox: 1 changes accepted, 1 rejected")
    );
    assert!(log.iter().all(|e| !e.what.contains(&token)));
    assert!(!holds(&on_disk(&data)));

    // Without a server and after locking the accepted list is there, and
    // nothing connects.
    let asked = fake.requests.lock().expect("requests").len();
    harness.state_mut().lock();
    harness.run();
    assert!(listed(&harness).is_empty());
    unlock(&mut harness, &password);
    assert_eq!(listed(&harness), [pair("sw1", "192.0.2.1")]);
    assert_eq!(fake.requests.lock().expect("requests").len(), asked);

    // A click connects to the address, and the tag marks production.
    connect(&mut harness, "sw1");
    assert_eq!(opened.borrow()[0].host, "192.0.2.1");
    assert_eq!(opened.borrow()[0].port, None);
    assert!(harness.state().tabs[0].production);
    assert_eq!(harness.state().sidebar.recent, ["sw1"]);
}

#[test]
fn a_token_stays_with_the_address_it_was_given_for() {
    let devices = Devices::default();
    let fake = netbox(&devices);
    let other = netbox(&devices);
    let (dir, _, mut harness, _) = start("moved");
    set_up(&mut harness, &dir, &fake, &token());

    type_into(&mut harness, "Address", &other.address);
    // Not saved yet: nothing to fetch.
    click(&mut harness, "Fetch");
    click(&mut harness, "Save");
    harness.get_by_label(
        "The address changed, so the token was removed. Enter a token for this address.",
    );
    assert!(storage(&harness).data.netboxes[0].token.0.is_empty());
    click(&mut harness, "Fetch");
    assert!(fake.requests.lock().expect("requests").is_empty());
    assert!(other.requests.lock().expect("requests").is_empty());

    click(&mut harness, "Forget this NetBox and its hosts");
    assert_eq!(
        storage(&harness).data.netboxes.len(),
        1,
        "not before the yes"
    );
    click(&mut harness, "Really delete");
    assert!(storage(&harness).data.netboxes.is_empty());
}

#[test]
fn two_netboxes_each_have_their_own_folder() {
    let devices: Devices = Devices::default();
    *devices.lock().expect("devices") = vec![device(1, "sw1", "192.0.2.1")];
    let first = netbox(&devices);
    let second = netbox(&devices);
    let (dir, _password, mut harness, _opened) = start("two");
    let token = token();
    set_up(&mut harness, &dir, &first, &token);
    fetch(&mut harness);
    click(&mut harness, "Accept all without warnings (1)");
    click(&mut harness, "Apply: 1 accepted, 0 rejected");

    click(&mut harness, "Another NetBox");
    set_up_more(&mut harness, &dir, &second, &token, "lab");
    fetch(&mut harness);
    click(&mut harness, "Accept all without warnings (1)");
    click(&mut harness, "Apply: 1 accepted, 0 rejected");

    let folders: Vec<String> = harness
        .state()
        .sidebar
        .hosts
        .iter()
        .map(|h| h.folder.clone())
        .collect();
    assert_eq!(folders, ["netbox", "lab"]);
    let sources = &storage(&harness).data.netboxes;
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[1].folder, "lab");
}

#[test]
fn a_refused_token_is_said_without_repeating_it() {
    let fake = Fake::start(|_, _, out| ok(out, "403 Forbidden", "go away"));
    let (dir, _, mut harness, _) = start("refused");
    let token = token();
    set_up(&mut harness, &dir, &fake, &token);
    fetch(&mut harness);
    harness.get_by_label("NetBox refused the token (wrong, expired or no rights).");
    assert!(harness.query_by_label_contains(&token).is_none());

    // Without its CA the certificate is refused and the token is not sent.
    let asked = fake.requests.lock().expect("requests").len();
    type_into(&mut harness, "Extra CA file (optional)", "");
    harness.key_press(Key::Backspace);
    harness.run();
    click(&mut harness, "Save");
    fetch(&mut harness);
    harness.get_by_label("Secure connection refused: the certificate is not trusted");
    assert_eq!(fake.requests.lock().expect("requests").len(), asked);
}

/// A device on one of the two sites of [`cabinets`].
fn made(id: u32, name: &str, site: u32, maker: &str) -> String {
    format!(
        r#"{{"id":{id},"name":"{name}","primary_ip":{{"address":"192.0.2.{id}/24"}},
            "site":{{"id":{site},"name":"{}"}},"role":{{"name":"Switch"}},
            "device_type":{{"manufacturer":{{"name":"{maker}"}}}}}}"#,
        100 + site
    )
}

fn cabinets() -> Fake {
    Fake::start(|path, _, out| {
        let all = match path {
            DEVICES => vec![
                made(1, "ex.abc.core1", 1, "Huawei"),
                made(2, "ex.abc.ups1", 1, "Acme"),
                made(3, "ex.def.sw1", 2, "Juniper"),
            ],
            SITES => vec![
                r#"{"id":1,"region":null,"group":{"name":"Cabinet"}}"#.to_owned(),
                r#"{"id":2,"region":null,"group":{"name":"Office"}}"#.to_owned(),
            ],
            _ => Vec::new(),
        };
        ok(out, "200 OK", &body(all.len(), false, &all));
    })
}

#[test]
fn a_selection_needs_no_new_fetch_and_is_kept() {
    let fake = cabinets();
    let (dir, password, mut harness, opened) = start("select");
    set_up(&mut harness, &dir, &fake, &token());
    fetch(&mut harness);
    harness.get_by_label("3 of 3 hosts are selected.");
    click(&mut harness, "Selection");
    let asked = fake.requests.lock().expect("requests").len();

    click(&mut harness, "Cabinet (2)");
    harness.get_by_label("2 of 3 hosts are selected.");
    assert!(harness.query_by_label_contains("ex.def.sw1").is_none());
    assert!(listed(&harness).is_empty());
    let kept = &storage(&harness).data.netboxes[0].selection;
    assert!(kept.include.site_group.contains("Cabinet"));
    click(&mut harness, "Accept all without warnings (2)");
    click(&mut harness, "Apply: 2 accepted, 0 rejected");

    // By site group, then site, which is named after what its devices share.
    let hosts = &harness.state().sidebar.hosts;
    assert_eq!(hosts.len(), 2);
    assert!(
        hosts
            .iter()
            .all(|h| h.folder == "netbox / Cabinet" && h.sub == "101 (ex.abc)")
    );
    harness.get_by_label("101 (ex.abc)");

    // What falls outside another choice is shown as a removal.
    click(&mut harness, "Cabinet (2)");
    click(&mut harness, "Office (1)");
    harness.get_by_label("1 of 3 hosts are selected.");
    harness.get_by_label("2 of the removals are hosts outside the selection.");
    harness.get_by_label("Removed: ex.abc.core1 (netbox:device:1)");
    assert_eq!(harness.state().sidebar.hosts.len(), 2);

    // A pattern takes all of a site that has such a device.
    click(&mut harness, "Clear selection");
    type_into(&mut harness, "Only sites with a device named", "*core*");
    harness.get_by_label("2 of 3 hosts are selected.");
    assert_eq!(fake.requests.lock().expect("requests").len(), asked);
    click(&mut harness, "Cabinet (2)");

    harness.state_mut().lock();
    harness.run();
    unlock(&mut harness, &password);
    let kept = &storage(&harness).data.netboxes[0].selection;
    assert_eq!(kept.device_names, "*core*");
    assert!(kept.include.site_group.contains("Cabinet"));

    // The manufacturer gives the device type.
    connect(&mut harness, "ex.abc.core1");
    assert_eq!(opened.borrow()[0].host, "192.0.2.1");
    assert_eq!(harness.state().tabs[0].view.lines.vendor, Vendor::Huawei);
}
