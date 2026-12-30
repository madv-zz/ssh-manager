//! Sending a block of commands one line at a time, without a screen or a
//! network. The caller passes in what the device says and the time, and gets
//! back the bytes to send. When in doubt it stops.

mod vendor;

use std::time::{Duration, Instant};

pub use vendor::Vendor;

/// Longest piece of output kept to recognise a prompt or a message in.
const MAX_LINE: usize = 4096;

/// When the next line may go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pace {
    /// After the device shows its prompt again.
    Prompt { timeout: Duration },
    /// After a fixed pause.
    Delay(Duration),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Stopped {
    /// The device reported an error; the text is its line.
    Error(String),
    /// The device asks something: a confirmation, a password, or a next page.
    Question(String),
    /// No prompt came back in time.
    NoPrompt,
    Disconnected,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum State {
    /// The next call to `tick` sends a line.
    Ready,
    Waiting,
    Paused,
    Stopped(Stopped),
    Done,
}

pub struct LineSender {
    lines: Vec<String>,
    /// How many lines have been sent.
    sent: usize,
    state: State,
    vendor: Vendor,
    pace: Pace,
    /// When the last line was sent.
    since: Instant,
    /// Whether the device ended a line since then: a prompt before that is the
    /// old one.
    answered: bool,
    /// The unfinished line of output.
    line: String,
    escape: Escape,
    /// A pager waits to be told to go on.
    page: bool,
}

/// Where in a terminal escape sequence the output is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Escape {
    None,
    Started,
    Control,
    Text,
}

impl LineSender {
    /// `block` is split into lines; empty lines are sent as well, because they
    /// can mean something to a device.
    pub fn new(block: &str, vendor: Vendor, pace: Pace, now: Instant) -> Self {
        let lines: Vec<String> = block
            .lines()
            // Nothing in a line may act as a key of its own.
            .map(|l| {
                l.chars()
                    .filter(|&c| c == '\t' || !c.is_control())
                    .collect()
            })
            .collect();
        let state = if lines.is_empty() {
            State::Done
        } else {
            State::Ready
        };
        Self {
            lines,
            sent: 0,
            state,
            vendor,
            pace,
            since: now,
            answered: false,
            line: String::new(),
            escape: Escape::None,
            page: false,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn sent(&self) -> usize {
        self.sent
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    /// Whether more bytes can still come out of this.
    pub fn finished(&self) -> bool {
        matches!(self.state, State::Stopped(_) | State::Done)
    }

    /// Look at what the device says. Call `tick` afterwards.
    pub fn output(&mut self, bytes: &[u8]) {
        // Lossy is fine: prompts and messages are plain text.
        for c in String::from_utf8_lossy(bytes).chars() {
            if self.skip(c) {
                continue;
            }
            match c {
                '\n' => {
                    self.inspect();
                    self.answered = true;
                    self.line.clear();
                }
                '\r' => {}
                '\x08' => {
                    self.line.pop();
                }
                c if c.is_control() => {}
                c if self.line.len() < MAX_LINE => self.line.push(c),
                _ => {}
            }
        }
        // Questions wait at the end of an unfinished line.
        if self.listening() {
            self.asked();
        }
    }

    /// True for characters that belong to an escape sequence.
    fn skip(&mut self, c: char) -> bool {
        self.escape = match (self.escape, c) {
            (Escape::None, '\x1b') => Escape::Started,
            (Escape::None, _) => return false,
            (Escape::Started, '[') => Escape::Control,
            (Escape::Started, ']') => Escape::Text,
            (Escape::Started, _) => Escape::None,
            (Escape::Control, '@'..='~') => Escape::None,
            (Escape::Control, _) => Escape::Control,
            (Escape::Text, '\x07') => Escape::None,
            (Escape::Text, '\x1b') => Escape::Started,
            // No title has a line break: a device that never ends one must not
            // hide its errors and questions.
            (Escape::Text, '\n') => {
                self.escape = Escape::None;
                return false;
            }
            (Escape::Text, _) => Escape::Text,
        };
        true
    }

    /// Whether output can still be an answer to something we sent.
    fn listening(&self) -> bool {
        self.sent > 0 && matches!(self.state, State::Waiting | State::Ready | State::Paused)
    }

    fn inspect(&mut self) {
        if !self.listening() {
            return;
        }
        if self.vendor.is_error(&self.line) {
            self.stop(Stopped::Error(self.line.trim().to_owned()));
        } else {
            self.asked();
        }
    }

    /// A pager only holds back the rest of the output of a command, so it is
    /// told to go on. Any other question is for the user.
    fn asked(&mut self) {
        if self.vendor.is_pager(&self.line) {
            self.page = true;
            self.line.clear();
        } else if self.vendor.is_question(&self.line) {
            self.stop(Stopped::Question(self.line.trim().to_owned()));
        }
    }

    /// Returns the bytes to send now, if any.
    pub fn tick(&mut self, now: Instant) -> Option<Vec<u8>> {
        // Not once paused or stopped: the user has taken over.
        if self.page && matches!(self.state, State::Waiting | State::Ready) {
            self.page = false;
            self.state = State::Waiting;
            self.since = now;
            // The command has answered already; the prompt may follow on the
            // line where the pager stood.
            self.answered = true;
            return Some(b" ".to_vec());
        }
        if self.state == State::Waiting {
            let waited = now.saturating_duration_since(self.since);
            let prompt = self.answered && self.vendor.is_prompt(self.line.trim_start());
            match self.pace {
                Pace::Prompt { timeout } => {
                    if prompt {
                        self.advance();
                    } else if waited >= timeout {
                        self.stop(Stopped::NoPrompt);
                    }
                }
                Pace::Delay(delay) if waited >= delay => self.advance(),
                Pace::Delay(_) => {}
            }
        }
        if self.state != State::Ready {
            return None;
        }
        let mut bytes = self.lines.get(self.sent)?.clone().into_bytes();
        bytes.push(b'\r');
        self.sent += 1;
        self.state = State::Waiting;
        self.since = now;
        self.answered = false;
        self.line.clear();
        Some(bytes)
    }

    /// When `tick` wants to be called again without new output.
    pub fn deadline(&self) -> Option<Instant> {
        match (&self.state, self.pace) {
            (State::Waiting, Pace::Prompt { timeout }) => Some(self.since + timeout),
            (State::Waiting, Pace::Delay(delay)) => Some(self.since + delay),
            _ => None,
        }
    }

    /// The line just sent is finished with.
    fn advance(&mut self) {
        self.state = if self.sent >= self.lines.len() {
            State::Done
        } else {
            State::Ready
        };
    }

    fn stop(&mut self, why: Stopped) {
        if !self.finished() {
            self.state = State::Stopped(why);
        }
    }

    pub fn pause(&mut self) {
        if matches!(self.state, State::Ready | State::Waiting) {
            self.state = State::Paused;
        }
    }

    /// Go on where it was paused.
    pub fn resume(&mut self, now: Instant) {
        if self.state == State::Paused {
            if self.sent == 0 {
                self.state = State::Ready;
            } else {
                // Wait for the line already sent before sending the next.
                self.state = State::Waiting;
                self.since = now;
            }
        }
    }

    /// Never sends anything again.
    pub fn cancel(&mut self) {
        self.stop(Stopped::Cancelled);
    }

    pub fn disconnected(&mut self) {
        self.stop(Stopped::Disconnected);
    }
}
