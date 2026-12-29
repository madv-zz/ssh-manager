//! The panel for sending lines one at a time.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use egui::{
    Checkbox, ComboBox, Event, Id, Key, Label, Modifiers, Rect, RichText, ScrollArea, Slider,
    TextEdit, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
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
    /// Lines that were unticked, by number; missing ones are sent.
    pub skipped: Vec<bool>,
    /// The text field of the panel, as last drawn.
    editor: Option<Id>,
    /// Where its cursor was last seen, in characters.
    cursor: usize,
    /// Put the cursor at the start of line `next` before the next frame.
    place: bool,
    /// This terminal has the keyboard.
    pub focused: bool,
    /// Other sessions follow this panel; sending all has to be confirmed.
    pub group: bool,
    pub asked: Vec<Asked>,
    run: Option<LineSender>,
    /// A number for every line, new when its text changes, unique among all
    /// panels.
    ids: Vec<u64>,
    /// The numbers of the lines this session has been sent.
    sent: HashSet<u64>,
    /// The numbers of the lines of the run, in its order.
    queued: Vec<u64>,
    /// The text of lines that were unticked, to know them again.
    left_out: HashSet<String>,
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
            skipped: Vec::new(),
            editor: None,
            cursor: 0,
            place: false,
            focused: true,
            group: false,
            asked: Vec::new(),
            run: None,
            ids: Vec::new(),
            sent: HashSet::new(),
            queued: Vec::new(),
            left_out: HashSet::new(),
        }
    }
}

impl LinePanel {
    /// Put a block in the panel and show it. Nothing is sent yet.
    pub fn load(&mut self, block: &str) {
        self.open = true;
        self.text = block.replace("\r\n", "\n");
        self.next = 0;
        self.place = true;
        self.skipped.clear();
        self.run = None;
        self.ids = self.text.lines().map(|_| fresh()).collect();
        self.sent.clear();
        self.left_out.clear();
    }

    /// Keep ticks with their lines after an edit. What was sent stays marked
    /// only while the lines keep their places; after a paste, or lines added
    /// or removed, the block is a new one.
    fn edited(&mut self, before: &str, pasted: bool) {
        let unticked = before.lines().zip(&self.skipped).filter(|&(_, &skip)| skip);
        self.left_out.extend(
            unticked
                .filter(|(line, _)| !line.trim().is_empty())
                .map(|(line, _)| line.to_owned()),
        );
        self.skipped = realign(before, &self.text, &self.skipped, &self.left_out);
        let old: Vec<&str> = before.lines().collect();
        let new: Vec<&str> = self.text.lines().collect();
        if pasted || old.len() != new.len() {
            self.sent.clear();
            self.ids = new.iter().map(|_| fresh()).collect();
            return;
        }
        self.ids.resize_with(old.len(), fresh);
        for (id, (old, new)) in self.ids.iter_mut().zip(old.iter().zip(&new)) {
            if old != new {
                *id = fresh();
            }
        }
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
        self.unsent()
            .iter()
            .map(|(_, line)| format!("{line}\n"))
            .collect()
    }

    /// The same with the number of every line. Lines already sent are not sent
    /// again; the cursor plays no part.
    pub fn unsent(&self) -> Vec<(u64, String)> {
        self.text
            .lines()
            .enumerate()
            .filter(|&(number, _)| self.sends(number) && !self.was_sent(number))
            .filter_map(|(number, line)| Some((*self.ids.get(number)?, line.to_owned())))
            .collect()
    }

    /// Another session sent this line here.
    pub fn mark(&mut self, line: u64) {
        self.sent.insert(line);
    }

    fn was_sent(&self, number: usize) -> bool {
        self.ids
            .get(number)
            .is_some_and(|id| self.sent.contains(id))
    }

    fn sends(&self, number: usize) -> bool {
        !self.skipped.get(number).copied().unwrap_or(false)
    }

    /// The first line from `next` that is ticked.
    fn upcoming(&self) -> Option<usize> {
        (self.next..self.text.lines().count()).find(|&number| self.sends(number))
    }

    pub fn start(&mut self, now: Instant) {
        let lines = self.unsent();
        self.start_with(&lines, self.fixed_delay, self.delay_ms, now);
    }

    /// Send lines that may be of another panel, whose text stays as it is. What
    /// this session already got is left out.
    pub fn start_with(
        &mut self,
        lines: &[(u64, String)],
        fixed: bool,
        delay_ms: u64,
        now: Instant,
    ) {
        let pace = if fixed {
            Pace::Delay(Duration::from_millis(delay_ms))
        } else {
            Pace::Prompt {
                timeout: PROMPT_TIMEOUT,
            }
        };
        let mut block = String::new();
        self.queued.clear();
        for (id, line) in lines.iter().filter(|(id, _)| !self.sent.contains(id)) {
            self.queued.push(*id);
            block.push_str(line);
            block.push('\n');
        }
        self.run = Some(LineSender::new(&block, self.vendor, pace, now));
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
        let run = self.run.as_mut()?;
        let bytes = run.tick(now)?;
        if let Some(&id) = self.queued.get(run.sent() - 1) {
            self.sent.insert(id);
            // Ctrl+Enter goes on after it.
            if let Some(number) = self.ids.iter().position(|&line| line == id) {
                self.next = number + 1;
            }
        }
        Some(bytes)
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

    /// Another session starts in another context: it has been sent nothing.
    pub fn new_session(&mut self) {
        self.disconnected();
        self.sent.clear();
        self.next = 0;
    }

    /// The next single line, and move on.
    fn step(&mut self) -> Option<(u64, Vec<u8>)> {
        let number = self.upcoming()?;
        let line = self.text.lines().nth(number)?;
        let mut bytes: Vec<u8> = line
            .chars()
            .filter(|&c| c == '\t' || !c.is_control())
            .collect::<String>()
            .into_bytes();
        bytes.push(b'\r');
        self.next = number + 1;
        let id = *self.ids.get(number)?;
        self.sent.insert(id);
        Some((id, bytes))
    }

    /// The next ticked line, from the top once past the end, taken out of the
    /// block as it is sent.
    fn take(&mut self) -> Option<(u64, Vec<u8>)> {
        if self.upcoming().is_none() {
            self.next = 0;
        }
        let number = self.upcoming()?;
        let single = self.step()?;
        let mut lines: Vec<&str> = self.text.lines().collect();
        lines.remove(number);
        let mut text = lines.join("\n");
        if self.text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        self.text = text;
        if number < self.skipped.len() {
            self.skipped.remove(number);
        }
        self.ids.remove(number);
        self.next = number;
        self.place = true;
        self.run = None;
        Some(single)
    }

    /// Draw the panel. Returns a single line to send now, with its number.
    pub fn ui(&mut self, ui: &mut Ui, live: bool, texts: &Texts) -> Option<(u64, Vec<u8>)> {
        let mut single = None;
        let running = self.running();
        // Before the editor, which would otherwise add a new line.
        // Not one typed in another text field, such as the send bar.
        let elsewhere = ui.ctx().text_edit_focused() && ui.memory(|m| m.focused()) != self.editor;
        let step = self.focused
            && !elsewhere
            && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
        if step && live && !running {
            single = self.step();
        }
        // Plain Enter in the block sends a line and takes it out; with Shift
        // it starts a new line as usual.
        let enter = live
            && !running
            && self.focused
            && self.editor.is_some()
            && ui.memory(|m| m.focused()) == self.editor
            && ui.input(|i| i.modifiers.is_none());
        if enter && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            single = self.take();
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
                    let left = !self.rest().is_empty();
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
        ScrollArea::vertical().show(ui, |ui| self.editor(ui, running, texts));
        single
    }

    /// The text, with a tick box before every line.
    fn editor(&mut self, ui: &mut Ui, running: bool, texts: &Texts) {
        ui.horizontal_top(|ui| {
            let side = ui.spacing().icon_width;
            let left = ui.cursor().min.x;
            // The box, then the mark of a sent line.
            ui.add_space(2.0 * side);
            let before = self.text.clone();
            let pasted = ui.input(|i| {
                let paste = |event: &Event| matches!(event, Event::Paste(_));
                i.events.iter().any(paste)
            });
            if self.place
                && let Some(id) = self.editor
                && let Some(mut state) = TextEdit::load_state(ui.ctx(), id)
            {
                let at = self
                    .text
                    .split_inclusive('\n')
                    .take(self.next)
                    .map(|line| line.chars().count())
                    .sum();
                let cursor = egui::text::CCursorRange::one(egui::text::CCursor::new(at));
                state.cursor.set_char_range(Some(cursor));
                state.store(ui.ctx(), id);
                self.cursor = at;
                self.place = false;
            }
            let output = TextEdit::multiline(&mut self.text)
                .code_editor()
                .desired_width(f32::INFINITY)
                .hint_text(texts.line_hint)
                // What is being sent cannot change underneath.
                .interactive(!running)
                .show(ui);
            self.editor = Some(output.response.id);
            if output.response.changed() {
                self.edited(&before, pasted);
            }
            // A click, typing or an arrow key chooses the line to send next: the
            // one the cursor is on.
            if let Some(range) = output.cursor_range {
                let at = range.primary.index;
                if pasted && output.response.changed() {
                    // A pasted block is sent from its first line.
                    self.next = 0;
                    self.place = true;
                    self.run = None;
                    ui.ctx().request_repaint();
                } else if at != self.cursor || output.response.clicked() {
                    self.next = self.text.chars().take(at).filter(|&c| c == '\n').count();
                    self.cursor = at;
                    self.run = None;
                }
            }
            // A wrapped line has one box, at its first row.
            let count = self.text.lines().count();
            self.skipped.resize(count, false);
            let mut number = 0;
            let mut first = true;
            for row in &output.galley.rows {
                if first && number < count {
                    let top = output.galley_pos.y + row.pos.y;
                    let area = Rect::from_min_size(pos2(left, top), vec2(side, row.size.y));
                    let mut send = !self.skipped[number];
                    let response = ui
                        .add_enabled_ui(!running, |ui| {
                            ui.put(area, Checkbox::without_text(&mut send))
                        })
                        .inner;
                    let label = fill(texts.send_line, &[&(number + 1).to_string()]);
                    response.widget_info(|| {
                        WidgetInfo::selected(WidgetType::Checkbox, !running, send, &label)
                    });
                    if response.changed() {
                        self.skipped[number] = !send;
                        if send && let Some(line) = self.text.lines().nth(number) {
                            self.left_out.remove(line);
                        }
                        self.run = None;
                    }
                    if self.was_sent(number) {
                        let area = area.translate(vec2(side, 0.0));
                        let mark = ui.put(area, Label::new(RichText::new("\u{2714}").weak()));
                        let label = fill(texts.line_sent, &[&(number + 1).to_string()]);
                        mark.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &label));
                    }
                }
                first = row.ends_with_newline;
                number += usize::from(row.ends_with_newline);
            }
        });
    }

    /// Where things stand, in words.
    pub fn summary(&self, texts: &Texts) -> String {
        let total = self.text.lines().count();
        let Some(run) = &self.run else {
            let next = self.upcoming().map_or(total, |number| number + 1);
            let next = next.to_string();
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

/// Keep each tick with its line while the text is edited. An unticked line must
/// never silently become a ticked one: when in doubt it stays unticked.
fn realign(before: &str, after: &str, skipped: &[bool], left_out: &HashSet<String>) -> Vec<bool> {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let flag = |number: usize| skipped.get(number).copied().unwrap_or(false);
    let (head, tail) = unchanged(&old, &new);
    // Split, joined or rewritten: one unticked line leaves all of them out.
    let changed = (head..old.len() - tail).any(flag);
    let copies = |lines: &[&str], line: &str| lines.iter().filter(|&&l| l == line).count();
    (0..new.len())
        .map(|number| {
            let line = new[number];
            let here = if number < head {
                flag(number)
            } else if number >= new.len() - tail {
                flag(number + old.len() - new.len())
            } else {
                changed
            };
            // Put back, copied or one of several removed: which is which is
            // not known.
            here || (left_out.contains(line) && copies(&old, line) != copies(&new, line))
        })
        .collect()
}

/// How many lines at the start and at the end an edit left as they were.
fn unchanged(old: &[&str], new: &[&str]) -> (usize, usize) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (head, tail)
}

fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn vendor_name(vendor: Vendor, texts: &Texts) -> &'static str {
    match vendor {
        Vendor::Other => texts.other,
        named => named.name(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use linesender::Vendor;

    use super::{LinePanel, realign};
    use crate::lang::ENGLISH;

    #[test]
    fn a_tick_stays_with_its_line() {
        let skipped = [false, true, false];
        let same = |after: &str| realign("a\nb\nc", after, &skipped, &Default::default());
        assert_eq!(same("new\na\nb\nc"), [false, false, true, false]);
        assert_eq!(same("b\nc"), [true, false]);
        assert_eq!(same("a\nbee\nc"), [false, true, false]);
        assert_eq!(same("a\nb\nc\nd"), [false, true, false, false]);
    }

    #[test]
    fn unticked_lines_are_not_sent() {
        let mut panel = LinePanel::default();
        panel.load("a\nb\nc\n");
        panel.skipped = vec![true, false, true];
        assert_eq!(panel.rest(), "b\n");
        assert_eq!(panel.step().map(|s| s.1), Some(b"b\r".to_vec()));
        assert_eq!(panel.step(), None);
    }

    #[test]
    fn the_cursor_does_not_cut_what_send_all_sends() {
        let mut panel = LinePanel::default();
        panel.load("a\nb\nc\n");
        // Where editing or a click leaves it: on the last line.
        panel.next = 2;
        assert_eq!(panel.rest(), "a\nb\nc\n");
        assert_eq!(panel.step().map(|s| s.1), Some(b"c\r".to_vec()));
        // One sent by hand is not sent again.
        assert_eq!(panel.rest(), "a\nb\n");
    }

    #[test]
    fn after_an_error_what_was_sent_stays_sent() {
        let now = Instant::now();
        let mut panel = LinePanel {
            vendor: Vendor::Huawei,
            ..LinePanel::default()
        };
        panel.load("a\nb\nc\n");
        panel.start(now);
        assert_eq!(panel.tick(now), Some(b"a\r".to_vec()));
        panel.output(b"a\r\nError: wrong\r\n");
        assert!(!panel.running());
        assert_eq!(panel.rest(), "b\nc\n");
        assert_eq!(panel.next, 1);
        // Also when unticked and ticked again.
        panel.skipped = vec![true, false, false];
        panel.skipped = vec![false, false, false];
        assert_eq!(panel.rest(), "b\nc\n");
        // A changed line is a new one.
        let before = std::mem::replace(&mut panel.text, "a2\nb\nc\n".to_owned());
        panel.edited(&before, false);
        assert_eq!(panel.rest(), "a2\nb\nc\n");
        panel.load("a\nb\nc\n");
        assert_eq!(panel.rest(), "a\nb\nc\n");
    }

    #[test]
    fn an_unticked_line_is_not_ticked_by_an_edit() {
        let after = |start: &str, skipped: &[bool], edits: &[&str]| {
            let mut panel = LinePanel::default();
            panel.load(start);
            panel.skipped = skipped.to_vec();
            for &text in edits {
                let before = std::mem::replace(&mut panel.text, text.to_owned());
                panel.edited(&before, false);
            }
            panel.skipped
        };
        // Select all, delete, undo.
        let undone = after("a\nb\nc", &[false, true, false], &["", "a\nb\nc"]);
        assert_eq!(undone, [false, true, false]);
        // Split and joined.
        assert_eq!(after("ab cd", &[true], &["ab\n cd"]), [true, true]);
        assert_eq!(after("a\nb", &[false, true], &["ab"]), [true]);
        // Duplicated, and one of two equal lines removed.
        let doubled = after("a\nx\nc", &[false, true, false], &["a\nx\nx\nc"]);
        assert_eq!(doubled, [false, true, true, false]);
        assert_eq!(after("q\nq", &[false, true], &["q"]), [true]);
    }

    #[test]
    fn a_new_block_does_not_inherit_what_was_sent() {
        let edit = |panel: &mut LinePanel, text: &str| {
            let before = std::mem::replace(&mut panel.text, text.to_owned());
            panel.edited(&before, false);
        };
        let sent = || {
            let mut panel = LinePanel::default();
            panel.load("a\nb\n");
            panel.step();
            panel.next = 0;
            panel
        };
        // Deleted and pasted again.
        let mut panel = sent();
        edit(&mut panel, "");
        edit(&mut panel, "a\nb\n");
        assert_eq!(panel.rest(), "a\nb\n");
        // A line added or removed.
        let mut panel = sent();
        edit(&mut panel, "a\nb\nc\n");
        assert_eq!(panel.rest(), "a\nb\nc\n");
        // As many lines: only a changed one is new.
        let mut panel = sent();
        edit(&mut panel, "a\nbee\n");
        assert_eq!(panel.rest(), "bee\n");
        edit(&mut panel, "x\nbee\n");
        edit(&mut panel, "a\nbee\n");
        assert_eq!(panel.rest(), "a\nbee\n");
        // A paste, also over as many lines.
        let mut panel = sent();
        let before = panel.text.clone();
        panel.edited(&before, true);
        assert_eq!(panel.rest(), "a\nb\n");
    }

    #[test]
    fn sent_lines_are_marked() {
        let mut panel = LinePanel::default();
        panel.load("a\nb\n");
        panel.step();
        let mut harness = Harness::new_ui_state(
            |ui, panel: &mut LinePanel| {
                panel.ui(ui, true, &ENGLISH);
            },
            panel,
        );
        harness.run();
        harness.get_by_label("Line 1 was sent");
        assert!(harness.query_by_label("Line 2 was sent").is_none());
    }

    #[test]
    fn a_click_on_the_box_leaves_the_line_out() {
        let mut panel = LinePanel::default();
        panel.load("a\nb\nc\n");
        let mut harness = Harness::new_ui_state(
            |ui, panel: &mut LinePanel| {
                panel.ui(ui, true, &ENGLISH);
            },
            panel,
        );
        harness.run();
        harness.get_by_label("Send line 2").click();
        harness.run();
        assert_eq!(harness.state().rest(), "a\nc\n");
    }
}
