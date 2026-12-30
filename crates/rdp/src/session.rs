//! Connecting and the running session.

use std::fmt;
use std::time::Duration;

use bytes::BytesMut;
use ironrdp::cliprdr::CliprdrClient;
use ironrdp::connector::credssp::{CredsspAuth, CredsspSequence, KerberosConfig};
use ironrdp::connector::sspi::credssp::ClientState;
use ironrdp::connector::sspi::generator::GeneratorState;
use ironrdp::connector::{
    self, ClientConnector, ConnectionOutcome, ConnectorError, ConnectorErrorKind, Credentials,
};
use ironrdp::core::WriteBuf;
use ironrdp::displaycontrol::client::DisplayControlClient;
use ironrdp::displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp::dvc::DrdynvcClient;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::input::Database;
use ironrdp::pdu::Action;
use ironrdp::pdu::gcc;
use ironrdp::pdu::geometry::InclusiveRectangle;
use ironrdp::pdu::nego::NegoRequestData;
use ironrdp::pdu::rdp::capability_sets::{MajorPlatformType, RailSupportLevel};
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp::svc::SvcProcessorMessages;
use ironrdp_tokio::{FramedWrite as _, TokioFramed};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use zeroize::Zeroizing;

use crate::clipboard::{Backend, Pending};
use crate::kdc::Kdc;
use crate::{Error, Input, MAX_CLIPBOARD, MAX_SIDE, MIN_SIDE, Ntlm, Options, input, tls};

const CONNECT: Duration = Duration::from_secs(60);
const WRITE: Duration = Duration::from_secs(30);
/// Shown to the server instead of the name of this computer or the user.
const CLIENT_NAME: &str = "ssh-manager";

type Framed = TokioFramed<TlsStream<TcpStream>>;

/// Something that happened in the session.
#[derive(PartialEq, Eq)]
pub enum Event {
    /// This part of [`Session::framebuffer`] changed.
    Updated {
        x: u16,
        y: u16,
        width: u16,
        height: u16,
    },
    /// The framebuffer has a new size and is to be shown again in full.
    Resized {
        width: u16,
        height: u16,
    },
    /// The server has text on its clipboard: [`Session::request_clipboard`].
    ClipboardOffered,
    ClipboardText(Zeroizing<String>),
    /// The server ended the session.
    Ended,
}

/// Never the clipboard text.
impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::Updated {
                x,
                y,
                width,
                height,
            } => write!(f, "Updated({x}, {y}, {width}x{height})"),
            Event::Resized { width, height } => write!(f, "Resized({width}x{height})"),
            Event::ClipboardOffered => f.write_str("ClipboardOffered"),
            Event::ClipboardText(_) => f.write_str("ClipboardText(..)"),
            Event::Ended => f.write_str("Ended"),
        }
    }
}

/// One message from the server, not yet processed.
pub struct Frame(Action, BytesMut);

/// A connected session. Dropping it closes the connection.
pub struct Session {
    framed: Framed,
    stage: ActiveStage,
    image: DecodedImage,
    input: Database,
    activation: connector::connection_activation::ConnectionActivationFactory,
    io_channel: u16,
    user_channel: u16,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session")
    }
}

/// Connect and log in. This is the only function that opens a connection (and,
/// for Kerberos, one to the domain controller). It gives up after a minute.
pub async fn connect(options: Options) -> Result<Session, Error> {
    tokio::time::timeout(CONNECT, establish(options))
        .await
        .map_err(|_| Error::Timeout)?
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

fn config(options: &Options) -> connector::Config {
    let (width, height) =
        MonitorLayoutEntry::adjust_display_size(options.width.into(), options.height.into());
    connector::Config {
        desktop_size: connector::DesktopSize {
            width: u16::try_from(width).unwrap_or(MAX_SIDE),
            height: u16::try_from(height).unwrap_or(MAX_SIDE),
        },
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        // Network Level Authentication only.
        enable_tls: false,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: options.username.clone(),
            password: options.password.as_str().to_owned(),
        },
        domain: options.domain.clone(),
        client_build: 0,
        client_name: CLIENT_NAME.to_owned(),
        keyboard_type: gcc::KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: options.keyboard_layout,
        connection_type: gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: None,
        dig_product_id: String::new(),
        client_dir: String::new(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: if cfg!(windows) {
            MajorPlatformType::WINDOWS
        } else {
            MajorPlatformType::UNIX
        },
        hardware_id: None,
        // Without this the user name goes over the wire before TLS.
        request_data: Some(NegoRequestData::cookie(CLIENT_NAME.to_owned())),
        autologon: false,
        #[expect(deprecated)]
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        performance_flags: PerformanceFlags::default(),
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        compression_type: None,
        enable_server_pointer: true,
        pointer_software_rendering: true,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: gcc::RdpVersion::V5_PLUS,
    }
}

async fn establish(options: Options) -> Result<Session, Error> {
    let host = options.host.clone();
    if !valid_name(&host)
        || !valid_name(&options.username)
        || options.domain.as_deref().is_some_and(|d| !valid_name(d))
        || options.password.is_empty()
    {
        return Err(Error::Address);
    }
    let kdc = match &options.kdc {
        Some(kdc) if valid_name(kdc) => Some(
            KerberosConfig::new_with_kdc_url(Some(format!("tcp://{kdc}")), CLIENT_NAME.to_owned())
                .map_err(|_| Error::Address)?,
        ),
        Some(_) => return Err(Error::Address),
        None => None,
    };
    let auth = match options.ntlm {
        Ntlm::Forbid => CredsspAuth::Kerberos(kdc),
        Ntlm::Allow => CredsspAuth::Negotiate(kdc),
    };

    let tcp = TcpStream::connect((host.as_str(), options.port)).await?;
    tcp.set_nodelay(true)?;
    let client_address = tcp.local_addr()?;

    let mut drdynvc = DrdynvcClient::new();
    drdynvc = drdynvc.with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));
    let mut connector =
        ClientConnector::new(config(&options), client_address).with_static_channel(drdynvc);
    if options.clipboard {
        connector = connector.with_static_channel(CliprdrClient::new(Box::new(Backend::default())));
    }

    let mut framed = TokioFramed::new(tcp);
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| failed(&e, options.ntlm))?;
    let (tcp, leftover) = framed.into_inner();
    // Bytes sent ahead of the TLS handshake have no place in the protocol.
    if !leftover.is_empty() {
        return Err(Error::Protocol);
    }
    let (stream, public_key) = tls::upgrade(tcp, &host, options.pin).await?;
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = TokioFramed::new(stream);

    if connector.should_perform_credssp() {
        credssp(
            &mut connector,
            &mut framed,
            host.as_str(),
            public_key.clone(),
            auth,
        )
        .await
        .map_err(|e| failed(&e, options.ntlm))?;
    } else {
        return Err(Error::NlaRequired);
    }

    // Kept for resizing, without the password.
    let mut scrubbed = connector.config.clone();
    scrubbed.credentials = Credentials::UsernamePassword {
        username: options.username.clone(),
        password: String::new(),
    };
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut Kdc,
        host.as_str().into(),
        public_key,
        None,
    )
    .await
    .map_err(|e| failed(&e, options.ntlm))?;
    let ConnectionOutcome::Connected(mut result) = outcome else {
        return Err(Error::Protocol);
    };

    let image = new_image(result.desktop_size)?;
    result.activation_factory = connector::connection_activation::ConnectionActivationFactory::new(
        scrubbed,
        result.io_channel_id,
        result.user_channel_id,
    );
    let stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();

    Ok(Session {
        framed,
        stage,
        image,
        input: Database::new(),
        activation: result.activation_factory,
        io_channel: result.io_channel_id,
        user_channel: result.user_channel_id,
    })
}

/// IronRDP's own driver chooses the security package itself and always allows
/// NTLM, so the exchange is driven here.
async fn credssp(
    connector: &mut ClientConnector,
    framed: &mut Framed,
    host: &str,
    public_key: Vec<u8>,
    auth: CredsspAuth,
) -> Result<(), ConnectorError> {
    use ironrdp_tokio::NetworkClient as _;

    let (mut sequence, mut request) =
        CredsspSequence::init_for_connector(connector, host.into(), public_key, auth)?;
    let mut buf = WriteBuf::new();
    loop {
        let state: ClientState = {
            let mut generator = sequence.process_ts_request(request);
            let mut state = generator.start();
            loop {
                match state {
                    GeneratorState::Suspended(wanted) => {
                        let reply = Kdc.send(&wanted).await?;
                        state = generator.resume(Ok(reply));
                    }
                    GeneratorState::Completed(done) => {
                        break done.map_err(|e| {
                            ConnectorError::new("CredSSP", ConnectorErrorKind::Credssp(e))
                        })?;
                    }
                }
            }
        };
        buf.clear();
        let written = sequence.handle_process_result(state, &mut buf)?;
        if let Some(length) = written.size() {
            framed
                .write_all(&buf[..length])
                .await
                .map_err(|e| connector::custom_err!("write", e))?;
        }
        let Some(hint) = sequence.next_pdu_hint() else {
            break;
        };
        let reply = framed
            .read_by_hint(hint)
            .await
            .map_err(|e| connector::custom_err!("read", e))?;
        match sequence.decode_server_message(&reply)? {
            Some(next) => request = next,
            None => break,
        }
    }
    connector.complete_credssp(sequence)
}

/// What went wrong, without repeating anything the server sent.
fn failed(error: &ConnectorError, ntlm: Ntlm) -> Error {
    match error.kind() {
        ConnectorErrorKind::AccessDenied => Error::Login,
        ConnectorErrorKind::Credssp(_) if ntlm == Ntlm::Forbid => Error::NtlmForbidden,
        ConnectorErrorKind::Credssp(_) => Error::Login,
        ConnectorErrorKind::Negotiation(_) => Error::NlaRequired,
        _ => {
            let mut source = std::error::Error::source(error);
            while let Some(cause) = source {
                if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                    return Error::from(std::io::Error::from(io.kind()));
                }
                source = cause.source();
            }
            Error::Protocol
        }
    }
}

fn new_image(size: connector::DesktopSize) -> Result<DecodedImage, Error> {
    let allowed = 1..=MAX_SIDE;
    if !allowed.contains(&size.width) || !allowed.contains(&size.height) {
        return Err(Error::ScreenSize);
    }
    Ok(DecodedImage::new(
        PixelFormat::RgbA32,
        size.width,
        size.height,
    ))
}

fn updated(area: &InclusiveRectangle) -> Event {
    Event::Updated {
        x: area.left,
        y: area.top,
        width: area.right.saturating_sub(area.left).saturating_add(1),
        height: area.bottom.saturating_sub(area.top).saturating_add(1),
    }
}

impl Session {
    pub fn size(&self) -> (u16, u16) {
        (self.image.width(), self.image.height())
    }

    /// The remote screen: rows from the top, four bytes per pixel in the order
    /// red, green, blue, alpha. The alpha byte has no meaning; draw opaque.
    pub fn framebuffer(&self) -> &[u8] {
        self.image.data()
    }

    /// Wait for the next message. Safe to drop, for use in `select!`; hand the
    /// frame to [`Session::handle`].
    pub async fn receive(&mut self) -> Result<Frame, Error> {
        let (action, frame) = self.framed.read_pdu().await?;
        Ok(Frame(action, frame))
    }

    /// Process one message: update the framebuffer and answer the server. Do
    /// not drop it halfway: a reply may be half written.
    pub async fn handle(&mut self, Frame(action, frame): Frame) -> Result<Vec<Event>, Error> {
        let outputs = self
            .stage
            .process(&mut self.image, action, &frame, None)
            .map_err(|_| Error::Protocol)?;
        let mut events = Vec::new();
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(reply) => self.send(&reply).await?,
                ActiveStageOutput::GraphicsUpdate(area) => events.push(updated(&area)),
                ActiveStageOutput::DeactivateAll => {
                    tokio::time::timeout(WRITE, self.reactivate())
                        .await
                        .map_err(|_| Error::Timeout)??;
                    let (width, height) = self.size();
                    events.push(Event::Resized { width, height });
                }
                ActiveStageOutput::Terminate(_) => events.push(Event::Ended),
                // Another server is not somewhere to take the password.
                ActiveStageOutput::ServerRedirection(_) => return Err(Error::Protocol),
                _ => {}
            }
        }
        self.clipboard(&mut events).await?;
        Ok(events)
    }

    /// Send keyboard and mouse input, in order.
    pub async fn input(&mut self, inputs: &[Input]) -> Result<Vec<Event>, Error> {
        let (width, height) = self.size();
        let events = self
            .input
            .apply(inputs.iter().map(|&i| input::operation(i, width, height)));
        self.send_input(&events).await
    }

    /// Release every held key and button, for when the window loses focus.
    pub async fn release_all(&mut self) -> Result<Vec<Event>, Error> {
        let events = self.input.release_all();
        self.send_input(&events).await
    }

    /// Set the state of the lock keys in the session.
    pub async fn lock_keys(&mut self, scroll: bool, num: bool, caps: bool) -> Result<(), Error> {
        let event = ironrdp::input::synchronize_event(scroll, num, caps, false);
        self.send_input(&[event]).await.map(drop)
    }

    async fn send_input(
        &mut self,
        events: &[ironrdp::pdu::input::fast_path::FastPathInputEvent],
    ) -> Result<Vec<Event>, Error> {
        let outputs = self
            .stage
            .process_fastpath_input(&mut self.image, events)
            .map_err(|_| Error::Protocol)?;
        let mut changed = Vec::new();
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) => self.send(&frame).await?,
                // The pointer moved in the framebuffer.
                ActiveStageOutput::GraphicsUpdate(area) => changed.push(updated(&area)),
                _ => {}
            }
        }
        Ok(changed)
    }

    /// Ask the server for another screen size, adjusted to what RDP allows.
    /// `false` when the server does not (yet) support it; the new size arrives
    /// as [`Event::Resized`].
    pub async fn resize(&mut self, width: u16, height: u16) -> Result<bool, Error> {
        let side = |side: u16| side.clamp(MIN_SIDE, MAX_SIDE);
        let (width, height) =
            MonitorLayoutEntry::adjust_display_size(side(width).into(), side(height).into());
        match self.stage.encode_resize(width, height, None, None) {
            Some(frame) => {
                let frame = frame.map_err(|_| Error::Protocol)?;
                self.send(&frame).await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// The text the server may paste; `None` withdraws it. Returns `false`
    /// without a clipboard or when the text is too long. A call before the
    /// server is ready is remembered and offered then.
    pub async fn set_clipboard(&mut self, text: Option<Zeroizing<String>>) -> Result<bool, Error> {
        if text.as_deref().is_some_and(|t| t.len() > MAX_CLIPBOARD) {
            return Ok(false);
        }
        let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
            return Ok(false);
        };
        let ready = channel.is_ready();
        let Some(backend) = channel.downcast_backend_mut::<Backend>() else {
            return Ok(false);
        };
        backend.text = text;
        if ready {
            let formats = backend.formats();
            let messages = channel
                .initiate_copy(&formats)
                .map_err(|_| Error::Protocol)?;
            self.send_channel(messages).await?;
        }
        Ok(true)
    }

    /// Fetch the server's clipboard text; it arrives as
    /// [`Event::ClipboardText`]. `false` when there is none.
    pub async fn request_clipboard(&mut self) -> Result<bool, Error> {
        let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
            return Ok(false);
        };
        if !channel.is_ready()
            || !channel
                .downcast_backend::<Backend>()
                .is_some_and(|b| b.available)
        {
            return Ok(false);
        }
        let messages = channel
            .initiate_paste(ironrdp::cliprdr::pdu::ClipboardFormatId::CF_UNICODETEXT)
            .map_err(|_| Error::Protocol)?;
        self.send_channel(messages).await?;
        Ok(true)
    }

    /// Tell the server we are leaving, then close.
    pub async fn disconnect(mut self) -> Result<(), Error> {
        let outputs = self
            .stage
            .graceful_shutdown()
            .map_err(|_| Error::Protocol)?;
        for output in outputs {
            if let ActiveStageOutput::ResponseFrame(frame) = output {
                self.send(&frame).await?;
            }
        }
        Ok(())
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.is_empty() {
            return Ok(());
        }
        tokio::time::timeout(WRITE, self.framed.write_all(bytes))
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(())
    }

    async fn send_channel<C>(&mut self, messages: SvcProcessorMessages<C>) -> Result<(), Error>
    where
        C: ironrdp::svc::SvcProcessor + 'static,
    {
        let frame = self
            .stage
            .process_svc_processor_messages(messages)
            .map_err(|_| Error::Protocol)?;
        self.send(&frame).await
    }

    async fn clipboard(&mut self, events: &mut Vec<Event>) -> Result<(), Error> {
        let pending = match self
            .stage
            .get_svc_processor_mut::<CliprdrClient>()
            .and_then(|c| c.downcast_backend_mut::<Backend>())
        {
            Some(backend) => std::mem::take(&mut backend.pending),
            None => return Ok(()),
        };
        for item in pending {
            let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
                break;
            };
            let Some(backend) = channel.downcast_backend::<Backend>() else {
                break;
            };
            let messages = match item {
                Pending::Advertise => {
                    let formats = backend.formats();
                    channel.initiate_copy(&formats)
                }
                Pending::Send(format) => {
                    let data = backend.data(format);
                    channel.submit_format_data(data)
                }
                Pending::Offered => {
                    events.push(Event::ClipboardOffered);
                    continue;
                }
                Pending::Text(text) => {
                    events.push(Event::ClipboardText(plain(&text)));
                    continue;
                }
            }
            .map_err(|_| Error::Protocol)?;
            self.send_channel(messages).await?;
        }
        Ok(())
    }

    /// The server starts over, usually with another screen size.
    async fn reactivate(&mut self) -> Result<(), Error> {
        use connector::connection_activation::ConnectionActivationState;

        let mut sequence = self.activation.create();
        let mut buf = WriteBuf::new();
        loop {
            ironrdp_tokio::single_sequence_step(&mut self.framed, &mut sequence, &mut buf)
                .await
                .map_err(|e| failed(&e, Ntlm::Allow))?;
            if let ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                enable_server_pointer,
                pointer_software_rendering,
                static_channel_chunk_size,
                ..
            } = sequence.connection_activation_state()
            {
                self.image = new_image(desktop_size)?;
                if !self.stage.reactivate(
                    self.io_channel,
                    self.user_channel,
                    share_id,
                    enable_server_pointer,
                    pointer_software_rendering,
                    static_channel_chunk_size,
                ) {
                    return Err(Error::Protocol);
                }
                return Ok(());
            }
        }
    }
}

/// The text of a server without what could act in a terminal it is pasted in.
fn plain(text: &str) -> Zeroizing<String> {
    Zeroizing::new(
        text.chars()
            .filter(|&c| matches!(c, '\r' | '\n' | '\t') || !c.is_control())
            .collect(),
    )
}
