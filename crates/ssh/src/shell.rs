//! An interactive shell, split in a reading and a writing half.

use russh::client::{Handle, Msg};
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};

use crate::{Error, Verifier};

pub(crate) async fn open(
    handle: &Handle<Verifier>,
    columns: u32,
    rows: u32,
) -> Result<(ShellReader, ShellWriter), Error> {
    start(terminal(handle, columns, rows).await?).await
}

/// A channel with a terminal asked for.
pub(crate) async fn terminal(
    handle: &Handle<Verifier>,
    columns: u32,
    rows: u32,
) -> Result<Channel<Msg>, Error> {
    let channel = handle.channel_open_session().await?;
    channel
        .request_pty(true, "xterm-256color", columns, rows, 0, 0, &[])
        .await?;
    Ok(channel)
}

pub(crate) async fn start(channel: Channel<Msg>) -> Result<(ShellReader, ShellWriter), Error> {
    channel.request_shell(true).await?;
    let (reader, writer) = channel.split();
    Ok((ShellReader(reader), ShellWriter(writer)))
}

pub struct ShellReader(ChannelReadHalf);

impl ShellReader {
    /// The next piece of output, or `None` when the shell has ended.
    pub async fn read(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.0.wait().await? {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    return Some(data.to_vec());
                }
                // The server refused the terminal or the shell.
                ChannelMsg::Failure | ChannelMsg::Close => return None,
                _ => {}
            }
        }
    }
}

pub struct ShellWriter(ChannelWriteHalf<Msg>);

impl ShellWriter {
    pub async fn write(&self, bytes: &[u8]) -> Result<(), Error> {
        Ok(self.0.data_bytes(bytes.to_vec()).await?)
    }

    /// Tell the server the window changed.
    pub async fn resize(&self, columns: u32, rows: u32) -> Result<(), Error> {
        Ok(self.0.window_change(columns, rows, 0, 0).await?)
    }
}
