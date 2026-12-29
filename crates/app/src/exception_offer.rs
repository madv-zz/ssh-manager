//! The button under a terminal that adds the exception a connection asked for.
//! An exception always has a reason and an end date.

use egui::{Button, Key, Modifiers, TextEdit, Ui};

use crate::date;
use crate::lang::{Texts, fill};
use crate::storage::Exception;

/// How long an exception is proposed for.
const PROPOSED_DAYS: u64 = 180;

pub struct Offer {
    /// The name the exception will be for.
    host: String,
    /// The old algorithms that were not used.
    algorithms: Vec<String>,
    open: bool,
    /// The reason field takes the keys once, when it appears.
    focus: bool,
    reason: String,
    until: String,
}

pub enum Answer {
    Waiting,
    Dismissed,
    Add(Exception),
}

impl Offer {
    /// None when the name would be read as a pattern: the exception would then
    /// cover more than this host.
    pub fn new(host: &str, algorithms: &[String]) -> Option<Self> {
        let plain = !host.is_empty()
            && !host.starts_with("tag:")
            && !host.contains(|c: char| {
                c.is_whitespace() || c.is_control() || matches!(c, ',' | '*' | '?' | '!')
            });
        plain.then(|| Self {
            host: host.to_owned(),
            algorithms: algorithms.to_vec(),
            open: false,
            focus: false,
            reason: String::new(),
            until: date::date(date::now() + PROPOSED_DAYS * 24 * 60 * 60),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn ui(&mut self, ui: &mut Ui, texts: &Texts) -> Answer {
        let mut answer = Answer::Waiting;
        ui.horizontal_wrapped(|ui| {
            let algorithms = self.algorithms.join(", ");
            let what = fill(texts.offer_exception, &[&self.host, &algorithms]);
            ui.colored_label(ui.visuals().warn_fg_color, what);
            if !self.open && ui.button(texts.offer_allow).clicked() {
                self.open = true;
                self.focus = true;
            }
            if !self.open && ui.button(texts.close).clicked() {
                answer = Answer::Dismissed;
            }
        });
        if !self.open {
            return answer;
        }
        ui.horizontal_wrapped(|ui| {
            let reason = ui.add(
                TextEdit::singleline(&mut self.reason)
                    .hint_text(texts.exception_reason)
                    .desired_width(240.0),
            );
            if std::mem::take(&mut self.focus) || ui.memory(|m| m.focused().is_none()) {
                reason.request_focus();
            }
            let until = ui.add(
                TextEdit::singleline(&mut self.until)
                    .hint_text(texts.exception_until)
                    .desired_width(140.0),
            );
            // Enter leaves a field and the terminal takes the keys again in the
            // same frame: it must not get this one.
            if reason.lost_focus() || until.lost_focus() {
                ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            }
            let complete = !self.reason.trim().is_empty()
                && date::is_date(&self.until)
                && self.until >= date::date(date::now());
            if ui
                .add_enabled(complete, Button::new(texts.offer_add))
                .clicked()
            {
                answer = Answer::Add(Exception {
                    hosts: self.host.clone(),
                    reason: self.reason.trim().to_owned(),
                    until: self.until.clone(),
                    algorithms: self.algorithms.clone(),
                });
            }
            if ui.button(texts.cancel).clicked() {
                answer = Answer::Dismissed;
            }
        });
        answer
    }
}
