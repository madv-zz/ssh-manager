//! Selecting, copying, scrolling and asking for a paste with the mouse.

use egui::{PointerButton, Pos2, Response, Ui, Vec2, ViewportCommand};
use termscreen::{Selecting, Terminal};

use crate::prefs::Prefs;

/// The cell under a point, and whether it is on the right half of that cell.
pub fn cell_at(position: Pos2, origin: Pos2, cell: Vec2) -> (usize, usize, bool) {
    let offset = (position - origin).max(Vec2::ZERO);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "not negative, and clamped by the terminal"
    )]
    let index = |value: f32, size: f32| (value / size) as usize;
    let right = (offset.x / cell.x).fract() > 0.5;
    (index(offset.x, cell.x), index(offset.y, cell.y), right)
}

/// Handle the mouse over the terminal. Returns true when a paste was asked
/// from the window system; it arrives later as an event.
pub fn handle(
    ui: &Ui,
    response: &Response,
    terminal: &mut Terminal,
    cell: Vec2,
    wheel: &mut f32,
    prefs: Prefs,
) -> bool {
    let at = |position| cell_at(position, response.rect.min, cell);
    let mut finished = false;

    // Where the button went down, not where the drag was first noticed.
    if response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let (column, row, right) = at(origin);
        terminal.select_from(column, row, right, Selecting::Characters);
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some(position) = response.interact_pointer_pos()
    {
        let (column, row, right) = at(position);
        terminal.select_to(column, row, right);
    }
    finished |= response.drag_stopped_by(PointerButton::Primary);

    if let Some(position) = response.interact_pointer_pos() {
        let (column, row, right) = at(position);
        let what = if response.triple_clicked() {
            Some(Selecting::Lines)
        } else if response.double_clicked() {
            Some(Selecting::Words)
        } else {
            None
        };
        if let Some(what) = what {
            terminal.select_from(column, row, right, what);
            finished = true;
        } else if response.clicked() {
            terminal.clear_selection();
        }
    }
    if finished
        && prefs.profile.copy_on_select()
        && let Some(text) = terminal.selected_text()
    {
        ui.ctx().copy_text(text);
    }

    if response.hovered() {
        *wheel += ui.input(|i| i.smooth_scroll_delta().y);
        #[allow(clippy::cast_possible_truncation, reason = "a few lines at a time")]
        let lines = (*wheel / cell.y) as i32;
        if lines != 0 {
            #[allow(clippy::cast_precision_loss, reason = "a few lines at a time")]
            let used = lines as f32 * cell.y;
            *wheel -= used;
            terminal.scroll(lines);
        }
    }

    let mut paste = (prefs.profile.right_click_pastes() && response.secondary_clicked())
        || (prefs.profile.middle_click_pastes() && response.middle_clicked());
    if !prefs.profile.right_click_pastes() {
        let texts = prefs.texts();
        response.context_menu(|ui| {
            let selected = terminal.selected_text();
            let copy = egui::Button::new(texts.copy);
            if ui.add_enabled(selected.is_some(), copy).clicked()
                && let Some(text) = selected
            {
                ui.ctx().copy_text(text);
            }
            paste |= ui.button(texts.paste).clicked();
        });
    }
    if paste {
        ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
    }
    paste
}
