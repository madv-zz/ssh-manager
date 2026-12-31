//! Sessions against a real OpenSSH server (Linux only), set up through an SSH
//! configuration file as a user would.
#![cfg(target_os = "linux")]

#[path = "../../ssh/tests/support/mod.rs"]
mod support;

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ssh_manager::cli::{Listed, Target, destination_of};
use ssh_manager::prefs::Language;
use ssh_manager::resolve::{Environment, excepted, plan};
use ssh_manager::session::{Event, Session};
use ssh_manager::storage::{Exception, StoredKey};
use support::{Server, user};

/// A home directory with this configuration, inside the server's temp dir.
fn home(server: &Server, config: &str) -> Environment {
    let home = server.dir.join("home");
    std::fs::create_dir_all(home.join(".ssh")).expect("home");
    std::fs::write(home.join(".ssh/config"), config).expect("config");
    Environment {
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
    }
}

/// A `Host` block that reaches `server` with its `ed25519` user key.
fn block(name: &str, server: &Server) -> String {
    server.user_key("ed25519", 0);
    format!(
        "Host {name}\n HostName 127.0.0.1\n Port {}\n IdentityFile {}\n",
        server.port,
        server.dir.join("user-ed25519-0").display()
    )
}

fn known(environment: &Environment, servers: &[&Server]) {
    let text: String = servers
        .iter()
        .map(|s| {
            let key = std::fs::read_to_string(s.dir.join("host.pub")).expect("key");
            format!("[127.0.0.1]:{} {key}", s.port)
        })
        .collect();
    std::fs::write(environment.home.join(".ssh/known_hosts"), text).expect("known_hosts");
}

fn start(host: &str, environment: &Environment) -> Session {
    let target = Target {
        host: host.to_owned(),
        ..Target::default()
    };
    Session::start(target, environment.clone(), (70, 20), || {})
}

fn next(session: &mut Session) -> Event {
    let started = Instant::now();
    loop {
        match session.events.try_recv() {
            // Has a test of its own.
            Ok(Event::Encrypted(_)) => continue,
            Ok(event) => return event,
            Err(_) => {}
        }
        assert!(started.elapsed() < Duration::from_secs(15), "no event");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the session offers to make an exception for.
fn offered(session: &mut Session) -> (String, Vec<String>) {
    loop {
        match next(session) {
            Event::NeedsException { host, algorithms } => return (host, algorithms),
            Event::Closed(reason) => panic!("no offer: {reason}"),
            _ => {}
        }
    }
}

fn closing_reason(session: &mut Session) -> String {
    loop {
        match next(session) {
            Event::Closed(reason) => return reason,
            // Checked by `offered`.
            Event::Output(_) | Event::NeedsException { .. } => {}
            _ => panic!("unexpected question"),
        }
    }
}

fn read_until(session: &mut Session, wanted: &str) {
    let mut seen = String::new();
    while !seen.contains(wanted) {
        match next(session) {
            Event::Output(bytes) => seen += &String::from_utf8_lossy(&bytes),
            Event::Closed(reason) => panic!("closed: {reason}"),
            Event::NeedsException { .. } => {}
            _ => panic!("unexpected question"),
        }
    }
}

fn send(session: &Session, line: &str) {
    session
        .input
        .send(format!("{line}\r").into_bytes())
        .expect("input");
}

/// 1A.4 to 1A.6 through the application's own session code.
#[test]
fn asks_once_then_runs_a_shell() {
    let server = Server::start("", ("ed25519", 0));
    let environment = home(&server, &block("box", &server));
    let mut session = start("box", &environment);
    let Event::HostKey {
        host,
        fingerprint,
        answer,
        line,
    } = next(&mut session)
    else {
        panic!("expected the host key question");
    };
    assert_eq!(host, "box");
    let expected = server
        .host_public_key()
        .fingerprint(ssh::keys::HashAlg::Sha256);
    assert_eq!(fingerprint, expected.to_string());
    answer.send(true).expect("answer");
    send(&session, "stty size");
    read_until(&mut session, "20 70");
    session.size.send((71, 21)).expect("size");
    // The resize and the next command travel separately.
    std::thread::sleep(Duration::from_millis(300));
    send(&session, "stty size");
    read_until(&mut session, "21 71");
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");

    // The remembered line is enough: no question the next time.
    let mut remembered = environment.clone();
    remembered.known_hosts = line;
    let mut session = start("box", &remembered);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

#[test]
fn a_changed_or_refused_host_key_ends_the_session() {
    let server = Server::start("", ("ed25519", 0));
    let other = Server::start("", ("ed25519", 0));
    let environment = home(&server, &block("box", &server));

    let wrong = std::fs::read_to_string(other.dir.join("host.pub")).expect("key");
    let text = format!("[127.0.0.1]:{} {wrong}", server.port);
    std::fs::write(environment.home.join(".ssh/known_hosts"), text).expect("write");
    let mut session = start("box", &environment);
    assert!(closing_reason(&mut session).contains("differs"));

    std::fs::remove_file(environment.home.join(".ssh/known_hosts")).expect("remove");
    let mut session = start("box", &environment);
    let Event::HostKey { answer, .. } = next(&mut session) else {
        panic!("expected the host key question");
    };
    answer.send(false).expect("answer");
    assert_eq!(
        closing_reason(&mut session),
        "box: The host key was not trusted."
    );
    assert!(!server.log().contains("userauth-request"));
}

#[test]
fn an_encrypted_key_asks_for_its_passphrase() {
    let server = Server::start("", ("ed25519", 0));
    let environment = home(&server, &block("box", &server));
    let key = server.dir.join("user-ed25519-0");
    let changed = std::process::Command::new("ssh-keygen")
        .args(["-q", "-p", "-P", "", "-N", "test passphrase", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(changed.success());
    known(&environment, &[&server]);

    let mut session = start("box", &environment);
    let Event::Passphrase { answer, .. } = next(&mut session) else {
        panic!("expected the passphrase question");
    };
    answer.send("wrong".to_owned()).expect("answer");
    assert!(closing_reason(&mut session).contains("passphrase"));

    let mut session = start("box", &environment);
    let Event::Passphrase { answer, .. } = next(&mut session) else {
        panic!("expected the passphrase question");
    };
    answer.send("test passphrase".to_owned()).expect("answer");
    send(&session, "echo in");
    read_until(&mut session, "in");
}

/// A throwaway SSH agent holding one key; killed when dropped.
struct Agent(std::process::Child, PathBuf);

impl Agent {
    fn with(server: &Server, key: &str) -> Self {
        let socket = server.dir.join("agent.sock");
        let child = std::process::Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("ssh-agent");
        while !socket.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let added = std::process::Command::new("ssh-add")
            .arg("-q")
            .arg(server.dir.join(key))
            .env("SSH_AUTH_SOCK", &socket)
            .status()
            .expect("ssh-add");
        assert!(added.success());
        Self(child, socket)
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 1C.4: the key only the agent can use is offered first and alone.
#[test]
fn logs_in_with_the_agent_using_the_configured_key_first() {
    // One attempt only, as some equipment does.
    let server = Server::start("MaxAuthTries 1", ("ed25519", 0));
    server.user_key("ecdsa", 256);
    let mut environment = home(&server, &block("box", &server));
    known(&environment, &[&server]);
    let agent = Agent::with(&server, "user-ed25519-0");
    environment.agent = Some(agent.1.display().to_string());
    // Without the private file, only the agent can sign.
    std::fs::remove_file(server.dir.join("user-ed25519-0")).expect("remove");
    let mut session = start("box", &environment);
    send(&session, "echo agent");
    read_until(&mut session, "agent");
}

/// 1C.6
#[test]
fn follows_proxy_jump() {
    let jump = Server::start("", ("ed25519", 0));
    let target = Server::start("", ("ed25519", 0));
    let config = block("hop", &jump) + &block("far", &target) + " ProxyJump hop\n";
    let environment = home(&jump, &config);
    known(&environment, &[&jump, &target]);
    let mut session = start("far", &environment);
    send(&session, "echo through");
    read_until(&mut session, "through");
    assert!(jump.log().contains("direct-tcpip"), "{}", jump.log());
}

/// 1C.7: a proxy command and a `Match exec` run only after a yes.
#[test]
fn commands_from_the_config_are_asked_first() {
    let jump = Server::start("", ("ed25519", 0));
    let target = Server::start("", ("ed25519", 0));
    let marker = jump.dir.join("ran");
    let through = block("hop", &jump);
    let config_text = format!(
        "{through}{} ProxyCommand touch {} && ssh -F {{config}} -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -W %h:%p hop\n",
        block("far", &target),
        marker.display()
    );
    let environment = home(&jump, &config_text);
    let file = environment.home.join(".ssh/config");
    let text = config_text.replace("{config}", &file.display().to_string());
    std::fs::write(&file, text).expect("config");
    known(&environment, &[&jump, &target]);

    let mut session = start("far", &environment);
    let Event::Command { command, answer } = next(&mut session) else {
        panic!("expected the command question");
    };
    assert!(
        command.contains(&format!("-W 127.0.0.1:{}", target.port)),
        "{command}"
    );
    answer.send(false).expect("answer");
    assert!(closing_reason(&mut session).contains("not allowed"));
    assert!(!marker.exists(), "nothing ran");

    let mut session = start("far", &environment);
    let Event::Command { answer, .. } = next(&mut session) else {
        panic!("expected the command question");
    };
    answer.send(true).expect("answer");
    send(&session, "echo proxied");
    read_until(&mut session, "proxied");
    assert!(marker.exists());
}

/// 1D.1: closing a tab hangs up, also when the server is silent.
#[test]
fn dropping_a_session_disconnects() {
    let server = Server::start("", ("ed25519", 0));
    let environment = home(&server, &block("box", &server));
    known(&environment, &[&server]);
    let mut session = start("box", &environment);
    send(&session, "echo up");
    read_until(&mut session, "up");
    drop(session);
    let started = Instant::now();
    // A proper goodbye, not a connection that just went away.
    while !server.log().contains("Received disconnect") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{}",
            server.log()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 1C.8: what is not applied is said, by name, when connecting fails: here the
/// server has nothing the program offers.
#[test]
fn says_which_options_are_not_used() {
    let server = Server::start("KexAlgorithms diffie-hellman-group14-sha1", ("ed25519", 0));
    let environment = home(&server, &(block("box", &server) + " ForwardAgent yes\n"));
    known(&environment, &[&server]);
    let mut session = start("box", &environment);
    read_until(
        &mut session,
        "Not used from your SSH configuration: ForwardAgent",
    );
}

/// 1H.3: a key made in the program logs in, without any key file.
#[test]
fn logs_in_with_a_key_from_the_vault() {
    let server = Server::start("", ("ed25519", 0));
    let made = ssh::keygen::generate(ssh::keygen::KeyType::EcdsaP384, "vault").expect("key");
    let authorised = server.dir.join("authorized_keys");
    let mut lines = std::fs::read_to_string(&authorised).unwrap_or_default();
    lines.push_str(&made.public);
    lines.push('\n');
    std::fs::write(&authorised, lines).expect("authorise");
    let config = format!(
        "Host box\n HostName 127.0.0.1\n Port {}\n IdentityFile /nonexistent\n",
        server.port
    );
    let mut environment = home(&server, &config);
    known(&environment, &[&server]);
    environment.keys = vec![StoredKey {
        name: "vault".to_owned(),
        private: made.private.to_string().into(),
        public: made.public.clone(),
        hosts: "bo*".to_owned(),
    }];
    assert!(!format!("{environment:?}").contains("PRIVATE KEY"));
    let mut session = start("box", &environment);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// 1H.6: old algorithms need an exception that has not ended.
#[test]
fn old_algorithms_need_a_valid_exception() {
    // This server only speaks an old message authentication.
    let server = Server::start("MACs hmac-sha1\nCiphers aes256-ctr", ("ed25519", 0));
    let config = block("box", &server) + " MACs +hmac-sha1\n Tag vrp\n";
    let mut environment = home(&server, &config);
    known(&environment, &[&server]);
    let exception = |hosts: &str, until: &str| Exception {
        hosts: hosts.to_owned(),
        reason: "old switch".to_owned(),
        until: until.to_owned(),
        ..Default::default()
    };
    for refused in [
        vec![],
        vec![exception("box", "2000-01-01")],
        vec![exception("other", "2999-01-01")],
        vec![exception("box", "someday")],
    ] {
        environment.exceptions = refused;
        let mut session = start("box", &environment);
        let (host, algorithms) = offered(&mut session);
        assert_eq!(
            (host.as_str(), algorithms),
            ("box", vec!["hmac-sha1".to_owned()])
        );
        assert!(closing_reason(&mut session).contains("Connection failed"));
    }
    environment.exceptions = vec![exception("tag:vrp", "2999-01-01")];
    let mut session = start("box", &environment);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// A short RSA host key is named as the reason, with its length.
#[test]
fn a_short_host_key_says_why() {
    let server = Server::start("", ("rsa", 1024));
    let config = block("box", &server);
    let mut environment = home(&server, &config);
    known(&environment, &[&server]);
    let mut session = start("box", &environment);
    assert_eq!(offered(&mut session).1, ["ssh-rsa"]);
    assert!(closing_reason(&mut session).contains("RSA host key has 1024 bits"));

    environment.exceptions = vec![Exception {
        hosts: "box".to_owned(),
        reason: "old switch".to_owned(),
        until: "2999-01-01".to_owned(),
        ..Default::default()
    }];
    let mut session = start("box", &environment);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// 3D.2: telnet only with an exception.
#[test]
fn telnet_needs_an_exception() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("address").port();
    let server = std::thread::spawn(move || {
        let (mut client, _) = listener.accept().expect("accept");
        std::io::Write::write_all(&mut client, b"login: ").expect("write");
    });
    let mut environment = telnet_home();
    let destination = format!("telnet://127.0.0.1:{port}");
    let mut session = start(&destination, &environment);
    assert!(closing_reason(&mut session).contains("only works with an exception"));

    environment.exceptions = vec![Exception {
        hosts: "127.0.0.1".to_owned(),
        reason: "console server".to_owned(),
        until: "2999-01-01".to_owned(),
        ..Default::default()
    }];
    let mut session = start(&destination, &environment);
    assert!(session.breaks.is_none());
    read_until(&mut session, "login: ");
    server.join().expect("server");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

fn telnet_home() -> Environment {
    Environment {
        home: std::env::temp_dir().join("no-such-home"),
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
    }
}

/// 3C: a serial port, on a pseudo terminal.
#[cfg(target_os = "linux")]
#[test]
fn a_serial_port_is_a_session() {
    let (mut device, port) = serial2::SerialPort::pair().expect("pair");
    let name = std::fs::read_link(format!(
        "/proc/self/fd/{}",
        std::os::fd::AsRawFd::as_raw_fd(&port)
    ))
    .expect("name");
    device
        .set_read_timeout(std::time::Duration::from_secs(10))
        .expect("timeout");
    let mut session = start(&format!("serial:{}", name.display()), &telnet_home());
    assert!(session.breaks.is_some());
    send(&session, "display version");
    let mut got = vec![0; "display version\r".len()];
    device.read_exact(&mut got).expect("read");
    assert_eq!(got, b"display version\r");
    std::io::Write::write_all(&mut device, b"switch>").expect("write");
    read_until(&mut session, "switch>");
}

/// A jump host named by a shared list, with the host key of every hop checked.
#[test]
fn follows_the_jump_host_of_a_list() {
    let jump = Server::start("", ("ed25519", 0));
    let target = Server::start("", ("ed25519", 0));
    jump.user_key("ed25519", 0);
    target.user_key("ed25519", 0);
    let key = |server: &Server| server.dir.join("user-ed25519-0").display().to_string();
    // The list gives addresses and ports; the keys are the user's own.
    let config = format!(
        "Host 127.0.0.1\n IdentityFile {}\n IdentityFile {}\n",
        key(&jump),
        key(&target)
    );
    let environment = home(&jump, &config);
    let listed = Target {
        host: "127.0.0.1".to_owned(),
        port: Some(target.port),
        listed: Some(Listed {
            jump: Some(format!("127.0.0.1:{}", jump.port)),
            allow_old: Vec::new(),
        }),
        ..Target::default()
    };
    let mut session = Session::start(listed, environment, (70, 20), || {});
    for server in [&jump, &target] {
        let Event::HostKey {
            fingerprint,
            answer,
            ..
        } = next(&mut session)
        else {
            panic!("expected the host key question");
        };
        let expected = server
            .host_public_key()
            .fingerprint(ssh::keys::HashAlg::Sha256);
        assert_eq!(fingerprint, expected.to_string());
        answer.send(true).expect("answer");
    }
    send(&session, "echo listed");
    read_until(&mut session, "listed");
    assert!(jump.log().contains("direct-tcpip"), "{}", jump.log());
}

#[test]
fn says_what_the_connection_is_encrypted_with() {
    let server = Server::start(
        "Ciphers aes256-ctr\nKexAlgorithms ecdh-sha2-nistp384",
        ("ed25519", 0),
    );
    let environment = home(&server, &block("box", &server));
    known(&environment, &[&server]);
    let mut session = start("box", &environment);
    let started = Instant::now();
    let used = loop {
        match session.events.try_recv() {
            Ok(Event::Encrypted(used)) => break used,
            Ok(Event::Closed(reason)) => panic!("closed: {reason}"),
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
        assert!(started.elapsed() < Duration::from_secs(15), "not said");
    };
    assert_eq!(used.cipher, "aes256-ctr");
    assert_eq!(used.key_exchange, "ecdh-sha2-nistp384");
    send(&session, "exit");
}

/// An exception added from the button names the algorithms it is for.
#[test]
fn an_exception_for_one_algorithm_allows_only_that() {
    // An old switch: a short RSA key, and the configuration names an old MAC.
    let server = Server::start("", ("rsa", 1024));
    let config = block("box", &server) + " MACs +hmac-sha1\n";
    let mut environment = home(&server, &config);
    known(&environment, &[&server]);
    let only = |algorithm: &str| Exception {
        hosts: "box".to_owned(),
        reason: "old switch".to_owned(),
        until: "2999-01-01".to_owned(),
        algorithms: vec![algorithm.to_owned()],
    };

    // The one for the host key leaves the MAC asked for.
    environment.exceptions = vec![only("ssh-rsa")];
    let target = destination_of("box").expect("target");
    let planned = plan(&target, &environment, &HashSet::new()).expect("plan");
    assert_eq!(planned.hops[0].security.allow_old, ["ssh-rsa"]);
    assert_eq!(planned.hops[0].needs_exception, ["hmac-sha1"]);
    // And it opens nothing else, such as telnet.
    assert!(!excepted(&environment, "box", ""));

    environment.exceptions = vec![only("hmac-sha1")];
    let mut session = start("box", &environment);
    assert_eq!(offered(&mut session).1, ["ssh-rsa"]);
    assert!(closing_reason(&mut session).contains("RSA host key has 1024 bits"));

    environment.exceptions.push(only("ssh-rsa"));
    let mut session = start("box", &environment);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// Nothing names the old algorithm: the server's answer does, and it is offered.
#[test]
fn an_old_key_exchange_is_offered_as_an_exception() {
    let server = Server::start("KexAlgorithms diffie-hellman-group14-sha1", ("ed25519", 0));
    let mut environment = home(&server, &block("box", &server));
    known(&environment, &[&server]);
    let mut session = start("box", &environment);
    let (_, algorithms) = offered(&mut session);
    assert_eq!(algorithms, ["diffie-hellman-group14-sha1"]);

    environment.exceptions = vec![Exception {
        hosts: "box".to_owned(),
        reason: "old router".to_owned(),
        until: "2999-01-01".to_owned(),
        algorithms,
    }];
    let mut session = start("box", &environment);
    send(&session, "exit");
    assert_eq!(closing_reason(&mut session), "Session ended.");
}

/// A closed tab lets go of a server that never says anything.
#[test]
fn closing_a_tab_gives_up_on_a_silent_server() {
    use std::io::Read;
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = server.local_addr().expect("address").port();
    let dir = std::env::temp_dir().join(format!("silent-server-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".ssh")).expect("home");
    let config = format!("Host silent\n HostName 127.0.0.1\n Port {port}\n");
    std::fs::write(dir.join(".ssh/config"), config).expect("config");
    let environment = Environment {
        home: dir.clone(),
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
    let session = start("silent", &environment);
    let (mut connection, _) = server.accept().expect("accept");
    connection
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let closed = Instant::now();
    drop(session);
    // Its greeting, then the end; long before the connection time limit.
    let mut read = Vec::new();
    connection.read_to_end(&mut read).expect("hung up");
    assert!(closed.elapsed() < Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(dir);
}
