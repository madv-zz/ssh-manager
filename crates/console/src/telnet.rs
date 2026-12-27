//! A small telnet client. It agrees to echo and suppress-go-ahead, tells the
//! terminal type and window size, and refuses every other option. Telnet is
//! not encrypted: whether it may be used at all is for the caller to decide.
//!
//! Everything from the network is hostile: memory use is bounded and no input
//! can make it panic.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::task::AbortHandle;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Answers waiting to be sent. A server that asks more than this without
/// reading is cut off.
const MAX_PENDING: usize = 64 * 1024;
/// Longest subnegotiation that is looked at. The ones we answer are tiny.
const MAX_SUBNEGOTIATION: usize = 16;
const TERMINAL_TYPE: &[u8] = b"XTERM-256COLOR";

const SE: u8 = 240;
const SB: u8 = 250;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const IAC: u8 = 255;

const ECHO: u8 = 1;
const SUPPRESS_GO_AHEAD: u8 = 3;
const TERMINAL_TYPE_OPTION: u8 = 24;
const WINDOW_SIZE: u8 = 31;
const TERMINAL_SEND: u8 = 1;
const TERMINAL_IS: u8 = 0;

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Data,
    /// After IAC.
    Command,
    /// After IAC and WILL, WONT, DO or DONT.
    Option(u8),
    Subnegotiation,
    /// After IAC inside a subnegotiation.
    SubnegotiationCommand,
}

/// The protocol without the network.
#[derive(Default)]
pub struct Parser {
    state: State,
    after_return: bool,
    /// The server has spoken telnet, not just plain TCP.
    negotiated: bool,
    // Options that are on: what the server does, and what we do.
    server_echo: bool,
    server_suppress: bool,
    our_suppress: bool,
    our_terminal_type: bool,
    our_window_size: bool,
    subnegotiation: Vec<u8>,
    too_long: bool,
    columns: u16,
    rows: u16,
}

impl Parser {
    #[must_use]
    pub fn new(columns: u32, rows: u32) -> Self {
        let mut parser = Self::default();
        (parser.columns, parser.rows) = (clamp(columns), clamp(rows));
        parser
    }

    /// Take bytes from the server: what is meant for the terminal is added to
    /// `data`, what must be sent back to `reply`. The input may be cut
    /// anywhere. `data` grows by at most the input, `reply` by at most eight
    /// times the input plus one answer.
    pub fn receive(&mut self, input: &[u8], data: &mut Vec<u8>, reply: &mut Vec<u8>) {
        for &byte in input {
            match self.state {
                State::Data if byte == IAC => self.state = State::Command,
                State::Data => {
                    // A lone carriage return arrives as CR NUL.
                    if !(self.negotiated && self.after_return && byte == 0) {
                        data.push(byte);
                    }
                    self.after_return = byte == b'\r';
                }
                State::Command => self.command(byte, data),
                State::Option(command) => {
                    self.state = State::Data;
                    self.option(command, byte, reply);
                }
                State::Subnegotiation if byte == IAC => self.state = State::SubnegotiationCommand,
                State::Subnegotiation => self.collect(byte),
                State::SubnegotiationCommand => match byte {
                    IAC => {
                        self.state = State::Subnegotiation;
                        self.collect(IAC);
                    }
                    SE => {
                        self.state = State::Data;
                        self.answer_subnegotiation(reply);
                    }
                    // The end is missing: give up on it and obey the command.
                    other => self.command(other, data),
                },
            }
        }
    }

    /// What the user typed, as it goes over the network.
    #[must_use]
    pub fn encode(&self, typed: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(typed.len());
        for &byte in typed {
            bytes.push(byte);
            if byte == IAC {
                bytes.push(IAC);
            } else if byte == b'\r' && self.negotiated {
                bytes.push(0);
            }
        }
        bytes
    }

    /// Change the window size; `reply` gets the message for the server, if it
    /// wants to know.
    pub fn resize(&mut self, columns: u32, rows: u32, reply: &mut Vec<u8>) {
        (self.columns, self.rows) = (clamp(columns), clamp(rows));
        if self.our_window_size {
            self.window_size(reply);
        }
    }

    /// Whether the server echoes what is typed.
    #[must_use]
    pub fn server_echoes(&self) -> bool {
        self.server_echo
    }

    fn command(&mut self, byte: u8, data: &mut Vec<u8>) {
        self.state = State::Data;
        match byte {
            IAC => {
                data.push(IAC);
                self.after_return = false;
            }
            WILL | WONT | DO | DONT => self.state = State::Option(byte),
            SB => {
                self.subnegotiation.clear();
                self.too_long = false;
                self.state = State::Subnegotiation;
            }
            // No operation, go ahead and the like need no answer.
            _ => {}
        }
    }

    fn option(&mut self, command: u8, option: u8, reply: &mut Vec<u8>) {
        self.negotiated = true;
        let on = matches!(command, WILL | DO);
        // WILL and WONT are about the server, DO and DONT about us.
        let server = matches!(command, WILL | WONT);
        let enabled = match (server, option) {
            (true, ECHO) => &mut self.server_echo,
            (true, SUPPRESS_GO_AHEAD) => &mut self.server_suppress,
            (false, SUPPRESS_GO_AHEAD) => &mut self.our_suppress,
            (false, TERMINAL_TYPE_OPTION) => &mut self.our_terminal_type,
            (false, WINDOW_SIZE) => &mut self.our_window_size,
            // Refuse. Being told to stop what we never did needs no answer.
            _ => {
                if on {
                    reply.extend([IAC, if server { DONT } else { WONT }, option]);
                }
                return;
            }
        };
        // Only answer a change, or two sides keep acknowledging each other.
        if *enabled == on {
            return;
        }
        *enabled = on;
        let answer = match (server, on) {
            (true, true) => DO,
            (true, false) => DONT,
            (false, true) => WILL,
            (false, false) => WONT,
        };
        reply.extend([IAC, answer, option]);
        if !server && on && option == WINDOW_SIZE {
            self.window_size(reply);
        }
    }

    fn collect(&mut self, byte: u8) {
        if self.subnegotiation.len() < MAX_SUBNEGOTIATION {
            self.subnegotiation.push(byte);
        } else {
            self.too_long = true;
        }
    }

    fn answer_subnegotiation(&mut self, reply: &mut Vec<u8>) {
        if !self.too_long
            && self.our_terminal_type
            && self.subnegotiation == [TERMINAL_TYPE_OPTION, TERMINAL_SEND]
        {
            reply.extend([IAC, SB, TERMINAL_TYPE_OPTION, TERMINAL_IS]);
            reply.extend(TERMINAL_TYPE);
            reply.extend([IAC, SE]);
        }
    }

    fn window_size(&self, reply: &mut Vec<u8>) {
        reply.extend([IAC, SB, WINDOW_SIZE]);
        for byte in [self.columns.to_be_bytes(), self.rows.to_be_bytes()].concat() {
            reply.push(byte);
            if byte == IAC {
                reply.push(IAC);
            }
        }
        reply.extend([IAC, SE]);
    }
}

fn clamp(size: u32) -> u16 {
    u16::try_from(size).unwrap_or(u16::MAX)
}

trait Stream: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> Stream for T {}

type Socket = std::pin::Pin<Box<dyn Stream>>;

struct Protocol {
    parser: Parser,
    /// Answers that still have to be sent.
    pending: Vec<u8>,
}

struct Shared {
    protocol: Mutex<Protocol>,
    wake: Notify,
    socket: tokio::sync::Mutex<WriteHalf<Socket>>,
}

impl Shared {
    fn protocol(&self) -> MutexGuard<'_, Protocol> {
        self.protocol.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Send the answers, apart from reading: a server that is slow to take
    /// them must not stop its output from being read.
    async fn answer(&self) {
        loop {
            self.wake.notified().await;
            let mut socket = self.socket.lock().await;
            let pending = std::mem::take(&mut self.protocol().pending);
            if socket.write_all(&pending).await.is_err() || socket.flush().await.is_err() {
                return;
            }
        }
    }
}

/// Stops the task that sends answers when both halves are gone.
struct Session {
    shared: Arc<Shared>,
    answering: AbortHandle,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.answering.abort();
    }
}

/// Connect to a telnet server.
pub async fn connect(
    host: &str,
    port: u16,
    columns: u32,
    rows: u32,
) -> io::Result<(TelnetReader, TelnetWriter)> {
    let socket = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    socket.set_nodelay(true)?;
    Ok(start(socket, columns, rows))
}

/// Speak telnet over a connection that is already there, such as a tunnel.
pub fn start(
    socket: impl AsyncRead + AsyncWrite + Send + 'static,
    columns: u32,
    rows: u32,
) -> (TelnetReader, TelnetWriter) {
    let (reading, writing) = tokio::io::split(Box::pin(socket) as Socket);
    let shared = Arc::new(Shared {
        protocol: Mutex::new(Protocol {
            parser: Parser::new(columns, rows),
            pending: Vec::new(),
        }),
        wake: Notify::new(),
        socket: tokio::sync::Mutex::new(writing),
    });
    let task = shared.clone();
    let answering = tokio::spawn(async move { task.answer().await }).abort_handle();
    let session = Arc::new(Session { shared, answering });
    (
        TelnetReader {
            socket: reading,
            session: session.clone(),
        },
        TelnetWriter(session),
    )
}

pub struct TelnetReader {
    socket: ReadHalf<Socket>,
    session: Arc<Session>,
}

impl TelnetReader {
    /// The next piece of output, or `None` when the connection has ended.
    pub async fn read(&mut self) -> Option<Vec<u8>> {
        let mut buffer = [0; 4096];
        loop {
            let length = match self.socket.read(&mut buffer).await {
                Ok(0) | Err(_) => return None,
                Ok(length) => length,
            };
            let mut data = Vec::with_capacity(length);
            {
                let mut protocol = self.session.shared.protocol();
                let Protocol { parser, pending } = &mut *protocol;
                parser.receive(&buffer[..length], &mut data, pending);
                if pending.len() > MAX_PENDING {
                    return None;
                }
                if !pending.is_empty() {
                    self.session.shared.wake.notify_one();
                }
            }
            if !data.is_empty() {
                return Some(data);
            }
        }
    }
}

pub struct TelnetWriter(Arc<Session>);

impl TelnetWriter {
    pub async fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut socket = self.0.shared.socket.lock().await;
        let encoded = self.0.shared.protocol().parser.encode(bytes);
        socket.write_all(&encoded).await?;
        socket.flush().await
    }

    /// Tell the server the window changed. It is sent in the background.
    pub async fn resize(&self, columns: u32, rows: u32) -> io::Result<()> {
        let mut protocol = self.0.shared.protocol();
        let Protocol { parser, pending } = &mut *protocol;
        // Without a reading server these would pile up.
        if pending.len() > MAX_PENDING {
            return Err(io::ErrorKind::TimedOut.into());
        }
        parser.resize(columns, rows, pending);
        self.0.shared.wake.notify_one();
        Ok(())
    }

    /// Whether the server echoes what is typed.
    #[must_use]
    pub fn server_echoes(&self) -> bool {
        self.0.shared.protocol().parser.server_echoes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parser: &mut Parser, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut data, mut reply) = (Vec::new(), Vec::new());
        parser.receive(input, &mut data, &mut reply);
        (data, reply)
    }

    #[test]
    fn supported_options_are_agreed_once() {
        let mut parser = Parser::new(80, 24);
        let offer = [
            IAC,
            WILL,
            ECHO,
            IAC,
            WILL,
            SUPPRESS_GO_AHEAD,
            IAC,
            DO,
            SUPPRESS_GO_AHEAD,
        ];
        let (data, reply) = feed(&mut parser, &offer);
        assert!(data.is_empty());
        assert_eq!(
            reply,
            [
                IAC,
                DO,
                ECHO,
                IAC,
                DO,
                SUPPRESS_GO_AHEAD,
                IAC,
                WILL,
                SUPPRESS_GO_AHEAD
            ]
        );
        assert!(parser.server_echoes());
        assert!(feed(&mut parser, &offer).1.is_empty());
        assert_eq!(feed(&mut parser, &[IAC, WONT, ECHO]).1, [IAC, DONT, ECHO]);
        assert!(!parser.server_echoes());
    }

    #[test]
    fn everything_else_is_refused() {
        let mut parser = Parser::new(80, 24);
        // We do not echo, and the server does not get to send us its terminal.
        for (command, option, answer) in [
            (DO, ECHO, WONT),
            (WILL, TERMINAL_TYPE_OPTION, DONT),
            (WILL, WINDOW_SIZE, DONT),
        ] {
            assert_eq!(
                feed(&mut parser, &[IAC, command, option]).1,
                [IAC, answer, option]
            );
        }
        for option in 0..=255 {
            if ![ECHO, SUPPRESS_GO_AHEAD, TERMINAL_TYPE_OPTION, WINDOW_SIZE].contains(&option) {
                assert_eq!(feed(&mut parser, &[IAC, DO, option]).1, [IAC, WONT, option]);
                assert_eq!(
                    feed(&mut parser, &[IAC, WILL, option]).1,
                    [IAC, DONT, option]
                );
                assert!(
                    feed(&mut parser, &[IAC, DONT, option, IAC, WONT, option])
                        .1
                        .is_empty()
                );
            }
        }
    }

    #[test]
    fn terminal_type_is_told_when_asked() {
        let mut parser = Parser::new(80, 24);
        let ask = [IAC, SB, TERMINAL_TYPE_OPTION, TERMINAL_SEND, IAC, SE];
        // Not before the option is on.
        assert!(feed(&mut parser, &ask).1.is_empty());
        feed(&mut parser, &[IAC, DO, TERMINAL_TYPE_OPTION]);
        let mut expected = vec![IAC, SB, TERMINAL_TYPE_OPTION, TERMINAL_IS];
        expected.extend(TERMINAL_TYPE);
        expected.extend([IAC, SE]);
        assert_eq!(feed(&mut parser, &ask).1, expected);
    }

    #[test]
    fn window_size_is_told_and_255_is_doubled() {
        let mut parser = Parser::new(255, 24);
        let (_, reply) = feed(&mut parser, &[IAC, DO, WINDOW_SIZE]);
        assert_eq!(
            reply,
            [
                IAC,
                WILL,
                WINDOW_SIZE,
                IAC,
                SB,
                WINDOW_SIZE,
                0,
                IAC,
                IAC,
                0,
                24,
                IAC,
                SE
            ]
        );
        let mut reply = Vec::new();
        parser.resize(100_000, 50, &mut reply);
        assert_eq!(
            reply,
            [IAC, SB, WINDOW_SIZE, IAC, IAC, IAC, IAC, 0, 50, IAC, SE]
        );
    }

    #[test]
    fn data_survives_being_cut_anywhere() {
        let input = [
            b'a', IAC, IAC, b'\r', 0, IAC, WILL, ECHO, b'\r', 0, b'\r', b'\n', IAC, SB, 99, 1, IAC,
            SE, IAC, 241, b'z',
        ];
        let whole = feed(&mut Parser::new(80, 24), &input);
        for cut in 0..input.len() {
            let mut parser = Parser::new(80, 24);
            let (mut data, mut reply) = feed(&mut parser, &input[..cut]);
            parser.receive(&input[cut..], &mut data, &mut reply);
            assert_eq!((data, reply), whole, "cut at {cut}");
        }
        // Before the first negotiation a NUL is just a byte of a plain stream.
        assert_eq!(whole.0, [b'a', IAC, b'\r', 0, b'\r', b'\r', b'\n', b'z']);
    }

    #[test]
    fn endless_and_broken_subnegotiations_stay_small() {
        let mut parser = Parser::new(80, 24);
        feed(&mut parser, &[IAC, SB, TERMINAL_TYPE_OPTION]);
        for _ in 0..1000 {
            let (data, reply) = feed(&mut parser, &[7; 1000]);
            assert!(data.is_empty() && reply.is_empty());
        }
        assert!(parser.subnegotiation.len() <= MAX_SUBNEGOTIATION);
        // A command without the end marker finishes it.
        let (data, reply) = feed(&mut parser, &[IAC, DO, 99, b'x']);
        assert_eq!(data, b"x");
        assert_eq!(reply, [IAC, WONT, 99]);
    }

    #[test]
    fn typed_bytes_are_escaped() {
        let mut parser = Parser::new(80, 24);
        assert_eq!(parser.encode(b"a\r\xff"), b"a\r\xff\xff");
        feed(&mut parser, &[IAC, WILL, ECHO]);
        assert_eq!(parser.encode(b"a\r\xff"), b"a\r\0\xff\xff");
    }
}
