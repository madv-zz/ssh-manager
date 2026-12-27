//! SSH connections.

mod algorithms;

use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, Handle};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use russh::{ChannelMsg, Disconnect};
use tokio::io::{AsyncRead, AsyncWrite};

pub use algorithms::{Policy, preferred};
pub use russh::keys;

/// Smallest RSA key accepted by the strict policy.
const MIN_RSA_BITS: usize = 3072;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub enum Error {
    /// The server's host key was not accepted.
    HostKeyRefused,
    /// The server did not accept the user's key or password.
    AuthRefused,
    /// The key is too weak for the strict policy.
    WeakKey,
    Timeout,
    Protocol(russh::Error),
}

impl From<russh::Error> for Error {
    fn from(error: russh::Error) -> Self {
        match error {
            russh::Error::UnknownKey => Self::HostKeyRefused,
            other => Self::Protocol(other),
        }
    }
}

/// Decides whether a server's host key is trusted.
pub type HostKeyCheck = Box<dyn Fn(&PublicKey) -> bool + Send>;

pub struct Verifier {
    policy: Policy,
    trusted: HostKeyCheck,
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
        Ok(strong_enough(self.policy, key) && (self.trusted)(key))
    }
}

fn strong_enough(policy: Policy, key: &PublicKey) -> bool {
    match (policy, key.key_data().rsa()) {
        (Policy::Strict, Some(rsa)) => bits(rsa.n().as_bytes()) >= MIN_RSA_BITS,
        _ => true,
    }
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
    policy: Policy,
}

impl Connection {
    /// Connect over TCP and check the host key. Nothing is authenticated yet.
    pub async fn open(
        host: &str,
        port: u16,
        policy: Policy,
        trusted: HostKeyCheck,
    ) -> Result<Self, Error> {
        let stream = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::TcpStream::connect((host, port)),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|error| Error::Protocol(error.into()))?;
        Self::over(stream, policy, trusted).await
    }

    /// Connect to a server that can be reached from this one (a jump host).
    pub async fn jump(
        &self,
        host: &str,
        port: u16,
        policy: Policy,
        trusted: HostKeyCheck,
    ) -> Result<Self, Error> {
        let channel = self
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await?;
        Self::over(channel.into_stream(), policy, trusted).await
    }

    async fn over<S>(stream: S, policy: Policy, trusted: HostKeyCheck) -> Result<Self, Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut config = client::Config::default();
        config.preferred = preferred(policy);
        let verifier = Verifier { policy, trusted };
        let handle = tokio::time::timeout(
            CONNECT_TIMEOUT,
            client::connect_stream(Arc::new(config), stream, verifier),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        Ok(Self { handle, policy })
    }

    pub async fn login_with_key(&mut self, user: &str, key: PrivateKey) -> Result<(), Error> {
        if !strong_enough(self.policy, key.public_key()) {
            return Err(Error::WeakKey);
        }
        let hash = match (self.policy, key.algorithm()) {
            (Policy::Strict, Algorithm::Rsa { .. }) => Some(HashAlg::Sha512),
            // Old servers may only know SHA-1; ask what this one supports.
            (Policy::Legacy, Algorithm::Rsa { .. }) => {
                self.handle.best_supported_rsa_hash().await?.flatten()
            }
            _ => None,
        };
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        accepted(self.handle.authenticate_publickey(user, key).await?)
    }

    pub async fn login_with_password(&mut self, user: &str, password: &str) -> Result<(), Error> {
        accepted(self.handle.authenticate_password(user, password).await?)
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

    pub async fn close(self) -> Result<(), Error> {
        self.handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await?;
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
