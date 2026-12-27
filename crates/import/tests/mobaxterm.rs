//! All files here are made up.

use import::{Dropped, Error, Reason, Target, mobaxterm};

/// Fields in the order of an SSH session, others left empty.
fn fields(values: &[(usize, &str)]) -> String {
    let mut fields = vec![String::new(); 39];
    for &(at, value) in values {
        value.clone_into(&mut fields[at]);
    }
    fields.join("%")
}

fn line(name: &str, settings: &str) -> String {
    format!("{name}= #109#{settings}#MobaFont%10%0#0# #-1\r\n")
}

#[test]
fn sessions_and_folders() {
    let ssh = fields(&[
        (0, "0"),
        (1, "router.example.com"),
        (2, "2222"),
        (3, "alice"),
        (5, "-1"),
        (7, "uptime"),
        (8, "jump.example.com"),
        (14, r"_ProfileDir_\lab__DIEZE__1.ppk"),
        (20, "proxy.example.com"),
    ]);
    let plain = fields(&[(0, "0"), (1, "192.0.2.10"), (2, "22"), (7, ""), (8, "-1")]);
    let telnet = fields(&[(0, "1"), (1, "198.51.100.4"), (2, "23")]);
    let rdp = fields(&[(0, "4"), (1, "desktop.example.com")]);
    let text = format!(
        "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n{}[Bookmarks_1]\r\nSubRep=Lab\\Core\r\nImgNum=41\r\n{}{}{}\
         [Passwords]\r\nssh22:alice@router.example.com={}\r\n",
        line("Router", &ssh),
        line("Plain", &plain),
        line("Old", &telnet),
        line("Desk", &rdp),
        std::process::id(),
    );
    let import = mobaxterm::mxtsessions(text.as_bytes()).unwrap();
    let [router, plain, old] = import.sessions.as_slice() else {
        panic!("{import:?}");
    };
    assert_eq!(
        (router.name.as_str(), router.folder.as_str()),
        ("Router", "")
    );
    assert_eq!(
        router.target,
        Target::Ssh {
            host: "router.example.com".to_owned(),
            port: Some(2222)
        }
    );
    assert_eq!(router.user.as_deref(), Some("alice"));
    assert_eq!(router.key.as_deref(), Some(r"_ProfileDir_\lab#1.ppk"));
    assert_eq!(
        router.dropped,
        [Dropped::Command, Dropped::JumpHost, Dropped::Proxy]
    );
    assert_eq!(plain.folder, "Lab/Core");
    assert_eq!(plain.dropped, []);
    assert_eq!(plain.user, None);
    assert_eq!(
        old.target,
        Target::Telnet {
            host: "198.51.100.4".to_owned(),
            port: Some(23)
        }
    );
    assert_eq!(import.skipped.len(), 1);
    assert_eq!(import.skipped[0].name, "Desk");
    assert_eq!(import.skipped[0].reason, Reason::Unsupported);
}

#[test]
fn broken_entries_are_reported() {
    let text = "[Bookmarks]\na=\nb=#109\nc=#109#0\nd=#109#0%-oX%22%u\n";
    let import = mobaxterm::mxtsessions(text.as_bytes()).unwrap();
    assert_eq!(import.sessions, []);
    assert_eq!(import.skipped.len(), 4);
    assert!(import.skipped.iter().all(|s| s.reason == Reason::Invalid));
    assert_eq!(
        mobaxterm::mxtsessions(b"[Other]\na=b\n"),
        Err(Error::NotThisFormat)
    );
    let many = format!("[Bookmarks]\n{}", "a=b\n".repeat(import::MAX_SESSIONS + 1));
    assert_eq!(
        mobaxterm::mxtsessions(many.as_bytes()),
        Err(Error::TooManySessions)
    );
}
