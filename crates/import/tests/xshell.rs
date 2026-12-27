//! All files here are made up.

use import::{Dropped, Error, Reason, Target, xshell};

fn utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

#[test]
fn ssh_session_without_its_password() {
    // Made at run time, so that no password stands in the code.
    let secret = format!("pw-{}-{:p}", std::process::id(), &0);
    let text = format!(
        "[CONNECTION]\r\nProtocol=SSH\r\nHost=db.example.com\r\nPort=2200\r\n\
         [CONNECTION:AUTHENTICATION]\r\nUserName=alice\r\nPassword={secret}\r\n\
         Passphrase={secret}\r\nUserKey=lab_key\r\n\
         [CONNECTION:SSH]\r\nFwdReqCount=1\r\nRemoteCommand=top\r\n\
         [CONNECTION:PROXY]\r\nProxy=office\r\n"
    );
    let import = xshell::xsh(r"Lab\Core\db.example.xsh", &utf16(&text)).unwrap();
    assert!(!format!("{import:?}").contains(&secret));
    let session = &import.sessions[0];
    assert_eq!(session.name, "db.example");
    assert_eq!(session.folder, "Lab/Core");
    assert_eq!(
        session.target,
        Target::Ssh {
            host: "db.example.com".to_owned(),
            port: Some(2200)
        }
    );
    assert_eq!(session.user.as_deref(), Some("alice"));
    assert_eq!(session.key.as_deref(), Some("lab_key"));
    assert_eq!(
        session.dropped,
        [Dropped::Proxy, Dropped::Forwarding, Dropped::Command]
    );
}

#[test]
fn telnet_others_and_broken() {
    let text = "[CONNECTION]\nProtocol=TELNET\nHost=192.0.2.20\nPort=23\n";
    let import = xshell::xsh("../../old.XSH", text.as_bytes()).unwrap();
    assert_eq!(import.sessions[0].name, "old");
    assert_eq!(import.sessions[0].folder, "");
    for (text, reason) in [
        ("[CONNECTION]\nProtocol=SERIAL\n", Reason::Unsupported),
        ("[CONNECTION]\nProtocol=SSH\nHost=\n", Reason::Invalid),
        ("[CONNECTION]\nProtocol=SSH\nHost=a b\n", Reason::Invalid),
    ] {
        let import = xshell::xsh("x.xsh", text.as_bytes()).unwrap();
        assert_eq!(import.skipped[0].reason, reason, "{text}");
    }
    assert_eq!(xshell::xsh("x.xsh", b"Host=x\n"), Err(Error::NotThisFormat));
    let large = vec![b'a'; import::MAX_FILE + 1];
    assert_eq!(xshell::xsh("x.xsh", &large), Err(Error::TooLarge));
}
