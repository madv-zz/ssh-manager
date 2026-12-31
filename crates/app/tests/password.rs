//! Logging in with a password, against a small server in this process:
//! OpenSSH cannot check passwords without running as root.

use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::server::{Auth, Config, Handler, Msg, Response, Session as Server, run_stream};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use ssh::keygen::{KeyType, generate, read_stored};
use ssh_manager::cli::Target;
use ssh_manager::prefs::Language;
use ssh_manager::resolve::Environment;
use ssh_manager::session::{Event, Session};
use ssh_manager::storage::StoredPassword;

/// Made for this run, so that no password is written in the source.
/// A new random text every time.
fn secret() -> String {
    format!("{:?}", &vault::new_key_file().expect("random")[..16])
}

#[derive(Clone)]
struct Device {
    password: String,
    /// Offer only keyboard-interactive, as some devices do.
    interactive: bool,
    /// Every password that arrived.
    tried: Arc<Mutex<Vec<String>>>,
}

impl Device {
    fn judge(&self, given: &str) -> Auth {
        self.tried.lock().expect("lock").push(given.to_owned());
        if given == self.password {
            Auth::Accept
        } else {
            Auth::reject()
        }
    }
}

impl Handler for Device {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        if self.interactive {
            return Ok(Auth::UnsupportedMethod);
        }
        Ok(self.judge(password))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some(mut answers) = response else {
            return Ok(Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Password: ".into(), false)].into(),
            });
        };
        let given = answers.next().unwrap_or_default();
        Ok(self.judge(&String::from_utf8_lossy(&given)))
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _: &mut Server,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Server,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, &b"welcome\r\n"[..])?;
        session.close(channel)?;
        Ok(())
    }
}

/// Listen on a free port and serve connections until the test ends.
fn serve(device: Device) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    listener.set_nonblocking(true).expect("nonblocking");
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            let method = if device.interactive {
                MethodKind::KeyboardInteractive
            } else {
                MethodKind::Password
            };
            let made = generate(KeyType::Ed25519, "test").expect("key");
            let mut config = Config::default();
            config.methods = MethodSet::from(&[method][..]);
            config.keys = vec![read_stored(&made.private).expect("key")];
            config.auth_rejection_time = Duration::from_millis(10);
            config.auth_rejection_time_initial = Some(Duration::ZERO);
            let config = Arc::new(config);
            while let Ok((stream, _)) = listener.accept().await {
                if let Ok(running) = run_stream(config.clone(), stream, device.clone()).await {
                    tokio::spawn(running);
                }
            }
        });
    });
    port
}

fn environment(passwords: Vec<StoredPassword>) -> Environment {
    Environment {
        home: std::env::temp_dir().join("no-such-home"),
        local_user: "me".to_owned(),
        agent: None,
        language: Language::English,
        known_hosts: String::new(),
        keys: Vec::new(),
        passwords,
        exceptions: Vec::new(),
        vnc_exceptions: Vec::new(),
        profiles: Vec::new(),
        shown: Default::default(),
        read_ssh_config: true,
    }
}

/// Run one session; answer the questions; return what was asked and shown.
fn run(
    port: u16,
    environment: Environment,
    typed: Option<(String, bool)>,
) -> (Vec<&'static str>, Vec<StoredPassword>, String) {
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port: Some(port),
        user: Some("admin".to_owned()),
        ..Target::default()
    };
    let mut session = Session::start(target, environment, (80, 24), || {});
    let (mut asked, mut remembered, mut shown) = (Vec::new(), Vec::new(), String::new());
    let mut typed = typed;
    while let Some(event) = session.events.blocking_recv() {
        match event {
            Event::HostKey { answer, .. } => {
                let _ = answer.send(true);
            }
            Event::Password { answer, .. } => {
                asked.push("password");
                if let Some(typed) = typed.take() {
                    let _ = answer.send(typed);
                }
            }
            Event::Remember(password) => remembered.push(password),
            Event::Output(bytes) => shown.push_str(&String::from_utf8_lossy(&bytes)),
            Event::Closed(reason) => {
                shown.push_str(&reason);
                break;
            }
            Event::Encrypted(_) => {}
            _ => asked.push("something else"),
        }
    }
    (asked, remembered, shown)
}

fn device(interactive: bool) -> Device {
    Device {
        password: secret(),
        interactive,
        tried: Arc::default(),
    }
}

/// 1H.5: typed once, remembered only after it worked, then used by itself.
#[test]
fn a_password_is_asked_remembered_and_used() {
    for interactive in [false, true] {
        let device = device(interactive);
        let port = serve(device.clone());
        let typed = Some((device.password.clone(), true));
        let (asked, remembered, shown) = run(port, environment(Vec::new()), typed);
        assert_eq!(asked, ["password"], "{interactive}");
        assert!(shown.contains("welcome"), "{shown}");
        assert_eq!(remembered.len(), 1);
        assert_eq!(remembered[0].hosts, "127.0.0.1");
        assert!(!format!("{remembered:?}").contains(&device.password));

        let (asked, again, shown) = run(port, environment(remembered), None);
        assert!(asked.is_empty() && again.is_empty());
        assert!(shown.contains("welcome"), "{shown}");
    }
}

#[test]
fn a_wrong_password_is_not_remembered_and_other_hosts_get_nothing() {
    let device = device(false);
    let port = serve(device.clone());
    let wrong = secret();
    let (_, remembered, shown) = run(port, environment(Vec::new()), Some((wrong, true)));
    assert!(remembered.is_empty());
    assert!(shown.contains("did not accept"), "{shown}");

    // Stored for other hosts, or without any host: never sent.
    device.tried.lock().expect("lock").clear();
    let elsewhere = ["*.example.com", ""].map(|hosts| StoredPassword {
        port: None,
        hosts: hosts.to_owned(),
        user: String::new(),
        password: device.password.clone().into(),
    });
    let (asked, _, _) = run(port, environment(elsewhere.to_vec()), None);
    assert_eq!(asked, ["password"]);
    assert!(device.tried.lock().expect("lock").is_empty());
}
