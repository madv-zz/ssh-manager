//! A SOCKS5 proxy (RFC 1928) whose connections are made by the server.
//!
//! Only what SSH can carry is offered: `CONNECT`, without authentication, so
//! it belongs on the loopback interface. Names are resolved by the server.
//! Everything a client sends is read with a fixed upper bound and a deadline.

use std::fmt::Write as _;
use std::io::{Error, ErrorKind, Result};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{Failure, Listen, Tunnel, listener, open, pipe};
use crate::Connection;

/// How long a client has to say where it wants to go.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const VERSION: u8 = 5;
const NO_AUTHENTICATION: u8 = 0;
const NO_ACCEPTABLE_METHOD: u8 = 0xff;
const CONNECT: u8 = 1;

const SUCCEEDED: u8 = 0;
const FAILED: u8 = 1;
const COMMAND_NOT_SUPPORTED: u8 = 7;
const ADDRESS_NOT_SUPPORTED: u8 = 8;

/// Run a SOCKS5 proxy on `listen`.
pub async fn socks(
    connection: Arc<Connection>,
    listen: impl Into<Listen>,
) -> std::result::Result<Tunnel, crate::Error> {
    let watched = connection.clone();
    listener(listen.into(), watched, move |mut stream, peer| {
        let connection = connection.clone();
        async move {
            let asked = tokio::time::timeout(HANDSHAKE_TIMEOUT, request(&mut stream)).await;
            let Ok(Ok((host, port))) = asked else {
                return Some(Failure::BadRequest);
            };
            match open(&connection, &host, port, peer).await {
                Ok(channel) => {
                    if reply(&mut stream, SUCCEEDED).await.is_ok() {
                        pipe(stream, channel).await;
                    }
                    None
                }
                Err(error) => {
                    let _ = reply(&mut stream, FAILED).await;
                    Some(Failure::from(&error))
                }
            }
        }
    })
    .await
}

/// Read the greeting and the request, and return where the client wants to go.
/// Reads exactly that and nothing after it. Refusals are answered here.
async fn request<S>(stream: &mut S) -> Result<(String, u16)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if stream.read_u8().await? != VERSION {
        return Err(refused());
    }
    let mut methods = [0; 255];
    let count = usize::from(stream.read_u8().await?);
    stream.read_exact(&mut methods[..count]).await?;
    if !methods[..count].contains(&NO_AUTHENTICATION) {
        stream.write_all(&[VERSION, NO_ACCEPTABLE_METHOD]).await?;
        return Err(refused());
    }
    stream.write_all(&[VERSION, NO_AUTHENTICATION]).await?;

    let mut head = [0; 4];
    stream.read_exact(&mut head).await?;
    let [version, command, reserved, kind] = head;
    if version != VERSION || reserved != 0 {
        return Err(refused());
    }
    if command != CONNECT {
        reply(stream, COMMAND_NOT_SUPPORTED).await?;
        return Err(refused());
    }
    let host = match kind {
        1 => {
            let mut octets = [0; 4];
            stream.read_exact(&mut octets).await?;
            Ipv4Addr::from(octets).to_string()
        }
        3 => {
            let mut name = [0; 255];
            let length = usize::from(stream.read_u8().await?);
            stream.read_exact(&mut name[..length]).await?;
            host_name(&name[..length])?
        }
        4 => {
            let mut octets = [0; 16];
            stream.read_exact(&mut octets).await?;
            Ipv6Addr::from(octets).to_string()
        }
        _ => {
            reply(stream, ADDRESS_NOT_SUPPORTED).await?;
            return Err(refused());
        }
    };
    let port = stream.read_u16().await?;
    if port == 0 {
        reply(stream, FAILED).await?;
        return Err(refused());
    }
    Ok((host, port))
}

/// A name the server can be asked to look up: letters, digits and the few
/// signs that occur in names and addresses. Nothing that could end up as a
/// control character in a log on the server.
fn host_name(bytes: &[u8]) -> Result<String> {
    let allowed = |&b: &u8| b.is_ascii_alphanumeric() || b"-._:%".contains(&b);
    if bytes.is_empty() || !bytes.iter().all(allowed) {
        return Err(refused());
    }
    let mut name = String::with_capacity(bytes.len());
    for &byte in bytes {
        let _ = name.write_char(char::from(byte));
    }
    Ok(name)
}

/// The answer to a request. The address the server connected from is not known
/// over SSH, so it is given as all zeros.
async fn reply<S: AsyncWrite + Unpin>(stream: &mut S, code: u8) -> Result<()> {
    stream
        .write_all(&[VERSION, code, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
}

fn refused() -> Error {
    Error::from(ErrorKind::InvalidData)
}

#[cfg(test)]
mod tests {
    use super::request;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Run the parser on `input` followed by the end of the stream. Returns
    /// what it made of it, what it answered and what it left unread.
    fn parse(input: &[u8]) -> (Option<(String, u16)>, Vec<u8>, Vec<u8>) {
        let run = async {
            let (mut client, mut server) = tokio::io::duplex(1024);
            client.write_all(input).await.expect("write");
            client.shutdown().await.expect("shutdown");
            let out = request(&mut server).await.ok();
            let mut left = Vec::new();
            server.read_to_end(&mut left).await.expect("rest");
            drop(server);
            let mut answered = Vec::new();
            client.read_to_end(&mut answered).await.expect("answer");
            (out, answered, left)
        };
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(run)
    }

    fn to(kind: u8, address: &[u8]) -> Vec<u8> {
        [&[5, 1, 0, 5, 1, 0, kind], address].concat()
    }

    fn goes_to(input: &[u8]) -> Option<(String, u16)> {
        parse(input).0
    }

    #[test]
    fn reads_the_three_kinds_of_address() {
        let v4 = goes_to(&to(1, &[192, 0, 2, 7, 0, 22]));
        assert_eq!(v4, Some(("192.0.2.7".into(), 22)));
        let name = goes_to(&to(3, b"\x0bexample.com\x01\xbb"));
        assert_eq!(name, Some(("example.com".into(), 443)));
        let mut address = [0; 18];
        address[15] = 1;
        address[17] = 80;
        assert_eq!(goes_to(&to(4, &address)), Some(("::1".into(), 80)));
    }

    #[test]
    fn leaves_what_follows_the_request_unread() {
        let (out, answered, left) = parse(&to(1, b"\x7f\0\0\x01\0\x50early"));
        assert!(out.is_some());
        assert_eq!(answered, [5, 0]);
        assert_eq!(left, b"early");
    }

    #[test]
    fn refuses_what_it_does_not_offer() {
        // Each case: input, and the answer the client gets.
        let after = |code| vec![5, 0, 5, code, 0, 1, 0, 0, 0, 0, 0, 0];
        let cases: &[(&[u8], Vec<u8>)] = &[
            // SOCKS4 and other protocols get no answer at all.
            (&[4, 1, 0, 80, 192, 0, 2, 1, 0], Vec::new()),
            (b"GET / HTTP/1.1\r\n", Vec::new()),
            // Only a password method, or none at all.
            (&[5, 1, 2], vec![5, 0xff]),
            (&[5, 0], vec![5, 0xff]),
            // Bind and UDP associate.
            (&[5, 1, 0, 5, 2, 0, 1], after(7)),
            (&[5, 1, 0, 5, 3, 0, 1], after(7)),
            // An unknown kind of address, a wrong reserved byte.
            (&[5, 1, 0, 5, 1, 0, 2], after(8)),
            (&[5, 1, 0, 5, 1, 1, 1], vec![5, 0]),
        ];
        for (input, answer) in cases {
            let (out, answered, _) = parse(input);
            assert_eq!(out, None, "{input:?}");
            assert_eq!(&answered, answer, "{input:?}");
        }
    }

    #[test]
    fn refuses_bad_names_and_ports() {
        for name in [&b""[..], b"a b", b"a\0b", b"a\nb", b"\xc3\xa9", b"a/b"] {
            let mut address = vec![u8::try_from(name.len()).expect("short")];
            address.extend_from_slice(name);
            address.extend_from_slice(&[0, 80]);
            assert_eq!(goes_to(&to(3, &address)), None, "{name:?}");
        }
        assert_eq!(goes_to(&to(1, &[192, 0, 2, 1, 0, 0])), None);
    }

    #[test]
    fn refuses_anything_cut_short() {
        let whole = to(3, b"\x0bexample.com\x01\xbb");
        for length in 0..whole.len() {
            assert_eq!(goes_to(&whole[..length]), None, "{length}");
        }
        assert!(goes_to(&whole).is_some());
    }
}
