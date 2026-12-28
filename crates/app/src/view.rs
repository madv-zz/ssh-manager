//! Drawing the terminal.

use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use highlight::{Colour, Highlighter};
use termscreen::{Rgb, Terminal};

use crate::prefs::terminal_style;

const FONT_SIZE: f32 = 14.0;

fn font(ui: &Ui) -> FontId {
    let chosen = ui.style().text_styles.get(&terminal_style()).cloned();
    chosen.unwrap_or_else(|| FontId::monospace(FONT_SIZE))
}
pub fn color(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

/// The size of one character cell.
pub fn cell(ui: &Ui) -> Vec2 {
    let font = font(ui);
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

/// The cursor is a filled block while the terminal takes the keys, and an
/// outline otherwise.
pub fn draw(ui: &Ui, terminal: &Terminal, highlighter: Option<&Highlighter>, has_keys: bool) {
    let size = cell(ui);
    let origin = ui.min_rect().min;
    let font = font(ui);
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
            if background != terminal.theme().background {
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
    // Words are coloured by painting over them; the text itself, and so what
    // is copied or logged, stays as it came.
    if let Some(highlighter) = highlighter {
        for row in 0..terminal.rows() {
            let line = terminal.row_text(row);
            // Only where every byte is one cell.
            if !line.is_ascii() {
                continue;
            }
            for span in highlighter.spans(&line) {
                let number = match span.colour {
                    Colour::Red => 1,
                    Colour::Green => 2,
                    Colour::Yellow => 3,
                    Colour::Blue => 4,
                    Colour::Magenta => 5,
                    Colour::Cyan => 6,
                };
                painter.text(
                    at(span.start, row),
                    Align2::LEFT_TOP,
                    &line[span.start..span.end],
                    font.clone(),
                    color(terminal.theme().basic(number)),
                );
            }
        }
    }
    if let Some((column, row)) = terminal.cursor() {
        let area = Rect::from_min_size(at(column, row), size);
        let fill = color(terminal.theme().foreground);
        if !has_keys {
            painter.rect_stroke(area, 0.0, Stroke::new(1.0_f32, fill), StrokeKind::Inside);
            return;
        }
        let line = terminal.row_text(row);
        // The character under the block is written again, where its place is
        // certain; otherwise the block lets it show through.
        if line.is_ascii() {
            painter.rect_filled(area, 0.0, fill);
            if let Some(under) = line.get(column..=column) {
                let background = color(terminal.theme().background);
                painter.text(area.min, Align2::LEFT_TOP, under, font, background);
            }
        } else {
            painter.rect_filled(area, 0.0, fill.gamma_multiply(0.5));
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::Shape;
    use egui_kittest::Harness;
    use termscreen::Terminal;

    /// Whether the cursor is painted full, and whether only its edge.
    fn painted(has_keys: bool) -> (bool, bool) {
        let terminal = Terminal::new(20, 3, 0);
        let foreground = super::color(terminal.theme().foreground);
        let mut harness = Harness::new_ui(move |ui| super::draw(ui, &terminal, None, has_keys));
        harness.run();
        let shapes = &harness.output().shapes;
        let rects = shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) => Some(rect),
            _ => None,
        });
        let full = rects.clone().any(|rect| rect.fill == foreground);
        let edge = rects.clone().any(|rect| rect.stroke.color == foreground);
        (full, edge)
    }

    #[test]
    fn the_cursor_is_full_only_with_the_keys() {
        assert_eq!(painted(true), (true, false));
        assert_eq!(painted(false), (false, true));
    }
}
