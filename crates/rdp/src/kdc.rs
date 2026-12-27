//! Reaching a Kerberos domain controller, over TCP only.

use std::time::Duration;

use ironrdp::connector::sspi::generator::NetworkRequest;
use ironrdp::connector::sspi::network_client::NetworkProtocol;
use ironrdp::connector::{ConnectorError, ConnectorErrorExt as _, ConnectorResult};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// A ticket with many group memberships is tens of kilobytes.
const MAX_REPLY: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Kdc;

impl ironrdp_tokio::NetworkClient for Kdc {
    async fn send(&mut self, request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        let failed = || ConnectorError::general("the domain controller cannot be reached");
        if request.protocol != NetworkProtocol::Tcp {
            return Err(failed());
        }
        let host = request.url.host_str().ok_or_else(failed)?;
        let port = request.url.port().unwrap_or(88);
        tokio::time::timeout(TIMEOUT, exchange(host, port, &request.data))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(failed)
    }
}

/// One message each way, each with its length in front (RFC 4120, 7.2.2).
async fn exchange(host: &str, port: u16, data: &[u8]) -> std::io::Result<Vec<u8>> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let mut tcp = TcpStream::connect((host, port)).await?;
    tcp.write_all(data).await?;
    let length = tcp.read_u32().await?;
    let size = usize::try_from(length).unwrap_or(usize::MAX);
    if size > MAX_REPLY {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut reply = vec![0; 4 + size];
    reply[..4].copy_from_slice(&length.to_be_bytes());
    tcp.read_exact(&mut reply[4..]).await?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server(reply: Vec<u8>) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut request = [0; 7];
            tcp.read_exact(&mut request).await.unwrap();
            tcp.write_all(&reply).await.unwrap();
        });
        port
    }

    fn run<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn reads_one_framed_reply() {
        run(async {
            let port = server(vec![0, 0, 0, 2, 7, 8, 9]).await;
            let reply = exchange("127.0.0.1", port, &[0, 0, 0, 3, 1, 2, 3]).await;
            assert_eq!(reply.unwrap(), [0, 0, 0, 2, 7, 8]);
        });
    }

    #[test]
    fn refuses_a_huge_reply_before_reading_it() {
        run(async {
            let port = server(vec![0xff, 0xff, 0xff, 0xff]).await;
            let reply = exchange("127.0.0.1", port, &[0, 0, 0, 3, 1, 2, 3]).await;
            assert_eq!(reply.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        });
    }
}
