//! A channel to a named subsystem of the server, such as `sftp`.

use std::time::Duration;

use russh::ChannelMsg;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Connection, Error};

impl Connection {
    /// Start a subsystem and wait until the server has agreed to it.
    pub async fn subsystem(
        &self,
        name: &str,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>, Error> {
        let open = async {
            let mut channel = self.handle.channel_open_session().await?;
            channel.request_subsystem(true, name).await?;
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
        tokio::time::timeout(Duration::from_secs(20), open)
            .await
            .map_err(|_| Error::Timeout)?
    }
}
