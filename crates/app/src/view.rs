//! Drawing the terminal.

use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use term::{Rgb, Terminal};

const FONT_SIZE: f32 = 14.0;
pub const BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
const CURSOR: Color32 = Color32::from_rgb(0xd0, 0xd0, 0xd0);

fn color(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

/// The size of one character cell.
pub fn cell(ui: &Ui) -> Vec2 {
    let font = FontId::monospace(FONT_SIZE);
    ui.ctx()
        .fonts_mut(|fonts| Vec2::new(fonts.glyph_width(&font, 'M'), fonts.row_height(&font)))
}

/// How many columns and rows fit in the remaining space.
pub fn fitting(ui: &Ui) -> (usize, usize) {
    let (cell, space) = (cell(ui), ui.available_size());
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small positive number of cells"
    )]
    let count = |space: f32, cell: f32| (space / cell).floor().max(1.0) as usize;
    (count(space.x, cell.x), count(space.y, cell.y))
}

pub fn draw(ui: &Ui, terminal: &Terminal) {
    let size = cell(ui);
    let origin = ui.min_rect().min;
    let font = FontId::monospace(FONT_SIZE);
    let painter = ui.painter();
    #[allow(clippy::cast_precision_loss, reason = "a column or row number")]
    let at = |column: usize, row: usize| -> Pos2 {
        origin + Vec2::new(column as f32 * size.x, row as f32 * size.y)
    };
    for row in 0..terminal.rows() {
        for run in terminal.runs(row) {
            let area = Rect::from_min_max(at(run.column, row), at(run.column + run.width, row + 1));
            // A selection swaps the two colours.
            let (foreground, background) = if run.selected {
                (run.background, run.foreground)
            } else {
                (run.foreground, run.background)
            };
            if background != term::BACKGROUND {
                painter.rect_filled(area, 0.0, color(background));
            }
            let foreground = color(foreground);
            if run.underline {
                painter.hline(
                    area.x_range(),
                    area.bottom() - 1.0,
                    Stroke::new(1.0_f32, foreground),
                );
            }
            if !run.text.trim().is_empty() {
                painter.text(
                    area.min,
                    Align2::LEFT_TOP,
                    run.text,
                    font.clone(),
                    foreground,
                );
            }
        }
    }
    if let Some((column, row)) = terminal.cursor() {
        let area = Rect::from_min_size(at(column, row), size);
        painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, CURSOR), StrokeKind::Inside);
    }
}
