//! The panel for sending lines one at a time.

use std::time::{Duration, Instant};

use egui::{ComboBox, Key, Modifiers, ScrollArea, Slider, TextEdit, Ui};
use linesender::{LineSender, Pace, State, Stopped, Vendor};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct LinePanel {
    pub open: bool,
    pub text: String,
    pub vendor: Vendor,
    /// Wait a fixed time instead of the prompt.
    pub fixed_delay: bool,
    pub delay_ms: u64,
    /// The line Ctrl+Enter sends next, counted from 0.
    pub next: usize,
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

    pub fn start(&mut self, now: Instant) {
        let pace = if self.fixed_delay {
            Pace::Delay(Duration::from_millis(self.delay_ms))
        } else {
            Pace::Prompt {
                timeout: PROMPT_TIMEOUT,
            }
        };
        // Lines already sent one by one are not sent again.
        let rest: String = self
            .text
            .lines()
            .skip(self.next)
            .map(|line| format!("{line}\n"))
            .collect();
        self.run = Some(LineSender::new(&rest, self.vendor, pace, now));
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
    pub fn ui(&mut self, ui: &mut Ui, live: bool) -> Option<Vec<u8>> {
        let mut single = None;
        let running = self.running();
        // Before the editor, which would otherwise add a new line.
        let step = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
        if step && live && !running {
            single = self.step();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Close").clicked() {
                if let Some(run) = &mut self.run {
                    run.cancel();
                }
                self.open = false;
            }
            ComboBox::from_id_salt("vendor")
                .selected_text(self.vendor.name())
                .show_ui(ui, |ui| {
                    for vendor in Vendor::ALL {
                        ui.selectable_value(&mut self.vendor, vendor, vendor.name());
                    }
                });
            ui.checkbox(&mut self.fixed_delay, "Fixed delay");
            if self.fixed_delay {
                ui.add(Slider::new(&mut self.delay_ms, 50..=10_000).suffix(" ms"));
            }
            match self.state() {
                Some(State::Ready | State::Waiting) => {
                    if ui.button("Pause").clicked() {
                        self.pause();
                    }
                }
                Some(State::Paused) => {
                    if ui.button("Resume").clicked()
                        && let Some(run) = &mut self.run
                    {
                        run.resume(Instant::now());
                    }
                }
                _ => {
                    let left = self.next < self.text.lines().count();
                    if ui
                        .add_enabled(live && left, egui::Button::new("Send all"))
                        .clicked()
                    {
                        self.start(Instant::now());
                    }
                }
            }
            if self.running()
                && ui.button("Stop").clicked()
                && let Some(run) = &mut self.run
            {
                run.cancel();
            }
            ui.label(self.summary());
        });
        ScrollArea::vertical().show(ui, |ui| {
            let editor = TextEdit::multiline(&mut self.text)
                .code_editor()
                .desired_width(f32::INFINITY)
                .hint_text("Ctrl+Enter sends one line")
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
    pub fn summary(&self) -> String {
        let total = self.text.lines().count();
        let Some(run) = &self.run else {
            return format!("Next: line {} of {total}", (self.next + 1).min(total));
        };
        let at = format!("{} of {} sent", run.sent(), run.total());
        match run.state() {
            State::Ready | State::Waiting => format!("Sending: {at}"),
            State::Paused => format!("Paused: {at}"),
            State::Done => format!("Done: {at}"),
            State::Stopped(why) => {
                let why = match why {
                    Stopped::Error(line) => format!("error: {line}"),
                    Stopped::Question(line) => format!("the device asks: {line}"),
                    Stopped::NoPrompt => "no prompt came back".to_owned(),
                    Stopped::Disconnected => "connection lost".to_owned(),
                    Stopped::Cancelled => "stopped by you".to_owned(),
                };
                format!("Stopped after {at}: {why}")
            }
        }
    }
}
