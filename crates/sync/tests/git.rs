//! Lists in a git repository: local repositories reached through a stand-in
//! for ssh.
#![cfg(all(unix, feature = "git"))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use sync::{Cancel, Edit, Error, GitSource, Host, List, Remote, Source, Ssh, State};

const LIST: &str = r#"version = 1
publish = "administrators"
administrators = ["alice"]

[[host]]
id = "r1"
name = "core"
address = "r1.example.com"
"#;

struct Repo {
    dir: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let done = Command::new("git")
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(arguments)
        .output()
        .expect("git");
    assert!(
        done.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

impl Repo {
    /// A bare repository `server` made from a working copy `copy`, which
    /// `fill` prepares.
    fn with(fill: impl FnOnce(&Path)) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sync-git-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let copy = dir.join("copy");
        fs::create_dir_all(&copy).expect("dir");
        fs::create_dir_all(dir.join("scratch")).expect("dir");
        git(&copy, &["init", "--quiet", "--initial-branch=main"]);
        fill(&copy);
        git(&copy, &["add", "-A"]);
        git(&copy, &["commit", "--quiet", "-m", "start"]);
        git(&dir, &["clone", "--quiet", "--bare", "copy", "server"]);
        Self { dir }
    }

    fn new() -> Self {
        Self::with(|copy| {
            fs::write(copy.join("hosts.toml"), LIST).expect("write");
            fs::write(copy.join("README"), "kept").expect("write");
        })
    }

    fn server(&self) -> PathBuf {
        self.dir.join("server")
    }

    fn address(&self) -> String {
        format!("ssh://git@example.com{}", self.server().display())
    }

    fn source(&self, extra: &[(&str, &Path)]) -> GitSource {
        let mut environment = vec![("FAKE_LOG".into(), self.dir.join("log").into())];
        environment.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).into(), value.as_os_str().to_owned())),
        );
        let ssh = Ssh {
            program: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-ssh.sh"),
            environment,
        };
        let remote = Remote::parse(&self.address()).expect("address");
        GitSource::new(remote, ssh, &self.dir.join("scratch"))
    }

    fn head(&self) -> String {
        git(&self.server(), &["rev-parse", "main"])
    }

    fn nothing_left(&self) -> bool {
        fs::read_dir(self.dir.join("scratch"))
            .expect("scratch")
            .count()
            == 0
    }
}

fn host(id: &str, address: &str) -> Host {
    let text = format!(
        "version = 1\npublish = \"everyone\"\n[[host]]\nid = \"{id}\"\nname = \"{id}\"\naddress = \"{address}\"\n"
    );
    let list = sync::List::from_toml(text.as_bytes()).expect("list");
    list.get(id).expect("host").clone()
}

fn add(id: &str) -> Edit {
    Edit {
        before: None,
        after: Some(host(id, "new.example.com")),
    }
}

#[test]
fn the_list_is_fetched_and_reviewed_like_any_other() {
    let repo = Repo::new();
    let list = repo.source(&[]).fetch().expect("fetch");
    let changes = State::default().review(&list);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].id(), "r1");
    assert!(repo.nothing_left(), "the temporary repository stays");
}

#[test]
fn git_gets_none_of_the_settings_of_the_user_and_speaks_only_ssh() {
    let repo = Repo::new();
    repo.source(&[]).fetch().expect("fetch");
    let seen = fs::read_to_string(repo.dir.join("log.env")).expect("env");
    for line in [
        "GIT_CONFIG_NOSYSTEM=1",
        "GIT_CONFIG_GLOBAL=/dev/null",
        "GIT_ALLOW_PROTOCOL=ssh",
        "GIT_TERMINAL_PROMPT=0",
    ] {
        assert!(seen.lines().any(|l| l == line), "{line} is missing");
    }
    // HOME is the temporary directory, not the one of the user.
    let home = std::env::var("HOME").expect("home");
    assert!(!seen.lines().any(|l| l == format!("HOME={home}")));
}

/// What git starts inherits the limits, so the stand-in for ssh sees them.
#[test]
fn git_and_what_it_starts_have_a_memory_limit() {
    let repo = Repo::new();
    repo.source(&[]).fetch().expect("fetch");
    let seen = fs::read_to_string(repo.dir.join("log.env")).expect("env");
    assert!(seen.lines().any(|l| l == "GIT_ALLOC_LIMIT=256m"), "{seen}");
    if cfg!(target_os = "linux") {
        let limit = fs::read_to_string(repo.dir.join("log.memory")).expect("limit");
        let limit: u64 = limit.trim().parse().expect("a limit");
        assert!(limit <= 1024 * 1024, "{limit} KiB");
    }
}

/// A few hundred kilobytes on the wire, far more in memory.
#[test]
fn an_object_that_takes_too_much_memory_stops_git() {
    let repo = Repo::with(|copy| {
        fs::write(copy.join("hosts.toml"), LIST).expect("write");
        let large = fs::File::create(copy.join("large")).expect("file");
        large.set_len(300 * 1024 * 1024).expect("size");
    });
    let error = repo.source(&[]).fetch().expect_err("too large for git");
    assert!(matches!(error, Error::Git(_)), "{error:?}");
    assert!(repo.nothing_left());
}

#[test]
fn what_git_started_is_stopped_with_it() {
    let repo = Repo::new();
    let error = repo
        .source(&[("FAKE_FLOOD", Path::new("yes"))])
        .fetch()
        .expect_err("too large");
    assert!(matches!(error, Error::TooLarge), "{error:?}");
    let child = fs::read_to_string(repo.dir.join("log.child")).expect("child");
    // Gone, or ended and not yet collected.
    let ended = || {
        fs::read_to_string(format!("/proc/{}/stat", child.trim()))
            .map_or(true, |stat| stat.contains(") Z "))
    };
    for _ in 0..100 {
        if ended() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ended(), "a process that git started still runs");
    assert!(repo.nothing_left());
}

/// Run `work` on a source that hangs as `hang` says, and cancel it there.
fn cancel_while_hanging(
    repo: &Repo,
    hang: (&str, &str),
    work: impl FnOnce(GitSource) -> Result<List, Error> + Send + 'static,
) -> Error {
    let cancel = Cancel::default();
    let source = repo
        .source(&[(hang.0, Path::new(hang.1))])
        .cancelled_by(cancel.clone());
    let working = std::thread::spawn(move || work(source));
    let hanging = repo.dir.join("log.hanging");
    for _ in 0..1000 {
        if hanging.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(hanging.exists(), "never got there");
    let asked = std::time::Instant::now();
    cancel.cancel();
    let done = working.join().expect("thread");
    let took = asked.elapsed();
    assert!(took.as_millis() < 1500, "stopped after {took:?}");
    assert!(repo.nothing_left(), "something still writes");
    done.expect_err("cancelled")
}

fn ended(repo: &Repo) -> bool {
    let child = fs::read_to_string(repo.dir.join("log.child")).expect("child");
    for _ in 0..100 {
        let gone = fs::read_to_string(format!("/proc/{}/stat", child.trim()))
            .map_or(true, |stat| stat.contains(") Z "));
        if gone {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

#[test]
fn a_cancelled_fetch_stops_git_and_all_it_started() {
    let repo = Repo::new();
    let error = cancel_while_hanging(&repo, ("FAKE_HANG", "git-upload-pack"), |source| {
        source.fetch()
    });
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(ended(&repo), "a process that git started still runs");
}

#[test]
fn a_publish_cancelled_before_the_push_publishes_nothing() {
    let repo = Repo::new();
    let before = repo.head();
    let error = cancel_while_hanging(&repo, ("FAKE_HANG", "git-upload-pack"), |source| {
        source.publish("alice", &[add("r2")])
    });
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert_eq!(repo.head(), before);
}

#[test]
fn a_publish_cancelled_during_the_push_does_not_push_afterwards() {
    let repo = Repo::new();
    let before = repo.head();
    let error = cancel_while_hanging(&repo, ("FAKE_HANG", "git-receive-pack"), |source| {
        source.publish("alice", &[add("r2")])
    });
    assert!(matches!(error, Error::Unconfirmed), "{error:?}");
    // Longer than the stand-in waits before it would have gone on.
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(repo.head(), before);
    assert!(ended(&repo), "a process that git started still runs");
}

/// The server has the commit, so "stopped" alone would not be true.
#[test]
fn a_publish_cancelled_after_the_server_took_it_says_it_is_not_known() {
    let repo = Repo::new();
    let before = repo.head();
    let error = cancel_while_hanging(&repo, ("FAKE_AFTER_PUSH", "1"), |source| {
        source.publish("alice", &[add("r2")])
    });
    assert!(matches!(error, Error::Unconfirmed), "{error:?}");
    assert!(error.to_string().contains("may or may not"));
    assert_ne!(repo.head(), before);
}

#[test]
fn a_cancelled_source_starts_nothing() {
    let repo = Repo::new();
    let cancel = Cancel::default();
    cancel.cancel();
    let error = repo
        .source(&[])
        .cancelled_by(cancel)
        .fetch()
        .expect_err("cancelled");
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert!(!repo.dir.join("log").exists());
    assert!(repo.nothing_left());
}

#[test]
fn only_what_dead_processes_left_is_removed() {
    let repo = Repo::new();
    let scratch = repo.dir.join("scratch");
    let mut ended = Command::new("true").spawn().expect("true");
    let dead = ended.id();
    ended.wait().expect("wait");
    let mut other = Command::new("sleep").arg("30").spawn().expect("sleep");
    let left = scratch.join(format!("git-{dead}-0-1"));
    let kept = [
        scratch.join(format!("git-{}-0-1", other.id())),
        scratch.join(format!("git-{}-0-1", std::process::id())),
        scratch.join(format!("git-{dead}-1-1")),
        scratch.join("git-notes"),
    ];
    for directory in kept.iter().chain([&left]) {
        fs::create_dir_all(directory.join("repository")).expect("dir");
    }
    // Holds something that is not a repository.
    fs::write(kept[2].join("mine"), "x").expect("write");
    sync::remove_leftovers(&scratch);
    let _ = other.kill();
    let _ = other.wait();
    assert!(!left.exists());
    for directory in &kept {
        assert!(directory.exists(), "{}", directory.display());
    }
}

#[test]
fn other_addresses_are_refused() {
    for address in [
        "ext::sh -c touch% /tmp/x",
        "ext::x@host:path",
        "file:///srv/repo",
        "/srv/repo",
        "https://example.com/repo",
        "git://example.com/repo",
        "-oProxyCommand=id",
        "ssh://-oProxyCommand=id/repo",
        "ssh://-l@host/repo",
        "git@-host:repo",
        "-u@host:repo",
        "git@host:-repo",
        "git:secret@host:repo",
        "ssh://git:secret@host/repo",
        "ssh://git@host/re%70o",
        "ssh://git@host/a b",
        "ssh://git@host/a'b",
        "ssh://git@host:0/repo",
        "ssh://git@host",
        "git@host:repo#--upload-pack=id",
        "git@host:repo#a..b",
        "git@host:repo#a:b",
        "git@host:repo\n",
    ] {
        assert!(Remote::parse(address).is_err(), "{address:?} was taken");
    }
    for address in [
        "git@example.com:team/lists.git",
        "ssh://git@example.com:2222/srv/lists.git#release/1",
        "ssh://[2001:db8::1]/lists",
    ] {
        Remote::parse(address).expect(address);
    }
}

#[test]
fn a_link_is_not_followed() {
    let repo = Repo::with(|copy| {
        std::os::unix::fs::symlink("/etc/hostname", copy.join("hosts.toml")).expect("link");
    });
    let error = repo.source(&[]).fetch().expect_err("a link");
    assert!(matches!(error, Error::Invalid { .. }), "{error:?}");
}

#[test]
fn a_directory_or_too_much_is_not_a_list() {
    let directory = Repo::with(|copy| {
        fs::create_dir(copy.join("hosts.toml")).expect("dir");
        fs::write(copy.join("hosts.toml/x"), "x").expect("write");
    });
    assert!(matches!(
        directory.source(&[]).fetch(),
        Err(Error::Invalid { .. })
    ));
    let large = Repo::with(|copy| {
        fs::write(copy.join("hosts.toml"), vec![b'#'; sync::MAX_BYTES + 1]).expect("write");
    });
    assert!(matches!(large.source(&[]).fetch(), Err(Error::TooLarge)));
}

#[test]
fn submodules_and_attributes_in_the_repository_have_no_effect() {
    let repo = Repo::with(|copy| {
        fs::write(copy.join("hosts.toml"), LIST).expect("write");
        fs::write(copy.join(".gitattributes"), "* filter=x text eol=crlf\n").expect("write");
        fs::write(
            copy.join(".gitmodules"),
            "[submodule \"x\"]\n\tpath = x\n\turl = ext::sh -c id\n",
        )
        .expect("write");
    });
    let list = repo.source(&[]).fetch().expect("fetch");
    assert!(list.get("r1").is_some());
}

#[test]
fn the_server_gets_one_quoted_command() {
    let repo = Repo::new();
    repo.source(&[]).fetch().expect("fetch");
    let called = fs::read_to_string(repo.dir.join("log")).expect("log");
    let wanted = format!(
        "git@example.com git-upload-pack '{}'",
        repo.server().display()
    );
    assert!(called.lines().all(|line| line == wanted), "{called}");
}

#[test]
fn publishing_adds_one_commit_and_leaves_the_rest() {
    let repo = Repo::new();
    let before = repo.head();
    let list = repo
        .source(&[])
        .publish("alice", &[add("r2")])
        .expect("publish");
    assert!(list.get("r2").is_some());
    let server = repo.server();
    assert_eq!(git(&server, &["rev-parse", "main~1"]), before);
    assert_eq!(git(&server, &["show", "main:README"]), "kept");
    assert_eq!(git(&server, &["log", "-1", "--format=%an"]), "alice");
    assert_eq!(repo.source(&[]).fetch().expect("fetch"), list);

    // The same edit again changes nothing and adds no commit.
    let after = repo.head();
    repo.source(&[])
        .publish("alice", &[add("r2")])
        .expect("nothing to do");
    assert_eq!(repo.head(), after);
    assert!(repo.nothing_left());
}

#[test]
fn only_administrators_and_no_conflicts() {
    let repo = Repo::new();
    let before = repo.head();
    assert!(matches!(
        repo.source(&[]).publish("bob", &[add("r2")]),
        Err(Error::NotAllowed)
    ));
    // Made while seeing another address than the repository has now.
    let edit = Edit {
        before: Some(host("r1", "old.example.com")),
        after: Some(host("r1", "new.example.com")),
    };
    assert!(matches!(
        repo.source(&[]).publish("alice", &[edit]),
        Err(Error::Conflicts(_))
    ));
    assert_eq!(repo.head(), before);
}

#[test]
fn someone_who_pushed_meanwhile_is_not_overwritten() {
    let repo = Repo::new();
    let script = repo.dir.join("other.sh");
    fs::write(
        &script,
        format!(
            "cd '{}' && echo theirs >README && \
             GIT_CONFIG_GLOBAL=/dev/null git -c user.name=o -c user.email=o@example.com \
             commit -qam theirs && git push -q ../server main\n",
            repo.dir.join("copy").display()
        ),
    )
    .expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).expect("mode");
    let error = repo
        .source(&[("FAKE_BEFORE_PUSH", &script)])
        .publish("alice", &[add("r2")])
        .expect_err("moved on");
    assert!(matches!(error, Error::Changed), "{error:?}");
    assert_eq!(git(&repo.server(), &["show", "main:README"]), "theirs");
}

/// git sends `~user/...` without the slash, and only that is allowed.
#[test]
fn a_path_in_a_home_directory_is_as_git_sends_it() {
    for address in [
        "ssh://git@server/~alice/lists.git",
        "git@server:/~alice/lists.git",
        "git@server:~alice/lists.git",
    ] {
        let remote = Remote::parse(address).expect(address);
        assert_eq!(remote.path, "~alice/lists.git", "{address}");
    }
}
