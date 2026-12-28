//! The panel for sending lines one at a time.

use std::time::{Duration, Instant};

use egui::{ComboBox, Key, Modifiers, ScrollArea, Slider, TextEdit, Ui};
use linesender::{LineSender, Pace, State, Stopped, Vendor};

use crate::lang::{Texts, fill};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// What the user asked of a panel that sends to several sessions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    SendAll,
    Pause,
    Resume,
    Stop,
}

pub struct LinePanel {
    pub open: bool,
    pub text: String,
    pub vendor: Vendor,
    /// Wait a fixed time instead of the prompt.
    pub fixed_delay: bool,
    pub delay_ms: u64,
    /// The line Ctrl+Enter sends next, counted from 0.
    pub next: usize,
    /// This terminal has the keyboard.
    pub focused: bool,
    /// Other sessions follow this panel; sending all has to be confirmed.
    pub group: bool,
    pub asked: Vec<Asked>,
    run: Option<LineSender>,
}

impl Default for LinePanel {
    fn default() -> Self {
        Self {
            open: false,
            text: String::new(),
            vendor: Vendor::Other,
            fixed_delay: false,
            delay_ms: 500,
            next: 0,
            focused: true,
            group: false,
            asked: Vec::new(),
            run: None,
        }
    }
}

impl LinePanel {
    /// Put a block in the panel and show it. Nothing is sent yet.
    pub fn load(&mut self, block: &str) {
        self.open = true;
        self.text = block.replace("\r\n", "\n");
        self.next = 0;
        self.run = None;
    }

    /// A run that can still send something.
    pub fn running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.finished())
    }

    pub fn state(&self) -> Option<&State> {
        self.run.as_ref().map(LineSender::state)
    }

    /// The lines that sending all would send.
    pub fn rest(&self) -> String {
        // Lines already sent one by one are not sent again.
        self.text
            .lines()
            .skip(self.next)
            .map(|line| format!("{line}\n"))
            .collect()
    }

    pub fn start(&mut self, now: Instant) {
        let rest = self.rest();
        self.start_with(&rest, self.fixed_delay, self.delay_ms, now);
    }

    /// Send a block that is not the text of this panel, which stays as it is.
    pub fn start_with(&mut self, block: &str, fixed: bool, delay_ms: u64, now: Instant) {
        let pace = if fixed {
            Pace::Delay(Duration::from_millis(delay_ms))
        } else {
            Pace::Prompt {
                timeout: PROMPT_TIMEOUT,
            }
        };
        self.run = Some(LineSender::new(block, self.vendor, pace, now));
    }

    pub fn cancel(&mut self) {
        if let Some(run) = &mut self.run {
            run.cancel();
        }
    }

    /// Do what was asked of the panel that leads.
    pub fn follow(&mut self, asked: Asked) {
        match asked {
            // Starting waits for the confirmation.
            Asked::SendAll => {}
            Asked::Pause => self.pause(),
            Asked::Resume => {
                if let Some(run) = &mut self.run {
                    run.resume(Instant::now());
                }
            }
            Asked::Stop => self.cancel(),
        }
    }

    fn ask(&mut self, asked: Asked) {
        if self.group {
            self.asked.push(asked);
        }
    }

    pub fn output(&mut self, bytes: &[u8]) {
        if let Some(run) = &mut self.run {
            run.output(bytes);
        }
    }

    pub fn tick(&mut self, now: Instant) -> Option<Vec<u8>> {
        self.run.as_mut()?.tick(now)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.run.as_ref()?.deadline()
    }

    pub fn pause(&mut self) {
        if let Some(run) = &mut self.run {
            run.pause();
        }
    }

    pub fn disconnected(&mut self) {
        if let Some(run) = &mut self.run {
            run.disconnected();
        }
    }

    /// The next single line, and move on.
    fn step(&mut self) -> Option<Vec<u8>> {
        let line = self.text.lines().nth(self.next)?;
        let mut bytes: Vec<u8> = line
            .chars()
            .filter(|&c| c == '\t' || !c.is_control())
            .collect::<String>()
            .into_bytes();
        bytes.push(b'\r');
        self.next += 1;
        Some(bytes)
    }

    /// Draw the panel. Returns a single line to send now.
    pub fn ui(&mut self, ui: &mut Ui, live: bool, texts: &Texts) -> Option<Vec<u8>> {
        let mut single = None;
        let running = self.running();
        // Before the editor, which would otherwise add a new line.
        let step = self.focused && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
        if step && live && !running {
            single = self.step();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(texts.close).clicked() {
                self.cancel();
                self.ask(Asked::Stop);
                self.open = false;
            }
            ComboBox::from_id_salt("vendor")
                .selected_text(vendor_name(self.vendor, texts))
                .show_ui(ui, |ui| {
                    for vendor in Vendor::ALL {
                        let name = vendor_name(vendor, texts);
                        ui.selectable_value(&mut self.vendor, vendor, name);
                    }
                });
            ui.checkbox(&mut self.fixed_delay, texts.fixed_delay);
            if self.fixed_delay {
                ui.add(Slider::new(&mut self.delay_ms, 50..=10_000).suffix(" ms"));
            }
            match self.state() {
                Some(State::Ready | State::Waiting) => {
                    if ui.button(texts.pause).clicked() {
                        self.pause();
                        self.ask(Asked::Pause);
                    }
                }
                Some(State::Paused) => {
                    if ui.button(texts.resume).clicked() {
                        self.follow(Asked::Resume);
                        self.ask(Asked::Resume);
                    }
                }
                _ => {
                    let left = self.next < self.text.lines().count();
                    if ui
                        .add_enabled(live && left, egui::Button::new(texts.send_all))
                        .clicked()
                    {
                        if self.group {
                            self.asked.push(Asked::SendAll);
                        } else {
                            self.start(Instant::now());
                        }
                    }
                }
            }
            if self.running() && ui.button(texts.stop).clicked() {
                self.cancel();
                self.ask(Asked::Stop);
            }
            ui.label(self.summary(texts));
        });
        ScrollArea::vertical().show(ui, |ui| {
            let editor = TextEdit::multiline(&mut self.text)
                .code_editor()
                .desired_width(f32::INFINITY)
                .hint_text(texts.line_hint)
                // What is being sent cannot change underneath.
                .interactive(!running);
            let output = editor.show(ui);
            // A click or an arrow key chooses the line to send next.
            if (output.response.clicked() || output.response.changed())
                && let Some(range) = output.cursor_range
            {
                let at = range.primary.index;
                self.next = self.text.chars().take(at).filter(|&c| c == '\n').count();
                self.run = None;
            }
        });
        single
    }

    /// Where things stand, in words.
    pub fn summary(&self, texts: &Texts) -> String {
        let total = self.text.lines().count();
        let Some(run) = &self.run else {
            let next = (self.next + 1).min(total).to_string();
            return fill(texts.next_line, &[&next, &total.to_string()]);
        };
        let at = fill(
            texts.sent_of,
            &[&run.sent().to_string(), &run.total().to_string()],
        );
        match run.state() {
            State::Ready | State::Waiting => fill(texts.sending, &[&at]),
            State::Paused => fill(texts.paused, &[&at]),
            State::Done => fill(texts.done, &[&at]),
            State::Stopped(why) => {
                let why = match why {
                    Stopped::Error(line) => fill(texts.device_error, &[line]),
                    Stopped::Question(line) => fill(texts.device_asks, &[line]),
                    Stopped::NoPrompt => texts.no_prompt.to_owned(),
                    Stopped::Disconnected => texts.connection_lost.to_owned(),
                    Stopped::Cancelled => texts.stopped_by_you.to_owned(),
                };
                fill(texts.stopped, &[&at, &why])
            }
        }
    }
}

fn vendor_name(vendor: Vendor, texts: &Texts) -> &'static str {
    match vendor {
        Vendor::Other => texts.other,
        named => named.name(),
    }
}
