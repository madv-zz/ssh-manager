//! Against a small RDP server built from IronRDP's server side of the login:
//! TLS, NLA with NTLM, a picture, input, the clipboard and a resize. It is not
//! Windows: Kerberos and Windows' own behaviour stay untested.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};
use ironrdp::cliprdr::CliprdrServer;
use ironrdp::cliprdr::backend::CliprdrBackend;
use ironrdp::cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp::connector::sspi::generator::NetworkRequest;
use ironrdp::connector::{ConnectorError, ConnectorErrorExt as _, ConnectorResult};
use ironrdp::core::{decode, encode_vec};
use ironrdp::displaycontrol::pdu::DisplayControlCapabilities;
use ironrdp::displaycontrol::server::DisplayControlServer;
use ironrdp::dvc::DrdynvcServer;
use ironrdp::pdu::Action;
use ironrdp::pdu::bitmap::{BitmapData, BitmapUpdateData, Compression};
use ironrdp::pdu::fast_path::{
    EncryptionFlags, FastPathHeader, FastPathUpdatePdu, Fragmentation, UpdateCode,
};
use ironrdp::pdu::geometry::InclusiveRectangle;
use ironrdp::pdu::input::fast_path::{FastPathInput, FastPathInputEvent};
use ironrdp::pdu::mcs::{McsMessage, SendDataIndication};
use ironrdp::pdu::nego::SecurityProtocol;
use ironrdp::pdu::rdp::capability_sets as caps;
use ironrdp::pdu::rdp::headers::{ServerDeactivateAll, ShareControlHeader, ShareControlPdu};
use ironrdp::pdu::x224::X224;
use ironrdp::svc::server_encode_svc_messages;
use ironrdp_acceptor::{Acceptor, DesktopSize};
use ironrdp_tokio::{FramedWrite as _, TokioFramed};
use rdp::{Error, Event, Fingerprint, Input, Key, Ntlm, Options, Session, connect};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use zeroize::Zeroizing;

const USER: &str = "user";

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let mut out = vec![tag];
    match content.len() {
        n @ 0..0x80 => out.push(n as u8),
        n @ 0x80..0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(content);
    out
}

/// A self-signed P-256 certificate, as a Windows server has one: signed by
/// nobody the client knows.
fn certificate() -> (Vec<u8>, Vec<u8>) {
    let random = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
    let seq = |parts: &[&[u8]]| der(0x30, parts);
    let oid = |bytes: &[u8]| der(0x06, &[bytes]);
    let common = seq(&[&oid(&[0x55, 4, 3]), &der(0x0c, &[b"test server"])]);
    let name = seq(&[&der(0x31, &[&common])]);
    let algorithm = seq(&[&oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2])]);
    let public = seq(&[
        &seq(&[
            &oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1]),
            &oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7]),
        ]),
        &der(0x03, &[&[0], key.public_key().as_ref()]),
    ]);
    let body = seq(&[
        &der(0xa0, &[&der(0x02, &[&[2]])]),
        &der(0x02, &[&[1]]),
        &algorithm,
        &name,
        &seq(&[
            &der(0x17, &[b"200101000000Z"]),
            &der(0x18, &[b"20990101000000Z"]),
        ]),
        &name,
        &public,
    ]);
    let signature = key.sign(&random, &body).unwrap();
    let certificate = seq(&[&body, &algorithm, &der(0x03, &[&[0], signature.as_ref()])]);
    (certificate, pkcs8.as_ref().to_vec())
}

/// Made for each run: none in the repository.
fn password() -> Zeroizing<String> {
    let mut bytes = [0; 16];
    SystemRandom::new().fill(&mut bytes).unwrap();
    Zeroizing::new(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the client sent inside TLS.
#[derive(Default, Clone)]
struct Recorded(Arc<Mutex<Vec<u8>>>);

struct Recording<S>(S, Recorded);

impl<S: AsyncRead + Unpin> AsyncRead for Recording<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.0).poll_read(context, buffer);
        let new = &buffer.filled()[before..];
        self.1.0.lock().unwrap().extend_from_slice(new);
        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Recording<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(context, data)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(context)
    }
}

type Framed = TokioFramed<Recording<TlsStream<TcpStream>>>;

struct NoKdc;

impl ironrdp_tokio::NetworkClient for NoKdc {
    async fn send(&mut self, _: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ConnectorError::general("no domain controller here"))
    }
}

/// What the server saw and what it is to do.
#[derive(Default)]
struct Seen {
    input: Vec<FastPathInputEvent>,
    offered: bool,
    pasted: Option<String>,
}

/// What the server's clipboard wants sent.
#[derive(Debug)]
enum Ask {
    Fetch,
    Give,
    Got(String),
}

// The trait asks for `Send`; this server runs on one thread.
struct Inbox(Arc<Mutex<Vec<Ask>>>);

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Inbox")
    }
}

impl ironrdp::core::AsAny for Inbox {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl CliprdrBackend for Inbox {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if !formats.is_empty() {
            self.0.lock().unwrap().push(Ask::Fetch);
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let _ = request;
        self.0.lock().unwrap().push(Ask::Give);
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let text = response.to_unicode_string().unwrap();
        self.0.lock().unwrap().push(Ask::Got(text));
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

enum Command {
    Paint,
    CopyOnServer,
}

#[derive(Clone)]
struct Server {
    certificate: Vec<u8>,
    key: Vec<u8>,
    password: Zeroizing<String>,
    security: SecurityProtocol,
    size: DesktopSize,
    recorded: Recorded,
    seen: Rc<RefCell<Seen>>,
}

impl Server {
    fn new() -> Self {
        let (certificate, key) = certificate();
        Self {
            certificate,
            key,
            password: password(),
            security: SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX,
            size: DesktopSize {
                width: 640,
                height: 480,
            },
            recorded: Recorded::default(),
            seen: Rc::default(),
        }
    }

    fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&self.certificate)
    }

    /// The options of a client that trusts this server.
    fn options(&self, port: u16) -> Options {
        let mut options = Options::new("127.0.0.1", USER, self.password.clone());
        options.port = port;
        options.pin = Some(self.fingerprint());
        options.ntlm = Ntlm::Allow;
        options.clipboard = true;
        options
    }

    /// Serve one connection in the background.
    async fn start(&self) -> (u16, mpsc::UnboundedSender<Command>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (commands, receiver) = mpsc::unbounded_channel();
        let server = self.clone();
        tokio::task::spawn_local(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            // A client that gives up is what some tests are about.
            let _ = server.serve(tcp, receiver).await;
        });
        (port, commands)
    }

    async fn serve(
        &self,
        tcp: TcpStream,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let clipboard = Arc::new(Mutex::new(Vec::new()));
        let display = DisplayControlServer::new(DisplayControlCapabilities::new(1, 8192, 8192)?);
        let mut acceptor = Acceptor::new(
            self.security,
            self.size,
            capabilities(self.size),
            Some(ironrdp::pdu::rdp::client_info::Credentials {
                username: USER.to_owned(),
                password: self.password.as_str().to_owned(),
                domain: None,
            }),
        );
        acceptor.attach_static_channel(DrdynvcServer::new().with_dynamic_channel(display));
        acceptor.attach_static_channel(CliprdrServer::new(Box::new(Inbox(clipboard.clone()))));

        let framed = TokioFramed::new(tcp);
        let ironrdp_acceptor::BeginResult::ShouldUpgrade(tcp) =
            ironrdp_acceptor::accept_begin(framed, &mut acceptor).await?
        else {
            return Err("no upgrade".into());
        };
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::default_fips_provider()))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(self.certificate.clone())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone())),
                )?;
        let tls = TlsAcceptor::from(Arc::new(config)).accept(tcp).await?;
        let mut framed: Framed = TokioFramed::new(Recording(tls, self.recorded.clone()));
        acceptor.mark_security_upgrade_as_done();
        // The public key of the certificate: the last 65 bytes of its
        // SubjectPublicKeyInfo, an uncompressed P-256 point.
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.key)?;
        ironrdp_acceptor::accept_credssp(
            &mut framed,
            &mut acceptor,
            &mut NoKdc,
            "SERVER".into(),
            key.public_key().as_ref().to_vec(),
            None,
        )
        .await?;
        let (mut framed, mut result) =
            ironrdp_acceptor::accept_finalize(framed, &mut acceptor).await?;
        let mut channels = result.static_channels.take().ok_or("no channels")?;
        let (user, io) = (result.user_channel_id, result.io_channel_id);
        let ids: Vec<u16> = channels
            .iter_by_key_mut()
            .filter_map(|(_, _, id)| id)
            .collect();
        for &id in &ids {
            let replies = channels.get_by_channel_id_mut(id).unwrap().start()?;
            framed
                .write_all(&server_encode_svc_messages(replies, id, user)?)
                .await?;
        }

        loop {
            tokio::select! {
                frame = framed.read_pdu() => {
                    let (action, frame) = frame?;
                    match action {
                        Action::FastPath => {
                            let input: FastPathInput = decode(&frame)?;
                            self.seen.borrow_mut().input.extend(input.input_events().iter().cloned());
                        }
                        Action::X224 => {
                            let X224(McsMessage::SendDataRequest(data)) = decode(&frame)? else {
                                continue;
                            };
                            let id = data.channel_id;
                            if let Some(channel) = channels.get_by_channel_id_mut(id) {
                                let replies = channel.process(&data.user_data)?;
                                if !replies.is_empty() {
                                    framed.write_all(&server_encode_svc_messages(replies, id, user)?).await?;
                                }
                            }
                        }
                    }
                }
                command = commands.recv() => match command {
                    Some(Command::Paint) => framed.write_all(&paint()?).await?,
                    Some(Command::CopyOnServer) => {
                        let messages = channels
                            .get_by_type_mut::<CliprdrServer>()
                            .and_then(|c| c.channel_processor_downcast_mut::<CliprdrServer>())
                            .unwrap()
                            .initiate_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)])?;
                        let id = channels.get_channel_id_by_type::<CliprdrServer>().unwrap();
                        framed.write_all(&server_encode_svc_messages(messages.into(), id, user)?).await?;
                    }
                    None => return Ok(()),
                },
            }

            let asked: Vec<Ask> = std::mem::take(&mut *clipboard.lock().unwrap());
            for ask in asked {
                let id = channels.get_channel_id_by_type::<CliprdrServer>().unwrap();
                let server = channels
                    .get_by_type_mut::<CliprdrServer>()
                    .and_then(|c| c.channel_processor_downcast_mut::<CliprdrServer>())
                    .unwrap();
                let messages = match ask {
                    Ask::Fetch => {
                        self.seen.borrow_mut().offered = true;
                        server.initiate_paste(ClipboardFormatId::CF_UNICODETEXT)?
                    }
                    Ask::Give => server.submit_format_data(
                        FormatDataResponse::new_unicode_string("from the server"),
                    )?,
                    Ask::Got(text) => {
                        self.seen.borrow_mut().pasted = Some(text);
                        continue;
                    }
                };
                framed
                    .write_all(&server_encode_svc_messages(messages.into(), id, user)?)
                    .await?;
            }

            let wanted = channels
                .get_by_type_mut::<DrdynvcServer>()
                .and_then(|c| c.channel_processor_downcast_mut::<DrdynvcServer>())
                .and_then(|dvc| {
                    let id = dvc.get_channel_id_by_type::<DisplayControlServer>()?;
                    let mut display = dvc.dvc_by_id_mut::<DisplayControlServer>(id)?;
                    let layout = display.processor_mut().take_monitor_layouts().pop()?;
                    Some(layout.monitors().first()?.dimensions())
                });
            if let Some((width, height)) = wanted {
                let deactivate = ShareControlHeader {
                    share_control_pdu: ShareControlPdu::ServerDeactivateAll(ServerDeactivateAll),
                    pdu_source: user,
                    share_id: 0,
                };
                let indication = SendDataIndication {
                    initiator_id: user,
                    channel_id: io,
                    user_data: encode_vec(&deactivate)?.into(),
                };
                framed.write_all(&encode_vec(&X224(indication))?).await?;
                acceptor = Acceptor::new_deactivation_reactivation(
                    acceptor,
                    DesktopSize {
                        width: width.try_into()?,
                        height: height.try_into()?,
                    },
                )?;
                framed = ironrdp_acceptor::accept_finalize(framed, &mut acceptor)
                    .await?
                    .0;
            }
        }
    }
}

fn capabilities(size: DesktopSize) -> Vec<caps::CapabilitySet> {
    vec![
        caps::CapabilitySet::General(caps::General {
            extra_flags: caps::GeneralExtraFlags::FASTPATH_OUTPUT_SUPPORTED,
            ..Default::default()
        }),
        caps::CapabilitySet::Bitmap(caps::Bitmap {
            pref_bits_per_pix: 32,
            desktop_width: size.width,
            desktop_height: size.height,
            desktop_resize_flag: true,
            drawing_flags: caps::BitmapDrawingFlags::empty(),
        }),
        caps::CapabilitySet::Input(caps::Input {
            input_flags: caps::InputFlags::SCANCODES
                | caps::InputFlags::MOUSEX
                | caps::InputFlags::UNICODE
                | caps::InputFlags::FASTPATH_INPUT
                | caps::InputFlags::FASTPATH_INPUT_2,
            keyboard_layout: 0,
            keyboard_type: None,
            keyboard_subtype: 0,
            keyboard_function_key: 128,
            keyboard_ime_filename: String::new(),
        }),
        caps::CapabilitySet::VirtualChannel(caps::VirtualChannel {
            flags: caps::VirtualChannelFlags::NO_COMPRESSION,
            chunk_size: None,
        }),
    ]
}

/// A red block of 64 by 64 at (8, 16), uncompressed at 32 bits.
fn paint() -> Result<Vec<u8>, ironrdp::core::EncodeError> {
    let pixels = [0, 0, 255, 0].repeat(64 * 64);
    let update = BitmapUpdateData {
        rectangles: vec![BitmapData {
            rectangle: InclusiveRectangle {
                left: 8,
                top: 16,
                right: 8 + 63,
                bottom: 16 + 63,
            },
            width: 64,
            height: 64,
            bits_per_pixel: 32,
            compression_flags: Compression::empty(),
            compressed_data_header: None,
            bitmap_data: &pixels,
        }],
    };
    let data = encode_vec(&update)?;
    let body = encode_vec(&FastPathUpdatePdu {
        fragmentation: Fragmentation::Single,
        update_code: UpdateCode::Bitmap,
        compression_flags: None,
        compression_type: None,
        data: &data,
    })?;
    let mut frame = encode_vec(&FastPathHeader::new(EncryptionFlags::empty(), body.len()))?;
    frame.extend(body);
    Ok(frame)
}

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
        serve_until(&mut session, || seen.borrow().input.len() >= 3).await;
        assert!(matches!(
            seen.borrow().input[..],
            [
                FastPathInputEvent::KeyboardEvent(_, 0x1e),
                FastPathInputEvent::KeyboardEvent(_, 0x1e),
                FastPathInputEvent::MouseEvent(_),
            ]
        ));

        // To the server. Before the channel is ready it is remembered.
        let text = Zeroizing::new("from the client \u{e9}".to_owned());
        assert!(session.set_clipboard(Some(text.clone())).await.unwrap());
        serve_until(&mut session, || seen.borrow().pasted.is_some()).await;
        assert_eq!(seen.borrow().pasted.as_deref(), Some(text.as_str()));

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
