//! The update button, updating from a folder and the age reminder. The keys
//! are made while testing: none is in the repository.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::Ed25519KeyPair;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::lang::{ENGLISH, fill};
use ssh_manager::wipe;
use ssh_manager::workspace::Workspace;
use update::{
    Error, File, Folder, MANIFEST, Manifest, Platform, SIGNATURE, SigningKey, Source, Version,
};

const OLD: &str = "the old program";
const NEW: &[u8] = b"the new program";

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let mut n = 0_u32;
        for i in 0..3 {
            n = n << 8 | u32::from(*group.get(i).unwrap_or(&0));
        }
        for i in 0..4 {
            if i <= group.len() {
                text.push(SET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

fn new_key() -> SigningKey {
    let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let label = ["PRIVATE", "KEY"].join(" ");
    let pem = format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        base64(der.as_ref())
    );
    SigningKey::from_pem(pem.as_bytes()).unwrap()
}

/// A release folder, and an installed program with its data directory.
struct Site {
    root: PathBuf,
    key: SigningKey,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Site {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("release")).unwrap();
        std::fs::create_dir_all(root.join("program")).unwrap();
        let site = Site {
            root,
            key: new_key(),
        };
        std::fs::write(site.program(), OLD).unwrap();
        site.publish(Version(99, 0, 0));
        site
    }

    fn release(&self) -> PathBuf {
        self.root.join("release")
    }

    fn program(&self) -> PathBuf {
        let platform = Platform::current().expect("a platform with releases");
        self.root.join("program").join(platform.program())
    }

    fn data(&self) -> PathBuf {
        self.root.join("program").join("data")
    }

    fn installed(&self) -> String {
        std::fs::read_to_string(self.program()).unwrap()
    }

    fn publish(&self, version: Version) {
        let platform = Platform::current().unwrap();
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(digest(&SHA256, NEW).as_ref());
        let manifest = Manifest {
            version,
            released: 1_800_000_000,
            files: vec![File {
                platform,
                size: NEW.len() as u64,
                sha256,
                asset: "asset".into(),
                name: platform.program().into(),
            }],
        };
        let text = manifest.to_text().unwrap();
        std::fs::write(self.release().join("asset"), NEW).unwrap();
        std::fs::write(self.release().join(MANIFEST), &text).unwrap();
        std::fs::write(
            self.release().join(SIGNATURE),
            self.key.sign(text.as_bytes()),
        )
        .unwrap();
    }

    /// The window of the program, with the release folder as the download
    /// site. Counts every time the site is asked for.
    fn window(&self) -> (Harness<'static, Workspace>, Arc<AtomicUsize>) {
        let mut workspace = Workspace::new(Box::new(|_, _| panic!("no session in this test")));
        workspace.updates.key = Some(self.key.public());
        workspace.updates.data = Some(self.data());
        workspace.updates.program = Some(self.program());
        let asked = Arc::new(AtomicUsize::new(0));
        let (count, release) = (asked.clone(), self.release());
        workspace.updates.online = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Folder(release.clone())))
        });
        workspace.updates.open = true;
        let harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace);
        (harness, asked)
    }
}

fn frames(harness: &mut Harness<'_, Workspace>) {
    harness.run_steps(3);
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    frames(harness);
    harness.get_by_label(label).click();
    frames(harness);
}

/// Wait for the thread to answer.
fn settle(harness: &mut Harness<'_, Workspace>) {
    let until = Instant::now() + Duration::from_secs(20);
    while harness.state().updates.busy() {
        assert!(Instant::now() < until, "the update thread did not answer");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    frames(harness);
}

fn check(harness: &mut Harness<'_, Workspace>) {
    click(harness, ENGLISH.update_check);
    settle(harness);
}

fn read_folder(harness: &mut Harness<'_, Workspace>, path: PathBuf) {
    harness.state_mut().updates.folder = path.display().to_string();
    click(harness, ENGLISH.update_read);
    settle(harness);
}

fn install_button(version: &str) -> String {
    fill(ENGLISH.update_install, &[version])
}

/// 2G.1
#[test]
fn nothing_is_fetched_without_a_click() {
    let site = Site::new("click");
    let (mut harness, asked) = site.window();
    harness.state_mut().updates.released = Some(0);
    harness.run_steps(20);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert!(!site.data().exists());
    check(&mut harness);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[test]
fn installed_only_after_the_version_is_confirmed() {
    let site = Site::new("install");
    let (mut harness, _) = site.window();
    check(&mut harness);
    harness.get_by_label_contains("Version 99.0.0 is available");
    harness.run_steps(10);
    assert_eq!(site.installed(), OLD);
    // Kept as soon as it is offered, installed or not.
    let seen = std::fs::read_to_string(site.data().join("update-seen.toml")).unwrap();
    assert_eq!(seen, "highest_seen = \"99.0.0\"\n");
    click(&mut harness, &install_button("99.0.0"));
    settle(&mut harness);
    harness.get_by_label(&fill(ENGLISH.update_installed, &["99.0.0"]));
    assert_eq!(site.installed().as_bytes(), NEW);
}

/// 2G.2
#[test]
fn an_older_release_from_a_folder_is_refused() {
    let site = Site::new("older");
    let (mut harness, asked) = site.window();
    // Offered, not installed.
    read_folder(&mut harness, site.release());
    harness.get_by_label_contains("Version 99.0.0 is available");
    drop(harness);

    // After a restart: newer than the running one, older than that offer.
    site.publish(Version(98, 0, 0));
    let (mut harness, _) = site.window();
    read_folder(&mut harness, site.release().join(MANIFEST));
    harness.get_by_label(&fill(ENGLISH.update_err_rollback, &["98.0.0"]));
    assert!(harness.query_by_label(&install_button("98.0.0")).is_none());

    site.publish(Version(0, 0, 0));
    read_folder(&mut harness, site.release());
    harness.get_by_label(&fill(ENGLISH.update_err_older, &["0.0.0"]));
    assert_eq!(site.installed(), OLD);
    // A folder is not the download site.
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn a_file_of_a_release_stands_for_its_folder() {
    let site = Site::new("file");
    let (mut harness, _) = site.window();
    read_folder(&mut harness, site.release().join(MANIFEST));
    click(&mut harness, &install_button("99.0.0"));
    settle(&mut harness);
    assert_eq!(site.installed().as_bytes(), NEW);
}

#[test]
fn another_signature_is_refused() {
    let site = Site::new("signature");
    let (mut harness, _) = site.window();
    harness.state_mut().updates.key = Some(new_key().public());
    check(&mut harness);
    harness.get_by_label(ENGLISH.update_err_signature);
    assert!(!site.data().exists());
    assert_eq!(site.installed(), OLD);
}

#[test]
fn a_damaged_memory_offers_nothing() {
    let site = Site::new("damaged");
    std::fs::create_dir_all(site.data()).unwrap();
    std::fs::write(site.data().join("update-seen.toml"), "highest_seen = 1").unwrap();
    let (mut harness, asked) = site.window();
    check(&mut harness);
    harness.get_by_label(ENGLISH.update_memory_damaged);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn without_a_release_key_it_says_so_and_does_nothing() {
    let site = Site::new("nokey");
    let (mut harness, asked) = site.window();
    harness.state_mut().updates.key = None;
    harness.state_mut().updates.folder = site.release().display().to_string();
    harness.run_steps(3);
    harness.get_by_label(ENGLISH.update_no_key);
    for button in [ENGLISH.update_check, ENGLISH.update_read] {
        click(&mut harness, button);
        settle(&mut harness);
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert!(!site.data().exists());
}

#[test]
fn a_renamed_program_is_not_installed_beside() {
    let site = Site::new("renamed");
    let (mut harness, _) = site.window();
    let renamed = site.program().with_file_name("another");
    std::fs::write(&renamed, b"renamed").expect("write");
    harness.state_mut().updates.program = Some(renamed);
    check(&mut harness);
    harness.get_by_label_contains("It cannot be installed here");
    assert!(harness.query_by_label(&install_button("99.0.0")).is_none());
}

#[test]
fn the_window_goes_on_while_the_site_is_silent() {
    let site = Site::new("slow");
    let (mut harness, _) = site.window();
    let (release, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    harness.state_mut().updates.online = Arc::new(move || {
        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
        Err(Error::Timeout)
    });
    let started = Instant::now();
    click(&mut harness, ENGLISH.update_check);
    harness.run_steps(5);
    harness.get_by_label(ENGLISH.update_checking);
    assert!(started.elapsed() < Duration::from_secs(10));
    release.send(()).unwrap();
    settle(&mut harness);
    harness.get_by_label(ENGLISH.update_err_timeout);
}

/// 2G.3
#[test]
fn an_old_version_is_reminded_of_without_network() {
    let site = Site::new("age");
    let (mut harness, asked) = site.window();
    harness.state_mut().updates.open = false;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    for released in [None, Some(now.as_secs() - 24 * 60 * 60)] {
        harness.state_mut().updates.released = released;
        frames(&mut harness);
        assert!(harness.query_by_label(ENGLISH.update_old).is_none());
    }
    harness.state_mut().updates.released = Some(now.as_secs() - 200 * 24 * 60 * 60);
    frames(&mut harness);
    harness.get_by_label(ENGLISH.update_old);
    click(&mut harness, ENGLISH.update_later);
    assert!(harness.query_by_label(ENGLISH.update_old).is_none());
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

/// The lock screen: no vault is needed, and "Wipe all" takes what was kept.
#[test]
fn works_without_the_vault_and_is_wiped_with_the_rest() {
    let site = Site::new("locked");
    let (mut harness, _) = site.window();
    harness.state_mut().use_data(site.data());
    harness.state_mut().updates.open = false;
    click(&mut harness, ENGLISH.updates);
    check(&mut harness);
    harness.get_by_label_contains("Version 99.0.0 is available");

    let found = wipe::listing(&site.data());
    let lock = site.data().join("update.lock");
    assert!(found.own.iter().any(|(path, _)| *path == lock));
    let seen = site.data().join("update-seen.toml");
    assert!(found.own.iter().any(|(path, _)| *path == seen));
    assert!(found.damaged.is_empty() && found.unknown.is_empty());
}

#[test]
fn a_newer_offer_in_another_window_stops_an_older_install() {
    let site = Site::new("two");
    let (mut first, _) = site.window();
    check(&mut first);
    site.publish(Version(100, 0, 0));
    let (mut second, _) = site.window();
    check(&mut second);
    second.get_by_label_contains("Version 100.0.0 is available");
    // The files of the first offer are still there.
    site.publish(Version(99, 0, 0));
    click(&mut first, &install_button("99.0.0"));
    settle(&mut first);
    first.get_by_label(&fill(ENGLISH.update_err_rollback, &["99.0.0"]));
    assert_eq!(site.installed(), OLD);
}

#[test]
fn a_higher_version_kept_during_the_check_refuses_the_offer() {
    let site = Site::new("meanwhile");
    let (mut harness, _) = site.window();
    let (data, release) = (site.data(), site.release());
    harness.state_mut().updates.online = Arc::new(move || {
        // Another window, after this one read what was kept.
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("update-seen.toml"),
            "highest_seen = \"100.0.0\"\n",
        )
        .unwrap();
        Ok(Box::new(Folder(release.clone())))
    });
    check(&mut harness);
    harness.get_by_label(&fill(ENGLISH.update_err_rollback, &["99.0.0"]));
}

#[test]
fn nothing_is_installed_while_another_window_holds_the_lock() {
    let site = Site::new("locked-out");
    let (mut harness, _) = site.window();
    check(&mut harness);
    let held = std::fs::File::options()
        .write(true)
        .open(site.data().join("update.lock"))
        .unwrap();
    held.lock().unwrap();
    click(&mut harness, &install_button("99.0.0"));
    settle(&mut harness);
    harness.get_by_label(ENGLISH.update_busy);
    assert_eq!(site.installed(), OLD);
}

#[cfg(unix)]
#[test]
fn a_link_in_the_data_folder_is_not_written_through() {
    let site = Site::new("link");
    std::fs::create_dir_all(site.data()).unwrap();
    let victim = site.root.join("victim");
    std::fs::write(&victim, "mine").unwrap();
    std::os::unix::fs::symlink(&victim, site.data().join("update-seen.new")).unwrap();
    let (mut harness, _) = site.window();
    check(&mut harness);
    harness.get_by_label_contains("Version 99.0.0 is available");
    assert_eq!(std::fs::read_to_string(victim).unwrap(), "mine");
}

/// Gives the release folder, but holds back the program until told.
struct Held {
    folder: Folder,
    wait: mpsc::Receiver<()>,
    done: mpsc::Sender<()>,
}

impl Source for Held {
    fn get(&self, version: Option<Version>, name: &str, limit: usize) -> Result<Vec<u8>, Error> {
        if name == "asset" {
            let _ = self.wait.recv_timeout(Duration::from_secs(20));
            let _ = self.done.send(());
        }
        self.folder.get(version, name, limit)
    }
}

#[test]
fn nothing_is_installed_after_the_program_closed() {
    let site = Site::new("closed");
    let (mut harness, _) = site.window();
    let (release, wait) = mpsc::channel();
    let (done, downloaded) = mpsc::channel();
    let held = Mutex::new(Some((wait, done)));
    let folder = site.release();
    harness.state_mut().updates.online = Arc::new(move || {
        let (wait, done) = held.lock().unwrap().take().unwrap();
        let folder = Folder(folder.clone());
        Ok(Box::new(Held { folder, wait, done }))
    });
    check(&mut harness);
    click(&mut harness, &install_button("99.0.0"));
    drop(harness);
    release.send(()).unwrap();
    downloaded.recv_timeout(Duration::from_secs(20)).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(site.installed(), OLD);
}
