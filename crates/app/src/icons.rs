//! Small drawn icons, so that no icon font or picture is needed.

use egui::{
    Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, WidgetType, pos2, vec2,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Icon {
    New,
    Break,
    Files,
    Tunnels,
    Lines,
    SplitRight,
    SplitDown,
    ClosePane,
    Folder,
    /// A router or switch.
    Network,
    Server,
    Screen,
    Serial,
    Tools,
    Help,
}

const GREEN: Color32 = Color32::from_rgb(47, 158, 68);
const BLUE: Color32 = Color32::from_rgb(51, 139, 224);
const ORANGE: Color32 = Color32::from_rgb(232, 137, 12);
const RED: Color32 = Color32::from_rgb(214, 62, 62);
const GREY: Color32 = Color32::from_rgb(134, 142, 150);

impl Icon {
    fn colour(self) -> Color32 {
        match self {
            Self::New | Self::Tunnels | Self::Network => GREEN,
            Self::Lines | Self::SplitRight | Self::SplitDown | Self::Help => BLUE,
            Self::Files | Self::Folder | Self::Screen => ORANGE,
            Self::Break | Self::ClosePane => RED,
            Self::Server | Self::Serial | Self::Tools => GREY,
        }
    }

    /// Draw in a square; the shapes are given on a grid of sixteen.
    pub fn paint(self, painter: &Painter, area: Rect) {
        let unit = area.width() / 16.0;
        let at = |x: f32, y: f32| -> Pos2 { area.min + vec2(x, y) * unit };
        let colour = self.colour();
        let pen = Stroke::new(1.4 * unit, colour);
        let line = |points: &[(f32, f32)]| {
            let points = points.iter().map(|&(x, y)| at(x, y)).collect();
            painter.line(points, pen);
        };
        let frame = |x: f32, y: f32, width: f32, height: f32| {
            let rect = Rect::from_min_size(at(x, y), vec2(width, height) * unit);
            painter.rect_stroke(rect, CornerRadius::same(1), pen, StrokeKind::Middle);
        };
        match self {
            Self::New => {
                frame(2.0, 3.0, 12.0, 10.0);
                line(&[(8.0, 5.5), (8.0, 10.5)]);
                line(&[(5.5, 8.0), (10.5, 8.0)]);
            }
            Self::Break => {
                line(&[
                    (3.0, 8.0),
                    (6.0, 8.0),
                    (8.0, 3.0),
                    (9.0, 13.0),
                    (11.0, 8.0),
                    (13.0, 8.0),
                ]);
            }
            Self::Files => {
                line(&[
                    (4.0, 2.0),
                    (10.0, 2.0),
                    (13.0, 5.0),
                    (13.0, 14.0),
                    (4.0, 14.0),
                    (4.0, 2.0),
                ]);
                line(&[(10.0, 2.0), (10.0, 5.0), (13.0, 5.0)]);
            }
            Self::Tunnels => {
                line(&[
                    (2.0, 13.0),
                    (2.0, 8.0),
                    (4.0, 4.0),
                    (8.0, 2.5),
                    (12.0, 4.0),
                    (14.0, 8.0),
                    (14.0, 13.0),
                ]);
                line(&[
                    (6.0, 13.0),
                    (6.0, 9.0),
                    (8.0, 7.0),
                    (10.0, 9.0),
                    (10.0, 13.0),
                ]);
            }
            Self::Lines => {
                for y in [4.0, 8.0, 12.0] {
                    line(&[(2.0, y - 0.5), (3.0, y + 0.5), (5.0, y - 1.5)]);
                    line(&[(7.5, y), (14.0, y)]);
                }
            }
            Self::SplitRight => {
                frame(2.0, 3.0, 12.0, 10.0);
                line(&[(8.0, 3.0), (8.0, 13.0)]);
            }
            Self::SplitDown => {
                frame(2.0, 3.0, 12.0, 10.0);
                line(&[(2.0, 8.0), (14.0, 8.0)]);
            }
            Self::ClosePane => {
                frame(2.0, 3.0, 12.0, 10.0);
                line(&[(5.5, 5.5), (10.5, 10.5)]);
                line(&[(10.5, 5.5), (5.5, 10.5)]);
            }
            Self::Folder => {
                let tab = Rect::from_min_max(at(1.5, 3.0), at(7.0, 6.0));
                let body = Rect::from_min_max(at(1.5, 4.5), at(14.5, 13.0));
                painter.rect_filled(tab, CornerRadius::same(1), colour);
                painter.rect_filled(body, CornerRadius::same(1), colour);
            }
            Self::Network => {
                frame(1.5, 5.0, 13.0, 6.0);
                for x in [4.0, 7.0, 10.0, 12.5] {
                    painter.circle_filled(at(x, 8.0), 0.9 * unit, colour);
                }
            }
            Self::Server => {
                frame(3.0, 2.0, 10.0, 5.0);
                frame(3.0, 9.0, 10.0, 5.0);
                line(&[(5.0, 4.5), (7.0, 4.5)]);
                line(&[(5.0, 11.5), (7.0, 11.5)]);
            }
            Self::Screen => {
                frame(2.0, 3.0, 12.0, 8.0);
                line(&[(5.0, 14.0), (11.0, 14.0)]);
                line(&[(8.0, 11.0), (8.0, 14.0)]);
            }
            Self::Tools => {
                painter.circle_stroke(at(8.0, 8.0), 3.5 * unit, pen);
                for (x, y) in [(0.0, 1.0), (0.7, 0.7), (1.0, 0.0), (0.7, -0.7)] {
                    for side in [-1.0, 1.0] {
                        let (x, y) = (x * side, y * side);
                        line(&[
                            (8.0 + 3.5 * x, 8.0 + 3.5 * y),
                            (8.0 + 6.0 * x, 8.0 + 6.0 * y),
                        ]);
                    }
                }
            }
            Self::Help => {
                painter.circle_stroke(at(8.0, 8.0), 6.5 * unit, pen);
                line(&[
                    (6.0, 6.0),
                    (7.0, 4.5),
                    (9.0, 4.5),
                    (10.0, 6.0),
                    (8.0, 8.5),
                    (8.0, 9.5),
                ]);
                painter.circle_filled(at(8.0, 11.7), 0.9 * unit, colour);
            }
            Self::Serial => {
                frame(2.0, 4.0, 12.0, 8.0);
                for (x, y) in [(5.0, 6.5), (8.0, 6.5), (11.0, 6.5), (6.5, 9.5), (9.5, 9.5)] {
                    painter.circle_filled(at(x, y), 0.9 * unit, colour);
                }
            }
        }
    }
}

/// An icon on its own, a little higher than a line of text.
pub fn show(ui: &mut Ui, icon: Icon) {
    let side = 1.25 * ui.text_style_height(&egui::TextStyle::Body);
    let (area, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    icon.paint(ui.painter(), area);
}

/// A toolbar button: the icon with its name under it.
pub fn button(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, ui.visuals().text_color());
    let side = 2.0 * ui.text_style_height(&egui::TextStyle::Body);
    let size = vec2(
        (text.size().x + 12.0).max(side + 12.0),
        side + text.size().y + 6.0,
    );
    let (area, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, label));
    if ui.is_rect_visible(area) {
        let style = ui.style().interact_selectable(&response, selected);
        if selected || response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(area, style.corner_radius, style.weak_bg_fill);
        }
        let middle = area.center().x;
        let square = Rect::from_min_size(
            pos2(middle - side / 2.0, area.top() + 2.0),
            Vec2::splat(side),
        );
        icon.paint(ui.painter(), square);
        let place = pos2(middle - text.size().x / 2.0, square.bottom() + 2.0);
        ui.painter().galley(place, text, style.text_color());
    }
    response
}

/// Green while a session runs, grey otherwise.
pub fn dot(ui: &mut Ui, connected: bool) {
    let (area, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
    let colour = if connected { GREEN } else { GREY };
    ui.painter().circle_filled(area.center(), 4.0, colour);
}
