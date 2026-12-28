//! The connection of one Remote Desktop tab, on its own thread, so that the
//! window never waits for the server.
//!
//! The server is not trusted: the picture is kept in one buffer of bounded
//! size, and what waits for the window is bounded too.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use rdp::{Error, Event, Fingerprint, Input, Ntlm, Options, Session};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

/// The largest width or height shown, in pixels.
pub const MAX_SHOWN: u16 = 4096;

/// What it takes to log in.
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Zeroizing<String>,
    pub pin: Option<Fingerprint>,
    pub ntlm: Ntlm,
    pub width: u16,
    pub height: u16,
    pub clipboard: bool,
    /// The largest screen side the window can show.
    pub max_side: u16,
}

impl Login {
    fn options(&self) -> Options {
        let mut options = Options::new(&self.host, &self.user, self.password.clone());
        options.port = self.port;
        options.pin = self.pin;
        options.ntlm = self.ntlm;
        options.width = self.width;
        options.height = self.height;
        options.clipboard = self.clipboard;
        options
    }
}

/// What the window asks of the connection. Dropping the sender hangs up.
pub enum Command {
    Input(Vec<Input>),
    ReleaseAll,
    Resize(u16, u16),
    /// The text the server may paste, then the keys that paste it.
    Paste(Zeroizing<String>, Vec<Input>),
}

/// What the connection tells the window.
pub enum Report {
    /// The certificate is unknown. Nothing was sent to the server. Dropping
    /// `answer` gives up. Another certificate than the pinned one is not
    /// asked about: that ends the connection.
    Certificate {
        seen: Fingerprint,
        answer: oneshot::Sender<bool>,
    },
    Connected,
    Clipboard(Zeroizing<String>),
    /// Over; `None` when the server ended the session itself.
    Closed(Option<Error>),
}

/// The remote picture, as far as the window has not taken it yet.
#[derive(Default)]
pub struct Screen {
    pub width: usize,
    pub height: usize,
    /// Red, green, blue and alpha per pixel, rows from the top, opaque.
    pub pixels: Vec<u8>,
    /// Left, top, right and bottom (exclusive) of what changed.
    pub changed: Option<[usize; 4]>,
    /// The size changed: show all of it anew.
    pub new_size: bool,
}

impl Screen {
    fn renew(&mut self, width: u16, height: u16, from: &[u8]) {
        self.width = width.into();
        self.height = height.into();
        self.pixels = from.to_vec();
        for pixel in self.pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 0xff;
        }
        self.pixels.resize(self.width * self.height * 4, 0xff);
        self.new_size = true;
        self.changed = None;
    }

    /// Copy one changed area, kept inside the picture.
    fn take(&mut self, from: &[u8], x: u16, y: u16, width: u16, height: u16) {
        let left = usize::from(x).min(self.width);
        let top = usize::from(y).min(self.height);
        let right = (left + usize::from(width)).min(self.width);
        let bottom = (top + usize::from(height)).min(self.height);
        if left >= right || top >= bottom || from.len() < self.pixels.len() {
            return;
        }
        for row in top..bottom {
            let range = (row * self.width + left) * 4..(row * self.width + right) * 4;
            self.pixels[range.clone()].copy_from_slice(&from[range.clone()]);
            for pixel in self.pixels[range].as_chunks_mut::<4>().0 {
                pixel[3] = 0xff;
            }
        }
        let [l, t, r, b] = self.changed.unwrap_or([left, top, right, bottom]);
        self.changed = Some([l.min(left), t.min(top), r.max(right), b.max(bottom)]);
    }
}

/// The window's end of the connection.
pub struct Link {
    pub reports: Receiver<Report>,
    pub commands: mpsc::UnboundedSender<Command>,
    pub screen: Arc<Mutex<Screen>>,
}

struct Window {
    reports: SyncSender<Report>,
    screen: Arc<Mutex<Screen>>,
    wake: Box<dyn Fn() + Send>,
    max_side: u16,
}

impl Window {
    fn send(&self, report: Report) {
        let _ = self.reports.send(report);
        (self.wake)();
    }

    fn renew(&self, session: &Session) -> Result<(), Error> {
        let (width, height) = session.size();
        if width > self.max_side || height > self.max_side {
            return Err(Error::ScreenSize);
        }
        if let Ok(mut screen) = self.screen.lock() {
            screen.renew(width, height, session.framebuffer());
        }
        (self.wake)();
        Ok(())
    }

    /// Returns false when the session ended.
    async fn apply(
        &self,
        session: &mut Session,
        events: Vec<Event>,
        clipboard: bool,
    ) -> Result<bool, Error> {
        for event in events {
            match event {
                Event::Updated {
                    x,
                    y,
                    width,
                    height,
                } => {
                    if let Ok(mut screen) = self.screen.lock() {
                        screen.take(session.framebuffer(), x, y, width, height);
                    }
                    (self.wake)();
                }
                Event::Resized { .. } => self.renew(session)?,
                Event::ClipboardOffered if clipboard => {
                    session.request_clipboard().await?;
                }
                Event::ClipboardText(text) if clipboard => {
                    // Dropped when the window does not keep up.
                    let _ = self.reports.try_send(Report::Clipboard(text));
                    (self.wake)();
                }
                Event::Ended => return Ok(false),
                Event::ClipboardOffered | Event::ClipboardText(_) => {}
            }
        }
        Ok(true)
    }
}

impl Link {
    /// Connect in the background. `wake` is called when there is news.
    pub fn start(login: Login, wake: impl Fn() + Send + 'static) -> Self {
        let (reports_in, reports) = sync_channel(16);
        let (commands, to_session) = mpsc::unbounded_channel();
        let screen = Arc::new(Mutex::new(Screen::default()));
        let window = Window {
            reports: reports_in,
            screen: Arc::clone(&screen),
            wake: Box::new(wake),
            max_side: login.max_side,
        };
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let ended = match runtime {
                Ok(runtime) => runtime.block_on(run(login, to_session, &window)),
                Err(error) => Err(Error::from(error)),
            };
            window.send(Report::Closed(ended.err()));
        });
        Self {
            reports,
            commands,
            screen,
        }
    }
}

async fn run(
    mut login: Login,
    mut commands: mpsc::UnboundedReceiver<Command>,
    window: &Window,
) -> Result<(), Error> {
    let mut session = loop {
        let connected = tokio::select! {
            connected = rdp::connect(login.options()) => connected,
            // Nothing is sent before the connection stands: the tab is gone.
            _ = commands.recv() => return Ok(()),
        };
        let seen = match connected {
            Ok(session) => break session,
            Err(Error::UnknownCertificate(seen)) => seen,
            Err(error) => return Err(error),
        };
        let (answer, decision) = oneshot::channel();
        window.send(Report::Certificate { seen, answer });
        if decision.await != Ok(true) {
            return Err(Error::UnknownCertificate(seen));
        }
        login.pin = Some(seen);
    };
    let clipboard = login.clipboard;
    drop(login);
    window.renew(&session)?;
    window.send(Report::Connected);

    // A size the server could not be asked for yet.
    let mut wanted = None;
    loop {
        let events = tokio::select! {
            frame = session.receive() => session.handle(frame?).await?,
            command = commands.recv() => match command {
                None => {
                    let _ = session.disconnect().await;
                    return Ok(());
                }
                Some(Command::Input(inputs)) => session.input(&inputs).await?,
                Some(Command::ReleaseAll) => session.release_all().await?,
                Some(Command::Resize(width, height)) => {
                    wanted = Some((width, height));
                    Vec::new()
                }
                Some(Command::Paste(text, keys)) => {
                    // Text that is too long: not paste what was there before.
                    if session.set_clipboard(Some(text)).await? {
                        session.input(&keys).await?
                    } else {
                        Vec::new()
                    }
                }
            },
        };
        if !window.apply(&mut session, events, clipboard).await? {
            return Ok(());
        }
        if let Some((width, height)) = wanted
            && session.resize(width, height).await?
        {
            wanted = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server can name any area; only what is inside the picture is copied.
    #[test]
    fn an_area_outside_the_picture_is_clipped() {
        let mut screen = Screen::default();
        screen.renew(4, 4, &[0; 64]);
        screen.take(&[7; 64], 3, 3, u16::MAX, u16::MAX);
        assert_eq!(screen.changed, Some([3, 3, 4, 4]));
        assert_eq!(screen.pixels[60..], [7, 7, 7, 0xff]);
        screen.take(&[9; 64], 500, 500, 1, 1);
        assert_eq!(screen.changed, Some([3, 3, 4, 4]));
    }
}
