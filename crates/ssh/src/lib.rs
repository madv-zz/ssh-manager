//! SSH connections.

mod algorithms;
pub mod forward;
pub mod keygen;
pub use keygen::affordable;
pub mod known_hosts;
mod options;
mod shell;
mod subsystem;
pub mod x11;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use russh::client::KeyboardInteractiveAuthResponse;
use russh::client::{self, AuthResult, ChannelOpenHandle, Handle, Msg};
use russh::keys::agent::client::AgentClient;
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use russh::{Channel, ChannelMsg, Disconnect, Names};
use russh::{MethodKind, MethodSet};
use tokio::io::{AsyncRead, AsyncWrite};

pub use algorithms::{Policy, Security, is_old, preferred};
pub use options::{KeepAlive, Options};
pub use russh::keys;
pub use shell::{ShellReader, ShellWriter};

/// Smallest RSA key accepted by the strict policy. NIST SP 800-131A allows
/// 2048 bits until the end of 2030; raise this to 3072 before then.
const MIN_RSA_BITS: usize = 2048;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// The most one attempt to log in waits for the server; an agent that asks for
/// a touch has to be answered within it too.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(60);

/// `attempt`, given up on after `limit`.
async fn within<T>(
    limit: Duration,
    attempt: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::time::timeout(limit, attempt)
        .await
        .map_err(|_| Error::Timeout)?
}

#[derive(Debug)]
pub enum Error {
    /// The server's host key was not accepted.
    HostKeyRefused,
    /// The server's RSA host key has only this many bits.
    ShortHostKey(usize),
    /// The server did not accept the user's key or password.
    AuthRefused,
    /// The key is too weak for the strict policy.
    WeakKey,
    Timeout,
    Protocol(russh::Error),
}

impl Error {
    /// The old algorithms the server offers where nothing matched; empty for
    /// every other failure.
    pub fn old_offered(&self) -> Vec<String> {
        let Self::Protocol(russh::Error::NoCommonAlgo { theirs, .. }) = self else {
            return Vec::new();
        };
        theirs.iter().filter(|n| is_old(n)).cloned().collect()
    }
}

impl From<russh::Error> for Error {
    fn from(error: russh::Error) -> Self {
        match error {
            russh::Error::UnknownKey => Self::HostKeyRefused,
            other => Self::Protocol(other),
        }
    }
}

/// What a connection agreed on with the server, by the SSH names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Negotiated {
    /// One name, or "sending / receiving" when the directions differ.
    pub cipher: String,
    pub key_exchange: String,
}

impl From<&Names> for Negotiated {
    fn from(names: &Names) -> Self {
        let (sending, receiving) = (names.client_cipher.as_ref(), names.server_cipher.as_ref());
        Self {
            cipher: if sending == receiving {
                sending.to_owned()
            } else {
                format!("{sending} / {receiving}")
            },
            key_exchange: names.kex.as_ref().to_owned(),
        }
    }
}

type Decision = Pin<Box<dyn Future<Output = bool> + Send>>;

/// Decides whether a server's host key is trusted.
pub struct HostCheck {
    /// Key types to ask the server for first.
    prefer: Vec<Algorithm>,
    decide: Box<dyn FnMut(PublicKey) -> Decision + Send>,
}

impl HostCheck {
    /// Decide at once.
    pub fn new(mut decide: impl FnMut(&PublicKey) -> bool + Send + 'static) -> Self {
        Self::asking(move |key| {
            let answer = decide(&key);
            async move { answer }
        })
    }

    /// Decide later, for example after asking the user. The time this takes
    /// does not count towards the connection timeout.
    pub fn asking<F>(mut decide: impl FnMut(PublicKey) -> F + Send + 'static) -> Self
    where
        F: Future<Output = bool> + Send + 'static,
    {
        Self {
            prefer: Vec::new(),
            decide: Box::new(move |key| Box::pin(decide(key))),
        }
    }

    /// Ask for these key types first, normally the ones already on record.
    #[must_use]
    pub fn prefer(mut self, algorithms: Vec<Algorithm>) -> Self {
        self.prefer = algorithms;
        self
    }
}

pub struct Verifier {
    weak_rsa: bool,
    /// Length of a host key that was refused as too short, otherwise 0.
    short: Arc<AtomicUsize>,
    check: HostCheck,
    /// Set while waiting for the decision.
    deciding: Arc<AtomicBool>,
    /// The remote forwards asked for on this connection.
    remotes: forward::Remotes,
    x11: x11::Forwards,
    /// Set by the first key exchange.
    negotiated: Arc<OnceLock<Negotiated>>,
}

impl client::Handler for Verifier {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Host certificates are not supported yet, so they are refused.
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            return Ok(false);
        };
        if !(self.weak_rsa || strong_enough(key)) {
            self.short.store(rsa_bits(key), Ordering::Release);
            return Ok(false);
        }
        self.deciding.store(true, Ordering::Release);
        let trusted = (self.check.decide)(key.clone()).await;
        self.deciding.store(false, Ordering::Release);
        Ok(trusted)
    }

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // A later exchange on the same connection has the same lists to
        // choose from.
        let _ = self.negotiated.set(names.into());
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        forward::incoming(
            &self.remotes,
            connected_address,
            connected_port,
            channel,
            reply,
        )
        .await;
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        x11::incoming(&self.x11, channel, reply).await;
        Ok(())
    }
}

fn strong_enough(key: &PublicKey) -> bool {
    key.key_data()
        .rsa()
        .is_none_or(|rsa| bits(rsa.n().as_bytes()) >= MIN_RSA_BITS)
}

/// The length of an RSA key, for saying why it is refused.
fn rsa_bits(key: &PublicKey) -> usize {
    key.key_data()
        .rsa()
        .map_or(0, |rsa| bits(rsa.n().as_bytes()))
}

/// Whether two names stand for the same kind of key. RSA keys are one kind,
/// whatever hash signs with them.
fn same_type(a: &Algorithm, b: &Algorithm) -> bool {
    matches!((a, b), (Algorithm::Rsa { .. }, Algorithm::Rsa { .. })) || a == b
}

/// Number of significant bits of a big-endian number.
fn bits(number: &[u8]) -> usize {
    let number: &[u8] = &number[number.iter().take_while(|&&b| b == 0).count()..];
    number
        .first()
        .map_or(0, |first| number.len() * 8 - first.leading_zeros() as usize)
}

/// An authenticated or not yet authenticated connection.
pub struct Connection {
    handle: Handle<Verifier>,
    security: Security,
    /// The ways to log in the server still offers, once it has said.
    offered: Option<MethodSet>,
    login_timeout: Duration,
    negotiated: Arc<OnceLock<Negotiated>>,
    remotes: forward::Remotes,
    x11: x11::Forwards,
}

impl Connection {
    /// Connect over TCP and check the host key. Nothing is authenticated yet.
    pub async fn open(
        host: &str,
        port: u16,
        options: impl Into<Options>,
        check: HostCheck,
    ) -> Result<Self, Error> {
        let stream = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::TcpStream::connect((host, port)),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|error| Error::Protocol(error.into()))?;
        Self::over(stream, options, check).await
    }

    /// Connect to a server that can be reached from this one (a jump host).
    pub async fn jump(
        &self,
        host: &str,
        port: u16,
        options: impl Into<Options>,
        check: HostCheck,
    ) -> Result<Self, Error> {
        let stream = self.direct_stream(host, port).await?;
        Self::over(stream, options, check).await
    }

    /// A stream to `host` and `port` as seen from the server, for a protocol
    /// spoken inside this program. Unlike a local forward nothing listens on
    /// this computer.
    pub async fn direct_stream(
        &self,
        host: &str,
        port: u16,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>, Error> {
        let open = self
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0);
        let channel = tokio::time::timeout(CONNECT_TIMEOUT, open)
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(channel.into_stream())
    }

    /// Speak SSH over an existing stream, such as a proxy command.
    pub async fn over<S>(
        stream: S,
        options: impl Into<Options>,
        check: HostCheck,
    ) -> Result<Self, Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut config = client::Config::default();
        let Options {
            security,
            keepalive,
        } = options.into();
        config.keepalive_interval = keepalive.interval;
        config.keepalive_max = keepalive.count;
        config.preferred = preferred(&security);
        // Stable sort: known key types first, otherwise the order stays.
        let keys = config.preferred.key.to_mut();
        keys.sort_by_key(|offered| !check.prefer.iter().any(|known| same_type(known, offered)));
        let deciding = Arc::new(AtomicBool::new(false));
        let remotes = forward::Remotes::default();
        let x11 = x11::Forwards::default();
        let short = Arc::new(AtomicUsize::new(0));
        let negotiated = Arc::new(OnceLock::new());
        let verifier = Verifier {
            weak_rsa: security.allows_weak_rsa(),
            short: short.clone(),
            check,
            deciding: deciding.clone(),
            remotes: remotes.clone(),
            x11: x11.clone(),
            negotiated: negotiated.clone(),
        };
        let handshake = client::connect_stream(Arc::new(config), stream, verifier);
        tokio::pin!(handshake);
        let handle = loop {
            tokio::select! {
                handle = &mut handshake => break handle.map_err(|error| {
                    match short.load(Ordering::Acquire) {
                        0 => Error::from(error),
                        bits => Error::ShortHostKey(bits),
                    }
                })?,
                () = tokio::time::sleep(CONNECT_TIMEOUT) => {
                    if !deciding.load(Ordering::Acquire) {
                        return Err(Error::Timeout);
                    }
                }
            }
        };
        Ok(Self {
            handle,
            security,
            offered: None,
            login_timeout: LOGIN_TIMEOUT,
            negotiated,
            remotes,
            x11,
        })
    }

    /// The encryption in use.
    pub fn negotiated(&self) -> Option<&Negotiated> {
        self.negotiated.get()
    }

    /// Start an interactive shell in a terminal of the given size.
    pub async fn shell(
        &self,
        columns: u32,
        rows: u32,
    ) -> Result<(ShellReader, ShellWriter), Error> {
        shell::open(&self.handle, columns, rows).await
    }

    /// The signature hash for a key: SHA-2, unless an old server needs less.
    async fn hash_for(&self, algorithm: &Algorithm) -> Result<Option<HashAlg>, Error> {
        Ok(match algorithm {
            Algorithm::Rsa { .. } if self.security.allows_weak_rsa() => {
                // Old servers may only know SHA-1; ask what this one supports.
                self.handle.best_supported_rsa_hash().await?.flatten()
            }
            Algorithm::Rsa { .. } => Some(HashAlg::Sha512),
            _ => None,
        })
    }

    /// Another limit for one attempt to log in.
    pub fn limit_login(&mut self, limit: Duration) {
        self.login_timeout = limit;
    }

    pub async fn login_with_key(&mut self, user: &str, key: PrivateKey) -> Result<(), Error> {
        within(self.login_timeout, self.try_key(user, key)).await
    }

    async fn try_key(&mut self, user: &str, key: PrivateKey) -> Result<(), Error> {
        if !(self.security.allows_weak_rsa() || strong_enough(key.public_key())) {
            return Err(Error::WeakKey);
        }
        let hash = self.hash_for(&key.algorithm()).await?;
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        let result = self.handle.authenticate_publickey(user, key).await?;
        self.note(&result);
        accepted(result)
    }

    /// Log in with a key the SSH agent holds; the private part stays there.
    pub async fn login_with_agent<S>(
        &mut self,
        user: &str,
        key: PublicKey,
        agent: &mut AgentClient<S>,
    ) -> Result<(), Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        within(self.login_timeout, self.try_agent(user, key, agent)).await
    }

    async fn try_agent<S>(
        &mut self,
        user: &str,
        key: PublicKey,
        agent: &mut AgentClient<S>,
    ) -> Result<(), Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        if !(self.security.allows_weak_rsa() || strong_enough(&key)) {
            return Err(Error::WeakKey);
        }
        let hash = self.hash_for(&key.algorithm()).await?;
        let result = self
            .handle
            .authenticate_publickey_with(user, key, hash, agent)
            .await
            // The agent refused to sign, or went away.
            .map_err(|_| Error::AuthRefused)?;
        self.note(&result);
        accepted(result)
    }

    /// Whether a password may still work. Unknown before the first attempt.
    pub fn password_may_work(&self) -> bool {
        self.offered.as_ref().is_none_or(|methods| {
            methods.contains(&MethodKind::Password)
                || methods.contains(&MethodKind::KeyboardInteractive)
        })
    }

    fn note(&mut self, result: &AuthResult) {
        if let AuthResult::Failure {
            remaining_methods, ..
        } = result
        {
            self.offered = Some(remaining_methods.clone());
        }
    }

    fn only_interactive(&self) -> bool {
        self.offered.as_ref().is_some_and(|methods| {
            !methods.contains(&MethodKind::Password)
                && methods.contains(&MethodKind::KeyboardInteractive)
        })
    }

    /// One attempt, by the `password` method or, for servers that only have
    /// that, by answering their one hidden question.
    pub async fn login_with_password(&mut self, user: &str, password: &str) -> Result<(), Error> {
        within(self.login_timeout, self.try_password(user, password)).await
    }

    async fn try_password(&mut self, user: &str, password: &str) -> Result<(), Error> {
        if !self.only_interactive() {
            let result = self.handle.authenticate_password(user, password).await?;
            self.note(&result);
            // The refusal may say the server wants it asked the other way.
            if result.success() || !self.only_interactive() {
                return accepted(result);
            }
        }
        self.answer_prompt(user, password).await
    }

    async fn answer_prompt(&mut self, user: &str, password: &str) -> Result<(), Error> {
        let mut reply = self
            .handle
            .authenticate_keyboard_interactive_start(user, None::<String>)
            .await?;
        let mut answered = false;
        // A server may send questions without any; do not follow for ever.
        for _ in 0..4 {
            let answers = match reply {
                KeyboardInteractiveAuthResponse::Success => return Ok(()),
                KeyboardInteractiveAuthResponse::Failure { .. } => break,
                KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                    match prompts.as_slice() {
                        [] => Vec::new(),
                        // Only a single question whose answer is not shown is
                        // taken to ask for the password, and only once.
                        [prompt] if !prompt.echo && !answered => {
                            answered = true;
                            vec![password.to_owned()]
                        }
                        _ => break,
                    }
                }
            };
            reply = self
                .handle
                .authenticate_keyboard_interactive_respond(answers)
                .await?;
        }
        Err(Error::AuthRefused)
    }

    /// Run one command and give its standard input and output as a stream.
    pub async fn exec_stream(
        &self,
        command: &str,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>, Error> {
        let start = async {
            let mut channel = self.handle.channel_open_session().await?;
            channel.exec(true, command).await?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(channel.into_stream()),
                    Some(ChannelMsg::Failure | ChannelMsg::Close) | None => {
                        return Err(Error::Protocol(russh::Error::RequestDenied));
                    }
                    Some(_) => {}
                }
            }
        };
        tokio::time::timeout(CONNECT_TIMEOUT, start)
            .await
            .map_err(|_| Error::Timeout)?
    }

    /// Run one command and collect its standard output.
    pub async fn run(&self, command: &str) -> Result<Vec<u8>, Error> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        let mut output = Vec::new();
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => output.extend_from_slice(&data),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(output)
    }

    /// Say goodbye and wait until that has been sent, but not for long.
    pub async fn close(self) -> Result<(), Error> {
        self.handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await?;
        // The connection's task ends after the goodbye went out. How it ended
        // does not matter any more.
        let _ = tokio::time::timeout(Duration::from_secs(2), self.handle).await;
        Ok(())
    }
}

fn accepted(result: AuthResult) -> Result<(), Error> {
    match result {
        AuthResult::Success => Ok(()),
        AuthResult::Failure { .. } => Err(Error::AuthRefused),
    }
}

#[cfg(test)]
mod tests {
    use super::bits;

    #[test]
    fn counts_the_significant_bits() {
        assert_eq!(bits(&[]), 0);
        assert_eq!(bits(&[0, 0]), 0);
        assert_eq!(bits(&[0, 0x80, 0]), 16);
        assert_eq!(bits(&[0x01, 0xff]), 9);
    }
}
