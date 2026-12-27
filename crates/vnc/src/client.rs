//! The protocol: handshake, messages of the server and input of the user.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use des::Des;
use des::cipher::{Block, BlockCipherEncrypt, KeyInit};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use zeroize::Zeroizing;

use crate::{Auth, Error, Framebuffer, MAX_CLIPBOARD, MAX_PIXELS, Options, Rect};

const SECURITY_NONE: u8 = 1;
const SECURITY_VNC: u8 = 2;

const RAW: i32 = 0;
const COPY_RECT: i32 = 1;
const DESKTOP_SIZE: i32 = -223;

/// 32 bits per pixel, 24 of them colour, little endian, true colour with red,
/// green and blue in that order: what arrives is RGBA but for the last byte.
const PIXEL_FORMAT: [u8; 16] = [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0];

const MAX_NAME: usize = 4096;
const MAX_REASON: usize = 1024;
/// A clipboard between [`MAX_CLIPBOARD`] and this is read past; above it the
/// connection ends.
const MAX_SKIPPED: usize = 16 << 20;
/// All rectangles of one update together, so that an update ends.
const MAX_UPDATE_PIXELS: usize = 4 * MAX_PIXELS;

/// What the server sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The framebuffer changed in these places. When `resized`, its size is
    /// another one now: ask for a whole screen, not for changes only.
    Updated {
        rects: Vec<Rect>,
        resized: bool,
    },
    /// Text put on the clipboard of the server. It comes from the other side:
    /// control characters other than tab and newline are removed.
    Clipboard(String),
    /// The server's clipboard is longer than [`MAX_CLIPBOARD`]; it was dropped.
    ClipboardTooLarge,
    Bell,
}

/// The screen size, shared so that the writer asks for what the reader has.
type Size = Arc<AtomicU32>;

fn pack(width: u16, height: u16) -> u32 {
    u32::from(width) << 16 | u32::from(height)
}

fn unpack(size: u32) -> (u16, u16) {
    ((size >> 16) as u16, size as u16)
}

/// Reads that do not wait forever.
struct Timed<R> {
    inner: R,
    timeout: Duration,
}

impl<R: AsyncRead + Unpin> Timed<R> {
    /// Fill `buffer`. The time limit is on each part that arrives, so a large
    /// screen over a slow line is not cut off.
    async fn fill(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
        let mut filled = 0;
        while filled < buffer.len() {
            let read = tokio::time::timeout(self.timeout, self.inner.read(&mut buffer[filled..]))
                .await
                .map_err(|_| Error::Timeout)??;
            if read == 0 {
                return Err(Error::Io(std::io::ErrorKind::UnexpectedEof));
            }
            filled += read;
        }
        Ok(())
    }

    async fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut buffer = [0; N];
        self.fill(&mut buffer).await?;
        Ok(buffer)
    }

    async fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.array::<1>().await?[0])
    }

    async fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(self.array().await?))
    }

    async fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(self.array().await?))
    }

    async fn skip(&mut self, mut length: usize) -> Result<(), Error> {
        let mut buffer = [0; 4096];
        while length > 0 {
            let part = length.min(buffer.len());
            self.fill(&mut buffer[..part]).await?;
            length -= part;
        }
        Ok(())
    }

    /// A reason for refusing: cut short and cleared of control characters.
    async fn reason(&mut self) -> Result<String, Error> {
        let length = (self.u32().await? as usize).min(MAX_REASON);
        let mut bytes = vec![0; length];
        self.fill(&mut bytes).await?;
        Ok(String::from_utf8_lossy(&bytes)
            .chars()
            .filter(|c| !c.is_control())
            .collect())
    }
}

/// Receives what the server sends.
pub struct Reader<S> {
    stream: Timed<ReadHalf<S>>,
    screen: Framebuffer,
    size: Size,
    name: String,
    max_pixels: usize,
    /// Set while inside a message. Still set means that the message was broken
    /// off, and the stream cannot be read further.
    lost: bool,
}

/// Sends input and requests.
pub struct Writer<S> {
    stream: WriteHalf<S>,
    size: Size,
    timeout: Duration,
    lost: bool,
}

/// Log in over `stream` and ask for the first screen.
pub async fn open<S>(stream: S, options: &Options) -> Result<(Reader<S>, Writer<S>), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    tokio::time::timeout(options.timeout, handshake(stream, options))
        .await
        .map_err(|_| Error::Timeout)?
}

async fn handshake<S>(stream: S, options: &Options) -> Result<(Reader<S>, Writer<S>), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (read, mut write) = tokio::io::split(stream);
    let mut read = Timed {
        inner: read,
        timeout: options.timeout,
    };

    let minor = version(&read.array().await?)?;
    send(&mut write, format!("RFB 003.00{minor}\n").as_bytes()).await?;
    let security = security(&mut read, &mut write, minor, &options.auth).await?;
    if security == SECURITY_VNC {
        let Auth::DesPassword(password) = &options.auth else {
            return Err(Error::PasswordNotAllowed);
        };
        let challenge = read.array().await?;
        send(&mut write, answer(password, &challenge).as_slice()).await?;
    }
    // Before 3.8 a server that asks nothing also says nothing about it.
    if (security == SECURITY_VNC || minor == 8) && read.u32().await? != 0 {
        let why = if minor == 8 {
            read.reason().await?
        } else {
            "login failed".to_owned()
        };
        return Err(Error::Refused(why));
    }

    send(&mut write, &[u8::from(options.shared)]).await?;
    let width = read.u16().await?;
    let height = read.u16().await?;
    read.skip(16).await?; // the server's own pixel format, replaced below
    let length = read.u32().await? as usize;
    if length > MAX_NAME {
        return Err(Error::TooLarge);
    }
    let mut name = vec![0; length];
    read.fill(&mut name).await?;
    let name = String::from_utf8_lossy(&name)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let screen = Framebuffer::new(width, height, options.max_pixels)?;

    let mut setup = vec![0, 0, 0, 0];
    setup.extend_from_slice(&PIXEL_FORMAT);
    setup.extend_from_slice(&[2, 0, 0, 3]);
    for encoding in [COPY_RECT, RAW, DESKTOP_SIZE] {
        setup.extend_from_slice(&encoding.to_be_bytes());
    }
    send(&mut write, &setup).await?;

    let size = Size::new(AtomicU32::new(pack(width, height)));
    let mut writer = Writer {
        stream: write,
        size: size.clone(),
        timeout: options.timeout,
        lost: false,
    };
    writer.request_update(false).await?;
    let reader = Reader {
        stream: read,
        screen,
        size,
        name,
        max_pixels: options.max_pixels,
        lost: false,
    };
    Ok((reader, writer))
}

async fn send<W: AsyncWrite + Unpin>(stream: &mut W, bytes: &[u8]) -> Result<(), Error> {
    stream.write_all(bytes).await?;
    stream.flush().await?;
    Ok(())
}

/// The protocol version to speak, as its last digit.
fn version(greeting: &[u8; 12]) -> Result<u8, Error> {
    let wrong = Error::Protocol("no RFB greeting");
    if &greeting[..4] != b"RFB " || greeting[7] != b'.' || greeting[11] != b'\n' {
        return Err(wrong);
    }
    let number = |digits: &[u8]| {
        digits.iter().try_fold(0u32, |value, digit| {
            digit
                .is_ascii_digit()
                .then(|| value * 10 + u32::from(digit - b'0'))
        })
    };
    let (Some(major), Some(minor)) = (number(&greeting[4..7]), number(&greeting[8..11])) else {
        return Err(wrong);
    };
    // Some servers announce versions of their own, above 3.8.
    match (major, minor) {
        (0..3, _) => Err(wrong),
        (3, 0..7) => Ok(3),
        (3, 7) => Ok(7),
        _ => Ok(8),
    }
}

/// Agree on how to log in. No password is preferred over a password.
async fn security<R, W>(
    read: &mut Timed<R>,
    write: &mut W,
    minor: u8,
    auth: &Auth,
) -> Result<u8, Error>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let may_use_password = matches!(auth, Auth::DesPassword(_));
    let chosen = if minor == 3 {
        // The server decides.
        match read.u32().await? {
            0 => return Err(Error::Refused(read.reason().await?)),
            1 => SECURITY_NONE,
            2 => SECURITY_VNC,
            _ => return Err(Error::UnsupportedSecurity),
        }
    } else {
        let count = read.u8().await?;
        if count == 0 {
            return Err(Error::Refused(read.reason().await?));
        }
        let mut offered = vec![0; usize::from(count)];
        read.fill(&mut offered).await?;
        if offered.contains(&SECURITY_NONE) {
            SECURITY_NONE
        } else if offered.contains(&SECURITY_VNC) {
            SECURITY_VNC
        } else {
            return Err(Error::UnsupportedSecurity);
        }
    };
    if chosen == SECURITY_VNC && !may_use_password {
        return Err(Error::PasswordNotAllowed);
    }
    if minor != 3 {
        send(write, &[chosen]).await?;
    }
    Ok(chosen)
}

/// The VNC password scheme: DES over the challenge, with the first 8 bytes of
/// the password as key, the bits of each byte in reverse order.
fn answer(password: &str, challenge: &[u8; 16]) -> Zeroizing<[u8; 16]> {
    let bytes = password.as_bytes();
    let key: Zeroizing<[u8; 8]> = Zeroizing::new(std::array::from_fn(|i| {
        bytes.get(i).map_or(0, |byte| byte.reverse_bits())
    }));
    let cipher = Des::new((&*key).into());
    let mut response = Zeroizing::new(*challenge);
    for part in response.as_chunks_mut::<8>().0 {
        if let Ok(block) = <&mut Block<Des>>::try_from(&mut part[..]) {
            cipher.encrypt_block(block);
        }
    }
    response
}

impl<S: AsyncRead> Reader<S> {
    /// The screen as it is after the last update.
    pub fn screen(&self) -> &Framebuffer {
        &self.screen
    }

    /// The name the server gives the desktop.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Wait for the next thing the server sends.
    ///
    /// Waiting may be given up, but giving up once a message has started to
    /// arrive loses the connection, so keep this in a task of its own. After an
    /// error the connection is of no further use.
    pub async fn next(&mut self) -> Result<Event, Error> {
        loop {
            if self.lost {
                return Err(Error::Protocol("a message was broken off"));
            }
            let mut kind = [0];
            // No time limit: a still screen sends nothing.
            if self.stream.inner.read(&mut kind).await? == 0 {
                return Err(Error::Io(std::io::ErrorKind::UnexpectedEof));
            }
            self.lost = true;
            let event = match kind[0] {
                0 => Some(self.update().await?),
                1 => {
                    // Colour map entries: not used with true colour.
                    self.stream.skip(3).await?;
                    let count = usize::from(self.stream.u16().await?);
                    self.stream.skip(count * 6).await?;
                    None
                }
                2 => Some(Event::Bell),
                3 => Some(self.clipboard().await?),
                _ => return Err(Error::Protocol("unknown message")),
            };
            self.lost = false;
            if let Some(event) = event {
                return Ok(event);
            }
        }
    }

    async fn update(&mut self) -> Result<Event, Error> {
        self.stream.skip(1).await?;
        let count = self.stream.u16().await?;
        let mut rects = Vec::new();
        let mut resized = false;
        let mut pixels = 0;
        for _ in 0..count {
            let rect = Rect {
                x: self.stream.u16().await?,
                y: self.stream.u16().await?,
                width: self.stream.u16().await?,
                height: self.stream.u16().await?,
            };
            match i32::from_be_bytes(self.stream.array().await?) {
                RAW => {
                    self.screen.check(rect)?;
                    add(&mut pixels, rect)?;
                    if rect.width > 0 {
                        for row in 0..rect.height {
                            let target = self.screen.row(rect, row);
                            self.stream.fill(target).await?;
                            for pixel in target.as_chunks_mut::<4>().0 {
                                pixel[3] = 0xff;
                            }
                        }
                    }
                    rects.push(rect);
                }
                COPY_RECT => {
                    let from_x = self.stream.u16().await?;
                    let from_y = self.stream.u16().await?;
                    self.screen.check(rect)?;
                    add(&mut pixels, rect)?;
                    self.screen.copy(rect, from_x, from_y)?;
                    rects.push(rect);
                }
                DESKTOP_SIZE => {
                    add(&mut pixels, rect)?;
                    self.screen = Framebuffer::new(rect.width, rect.height, self.max_pixels)?;
                    self.size
                        .store(pack(rect.width, rect.height), Ordering::Release);
                    rects.clear();
                    resized = true;
                }
                _ => return Err(Error::Protocol("an encoding that was not asked for")),
            }
        }
        Ok(Event::Updated { rects, resized })
    }

    async fn clipboard(&mut self) -> Result<Event, Error> {
        self.stream.skip(3).await?;
        let length = self.stream.u32().await? as usize;
        if length > MAX_SKIPPED {
            return Err(Error::TooLarge);
        }
        if length > MAX_CLIPBOARD {
            self.stream.skip(length).await?;
            return Ok(Event::ClipboardTooLarge);
        }
        let mut bytes = vec![0; length];
        self.stream.fill(&mut bytes).await?;
        // Latin-1: every byte is the character with the same number.
        let text = bytes
            .into_iter()
            .map(char::from)
            .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
            .collect();
        Ok(Event::Clipboard(text))
    }
}

fn add(pixels: &mut usize, rect: Rect) -> Result<(), Error> {
    *pixels = pixels.saturating_add(usize::from(rect.width) * usize::from(rect.height));
    if *pixels > MAX_UPDATE_PIXELS {
        return Err(Error::TooLarge);
    }
    Ok(())
}

impl<S: AsyncWrite> Writer<S> {
    async fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.lost {
            return Err(Error::Protocol("a message was broken off"));
        }
        self.lost = true;
        tokio::time::timeout(self.timeout, send(&mut self.stream, bytes))
            .await
            .map_err(|_| Error::Timeout)??;
        self.lost = false;
        Ok(())
    }

    /// Ask for the screen. With `incremental` the server answers when something
    /// changes, and sends only that.
    pub async fn request_update(&mut self, incremental: bool) -> Result<(), Error> {
        let (width, height) = unpack(self.size.load(Ordering::Acquire));
        let [w0, w1] = width.to_be_bytes();
        let [h0, h1] = height.to_be_bytes();
        self.send(&[3, u8::from(incremental), 0, 0, 0, 0, w0, w1, h0, h1])
            .await
    }

    /// The mouse is at `x`, `y` with these buttons down ([`crate::keys`]).
    /// A position outside the screen is moved to its edge.
    pub async fn pointer(&mut self, x: u16, y: u16, buttons: u8) -> Result<(), Error> {
        let (width, height) = unpack(self.size.load(Ordering::Acquire));
        let [x0, x1] = x.min(width.saturating_sub(1)).to_be_bytes();
        let [y0, y1] = y.min(height.saturating_sub(1)).to_be_bytes();
        self.send(&[5, buttons, x0, x1, y0, y1]).await
    }

    /// A key went down or up, as an X11 keysym ([`crate::keys`]).
    pub async fn key(&mut self, keysym: u32, down: bool) -> Result<(), Error> {
        let [a, b, c, d] = keysym.to_be_bytes();
        self.send(&[4, u8::from(down), 0, 0, a, b, c, d]).await
    }

    /// Put text on the clipboard of the server. The protocol carries Latin-1
    /// only; other text is refused rather than changed.
    pub async fn set_clipboard(&mut self, text: &str) -> Result<(), Error> {
        let mut message = Zeroizing::new(vec![6, 0, 0, 0, 0, 0, 0, 0]);
        // Lines end with a newline alone.
        for c in text.replace("\r\n", "\n").chars() {
            message.push(u8::try_from(c).map_err(|_| Error::ClipboardText)?);
            if message.len() - 8 > MAX_CLIPBOARD {
                return Err(Error::TooLarge);
            }
        }
        let length = u32::try_from(message.len() - 8).map_err(|_| Error::TooLarge)?;
        message[4..8].copy_from_slice(&length.to_be_bytes());
        self.send(&message).await
    }

    /// Close the connection.
    pub async fn close(mut self) -> Result<(), Error> {
        tokio::time::timeout(self.timeout, self.stream.shutdown())
            .await
            .map_err(|_| Error::Timeout)??;
        Ok(())
    }
}
