//! Against a small RDP server built from IronRDP's server side of the login:
//! TLS, NLA with NTLM, a picture, input, the clipboard and a resize. It is not
//! Windows: Kerberos and Windows' own behaviour stay untested.

mod support;

use std::time::Duration;

use ironrdp::pdu::input::fast_path::FastPathInputEvent;
use ironrdp::pdu::nego::SecurityProtocol;
use ironrdp_acceptor::DesktopSize;
use rdp::{Error, Event, Fingerprint, Input, Key, Ntlm, Options, Session, connect};
use zeroize::Zeroizing;

use support::{Command, Server, USER, password};

fn run<F: std::future::Future<Output = ()>>(test: F) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        tokio::time::timeout(Duration::from_secs(60), test)
            .await
            .expect("test took too long")
    });
}

/// Handle messages until an event satisfies `wanted`.
async fn until(session: &mut Session, wanted: impl Fn(&Event) -> bool) -> Event {
    loop {
        let frame = session.receive().await.unwrap();
        if let Some(event) = session
            .handle(frame)
            .await
            .unwrap()
            .into_iter()
            .find(&wanted)
        {
            return event;
        }
    }
}

/// Handle messages until `done`, for what only the server can see.
async fn serve_until(session: &mut Session, done: impl Fn() -> bool) {
    while !done() {
        if let Ok(frame) = tokio::time::timeout(Duration::from_millis(20), session.receive()).await
        {
            session.handle(frame.unwrap()).await.unwrap();
        }
    }
}

fn contains(data: &[u8], part: &[u8]) -> bool {
    data.windows(part.len()).any(|w| w == part)
}

#[test]
fn an_unknown_certificate_is_reported_before_any_credential() {
    run(async {
        let server = Server::new();
        let (port, _commands) = server.start().await;
        let mut options = server.options(port);
        options.pin = None;
        let error = connect(options).await.unwrap_err();
        assert_eq!(error, Error::UnknownCertificate(server.fingerprint()));
        assert!(server.recorded.0.lock().unwrap().is_empty());
    });
}

#[test]
fn a_changed_certificate_is_refused() {
    run(async {
        let server = Server::new();
        let (port, _commands) = server.start().await;
        let mut options = server.options(port);
        options.pin = Some(Server::new().fingerprint());
        let error = connect(options).await.unwrap_err();
        assert_eq!(error, Error::CertificateChanged(server.fingerprint()));
        assert!(server.recorded.0.lock().unwrap().is_empty());
    });
}

#[test]
fn a_server_without_nla_is_refused() {
    run(async {
        let mut server = Server::new();
        server.security = SecurityProtocol::SSL;
        let (port, _commands) = server.start().await;
        let error = connect(server.options(port)).await.unwrap_err();
        assert_eq!(error, Error::NlaRequired);
    });
}

#[test]
fn a_wrong_password_is_refused() {
    run(async {
        let server = Server::new();
        let (port, _commands) = server.start().await;
        let mut options = server.options(port);
        options.password = password();
        assert_eq!(connect(options).await.unwrap_err(), Error::Login);
    });
}

#[test]
fn without_permission_no_ntlm_message_is_sent() {
    run(async {
        for host in ["127.0.0.1", "localhost"] {
            let server = Server::new();
            let (port, _commands) = server.start().await;
            let mut options = server.options(port);
            options.host = host.to_owned();
            options.ntlm = Ntlm::Forbid;
            assert_eq!(connect(options).await.unwrap_err(), Error::NtlmForbidden);
            assert!(!contains(&server.recorded.0.lock().unwrap(), b"NTLMSSP"));
        }
        // The same record does show it when allowed.
        let server = Server::new();
        let (port, _commands) = server.start().await;
        connect(server.options(port)).await.unwrap();
        assert!(contains(&server.recorded.0.lock().unwrap(), b"NTLMSSP"));
    });
}

#[test]
fn an_impossible_screen_size_is_refused() {
    run(async {
        let mut server = Server::new();
        server.size = DesktopSize {
            width: 20_000,
            height: 20_000,
        };
        let (port, _commands) = server.start().await;
        let error = connect(server.options(port)).await.unwrap_err();
        assert_eq!(error, Error::ScreenSize);
    });
}

#[test]
fn picture_input_clipboard_and_resize() {
    run(async {
        let server = Server::new();
        let (port, commands) = server.start().await;
        let mut session = connect(server.options(port)).await.unwrap();
        assert_eq!(session.size(), (640, 480));

        commands.send(Command::Paint).unwrap();
        let area = until(&mut session, |e| matches!(e, Event::Updated { .. })).await;
        assert_eq!(
            area,
            Event::Updated {
                x: 8,
                y: 16,
                width: 64,
                height: 64
            }
        );
        let pixel = |x: usize, y: usize| session.framebuffer()[(y * 640 + x) * 4..][..3].to_vec();
        assert_eq!(pixel(8, 16), [255, 0, 0]);
        assert_eq!(pixel(71, 79), [255, 0, 0]);
        assert_eq!(pixel(7, 16), [0, 0, 0]);

        let a = Key {
            code: 0x1e,
            extended: false,
        };
        session
            .input(&[
                Input::KeyDown(a),
                Input::KeyUp(a),
                Input::MouseMove { x: 100, y: 50 },
            ])
            .await
            .unwrap();
        let seen = server.seen.clone();
        serve_until(&mut session, || seen.lock().unwrap().input.len() >= 3).await;
        assert!(matches!(
            seen.lock().unwrap().input[..],
            [
                FastPathInputEvent::KeyboardEvent(_, 0x1e),
                FastPathInputEvent::KeyboardEvent(_, 0x1e),
                FastPathInputEvent::MouseEvent(_),
            ]
        ));

        // To the server. Before the channel is ready it is remembered.
        let text = Zeroizing::new("from the client \u{e9}".to_owned());
        assert!(session.set_clipboard(Some(text.clone())).await.unwrap());
        serve_until(&mut session, || seen.lock().unwrap().pasted.is_some()).await;
        assert_eq!(seen.lock().unwrap().pasted.as_deref(), Some(text.as_str()));

        // From the server.
        assert!(!session.request_clipboard().await.unwrap());
        commands.send(Command::CopyOnServer).unwrap();
        until(&mut session, |e| *e == Event::ClipboardOffered).await;
        assert!(session.request_clipboard().await.unwrap());
        let got = until(&mut session, |e| matches!(e, Event::ClipboardText(_))).await;
        assert_eq!(
            got,
            Event::ClipboardText(Zeroizing::new("from the server".to_owned()))
        );
        assert_eq!(format!("{got:?}"), "ClipboardText(..)");

        // The display control channel opens a little after the login.
        while !session.resize(801, 600).await.unwrap() {
            serve_until(&mut session, {
                let start = std::time::Instant::now();
                move || start.elapsed() > Duration::from_millis(100)
            })
            .await;
        }
        let resized = until(&mut session, |e| matches!(e, Event::Resized { .. })).await;
        assert_eq!(
            resized,
            Event::Resized {
                width: 800,
                height: 600
            }
        );
        assert_eq!(session.framebuffer().len(), 800 * 600 * 4);

        session.disconnect().await.unwrap();
    });
}

#[test]
fn the_password_does_not_show() {
    let options = Options::new("example.com", USER, password());
    let shown = format!("{options:?}");
    assert!(!shown.contains(options.password.as_str()));
    assert!(!shown.contains(USER));
}

#[test]
fn a_fingerprint_reads_back() {
    let fingerprint = Fingerprint::of(b"certificate");
    assert_eq!(fingerprint.to_string().parse(), Ok(fingerprint));
    assert_eq!("SHA256:zz".parse::<Fingerprint>(), Err(Error::Fingerprint));
}
