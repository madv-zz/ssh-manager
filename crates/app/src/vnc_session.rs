//! The session side of a VNC tab: on its own thread, like every session.
//!
//! One picture is under way at a time: the next one is only asked for after the
//! window has taken this one, so a server cannot fill the memory.

use egui::{Color32, ColorImage};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use vnc::{Auth, BoxedStream, Framebuffer, Options, Reader, Rect, Route, Writer};

use crate::cli::Target;
use crate::lang::{Texts, fill};
use crate::resolve::{self, Environment};
use crate::session::{Event, Report, connect_chain};
use crate::vnc_address::Address;
use crate::workspace::tag_of;

/// The side of the textures the picture is cut into. The window system takes
/// no texture larger than 2048.
pub const TILE: usize = 512;

/// What the session tells the pane.
pub enum Message {
    /// A connection outside SSH is about to be made: go on?
    ConfirmDirect {
        host: String,
        answer: oneshot::Sender<bool>,
    },
    /// The server wants a VNC password. Dropping `answer` gives up.
    Password {
        host: String,
        answer: oneshot::Sender<Zeroizing<String>>,
    },
    /// Logged in.
    Open {
        input: mpsc::UnboundedSender<Input>,
        direct: bool,
        password: bool,
    },
    Frame(Frame),
    /// Text from the clipboard of the server; `None` when it was too long.
    Clipboard(Option<String>),
    /// The text holds characters the server's clipboard cannot carry.
    NotSent,
}

/// What the pane sends to the server.
#[derive(Debug, Eq, PartialEq)]
pub enum Input {
    Pointer { x: u16, y: u16, buttons: u8 },
    Key { keysym: u32, down: bool },
    Clipboard(String),
}

pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// The changed tiles, by column and row.
    pub tiles: Vec<(usize, usize, ColorImage)>,
    /// Dropped by the pane once it has taken the picture.
    pub taken: oneshot::Sender<()>,
}

/// The tiles that `rects` touch, or all of them.
pub fn tiles(screen: &Framebuffer, rects: &[Rect], all: bool) -> Vec<(usize, usize, ColorImage)> {
    let (width, height) = (usize::from(screen.width()), usize::from(screen.height()));
    let columns = width.div_ceil(TILE);
    let mut changed = vec![all; columns * height.div_ceil(TILE)];
    for rect in rects {
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let (x, y) = (usize::from(rect.x), usize::from(rect.y));
        let right = x + usize::from(rect.width) - 1;
        let bottom = y + usize::from(rect.height) - 1;
        for row in y / TILE..=bottom / TILE {
            for column in x / TILE..=right / TILE {
                if let Some(tile) = changed.get_mut(row * columns + column) {
                    *tile = true;
                }
            }
        }
    }
    changed
        .iter()
        .enumerate()
        .filter(|(_, changed)| **changed)
        .map(|(index, _)| {
            let (column, row) = (index % columns, index / columns);
            let size = [
                TILE.min(width - column * TILE),
                TILE.min(height - row * TILE),
            ];
            let mut pixels = Vec::with_capacity(size[0] * size[1]);
            for y in row * TILE..row * TILE + size[1] {
                let start = (y * width + column * TILE) * 4;
                let line = &screen.rgba()[start..start + size[0] * 4];
                let line = line.as_chunks::<4>().0.iter();
                pixels.extend(line.map(|p| Color32::from_rgb(p[0], p[1], p[2])));
            }
            (column, row, ColorImage::new(size, pixels))
        })
        .collect()
}

fn printable(text: &str) -> String {
    transfer::printable(text)
}

fn explain(error: &vnc::Error, texts: &Texts) -> String {
    use vnc::Error;
    match error {
        Error::Io(_) => texts.connection_lost.to_owned(),
        Error::Timeout => texts.timeout.to_owned(),
        Error::Tunnel(why) => fill(texts.vnc_no_tunnel, &[&printable(why)]),
        Error::Protocol(_) => texts.vnc_protocol.to_owned(),
        Error::PasswordNotAllowed | Error::UnsupportedSecurity => texts.vnc_security.to_owned(),
        Error::Refused(why) => fill(texts.vnc_refused, &[&printable(why)]),
        Error::TooLarge => texts.vnc_too_large.to_owned(),
        Error::ClipboardText => texts.vnc_clipboard_chars.to_owned(),
    }
}

async fn tell(report: &Report, message: Message) -> bool {
    report.send(Event::Vnc(message)).await
}

pub(crate) async fn run(
    address: Address,
    target: Target,
    environment: &Environment,
    report: Report,
) -> Result<(), String> {
    let texts = environment.language.texts();
    let shown = printable(&address.host);
    let ssh_target = Target {
        host: address.host.clone(),
        ..target
    };
    // Outside the work, so that the servers can be told when it is broken off.
    let mut chain = Vec::new();
    let work = async {
        let (server, tag) = if address.direct {
            // Everything goes over the line readable, so only on purpose, as
            // for telnet.
            if !resolve::excepted(environment, &address.host, "") {
                return Err(fill(texts.vnc_direct_needs_exception, &[&shown]));
            }
            let (answer, decision) = oneshot::channel();
            let question = Message::ConfirmDirect {
                host: shown.clone(),
                answer,
            };
            if !tell(&report, question).await || decision.await != Ok(true) {
                return Err(texts.vnc_not_connected.to_owned());
            }
            let server = vnc::Address {
                host: address.host.clone(),
                port: address.port,
            };
            (server, String::new())
        } else {
            chain = tokio::select! {
                connected = connect_chain(&ssh_target, environment, &report) => connected?,
                () = report.closed() => return Ok(()),
            };
            // As seen from the SSH server: its own loopback interface.
            let server = vnc::Address {
                port: address.port,
                ..vnc::Address::default()
            };
            (server, tag_of(environment, &ssh_target))
        };
        let route = || match chain.last() {
            Some(connection) => Route::Tunnel(connection),
            None => Route::Direct,
        };
        // Without a password first: it is only asked when the server insists
        // and an exception allows it.
        let mut password = false;
        let mut options = Options::default();
        let mut opened = vnc::connect(route(), &server, &options).await;
        if matches!(opened, Err(vnc::Error::PasswordNotAllowed)) {
            if !resolve::vnc_excepted(environment, &address.host, &tag) {
                return Err(fill(texts.vnc_needs_exception, &[&shown]));
            }
            let (answer, typed) = oneshot::channel();
            let question = Message::Password {
                host: shown.clone(),
                answer,
            };
            if !tell(&report, question).await {
                return Ok(());
            }
            let Ok(typed) = typed.await else {
                return Err(texts.vnc_not_connected.to_owned());
            };
            password = true;
            options.auth = Auth::DesPassword(typed);
            opened = vnc::connect(route(), &server, &options).await;
        }
        drop(options);
        let (reader, writer) = opened.map_err(|error| explain(&error, texts))?;
        let (input, input_out) = mpsc::unbounded_channel();
        let open = Message::Open {
            input,
            direct: address.direct,
            password,
        };
        if !tell(&report, open).await {
            return Ok(());
        }
        let (again, requests) = mpsc::channel(1);
        tokio::select! {
            ended = showing(reader, again, &report) => ended.map_err(|e| explain(&e, texts)),
            ended = sending(writer, input_out, requests, &report) => {
                ended.map_err(|e| explain(&e, texts))
            }
        }
    };
    // A closed tab ends everything at once, whatever it was waiting for.
    let result = tokio::select! {
        result = work => result,
        () = report.closed() => Ok(()),
    };
    // Tell each server, the destination first.
    while let Some(connection) = chain.pop() {
        let _ = connection.close().await;
    }
    result
}

/// Pass on what the server sends; ask for more when the window has taken it.
async fn showing(
    mut reader: Reader<BoxedStream>,
    again: mpsc::Sender<bool>,
    report: &Report,
) -> Result<(), vnc::Error> {
    let mut first = true;
    loop {
        match reader.next().await? {
            vnc::Event::Updated { rects, resized } => {
                let screen = reader.screen();
                let (taken, wait) = oneshot::channel();
                let frame = Frame {
                    width: usize::from(screen.width()),
                    height: usize::from(screen.height()),
                    tiles: tiles(screen, &rects, first || resized),
                    taken,
                };
                first = false;
                if !tell(report, Message::Frame(frame)).await {
                    return Ok(());
                }
                // Either an answer or a dropped sender.
                let _ = wait.await;
                if again.send(!resized).await.is_err() {
                    return Ok(());
                }
            }
            vnc::Event::Clipboard(text) => {
                tell(report, Message::Clipboard(Some(text))).await;
            }
            vnc::Event::ClipboardTooLarge => {
                tell(report, Message::Clipboard(None)).await;
            }
            vnc::Event::Bell => {}
        }
    }
}

async fn sending(
    mut writer: Writer<BoxedStream>,
    mut input: mpsc::UnboundedReceiver<Input>,
    mut requests: mpsc::Receiver<bool>,
    report: &Report,
) -> Result<(), vnc::Error> {
    loop {
        tokio::select! {
            typed = input.recv() => match typed {
                Some(Input::Pointer { x, y, buttons }) => writer.pointer(x, y, buttons).await?,
                Some(Input::Key { keysym, down }) => writer.key(keysym, down).await?,
                Some(Input::Clipboard(text)) => {
                    match writer.set_clipboard(&Zeroizing::new(text)).await {
                        // Nothing was sent; the connection is fine.
                        Err(vnc::Error::ClipboardText | vnc::Error::TooLarge) => {
                            tell(report, Message::NotSent).await;
                        }
                        other => other?,
                    }
                }
                None => return Ok(()),
            },
            Some(incremental) = requests.recv() => writer.request_update(incremental).await?,
        }
    }
}
