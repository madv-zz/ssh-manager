//! Below the terminals: the stored commands as buttons, and a bar that sends
//! one line to the session in front, and so to the ticked ones with it.

use egui::{Panel, RichText, TextEdit, Ui, WidgetInfo, WidgetType};

use crate::lang::{Texts, fill};
use crate::multi::Sent;
use crate::storage::Snippet;
use crate::workspace::{PRODUCTION, Workspace};

impl Workspace {
    pub(crate) fn quick_bars(&mut self, ui: &mut Ui, texts: &Texts) {
        if self.tabs.is_empty() {
            return;
        }
        Panel::bottom("sendbar").show_inside(ui, |ui| self.send_bar(ui, texts));
        let commands: Vec<Snippet> = self.storage.as_ref().map_or_else(Vec::new, |storage| {
            let data = &storage.data;
            let shared = &data.shared_commands.accepted;
            data.snippets.iter().chain(shared).cloned().collect()
        });
        if !commands.is_empty() {
            Panel::bottom("commandbar")
                .show_inside(ui, |ui| self.command_bar(ui, &commands, texts));
        }
    }

    /// A button fills the line panel; nothing reaches a host before the user
    /// sends it from there.
    fn command_bar(&mut self, ui: &mut Ui, commands: &[Snippet], texts: &Texts) {
        // With an empty pane in front there is no tab to fill.
        if self.panes.focused_empty() {
            ui.disable();
        }
        ui.horizontal_wrapped(|ui| {
            for command in commands {
                let button = ui.small_button(&command.name);
                // Told apart from the button in the window of the commands.
                let label = fill(texts.to_panel, &[&command.name]);
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
                if button.on_hover_text(&command.text).clicked()
                    && let Some(tab) = self.tabs.get_mut(self.active)
                {
                    // Fields are filled in in the window of the commands.
                    if command.text.contains("{{") {
                        self.commands.open = true;
                    } else {
                        tab.view.lines.load(&command.text);
                    }
                }
            }
        });
    }

    fn send_bar(&mut self, ui: &mut Ui, texts: &Texts) {
        // With an empty pane in front nothing says where a line would go.
        let target = self
            .tabs
            .get(self.active)
            .filter(|_| !self.panes.focused_empty());
        let hint = match target {
            Some(tab) if tab.production => {
                let named = fill(texts.production, &[&tab.title]);
                RichText::new(format!("{named}. {}", texts.send_bar)).color(PRODUCTION)
            }
            Some(tab) => RichText::new(format!("{}. {}", tab.title, texts.send_bar)),
            None => RichText::new(texts.no_session),
        };
        let production = target.filter(|tab| tab.production);
        let field = ui
            .horizontal(|ui| {
                // The hint is gone at the first character typed; this stays.
                if let Some(tab) = production {
                    let named = fill(texts.send_to_production, &[&tab.title]);
                    ui.label(RichText::new(named).strong().color(PRODUCTION));
                }
                ui.add_enabled(
                    target.is_some(),
                    TextEdit::singleline(&mut self.sending)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
        field.widget_info(|| WidgetInfo::labeled(WidgetType::TextEdit, true, texts.send_bar));
        if !(field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            return;
        }
        // Stay in the bar for the next line.
        field.request_focus();
        let Some(view) = self.tabs.get_mut(self.active).map(|tab| &mut tab.view) else {
            return;
        };
        // Not past a question that still waits for its answer.
        if view.ended || view.multi.blocked || view.question.is_some() {
            return;
        }
        let mut bytes: Vec<u8> = std::mem::take(&mut self.sending)
            .chars()
            .filter(|&c| c == '\t' || !c.is_control())
            .collect::<String>()
            .into_bytes();
        bytes.push(b'\r');
        // Typing by hand and sending lines do not mix.
        view.lines.pause();
        view.repeat(Sent::Typed(bytes.clone()));
        view.send_line(bytes);
    }
}
