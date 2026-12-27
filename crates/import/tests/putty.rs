//! All files here are made up.

use import::{Dropped, Error, Reason, Target, putty};

const ROOT: &str = r"HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions";

fn ssh(host: &str, port: Option<u16>) -> Target {
    Target::Ssh {
        host: host.to_owned(),
        port,
    }
}

fn reg(body: &str) -> String {
    format!("Windows Registry Editor Version 5.00\r\n\r\n{body}")
}

fn utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

/// Made at run time, so that no password stands in the code.
fn secret() -> String {
    format!("pw-{}-{:p}", std::process::id(), &0)
}

#[test]
fn registry_export_in_utf16() {
    let hidden = secret();
    let text = reg(&format!(
        "[{ROOT}]\r\n\
         [{ROOT}\\Default%20Settings]\r\n\"HostName\"=\"default.example.com\"\r\n\r\n\
         [{ROOT}\\Core%20switch%20%231]\r\n\
         \"HostName\"=\"switch.example.com\"\r\n\
         \"PortNumber\"=dword:000008ae\r\n\
         \"Protocol\"=\"ssh\"\r\n\
         \"UserName\"=\"alice\"\r\n\
         \"PublicKeyFile\"=\"C:\\\\keys\\\\lab.ppk\"\r\n\
         \"ProxyMethod\"=dword:00000002\r\n\
         \"ProxyPassword\"=\"{hidden}\"\r\n\
         \"PortForwardings\"=\"L8080=192.0.2.1:80\"\r\n\
         \"RemoteCommand\"=\"reboot\"\r\n\r\n\
         [{ROOT}\\Old]\r\n\"HostName\"=\"bob@192.0.2.7\"\r\n\"Protocol\"=\"telnet\"\r\n\r\n\
         [{ROOT}\\Console]\r\n\"Protocol\"=\"serial\"\r\n\"SerialLine\"=\"COM3\"\r\n\
         \"SerialSpeed\"=dword:00002580\r\n\r\n\
         [{ROOT}\\Raw]\r\n\"HostName\"=\"raw.example.com\"\r\n\"Protocol\"=\"raw\"\r\n\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\SshHostKeys]\r\n\"x\"=\"y\"\r\n"
    ));
    let import = putty::reg(&utf16(&text)).unwrap();
    assert!(!format!("{import:?}").contains(&hidden));
    let [core, old, console] = import.sessions.as_slice() else {
        panic!("{import:?}");
    };
    assert_eq!(core.name, "Core switch #1");
    assert_eq!(core.target, ssh("switch.example.com", Some(2222)));
    assert_eq!(core.user.as_deref(), Some("alice"));
    assert_eq!(core.key.as_deref(), Some(r"C:\keys\lab.ppk"));
    assert_eq!(
        core.dropped,
        [Dropped::Proxy, Dropped::Forwarding, Dropped::Command]
    );
    assert_eq!(
        old.target,
        Target::Telnet {
            host: "192.0.2.7".to_owned(),
            port: None
        }
    );
    assert_eq!(old.user.as_deref(), Some("bob"));
    assert_eq!(
        console.target,
        Target::Serial {
            line: "COM3".to_owned(),
            baud: Some(9600)
        }
    );
    assert_eq!(import.skipped.len(), 1);
    assert_eq!(import.skipped[0].reason, Reason::Unsupported);
}

#[test]
fn old_ansi_export() {
    let mut bytes =
        b"REGEDIT4\n\n[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Caf%E9%80]\n"
            .to_vec();
    bytes.extend_from_slice(b"\"HostName\"=\"host.example.com\"\n");
    let import = putty::reg(&bytes).unwrap();
    assert_eq!(import.sessions[0].name, "Café€");
    assert_eq!(import.sessions[0].target, ssh("host.example.com", None));
}

#[test]
fn session_file_of_unix() {
    let text = "Present=1\nHostName=host.example.com\nProtocol=ssh\nPortNumber=22\nUserName=alice\nProxyMethod=0\n";
    let import = putty::session_file("My%20host", text.as_bytes()).unwrap();
    let session = &import.sessions[0];
    assert_eq!(session.name, "My host");
    assert_eq!(session.target, ssh("host.example.com", Some(22)));
    assert_eq!(session.user.as_deref(), Some("alice"));
    assert_eq!(session.dropped, []);
    let defaults = putty::session_file("Default%20Settings", text.as_bytes()).unwrap();
    assert_eq!(defaults, import::Import::default());
}

#[test]
fn unusable_values_are_refused() {
    for line in [
        "HostName=-v",
        "HostName=host.example.com;id",
        "HostName=two words",
        "HostName=",
        "HostName=host.example.com\nPortNumber=65536",
        "HostName=host.example.com\nPortNumber=0",
        "HostName=host.example.com\nUserName=-l",
        "HostName=host.example.com\nUserName=a\u{202e}b",
        "Protocol=serial\nSerialLine=\\\\server\\share",
    ] {
        let import = putty::session_file("x", line.as_bytes()).unwrap();
        assert_eq!(import.sessions, [], "{line}");
        assert_eq!(import.skipped[0].reason, Reason::Invalid, "{line}");
    }
}

#[test]
fn names_cannot_disguise_themselves() {
    let import = putty::session_file("a%0Ab%E2%80%AEc", b"HostName=host.example.com").unwrap();
    assert_eq!(import.sessions[0].name, "abc");
}

#[test]
fn limits_and_other_files() {
    assert_eq!(putty::reg(b"hello"), Err(Error::NotThisFormat));
    assert_eq!(
        putty::session_file("x", b"hello"),
        Err(Error::NotThisFormat)
    );
    let large = vec![b'a'; import::MAX_FILE + 1];
    assert_eq!(putty::reg(&large), Err(Error::TooLarge));
    let many: String = (0..=import::MAX_SESSIONS)
        .map(|n| format!("[{ROOT}\\s{n}]\n\"HostName\"=\"host.example.com\"\n"))
        .collect();
    assert_eq!(
        putty::reg(reg(&many).as_bytes()),
        Err(Error::TooManySessions)
    );
}

#[test]
fn broken_input_does_not_panic() {
    let text = reg(&format!(
        "[{ROOT}\\a%2]\n\"HostName\"=\"h\\\n\"é\"=\"é\"\n\"x\"=dword:zz\n[\n[{ROOT}\\"
    ));
    for end in 0..text.len() {
        let _ = putty::reg(&text.as_bytes()[..end]);
    }
    for end in 0..40 {
        let _ = putty::reg(&utf16(&text)[..end]);
    }
}
