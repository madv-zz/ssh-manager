//! A made-up VNC server for the tests.
#![allow(dead_code, reason = "not every test file uses every helper")]

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const NAME: &str = "test desktop";

/// What the client sends after logging in without a password: the pixel
/// format, the encodings and the first request.
pub const SETUP_LENGTH: usize = 20 + 16 + 10;

/// The log-in of a 3.8 server that asks for nothing, then a screen of the
/// given size. Returns what the client set up.
pub async fn welcome<S>(stream: &mut S, width: u16, height: u16) -> Vec<u8>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream.write_all(b"RFB 003.008\n").await.expect("greeting");
    assert_eq!(&take::<12>(stream).await, b"RFB 003.008\n");
    stream.write_all(&[1, 1]).await.expect("security");
    assert_eq!(take::<1>(stream).await, [1]);
    stream.write_all(&[0; 4]).await.expect("result");
    init(stream, width, height).await
}

/// From the client's first byte after logging in up to its first request.
pub async fn init<S>(stream: &mut S, width: u16, height: u16) -> Vec<u8>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    assert_eq!(take::<1>(stream).await, [1], "shared");
    let mut hello = Vec::new();
    hello.extend(width.to_be_bytes());
    hello.extend(height.to_be_bytes());
    hello.extend([0; 16]);
    hello.extend((NAME.len() as u32).to_be_bytes());
    hello.extend(NAME.bytes());
    stream.write_all(&hello).await.expect("init");
    take::<SETUP_LENGTH>(stream).await.to_vec()
}

pub async fn take<const N: usize>(stream: &mut (impl AsyncRead + Unpin)) -> [u8; N] {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes).await.expect("from client");
    bytes
}

/// The header of an update with this many rectangles.
pub fn update(count: u16) -> Vec<u8> {
    let mut message = vec![0, 0];
    message.extend(count.to_be_bytes());
    message
}

pub fn rect(message: &mut Vec<u8>, at: [u16; 4], encoding: i32) {
    for number in at {
        message.extend(number.to_be_bytes());
    }
    message.extend(encoding.to_be_bytes());
}

/// Pixels as the client asked for them: the fourth byte is padding.
pub fn pixels(count: usize, colour: [u8; 3]) -> Vec<u8> {
    std::iter::repeat_n([colour[0], colour[1], colour[2], 0], count)
        .flatten()
        .collect()
}

pub fn clipboard(text: &[u8]) -> Vec<u8> {
    let mut message = vec![3, 0, 0, 0];
    message.extend((text.len() as u32).to_be_bytes());
    message.extend(text);
    message
}
