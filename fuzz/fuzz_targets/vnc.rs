#![no_main]
//! Whatever a VNC server sends: no panic, and the screen stays as large as it
//! says it is.

use std::pin::Pin;
use std::task::{Context, Poll};

use libfuzzer_sys::fuzz_target;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use vnc::{Auth, Options};

/// Gives the input and takes whatever is sent.
struct Server<'a>(&'a [u8]);

impl AsyncRead for Server<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let length = self.0.len().min(buffer.remaining());
        let (part, rest) = self.0.split_at(length);
        buffer.put_slice(part);
        self.0 = rest;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Server<'_> {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fuzz_target!(|input: (bool, &[u8])| {
    let (password, bytes) = input;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let auth = match password {
            // Made from the input, so that no password is written here.
            true => Auth::DesPassword(format!("{}", bytes.len()).into()),
            false => Auth::None,
        };
        let options = Options {
            auth,
            max_pixels: 1 << 16,
            ..Options::default()
        };
        let Ok((mut reader, mut writer)) = vnc::open(Server(bytes), &options).await else {
            return;
        };
        while reader.next().await.is_ok() {
            let screen = reader.screen();
            let pixels = usize::from(screen.width()) * usize::from(screen.height());
            assert!(pixels <= 1 << 16);
            assert_eq!(screen.rgba().len(), pixels * 4);
            writer.request_update(true).await.expect("request");
            writer.pointer(u16::MAX, u16::MAX, 0).await.expect("pointer");
        }
    });
});
