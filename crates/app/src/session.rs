//! One SSH session, running on its own thread.

use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ssh::keys::agent::AgentIdentity;
use ssh::keys::agent::client::{AgentClient, AgentStream};
use ssh::keys::{self, PrivateKey, PublicKey};
use ssh::known_hosts::{Recorded, Verdict};
use ssh::{Connection, HostCheck};
use tokio::sync::{mpsc, oneshot, watch};

use zeroize::Zeroizing;

use crate::backlog::Backlog;
use crate::cli::Target;
use crate::console_session::{self, Address};
use crate::files::{self, Opener};
use crate::lang::{Texts, fill};
use crate::remote;
use crate::resolve::{self, Environment, Hop, Plan, Problem};
use crate::storage::StoredPassword;
use crate::tunnels::{self, Configured, X11, X11State};
use crate::vnc_address;
use ssh::keygen;

/// What the session tells the window.
pub enum Event {
    /// An unknown host key: trust it this once?
    HostKey {
        host: String,
        fingerprint: String,
        /// The line for `known_hosts`, to remember the key.
        line: String,
        answer: oneshot::Sender<bool>,
    },
    /// A key file is encrypted.
    Passphrase {
        file: String,
        answer: oneshot::Sender<String>,
    },
    /// May this command from the SSH configuration run?
    Command {
        command: String,
        answer: oneshot::Sender<bool>,
    },
    /// The server offers to take a password. Dropping `answer` gives up.
    Password {
        host: String,
        user: String,
        answer: oneshot::Sender<(String, bool)>,
    },
    /// A typed password that worked and was asked to be remembered.
    Remember(StoredPassword),
    Output(Vec<u8>),
    /// What the connection to the destination is encrypted with.
    /// Old algorithms were not used for want of an exception.
    NeedsException {
        host: String,
        algorithms: Vec<String>,
    },
    Encrypted(ssh::Negotiated),
    /// The forwards of the configuration and the state of X11.
    Tunnels(Box<tunnels::Link>),
    /// From a VNC session, for its pane.
    #[cfg(feature = "vnc")]
    Vnc(crate::vnc_session::Message),
    /// The session is over; the text says why.
    Closed(String),
}

/// The window's end of a session.
pub struct Session {
    pub events: mpsc::Receiver<Event>,
    pub input: mpsc::UnboundedSender<Vec<u8>>,
    /// Columns and rows of the terminal.
    pub size: watch::Sender<(u32, u32)>,
    /// Send a Break; only a serial line has it.
    pub breaks: Option<mpsc::UnboundedSender<()>>,
    /// Open a file window; only SSH has it.
    pub files: Option<Opener>,
}

impl Session {
    /// Connect in the background. `wake` is called after every event.
    pub fn start(
        target: Target,
        environment: Environment,
        size: (u32, u32),
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with_x11(target, environment, size, X11::Off, wake)
    }

    /// Like [`Session::start`]; an SSH shell then forwards X11 as `x11` says.
    pub fn start_with_x11(
        target: Target,
        environment: Environment,
        size: (u32, u32),
        x11: X11,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        // Bounded: a flood of output waits for the window instead of piling up.
        let (events_in, events) = mpsc::channel(64);
        let (input, input_out) = mpsc::unbounded_channel();
        let (size, size_out) = watch::channel(size);
        let (breaks, breaks_out) = mpsc::unbounded_channel();
        // A host from a list is SSH only; the plan refuses anything else.
        let other = match target.listed {
            Some(_) => None,
            None => console_session::address(&target.host),
        };
        let breaks = matches!(other, Some(Address::Serial { .. })).then_some(breaks);
        let (files, files_out) = mpsc::unbounded_channel();
        let screen = vnc_address::parse(&target.host);
        let desktop = target.host.starts_with(remote::RDP);
        let files = (other.is_none() && screen.is_none() && !desktop).then_some(files);
        let report = Report {
            events: events_in,
            wake: Arc::new(wake),
        };
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let texts = environment.language.texts();
            let reason = match runtime {
                Ok(runtime) => runtime.block_on(async {
                    let (size, input, report) = (size_out, input_out, report.clone());
                    if let Some(address) = screen {
                        return screen_session(address, target, &environment, report).await;
                    }
                    // The window draws Remote Desktop itself; here only a build
                    // without it arrives.
                    if desktop {
                        return Err(environment.language.texts().desktop_not_built.to_owned());
                    }
                    match other {
                        Some(other) => {
                            console_session::run(
                                other,
                                &environment,
                                size,
                                input,
                                breaks_out,
                                report,
                            )
                            .await
                        }
                        None => {
                            run(target, &environment, size, input, files_out, x11, report).await
                        }
                    }
                }),
                Err(error) => Err(error.to_string()),
            };
            let reason = reason
                .err()
                .unwrap_or_else(|| texts.session_ended.to_owned());
            let _ = report.events.blocking_send(Event::Closed(reason));
            (report.wake)();
        });
        Self {
            events,
            input,
            size,
            breaks,
            files,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Report {
    events: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Report {
    /// For a connection without a tab.
    pub(crate) fn new(events: mpsc::Sender<Event>) -> Self {
        Self {
            events,
            wake: Arc::new(|| {}),
        }
    }

    pub(crate) async fn closed(&self) {
        self.events.closed().await;
    }

    /// Returns false when the window is gone.
    pub(crate) async fn send(&self, event: Event) -> bool {
        let sent = self.events.send(event).await.is_ok();
        (self.wake)();
        sent
    }
}

/// A VNC tab: its own thread does the SSH part and the protocol.
async fn screen_session(
    address: vnc_address::Address,
    target: Target,
    environment: &Environment,
    report: Report,
) -> Result<(), String> {
    #[cfg(feature = "vnc")]
    return crate::vnc_session::run(address, target, environment, report).await;
    #[cfg(not(feature = "vnc"))]
    {
        let _ = (address, target, report);
        Err(environment.language.texts().vnc_not_built.to_owned())
    }
}

async fn run(
    target: Target,
    environment: &Environment,
    mut size: watch::Receiver<(u32, u32)>,
    input: mpsc::UnboundedReceiver<Vec<u8>>,
    files: mpsc::UnboundedReceiver<files::Link>,
    x11: X11,
    report: Report,
) -> Result<(), String> {
    let texts = environment.language.texts();
    // A closed tab gives up also while the server keeps it waiting.
    let (mut chain, forwards) = tokio::select! {
        connected = connect_with_forwards(&target, environment, &report) => connected?,
        () = report.closed() => return Ok(()),
    };
    let Some(connection) = chain.pop() else {
        return Err(texts.nothing_to_connect.to_owned());
    };
    if let Some(negotiated) = connection.negotiated() {
        report.send(Event::Encrypted(negotiated.clone())).await;
    }
    // Shared with the tunnels while they run.
    let connection = Arc::new(connection);
    let (columns, rows) = *size.borrow_and_update();
    let (mut reader, writer, forwarding, x11) = tunnels::shell(&connection, columns, rows, x11)
        .await
        .map_err(|error| explain(&target.host, error, &Refusal::default(), texts))?;
    let said = match x11 {
        X11State::Off => None,
        X11State::On => Some(texts.x11_on),
        X11State::Refused => Some(texts.x11_refused),
        X11State::NoServer => Some(texts.x11_no_server),
    };
    if let Some(said) = said {
        let text = format!("\x1b[33m{said}\x1b[0m\r\n");
        report.send(Event::Output(text.into_bytes())).await;
    }
    let (mut tunnels, link) = tunnels::Service::new(forwards, x11);
    if let Some(link) = link {
        report.send(Event::Tunnels(Box::new(link))).await;
    }

    // Sending runs beside receiving, so that a busy screen does not hold back
    // a key press such as Ctrl+C.
    let mut input = Backlog::new(input);
    let sending = tokio::spawn(async move {
        loop {
            let sent = tokio::select! {
                bytes = input.recv() => match bytes {
                    Some(bytes) => writer.write(&bytes).await,
                    None => break,
                },
                changed = size.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let (columns, rows) = *size.borrow_and_update();
                    writer.resize(columns, rows).await
                }
            };
            if sent.is_err() {
                break;
            }
        }
    });
    let showing = async {
        loop {
            let output = tokio::select! {
                output = reader.read() => output,
                // The window closed this session: hang up, do not wait for output.
                () = report.events.closed() => break,
            };
            let Some(output) = output else { break };
            if !report.send(Event::Output(output)).await {
                break;
            }
        }
    };
    let mut files = files::Service::new(files);
    tokio::select! {
        () = showing => {}
        () = files.serve(&connection, &report.wake) => {}
        () = tunnels.serve(&connection, &*report.wake) => {}
    }
    sending.abort();
    // Running transfers are cancelled while the connection still stands.
    files.finish().await;
    tunnels.finish().await;
    drop(forwarding);
    // Tell each server, the destination first.
    if let Some(connection) = Arc::into_inner(connection) {
        let _ = connection.close().await;
    }
    while let Some(connection) = chain.pop() {
        let _ = connection.close().await;
    }
    Ok(())
}

/// Connect and log in to `target`, through its jump hosts. The destination is
/// last; the earlier connections carry it.
pub(crate) async fn connect_chain(
    target: &Target,
    environment: &Environment,
    report: &Report,
) -> Result<Vec<Connection>, String> {
    let (chain, _) = connect_with_forwards(target, environment, report).await?;
    Ok(chain)
}

/// Connect and log in, and give the forwards the configuration has for the
/// destination. The earlier connections of the chain carry the later ones.
async fn connect_with_forwards(
    target: &Target,
    environment: &Environment,
    report: &Report,
) -> Result<(Vec<Connection>, Vec<Configured>), String> {
    let texts = environment.language.texts();
    let plan = approved_plan(target, environment, report).await?;
    // The earlier connections carry the later ones and have to stay.
    let mut chain: Vec<Connection> = Vec::new();
    for (index, hop) in plan.hops.iter().enumerate() {
        let (check, refusal) = host_check(hop, report, texts);
        let mut security = ssh::Options::from(hop.security.clone());
        security.keepalive = hop.keepalive;
        let opened = match (chain.last(), &plan.proxy_command) {
            (Some(previous), _) => previous.jump(&hop.host, hop.port, security, check).await,
            (None, Some(command)) if index == 0 => {
                Connection::over(proxy(command, texts)?, security, check).await
            }
            (None, _) => Connection::open(&hop.host, hop.port, security, check).await,
        };
        // A short host key is let through by the exception for ssh-rsa.
        if matches!(opened, Err(ssh::Error::ShortHostKey(_))) {
            offer(vec!["ssh-rsa".to_owned()], hop, report).await;
        }
        let connected = match opened {
            Ok(mut connection) => login(&mut connection, hop, report, texts)
                .await
                .map(|()| connection),
            Err(error) => {
                offer_missing(&error, hop, report).await;
                Err(explain(&hop.name, error, &refusal, texts))
            }
        };
        match connected {
            Ok(connection) => chain.push(connection),
            Err(why) => {
                // What was left out only matters when it did not work.
                left_out(&plan.unused, hop, report, texts).await;
                return Err(why);
            }
        }
    }
    Ok((chain, plan.forwards))
}

/// The server only has old algorithms of some kind: offer the exception for the
/// ones we know, though nothing in the configuration names them.
async fn offer_missing(error: &ssh::Error, hop: &Hop, report: &Report) {
    offer(error.old_offered(), hop, report).await;
}

/// Offer an exception that nothing has configured yet.
async fn offer(algorithms: Vec<String>, hop: &Hop, report: &Report) {
    let (name, port) = &hop.known_as;
    let recorded = Recorded::find(&hop.known_hosts, name, *port);
    let algorithms = worth_offering(algorithms, &recorded);
    if !algorithms.is_empty() && hop.needs_exception.is_empty() {
        let offer = Event::NeedsException {
            host: hop.name.clone(),
            algorithms,
        };
        report.send(offer).await;
    }
}

/// A host known by another kind of key than RSA has no reason to need the old
/// RSA signature: whoever answers with only that is likely someone else, and an
/// exception made for them would stay.
fn worth_offering(mut algorithms: Vec<String>, recorded: &Recorded) -> Vec<String> {
    let other = |known: &ssh::keys::Algorithm| !matches!(known, ssh::keys::Algorithm::Rsa { .. });
    if recorded.algorithms().iter().any(other) {
        algorithms.retain(|algorithm| algorithm != "ssh-rsa");
    }
    algorithms
}

/// Say what of the configuration was not used, and offer the exception.
async fn left_out(unused: &[String], hop: &Hop, report: &Report, texts: &Texts) {
    let show = |text: String| {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        Event::Output(format!("\x1b[33m{text}\x1b[0m\r\n").into_bytes())
    };
    if !unused.is_empty() {
        let text = fill(texts.not_used, &[&unused.join(", ")]);
        report.send(show(text)).await;
    }
    if !hop.needs_exception.is_empty() {
        let algorithms = hop.needs_exception.join(", ");
        let text = fill(texts.needs_exception, &[&hop.name, &algorithms]);
        report.send(show(text)).await;
        let offer = Event::NeedsException {
            host: hop.name.clone(),
            algorithms: hop.needs_exception.clone(),
        };
        report.send(offer).await;
    }
}

/// Ask about every command the configuration wants to run, one by one.
async fn approved_plan(
    target: &Target,
    environment: &Environment,
    report: &Report,
) -> Result<Plan, String> {
    let mut approved = HashSet::new();
    let mut refused = HashSet::new();
    let mut asked = HashSet::new();
    loop {
        match resolve::plan_refusing(target, environment, &approved, &refused) {
            Ok(plan) => return Ok(plan),
            Err(Problem::Invalid(why)) => return Err(why),
            Err(Problem::Approval(commands)) => {
                let mut new = false;
                for command in commands {
                    if !asked.insert(command.clone()) {
                        continue;
                    }
                    new = true;
                    let (answer, decision) = oneshot::channel();
                    let question = Event::Command {
                        command: command.clone(),
                        answer,
                    };
                    if report.send(question).await && decision.await == Ok(true) {
                        approved.insert(command);
                    } else {
                        refused.insert(command);
                    }
                }
                // Everything was asked and something was refused. A refused
                // `Match exec` block is left out; a refused proxy ends here.
                if !new {
                    let texts = environment.language.texts();
                    return Err(texts.command_refused.to_owned());
                }
            }
        }
    }
}

/// Long enough for an agent that asks its user first.
const AGENT_TIMEOUT: Duration = Duration::from_secs(60);
/// Far more than a person has; an agent is not trusted to stop by itself.
const MAX_AGENT_KEYS: usize = 256;

type Refusal = Arc<Mutex<Option<&'static str>>>;

fn host_check(hop: &Hop, report: &Report, texts: &'static Texts) -> (HostCheck, Refusal) {
    let (name, port) = &hop.known_as;
    let recorded = Recorded::find(&hop.known_hosts, name, *port);
    let listed = if *port == 22 {
        name.clone()
    } else {
        format!("[{name}]:{port}")
    };
    let prefer = recorded.algorithms();
    let refusal = Refusal::default();
    let (asker, why, host) = (report.clone(), refusal.clone(), hop.name.clone());
    let check = HostCheck::asking(move |presented| {
        let verdict = recorded.judge(&presented);
        let (asker, why, host) = (asker.clone(), why.clone(), host.clone());
        let listed = listed.clone();
        async move {
            let message = match verdict {
                Verdict::Trusted => return true,
                Verdict::Changed => texts.key_changed,
                Verdict::Revoked => texts.key_revoked,
                Verdict::Unknown => {
                    let (answer, decision) = oneshot::channel();
                    let fingerprint = presented.fingerprint(keys::HashAlg::Sha256).to_string();
                    // A key that cannot be written down cannot be remembered.
                    let line = presented
                        .to_openssh()
                        .map(|key| format!("{listed} {key}\n"))
                        .unwrap_or_default();
                    let question = Event::HostKey {
                        host,
                        fingerprint,
                        line,
                        answer,
                    };
                    if asker.send(question).await && decision.await == Ok(true) {
                        return true;
                    }
                    texts.key_not_trusted
                }
            };
            if let Ok(mut why) = why.lock() {
                *why = Some(message);
            }
            false
        }
    })
    .prefer(prefer);
    (check, refusal)
}

fn explain(host: &str, error: ssh::Error, refusal: &Refusal, texts: &Texts) -> String {
    let what = match error {
        ssh::Error::HostKeyRefused => refusal
            .lock()
            .ok()
            .and_then(|why| *why)
            .unwrap_or(texts.key_refused)
            .to_owned(),
        ssh::Error::ShortHostKey(bits) => fill(texts.short_host_key, &[&bits.to_string()]),
        ssh::Error::AuthRefused => texts.auth_refused.to_owned(),
        ssh::Error::WeakKey => texts.weak_key.to_owned(),
        ssh::Error::Timeout => texts.timeout.to_owned(),
        ssh::Error::Protocol(error) => fill(texts.connection_failed, &[&error.to_string()]),
    };
    format!("{host}: {what}")
}

/// The standard input and output of an approved command, as one stream.
fn proxy(
    command: &str,
    texts: &Texts,
) -> Result<tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>, String> {
    let (program, args) = resolve::shell(command);
    let mut command = tokio::process::Command::new(program);
    #[cfg(windows)]
    command.creation_flags(resolve::CREATE_NO_WINDOW);
    let mut child = command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(false)
        .spawn()
        .map_err(|error| fill(texts.proxy_not_started, &[&error.to_string()]))?;
    match (child.stdout.take(), child.stdin.take()) {
        (Some(out), Some(into)) => Ok(tokio::io::join(out, into)),
        _ => Err(texts.proxy_no_pipes.to_owned()),
    }
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn agent(address: &str) -> Option<Agent> {
    let client = AgentClient::connect_uds(address).await.ok()?;
    Some(client.dynamic())
}

#[cfg(windows)]
async fn agent(address: &str) -> Option<Agent> {
    if address == resolve::PAGEANT {
        // None when Pageant is not running.
        let client = AgentClient::connect_pageant().await.ok()?;
        return Some(client.dynamic());
    }
    let client = AgentClient::connect_named_pipe(address).await.ok()?;
    Some(client.dynamic())
}

/// The keys an agent holds. An agent that does not answer is left alone, as
/// the rest of the login does not need it.
async fn identities(agent: &mut Option<Agent>) -> Vec<PublicKey> {
    let Some(client) = agent else {
        return Vec::new();
    };
    let Ok(answer) = tokio::time::timeout(AGENT_TIMEOUT, client.request_identities()).await else {
        // Half an answer may be left in the stream.
        *agent = None;
        return Vec::new();
    };
    answer
        .unwrap_or_default()
        .into_iter()
        .filter_map(|identity| match identity {
            AgentIdentity::PublicKey { key, .. } => Some(key),
            AgentIdentity::Certificate { .. } => None,
        })
        .take(MAX_AGENT_KEYS)
        .collect()
}

/// The public half of a key file, if it can be had without a passphrase.
fn public_of(file: &Path) -> Option<PublicKey> {
    let mut name = file.as_os_str().to_owned();
    name.push(".pub");
    keys::load_public_key(&name)
        .ok()
        .or_else(|| keys::load_public_key(file).ok())
}

/// Try the configured keys first, in their order, then other keys of the
/// agent. Some equipment allows only one attempt.
async fn login(
    connection: &mut Connection,
    hop: &Hop,
    report: &Report,
    texts: &Texts,
) -> Result<(), String> {
    let mut agent = match &hop.agent {
        Some(socket) => agent(socket).await,
        None => None,
    };
    let held = identities(&mut agent).await;

    let mut last = None;
    let mut tried = Vec::new();
    let in_agent = |key: &PublicKey| held.iter().any(|h| h.key_data() == key.key_data());
    for stored in &hop.keys_first {
        let Some(key) = keygen::read_stored(&stored.private) else {
            continue;
        };
        tried.push(key.public_key().clone());
        match connection.login_with_key(&hop.user, key).await {
            Ok(()) => return Ok(()),
            Err(error @ (ssh::Error::AuthRefused | ssh::Error::WeakKey)) => last = Some(error),
            Err(error) => return Err(explain(&hop.name, error, &Refusal::default(), texts)),
        }
    }
    for file in &hop.identity_files {
        let public = public_of(file);
        let attempt = match (&public, &mut agent) {
            (Some(public), Some(agent)) if in_agent(public) => {
                tried.push(public.clone());
                connection
                    .login_with_agent(&hop.user, public.clone(), agent)
                    .await
            }
            _ => {
                if !file.is_file() {
                    continue;
                }
                let key = load_key(file, report, texts).await?;
                tried.push(key.public_key().clone());
                connection.login_with_key(&hop.user, key).await
            }
        };
        match attempt {
            Ok(()) => return Ok(()),
            Err(error @ (ssh::Error::AuthRefused | ssh::Error::WeakKey)) => last = Some(error),
            Err(error) => return Err(explain(&hop.name, error, &Refusal::default(), texts)),
        }
    }
    for stored in &hop.keys_after {
        let Some(key) = keygen::read_stored(&stored.private) else {
            continue;
        };
        tried.push(key.public_key().clone());
        match connection.login_with_key(&hop.user, key).await {
            Ok(()) => return Ok(()),
            Err(error @ (ssh::Error::AuthRefused | ssh::Error::WeakKey)) => last = Some(error),
            Err(error) => return Err(explain(&hop.name, error, &Refusal::default(), texts)),
        }
    }
    if !hop.identities_only
        && let Some(agent) = &mut agent
    {
        for key in &held {
            if tried.iter().any(|t| t.key_data() == key.key_data()) {
                continue;
            }
            match connection
                .login_with_agent(&hop.user, key.clone(), agent)
                .await
            {
                Ok(()) => return Ok(()),
                // A server that does not answer is not asked again.
                Err(error @ ssh::Error::Timeout) => {
                    return Err(explain(&hop.name, error, &Refusal::default(), texts));
                }
                Err(error) => last = Some(error),
            }
        }
    }
    if connection.password_may_work() {
        match login_with_password(connection, hop, report, texts).await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => last = Some(error),
        }
    }
    Err(match last {
        Some(error) => explain(&hop.name, error, &Refusal::default(), texts),
        None => fill(texts.no_key, &[&hop.name]),
    })
}

/// The stored password first, then one that is typed. It only goes into the
/// login of the protocol, never to a terminal. False when there was none.
async fn login_with_password(
    connection: &mut Connection,
    hop: &Hop,
    report: &Report,
    texts: &Texts,
) -> Result<bool, ssh::Error> {
    if let Some(stored) = &hop.password {
        match connection
            .login_with_password(&hop.user, &stored.password)
            .await
        {
            Ok(()) => return Ok(true),
            Err(ssh::Error::AuthRefused) if connection.password_may_work() => {}
            Err(error) => return Err(error),
        }
    }
    if let Some(other) = hop.password_elsewhere {
        let text = fill(
            texts.password_other_port,
            &[&hop.name, &other.to_string(), &hop.port.to_string()],
        );
        let line = format!("\x1b[33m{text}\x1b[0m\r\n");
        report.send(Event::Output(line.into_bytes())).await;
    }
    let (answer, typed) = oneshot::channel();
    let question = Event::Password {
        host: hop.name.clone(),
        user: hop.user.clone(),
        answer,
    };
    if !report.send(question).await {
        return Ok(false);
    }
    let Ok((password, remember)) = typed.await else {
        return Ok(false);
    };
    let password = Zeroizing::new(password);
    connection.login_with_password(&hop.user, &password).await?;
    if remember {
        let stored = StoredPassword {
            hosts: hop.name.clone(),
            user: hop.user.clone(),
            password: password.to_string().into(),
            port: Some(hop.port),
        };
        report.send(Event::Remember(stored)).await;
    }
    Ok(true)
}

async fn load_key(path: &Path, report: &Report, texts: &Texts) -> Result<PrivateKey, String> {
    match keys::load_secret_key(path, None) {
        Ok(key) => Ok(key),
        Err(keys::Error::KeyIsEncrypted) => {
            let (answer, passphrase) = oneshot::channel();
            let file = path.display().to_string();
            report.send(Event::Passphrase { file, answer }).await;
            let passphrase = passphrase
                .await
                .map_err(|_| texts.no_passphrase.to_owned())?;
            let passphrase = zeroize::Zeroizing::new(passphrase);
            let text = std::fs::read_to_string(path)
                .map_err(|e| fill(texts.key_unreadable, &[&e.to_string()]))?;
            if !ssh::affordable(&text) {
                return Err(texts.key_too_costly.to_owned());
            }
            keys::decode_secret_key(&text, Some(&passphrase))
                .map_err(|_| texts.wrong_passphrase.to_owned())
        }
        Err(error) => Err(fill(texts.key_unreadable, &[&error.to_string()])),
    }
}

#[cfg(test)]
mod offer_tests {
    use super::*;

    #[test]
    fn no_rsa_exception_for_a_host_known_by_a_stronger_key() {
        let asked = || vec!["ssh-rsa".to_owned(), "ssh-dss".to_owned()];
        let known = "sw1 ssh-ed25519 \
                     AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        let recorded = Recorded::find(known, "sw1", 22);
        assert_eq!(worth_offering(asked(), &recorded), ["ssh-dss"]);
        let unknown = Recorded::find(known, "sw2", 22);
        assert_eq!(worth_offering(asked(), &unknown), asked());
    }
}
