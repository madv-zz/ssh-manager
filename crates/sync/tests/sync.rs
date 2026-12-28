use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use sync::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sync-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn host(id: &str) -> Host {
    Host {
        id: id.to_owned(),
        name: format!("router-{id}"),
        address: format!("{id}.example.com"),
        port: 22,
        ..Host::default()
    }
}

fn list(hosts: Vec<Host>) -> List {
    List::new(Access::Everyone, hosts).expect("list")
}

fn kinds(changes: &[Change]) -> Vec<(String, Kind)> {
    changes
        .iter()
        .map(|c| (c.id().to_owned(), c.kind()))
        .collect()
}

fn accept_each(state: &mut State, changes: &[Change]) {
    for change in changes {
        state.accept(change).expect("accept");
    }
}

fn add(host: Host) -> Edit {
    Edit {
        before: None,
        after: Some(host),
    }
}

fn change(before: &Host, set: impl FnOnce(&mut Host)) -> Edit {
    let mut after = before.clone();
    set(&mut after);
    Edit {
        before: Some(before.clone()),
        after: Some(after),
    }
}

#[test]
fn new_changed_and_removed() {
    let mut state = State::default();
    let changes = state.review(&list(vec![host("a"), host("b")]));
    assert_eq!(
        kinds(&changes),
        [("a".into(), Kind::New), ("b".into(), Kind::New)]
    );
    accept_each(&mut state, &changes);
    assert!(state.review(&list(vec![host("a"), host("b")])).is_empty());

    let mut b = host("b");
    b.folder = Some("core/edge".into());
    let next = list(vec![b.clone(), host("c")]);
    let changes = state.review(&next);
    assert_eq!(
        kinds(&changes),
        [
            ("a".into(), Kind::Removed),
            ("b".into(), Kind::Changed),
            ("c".into(), Kind::New)
        ]
    );
    accept_each(&mut state, &changes);
    assert_eq!(state.hosts().cloned().collect::<Vec<_>>(), [b, host("c")]);
    assert!(matches!(state.accept(&changes[0]), Err(Error::Stale)));
}

#[test]
fn rejected_stays_rejected_until_the_source_changes() {
    let mut state = State::default();
    let first = list(vec![host("a"), host("b")]);
    let changes = state.review(&first);
    state.accept(&changes[0]).expect("accept");
    state.reject(&changes[1]).expect("reject new");
    assert!(state.review(&first).is_empty());
    assert!(state.get("b").is_none());

    // Kept over a restart.
    let mut state = State::from_toml(&state.to_toml().expect("write")).expect("read");
    assert!(state.review(&first).is_empty());

    // The source changes it: ask again.
    let mut other = host("b");
    other.user = Some("admin".into());
    let changes = state.review(&list(vec![host("a"), other]));
    assert_eq!(kinds(&changes), [("b".into(), Kind::New)]);

    // Rejected removal and rejected change keep what was accepted.
    let without = list(vec![]);
    let changes = state.review(&without);
    state.reject(&changes[0]).expect("reject removal");
    let mut state = State::from_toml(&state.to_toml().expect("write")).expect("read");
    assert!(state.review(&without).is_empty());
    assert!(state.get("a").is_some());

    let mut moved = host("a");
    moved.address = "192.0.2.7".into();
    let with_move = list(vec![moved]);
    let changes = state.review(&with_move);
    state.reject(&changes[0]).expect("reject change");
    assert!(state.review(&with_move).is_empty());
    assert_eq!(state.get("a"), Some(&host("a")));

    // Back to what is accepted, and then the refused value again: that is a
    // new change of the source.
    assert!(state.review(&list(vec![host("a")])).is_empty());
    assert_eq!(state.review(&with_move).len(), 1);
}

#[test]
fn warnings_are_not_accepted_in_bulk() {
    let mut state = State::default();
    let all: Vec<Host> = ["a", "b", "c", "d", "e"].map(host).into();
    let changes = state.review(&list(all.clone()));
    assert!(changes.iter().all(|c| c.warnings.is_empty()));
    assert!(state.accept_all(changes).expect("all").is_empty());

    let mut next = all;
    next[0].address = "192.0.2.1".into();
    next[1].port = 2222;
    next[2].jump = Some("jump.example.com".into());
    next[3].allow_old = vec!["ssh-rsa".into()];
    next[4].folder = Some("moved".into());
    let changes = state.review(&list(next.clone()));
    let left = state.accept_all(changes).expect("all");
    let got: Vec<_> = left.iter().map(|c| c.warnings.clone()).collect();
    assert_eq!(
        got,
        [
            vec![Warning::Address],
            vec![Warning::Address],
            vec![Warning::Jump],
            vec![Warning::Weaker(vec!["ssh-rsa".into()])],
        ]
    );
    assert_eq!(state.get("e"), Some(&next[4]), "the harmless one went in");
    assert_eq!(state.get("a"), Some(&host("a")));

    // One by one it is possible, and dropping an exception needs no warning.
    accept_each(&mut state, &left);
    next[3].allow_old.clear();
    assert!(state.review(&list(next))[0].warnings.is_empty());

    // A new host with an exception or a jump host is warned about as well.
    let mut new = host("f");
    new.allow_old = vec!["3des-cbc".into()];
    new.jump = Some("admin@jump.example.com:2222".into());
    let changes = State::default().review(&list(vec![new]));
    assert_eq!(changes[0].warnings.len(), 2);
}

#[test]
fn a_replacement_under_another_id_is_warned_about_every_time() {
    for keep_old_under_new_name in [false, true] {
        let mut state = State::default();
        let changes = state.review(&list(vec![host("a")]));
        state.accept_all(changes).expect("all");

        let mut fake = host("z");
        fake.name = "ROUTER-A".into();
        fake.address = "192.0.2.66".into();
        let mut next = vec![fake];
        if keep_old_under_new_name {
            let mut renamed = host("a");
            renamed.name = "spare".into();
            next.push(renamed);
        }
        let next = list(next);
        for _ in 0..3 {
            let changes = state.review(&next);
            let left = state.accept_all(changes).expect("all");
            assert!(left.iter().any(|c| c.warnings == [Warning::Address]));
            assert!(state.get("z").is_none());
        }
    }
}

#[test]
fn two_users_one_file() {
    let dir = Dir::new();
    let source = FileSource::new(&dir.0);
    assert_eq!(source.path(), dir.0.join(LIST_NAME));
    source
        .create(&list(vec![host("a"), host("b")]))
        .expect("create");
    assert!(matches!(source.create(&list(vec![])), Err(Error::Exists)));

    // Both start from the same list.
    let seen = source.fetch().expect("fetch");
    let (a, b) = (host("a"), host("b"));

    let first = change(&a, |h| h.user = Some("one".into()));
    source
        .publish("one", std::slice::from_ref(&first))
        .expect("one");

    // Another host, and one that is added: no conflict, nothing lost.
    let edits = [change(&b, |h| h.user = Some("two".into())), add(host("c"))];
    let now = source.publish("two", &edits).expect("two");
    assert_eq!(now.get("a"), first.after.as_ref());
    assert_eq!(now.hosts().count(), 3);
    assert_eq!(source.fetch().expect("fetch"), now);
    assert_ne!(seen, now);

    // The same host, from what was seen at the start: a conflict, and nothing
    // at all is written, not even the other edit.
    let before = fs::read(source.path()).expect("read");
    let mine = change(&a, |h| h.user = Some("two".into()));
    let removal = Edit {
        before: Some(b.clone()),
        after: None,
    };
    let Err(Error::Conflicts(conflicts)) =
        source.publish("two", &[mine.clone(), add(host("d")), removal])
    else {
        panic!("expected conflicts");
    };
    assert_eq!(conflicts.len(), 2);
    assert_eq!(conflicts[0].edit, mine);
    assert_eq!(conflicts[0].theirs, first.after);
    assert_eq!(fs::read(source.path()).expect("read"), before);

    // Adding an id that exists is a conflict too.
    let mut other_c = host("c");
    other_c.address = "192.0.2.9".into();
    assert!(matches!(
        source.publish("two", &[add(other_c)]),
        Err(Error::Conflicts(_))
    ));

    // Choosing one's own version after seeing theirs.
    let again = Edit {
        before: conflicts[0].theirs.clone(),
        after: mine.after.clone(),
    };
    source.publish("two", &[again]).expect("resolved");
    assert_eq!(source.fetch().expect("fetch").get("a"), mine.after.as_ref());

    let previous = fs::read(dir.0.join("hosts.toml.previous")).expect("previous");
    assert_eq!(previous, before);
    let names: Vec<_> = fs::read_dir(&dir.0)
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 3, "list, previous and lock: {names:?}");
}

#[test]
fn many_writers_lose_nothing() {
    let dir = Dir::new();
    let source = FileSource::new(&dir.0);
    source.create(&list(vec![])).expect("create");
    std::thread::scope(|scope| {
        for n in 0..8 {
            let source = source.clone();
            scope.spawn(move || {
                loop {
                    match source.publish("any", &[add(host(&format!("h{n}")))]) {
                        Ok(_) => break,
                        Err(Error::InUse | Error::Changed) => std::thread::yield_now(),
                        Err(error) => panic!("{error}"),
                    }
                }
            });
        }
    });
    assert_eq!(source.fetch().expect("fetch").hosts().count(), 8);
}

#[test]
fn publishing_updates_the_own_state() {
    let mut state = State::default();
    let edits = [add(host("a"))];
    state.published(&edits);
    assert!(state.review(&list(vec![host("a")])).is_empty());
}

#[test]
fn administrators_only() {
    let dir = Dir::new();
    let source = FileSource::new(&dir.0);
    let access = Access::Administrators(vec!["Boss".into()]);
    source
        .create(&List::new(access.clone(), vec![]).expect("list"))
        .expect("create");
    assert!(matches!(
        source.publish("someone", &[add(host("a"))]),
        Err(Error::NotAllowed)
    ));
    assert!(matches!(
        source.set_access("someone", Access::Everyone),
        Err(Error::NotAllowed)
    ));
    let now = source.publish("boss", &[add(host("a"))]).expect("boss");
    assert_eq!(now.access(), &access);
    source
        .set_access("boss", Access::Everyone)
        .expect("open up");
    source.publish("someone", &[add(host("b"))]).expect("open");

    assert!(List::new(Access::Administrators(vec![]), vec![]).is_err());
}

#[cfg(unix)]
#[test]
fn permissions_stay_and_links_are_not_replaced() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = Dir::new();
    let source = FileSource::new(&dir.0.join("list.toml"));
    source.create(&list(vec![])).expect("create");
    fs::set_permissions(source.path(), fs::Permissions::from_mode(0o664)).expect("mode");
    source.publish("any", &[add(host("a"))]).expect("publish");
    let mode = fs::metadata(source.path())
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o664);

    let link = dir.0.join("link.toml");
    symlink(source.path(), &link).expect("link");
    assert!(matches!(
        FileSource::new(&link).publish("any", &[add(host("b"))]),
        Err(Error::Invalid { .. })
    ));
    assert!(fs::symlink_metadata(&link).expect("meta").is_symlink());

    // A file the user may not write is not replaced through the directory.
    // Root may write anything, so there is nothing to see then.
    fs::set_permissions(source.path(), fs::Permissions::from_mode(0o444)).expect("mode");
    if fs::OpenOptions::new()
        .append(true)
        .open(source.path())
        .is_err()
    {
        assert!(matches!(
            source.publish("any", &[add(host("c"))]),
            Err(Error::Io(_))
        ));
    }
    fs::set_permissions(source.path(), fs::Permissions::from_mode(0o664)).expect("mode");

    // A planted lock file is not followed.
    let lock = dir.0.join("list.toml.lock");
    fs::remove_file(&lock).expect("lock");
    symlink(dir.0.join("elsewhere"), &lock).expect("link");
    assert!(source.publish("any", &[add(host("c"))]).is_err());
    assert!(!dir.0.join("elsewhere").exists());
}

#[test]
fn hostile_input_is_refused() {
    let parse = |text: &str| List::from_toml(text.as_bytes());
    let one = |line: &str| {
        let mut fields = vec!["id = 'a'", "name = 'a'", "address = 'a.example.com'"];
        let key = line.split(' ').next().expect("key");
        fields.retain(|f| !f.starts_with(&format!("{key} ")));
        fields.push(line);
        parse(&format!("version = 1\n[[host]]\n{}\n", fields.join("\n")))
    };
    assert!(one("port = 2222").is_ok());
    assert!(one("jump = 'admin@a.example.com:22,[2001:db8::1]:22,2001:db8::2'").is_ok());
    for bad in [
        "id = ''",
        "id = 'a b'",
        "name = ''",
        "name = \"a\\nb\"",
        "name = \"a\\u202eb\"",
        "name = 'a '",
        "address = '-oProxyCommand=x'",
        "address = 'a b'",
        "address = 'user@a.example.com'",
        "address = '%h'",
        "port = 0",
        "port = 70000",
        "user = '-l'",
        "user = 'a:b'",
        "jump = 'a:b@a.example.com'",
        "jump = 'a.example.com;x'",
        "jump = 'a.example.com,'",
        "jump = 'a.example.com:0'",
        "allow_old = ['a b']",
        "tags = ['']",
        // No place for secrets.
        "password = 'x'",
        "identity_file = 'x'",
        "proxy_command = 'x'",
    ] {
        assert!(one(bad).is_err(), "{bad}");
    }
    assert!(matches!(parse("version = 2\nnew = 1"), Err(Error::Newer)));
    assert!(parse("version = 0").is_err());
    assert!(parse("").is_err());
    assert!(parse("version = 1\npublish = 'nobody'").is_err());
    assert!(parse(&format!("version = 1\nx = {}", "[".repeat(100_000))).is_err());
    assert!(List::from_toml(&[0xff, 0xfe]).is_err());
    assert!(matches!(
        List::from_toml(&vec![b' '; MAX_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    assert!(List::new(Access::Everyone, vec![host("a"), host("a")]).is_err());
    let many = (0..=MAX_HOSTS).map(|n| host(&n.to_string())).collect();
    assert!(matches!(
        List::new(Access::Everyone, many),
        Err(Error::TooLarge)
    ));

    let dir = Dir::new();
    let big = dir.0.join("big.toml");
    fs::write(&big, vec![b' '; MAX_BYTES + 1]).expect("write");
    assert!(matches!(
        FileSource::new(&big).fetch(),
        Err(Error::TooLarge)
    ));
    assert!(FileSource::new(&dir.0.join("missing")).fetch().is_err());
    assert!(State::from_toml("accepted = 1").is_err());
    assert!(State::from_toml("[[rejected]]\nid = 'a b'").is_err());
}

/// "a" accepted, and a list in which "z" takes its name at another address.
fn replaced() -> (State, Host) {
    let mut state = State::default();
    let changes = state.review(&list(vec![host("a")]));
    state.accept_all(changes).expect("all");
    let mut fake = host("z");
    fake.name = "ROUTER-A".into();
    fake.address = "192.0.2.66".into();
    (state, fake)
}

fn of<'a>(changes: &'a [Change], id: &str) -> &'a Change {
    changes.iter().find(|c| c.id() == id).expect("change")
}

fn restart(state: &State) -> State {
    State::from_toml(&state.to_toml().expect("write")).expect("read")
}

/// Accept all, twice and over a restart, and see that "a" stays.
fn assert_held(state: &mut State, next: &List) {
    for _ in 0..2 {
        let changes = state.review(next);
        assert_eq!(of(&changes, "a").warnings, [Warning::Address]);
        state.accept_all(changes).expect("all");
        assert_eq!(state.get("a"), Some(&host("a")));
        assert!(state.get("z").is_none());
        *state = restart(state);
    }
}

#[test]
fn rejecting_a_warned_new_host_holds_the_removal_of_the_old_one() {
    let (mut state, fake) = replaced();
    let next = list(vec![fake]);
    let changes = state.review(&next);
    // The removal is warned from the start: the screen keeps the changes it
    // has after a decision, and must not take the removal in bulk then.
    assert_eq!(of(&changes, "a").warnings, [Warning::Address]);
    state.reject(of(&changes, "z")).expect("reject");
    let left = state.accept_all(changes[..1].to_vec()).expect("all");
    assert_eq!(left.len(), 1);
    assert_held(&mut state, &next);
}

#[test]
fn a_host_rejected_earlier_holds_a_later_removal() {
    let (mut state, fake) = replaced();
    let both = list(vec![host("a"), fake.clone()]);
    let changes = state.review(&both);
    state.reject(of(&changes, "z")).expect("reject");
    let mut state = restart(&state);
    assert!(state.review(&both).is_empty());
    assert_held(&mut state, &list(vec![fake.clone()]));

    // A rename takes the name away just the same.
    let mut spare = host("a");
    spare.name = "spare".into();
    assert_held(&mut state, &list(vec![spare, fake]));

    // Without the replacement it is an ordinary removal.
    let changes = state.review(&list(vec![]));
    assert!(state.accept_all(changes).expect("all").is_empty());
}

#[test]
fn a_rejected_host_stays_warned_about_when_it_changes() {
    for rename in [false, true] {
        // The removal is accepted by hand: together with the rejection, before
        // or after it, or while the replacement is left for later.
        for order in 0..3 {
            let (mut state, mut fake) = replaced();
            let next = list(vec![fake.clone()]);
            let changes = state.review(&next);
            if order == 1 {
                state.reject(of(&changes, "z")).expect("reject");
            }
            state.accept(of(&changes, "a")).expect("accept");
            if order == 0 {
                state.reject(of(&changes, "z")).expect("reject");
            }
            assert!(state.get("a").is_none());
            let mut state = restart(&state);

            // Gone for a while, then back with something else changed.
            assert!(state.review(&list(vec![])).is_empty());
            fake.user = Some("admin".into());
            if rename {
                fake.name = "desk".into();
            }
            for _ in 0..3 {
                let changes = state.review(&list(vec![fake.clone()]));
                assert_eq!(of(&changes, "z").warnings, [Warning::Address]);
                state.accept_all(changes).expect("all");
                assert!(state.get("z").is_none());
                state = restart(&state);
            }

            // Accepted by hand, it is compared with itself from then on.
            let changes = state.review(&list(vec![fake.clone()]));
            state.accept(of(&changes, "z")).expect("accept");
            fake.user = None;
            let changes = state.review(&list(vec![fake]));
            assert!(of(&changes, "z").warnings.is_empty());
        }
    }
}

/// What was stored before the comparison was remembered.
#[test]
fn a_rejection_stored_earlier_is_held_and_warned_about_too() {
    let (_, fake) = replaced();
    let text = |hosts: Vec<Host>| {
        let mut state = State::default();
        for host in hosts {
            state.published(&[add(host)]);
        }
        state.to_toml().expect("write")
    };
    let rejected = format!(
        "{}\n[[rejected]]\nid = 'z'\n[rejected.host]\nid = 'z'\nname = 'ROUTER-A'\naddress = '192.0.2.66'\n",
        text(vec![host("a")]).replace("rejected = []\n", "")
    );

    let mut state = State::from_toml(&rejected).expect("read");
    assert_held(&mut state, &list(vec![fake.clone()]));

    // The first fetch after the update already has another value.
    let mut state = State::from_toml(&rejected).expect("read");
    let mut desk = fake;
    desk.name = "desk".into();
    let changes = state.review(&list(vec![desk]));
    assert_eq!(of(&changes, "z").warnings, [Warning::Address]);
    assert_eq!(of(&changes, "a").warnings, [Warning::Address]);
}
