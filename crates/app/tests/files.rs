//! The file window: against a real OpenSSH server through the application's
//! own session (Linux only), and against a session side that the test plays.
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{DroppedFile, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::cli::Target;
use ssh_manager::files::{Command, Link, Reply, Transfer};
use ssh_manager::gate::Gate;
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::session::Session;
use ssh_manager::storage::Storage;
use ssh_manager::workspace::Workspace;
use support::{Server, user};
use tokio::sync::{mpsc, watch};
use transfer::{Entry, Existing, Kind, Listing};

fn harness(workspace: Workspace) -> Harness<'static, Workspace> {
    Harness::builder()
        .with_size(egui::vec2(1100.0, 700.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

/// Draw frames until `done`; the answers come from other threads.
fn until(
    harness: &mut Harness<'_, Workspace>,
    what: &str,
    done: impl Fn(&Harness<'_, Workspace>) -> bool,
) {
    let started = Instant::now();
    loop {
        harness.step();
        if done(harness) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
    harness.step();
}

fn shows(harness: &mut Harness<'_, Workspace>, label: &str) {
    until(harness, label, |h| h.query_all_by_label(label).count() > 0);
}

fn click(harness: &mut Harness<'_, Workspace>, label: &str) {
    shows(harness, label);
    harness.get_by_label(label).click();
    harness.step();
    harness.step();
}

/// A server with SFTP, a directory on it and one here.
struct Setup {
    server: Server,
    there: PathBuf,
    here: PathBuf,
    harness: Harness<'static, Workspace>,
}

/// One tab, connected the way the application does it, with the file window
/// showing `there`.
fn connected(tag: &str) -> Setup {
    let server = Server::start("Subsystem sftp internal-sftp", ("ed25519", 0));
    server.user_key("ed25519", 0);
    let home = server.dir.join("home");
    let (there, here) = (server.dir.join("there"), server.dir.join("here"));
    for directory in [&home.join(".ssh"), &there, &here] {
        fs::create_dir_all(directory).expect("directory");
    }
    let config = format!(
        "Host box\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n",
        server.port,
        server.dir.join("user-ed25519-0").display()
    );
    fs::write(home.join(".ssh/config"), config).expect("config");
    let key = fs::read_to_string(server.dir.join("host.pub")).expect("key");
    let known = format!("[127.0.0.1]:{} {key}", server.port);
    fs::write(home.join(".ssh/known_hosts"), known).expect("known_hosts");
    let environment = Environment {
        home,
        local_user: user(),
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
    };
    let mut workspace = Workspace::new(Box::new(move |target, _| {
        Session::start(target.clone(), environment.clone(), (80, 24), || {})
    }));
    let target = Target {
        host: "box".to_owned(),
        ..Target::default()
    };
    workspace.open(target, tag);
    let mut harness = harness(workspace);
    click(&mut harness, "Files");
    shows(&mut harness, "Upload");
    // The window starts in the server's home; go to the test directory.
    until(&mut harness, "home", |h| {
        h.query_by_label("Reading the directory...").is_none()
            && h.query_by_label("Opening SFTP...").is_none()
    });
    let mut setup = Setup {
        server,
        there,
        here,
        harness,
    };
    setup.enter_there();
    setup
}

impl Setup {
    fn enter_there(&mut self) {
        let path = self.there.display().to_string();
        let files = self.harness.state_mut().tabs[0].view.files.as_mut();
        let files = files.expect("window");
        files.folder = self.here.display().to_string();
        files.go_to(path.as_bytes().to_vec());
        shows(&mut self.harness, &path);
    }

    fn refresh(&mut self) {
        click(&mut self.harness, "Refresh");
        until(&mut self.harness, "listing", |h| {
            h.query_by_label("Reading the directory...").is_none()
        });
    }
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("read")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn holds(path: &Path, content: &[u8]) -> bool {
    fs::read(path).is_ok_and(|read| read == content)
}

#[test]
fn download_upload_and_replace_only_after_a_yes() {
    let mut setup = connected("");
    let (there, here) = (setup.there.clone(), setup.here.clone());
    fs::write(there.join("f.txt"), b"from the server").expect("write");
    setup.refresh();

    click(&mut setup.harness, "f.txt");
    click(&mut setup.harness, "Download");
    until(&mut setup.harness, "download", |_| {
        holds(&here.join("f.txt"), b"from the server")
    });

    // A second time it asks, naming the whole local path.
    fs::write(here.join("f.txt"), b"mine").expect("write");
    let local = here.join("f.txt").display().to_string();
    click(&mut setup.harness, "Download");
    shows(&mut setup.harness, "Replace");
    setup.harness.get_by_label(&local);
    // Enter does not agree.
    setup.harness.key_press(Key::Enter);
    setup.harness.step();
    assert!(holds(&here.join("f.txt"), b"mine"));
    click(&mut setup.harness, "Cancel");
    assert!(setup.harness.query_by_label("Replace").is_none());
    assert!(holds(&here.join("f.txt"), b"mine"));
    click(&mut setup.harness, "Download");
    click(&mut setup.harness, "Replace");
    until(&mut setup.harness, "replacement", |_| {
        holds(&here.join("f.txt"), b"from the server")
    });

    // Upload by dragging a file onto the program.
    let dragged = here.join("up.txt");
    fs::write(&dragged, b"sent").expect("write");
    let file = DroppedFile {
        path: Some(dragged),
        ..DroppedFile::default()
    };
    setup.harness.input_mut().dropped_files.push(file.clone());
    until(&mut setup.harness, "upload", |_| {
        holds(&there.join("up.txt"), b"sent")
    });
    shows(&mut setup.harness, "up.txt");

    fs::write(there.join("up.txt"), b"theirs").expect("write");
    setup.harness.input_mut().dropped_files.push(file);
    shows(&mut setup.harness, "Replace");
    setup
        .harness
        .get_by_label(&there.join("up.txt").display().to_string());
    assert!(holds(&there.join("up.txt"), b"theirs"));
    click(&mut setup.harness, "Replace");
    until(&mut setup.harness, "replacement", |_| {
        holds(&there.join("up.txt"), b"sent")
    });
    assert_eq!(names(&there), ["f.txt", "up.txt"]);

    // All of it went over the one login of the session.
    assert_eq!(setup.server.log().matches("Accepted publickey").count(), 1);
}

#[test]
fn delete_and_rename_on_a_production_host() {
    let mut setup = connected("production");
    let there = setup.there.clone();
    fs::write(there.join("old"), b"x").expect("write");
    setup.refresh();

    // A dropped file is only sent after a yes.
    let dragged = setup.here.join("drop.txt");
    fs::write(&dragged, b"sent").expect("write");
    let file = DroppedFile {
        path: Some(dragged),
        ..DroppedFile::default()
    };
    setup.harness.input_mut().dropped_files.push(file.clone());
    shows(&mut setup.harness, "Upload to production?");
    let asked = format!(
        "These files will be uploaded to box, into {}:",
        there.display()
    );
    setup.harness.get_by_label(&asked);
    click(&mut setup.harness, "Cancel");
    assert!(!there.join("drop.txt").exists());
    setup.harness.input_mut().dropped_files.push(file);
    shows(&mut setup.harness, "Upload to production?");
    // The window has an Upload button of its own; the question's comes last.
    setup
        .harness
        .query_all_by_label("Upload")
        .last()
        .expect("button")
        .click();
    until(&mut setup.harness, "upload", |_| {
        holds(&there.join("drop.txt"), b"sent")
    });
    fs::remove_file(there.join("drop.txt")).expect("remove");
    setup.refresh();

    let whole = there.join("old").display().to_string();
    click(&mut setup.harness, "old");
    click(&mut setup.harness, "Delete");
    shows(&mut setup.harness, "Really delete");
    setup.harness.get_by_label(&whole);
    // Above the terminal, in the file window and in the question.
    assert_eq!(
        setup.harness.query_all_by_label("PRODUCTION: box").count(),
        3
    );
    setup.harness.key_press(Key::Escape);
    setup.harness.step();
    setup.harness.step();
    assert!(setup.harness.query_by_label("Really delete").is_none());
    assert_eq!(names(&there), ["old"]);

    click(&mut setup.harness, "Rename");
    shows(&mut setup.harness, "Change the name");
    setup.harness.event(egui::Event::Text("er".to_owned()));
    setup.harness.step();
    click(&mut setup.harness, "Change the name");
    shows(&mut setup.harness, "older");
    assert_eq!(names(&there), ["older"]);

    click(&mut setup.harness, "older");
    click(&mut setup.harness, "Delete");
    click(&mut setup.harness, "Really delete");
    until(&mut setup.harness, "removal", |_| names(&there).is_empty());
}

/// A sparse file: large enough to still be on its way when something happens.
fn large(path: &Path) {
    fs::File::create(path)
        .expect("create")
        .set_len(4 << 30)
        .expect("length");
}

fn partial(directory: &Path) -> bool {
    names(directory).iter().any(|name| name.ends_with(".part"))
}

#[test]
fn closing_the_tab_or_cancel_removes_the_partial_file() {
    for close in [true, false] {
        let mut setup = connected("");
        let (there, here) = (setup.there.clone(), setup.here.clone());
        large(&here.join("big"));
        let file = DroppedFile {
            path: Some(here.join("big")),
            ..DroppedFile::default()
        };
        setup.harness.input_mut().dropped_files.push(file);
        until(&mut setup.harness, "start", |_| partial(&there));
        shows(&mut setup.harness, "Cancel");
        if close {
            setup.harness.state_mut().close(0);
        } else {
            click(&mut setup.harness, "Cancel");
        }
        until(&mut setup.harness, "clean up", |_| names(&there).is_empty());
    }
}

/// The end of the shell ends the file transfers of that session too.
#[test]
fn the_end_of_the_session_is_the_end_of_the_window() {
    let mut setup = connected("");
    let (there, here) = (setup.there.clone(), setup.here.clone());
    large(&here.join("big"));
    let file = DroppedFile {
        path: Some(here.join("big")),
        ..DroppedFile::default()
    };
    setup.harness.input_mut().dropped_files.push(file);
    until(&mut setup.harness, "start", |_| partial(&there));
    let session = setup.harness.state().tabs[0].view.session.as_ref();
    let input = session.expect("session").input.clone();
    input.send(b"exit\r".to_vec()).expect("input");
    until(&mut setup.harness, "clean up", |_| names(&there).is_empty());
    until(&mut setup.harness, "the end", |h| {
        h.state().tabs[0].view.ended && h.query_by_label("Cancel").is_none()
    });
}

/// The session side, played by the test.
struct Played {
    harness: Harness<'static, Workspace>,
    link: Link,
    typed: mpsc::UnboundedReceiver<Vec<u8>>,
    _events: mpsc::Sender<ssh_manager::session::Event>,
}

fn played() -> Played {
    let (events_in, events) = mpsc::channel(8);
    let (input, typed) = mpsc::unbounded_channel();
    let (opener, mut links) = mpsc::unbounded_channel();
    let mut session = Some({
        let (size, _) = watch::channel((80, 24));
        Session {
            events,
            input,
            size,
            breaks: None,
            files: Some(opener),
        }
    });
    let mut workspace = Workspace::new(Box::new(move |_, _| session.take().expect("once")));
    workspace.open(
        Target {
            host: "a".to_owned(),
            ..Target::default()
        },
        "",
    );
    let mut harness = harness(workspace);
    click(&mut harness, "Files");
    let link = links.try_recv().expect("asked for SFTP");
    Played {
        harness,
        link,
        typed,
        _events: events_in,
    }
}

impl Played {
    fn command(&mut self) -> Command {
        self.link.commands.try_recv().expect("a command")
    }

    fn reply(&mut self, reply: Reply) {
        self.link.replies.send(reply).expect("window");
        self.harness.step();
        self.harness.step();
    }

    fn list(&mut self, names: &[&[u8]]) {
        let Command::List { number, .. } = self.command() else {
            panic!("expected a listing");
        };
        self.reply(Reply::Ready {
            folder: "/tmp".to_owned(),
        });
        let entries = names
            .iter()
            .map(|name| Entry {
                name: name.to_vec(),
                kind: Kind::File,
                size: Some(1),
                modified: None,
                permissions: None,
            })
            .collect();
        let listing = Listing {
            entries,
            refused: 0,
            truncated: false,
        };
        self.reply(Reply::Listed {
            number,
            result: Ok((b"/srv".to_vec(), listing)),
        });
    }
}

#[test]
fn names_of_the_server_cannot_mislead() {
    let mut played = played();
    played.list(&[b"gpj\xe2\x80\xaeexe", b"a\nb"]);
    played.harness.get_by_label("gpj\u{fffd}exe");
    played.harness.get_by_label("a\u{fffd}b");
}

/// While locked there is no window, no dropping and no new transfer.
#[test]
fn the_lock_screen_hides_the_window() {
    let mut played = played();
    played.list(&[b"f"]);
    played.harness.get_by_label("f");
    let locked = Gate::locked(std::env::temp_dir());
    played.harness.state_mut().gate = Some(locked);
    played.harness.step();
    let file = DroppedFile {
        path: Some(PathBuf::from("/tmp/x")),
        ..DroppedFile::default()
    };
    played.harness.input_mut().dropped_files.push(file);
    played.harness.step();
    played.harness.step();
    assert!(played.harness.query_by_label("f").is_none());
    assert!(played.harness.query_by_label("Upload").is_none());
    assert!(played.link.commands.try_recv().is_err());
    // The session and its window are still there afterwards.
    played.harness.state_mut().gate = None;
    played.harness.step();
    played.harness.get_by_label("f");
}

#[test]
fn keys_stay_out_of_the_session_while_a_question_is_open() {
    let mut played = played();
    played.list(&[b"f"]);
    let existing = Transfer::Download {
        remote: b"/srv/f".to_vec(),
        name: b"f".to_vec(),
        folder: PathBuf::from("/tmp"),
    };
    click(&mut played.harness, "f");
    click(&mut played.harness, "Download");
    let Command::Transfer {
        job,
        what,
        existing: asked,
    } = played.command()
    else {
        panic!("expected a transfer");
    };
    assert_eq!(asked, Existing::Refuse);
    assert_eq!(what.local(), existing.local());
    played.reply(Reply::Transferred {
        job: job.id,
        result: Err(transfer::Error::Exists),
    });
    played.harness.event(egui::Event::Text("y".to_owned()));
    played.harness.key_press(Key::Enter);
    played.harness.step();
    assert!(played.typed.try_recv().is_err(), "nothing may be typed");
    assert!(played.link.commands.try_recv().is_err(), "nothing replaced");
}

/// Closing the window cancels what it was doing.
#[test]
fn closing_the_window_cancels() {
    let mut played = played();
    played.list(&[b"f"]);
    click(&mut played.harness, "f");
    click(&mut played.harness, "Download");
    let Command::Transfer { job, .. } = played.command() else {
        panic!("expected a transfer");
    };
    assert!(!job.cancel.is_cancelled());
    click(&mut played.harness, "Files");
    assert!(job.cancel.is_cancelled());
    assert!(played.harness.query_by_label("Upload").is_none());
}

#[test]
fn file_actions_are_in_the_audit_log() {
    let mut played = played();
    played.list(&[b"f"]);
    let directory = std::env::temp_dir().join(format!("sftp-log-{}", std::process::id()));
    // Made for this run, so that no password is written in the source.
    let password = format!("{:?}", &vault::new_key_file().expect("random")[..16]);
    let storage = Storage::create(&directory, &password).expect("vault");
    played.harness.state_mut().storage = Some(storage);
    click(&mut played.harness, "f");
    click(&mut played.harness, "Download");
    played.harness.step();
    let storage = played.harness.state().storage.as_ref().expect("vault");
    let notes: Vec<&str> = storage.data.log.iter().map(|e| e.what.as_str()).collect();
    assert_eq!(notes, ["sftp on a: download: /srv/f"]);
    drop(played);
    let _ = fs::remove_dir_all(directory);
}
