//! The choices of the user. Nothing is stored yet; that comes with the vault.

use egui::ThemePreference;

use crate::lang::{DUTCH, ENGLISH, Texts};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Language {
    #[default]
    English,
    Dutch,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::Dutch];

    pub fn texts(self) -> &'static Texts {
        match self {
            Self::English => &ENGLISH,
            Self::Dutch => &DUTCH,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Dutch => "nl",
        }
    }

    /// Each language names itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Dutch => "Nederlands",
        }
    }

    /// From a locale name such as `nl-NL` or `en_US.UTF-8`.
    pub fn from_locale(locale: &str) -> Self {
        let primary = locale.split(['-', '_', '.']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("nl") {
            Self::Dutch
        } else {
            Self::English
        }
    }

    pub fn of_this_system() -> Self {
        Self::from_locale(&sys_locale::get_locale().unwrap_or_default())
    }
}

/// Keys and mouse as in the program the user comes from.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Profile {
    Xshell,
    #[default]
    MobaXterm,
    Putty,
    Linux,
}

impl Profile {
    pub const ALL: [Self; 4] = [Self::Xshell, Self::MobaXterm, Self::Putty, Self::Linux];

    pub fn name(self) -> &'static str {
        match self {
            Self::Xshell => "Xshell",
            Self::MobaXterm => "MobaXterm",
            Self::Putty => "PuTTY",
            Self::Linux => "Linux",
        }
    }

    /// Selecting text copies it at once.
    pub fn copy_on_select(self) -> bool {
        matches!(self, Self::MobaXterm | Self::Putty)
    }

    /// The right button pastes; otherwise it opens a menu.
    pub fn right_click_pastes(self) -> bool {
        matches!(self, Self::MobaXterm | Self::Putty)
    }

    pub fn middle_click_pastes(self) -> bool {
        self == Self::Linux
    }
}

/// How large the interface and the terminal are drawn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TextSize {
    Small,
    #[default]
    Normal,
    Large,
}

impl TextSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Normal, Self::Large];

    /// Times the size of the text of the interface library.
    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 1.0,
            Self::Normal => 1.15,
            Self::Large => 1.35,
        }
    }

    pub fn terminal(self) -> f32 {
        match self {
            Self::Small => 14.0,
            Self::Normal => 16.0,
            Self::Large => 19.0,
        }
    }

    /// Set the text and the room around it. Unlike zooming, this leaves the
    /// picture of a remote screen as it is.
    pub fn apply(self, ctx: &egui::Context) {
        let plain = egui::Style::default();
        ctx.all_styles_mut(|style| {
            style.text_styles = plain.text_styles.clone();
            for font in style.text_styles.values_mut() {
                font.size *= self.scale();
            }
            style
                .text_styles
                .insert(terminal_style(), egui::FontId::monospace(self.terminal()));
            let text = if style.visuals.dark_mode {
                egui::Color32::from_gray(215)
            } else {
                egui::Color32::from_gray(25)
            };
            style.visuals.widgets.noninteractive.fg_stroke.color = text;
            style.visuals.widgets.inactive.fg_stroke.color = text;
            readable(&mut style.visuals);
            // Rows of the library almost touch.
            let spacing = egui::Vec2::new(plain.spacing.item_spacing.x, 5.0);
            style.spacing.item_spacing = spacing * self.scale();
            style.spacing.button_padding = plain.spacing.button_padding * self.scale();
            style.spacing.interact_size = plain.spacing.interact_size * self.scale();
        });
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "normal",
            Self::Large => "large",
        }
    }

    pub fn from_code(code: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|size| size.code() == code)
            .unwrap_or_default()
    }

    pub fn name(self, texts: &Texts) -> &'static str {
        match self {
            Self::Small => texts.size_small,
            Self::Normal => texts.size_normal,
            Self::Large => texts.size_large,
        }
    }
}

/// How many lines each terminal keeps to scroll back to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scrollback {
    Short,
    Medium,
    #[default]
    Long,
    Longest,
}

impl Scrollback {
    pub const ALL: [Self; 4] = [Self::Short, Self::Medium, Self::Long, Self::Longest];

    pub fn lines(self) -> usize {
        match self {
            Self::Short => 1_000,
            Self::Medium => 5_000,
            Self::Long => 10_000,
            Self::Longest => 50_000,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Short => "1000",
            Self::Medium => "5000",
            Self::Long => "10000",
            Self::Longest => "50000",
        }
    }

    pub fn from_code(code: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|choice| choice.code() == code)
            .unwrap_or_default()
    }
}

/// Colours that keep their contrast: the library draws no edge around a text
/// field or a box to tick, and its warnings are pale on a light background.
fn readable(visuals: &mut egui::Visuals) {
    use egui::Color32;
    let (edge, weak, warn, error) = if visuals.dark_mode {
        (
            Color32::from_gray(105),
            Color32::from_gray(150),
            Color32::from_rgb(255, 143, 0),
            Color32::from_rgb(255, 110, 110),
        )
    } else {
        (
            Color32::from_gray(135),
            Color32::from_gray(95),
            Color32::from_rgb(160, 70, 0),
            Color32::from_rgb(180, 0, 0),
        )
    };
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, edge);
    visuals.weak_text_color = Some(weak);
    visuals.warn_fg_color = warn;
    visuals.error_fg_color = error;
}

/// The name under which the size of the terminal is kept in the style.
pub fn terminal_style() -> egui::TextStyle {
    egui::TextStyle::Name("terminal".into())
}

#[derive(Clone, Copy, Debug)]
pub struct Prefs {
    pub text_size: TextSize,
    pub scrollback: Scrollback,
    /// Hosts and settings of `~/.ssh/config` are used. Only when asked for.
    pub ssh_config: bool,
    /// The user was asked where hosts come from.
    pub set_up: bool,
    pub language: Language,
    pub theme: ThemePreference,
    pub profile: Profile,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            text_size: TextSize::default(),
            scrollback: Scrollback::default(),
            ssh_config: false,
            set_up: false,
            language: Language::default(),
            theme: ThemePreference::System,
            profile: Profile::default(),
        }
    }
}

impl Prefs {
    pub fn texts(self) -> &'static Texts {
        self.language.texts()
    }
}

pub fn theme_name(theme: ThemePreference) -> &'static str {
    match theme {
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
        ThemePreference::System => "system",
    }
}

pub fn theme_from_name(name: &str) -> ThemePreference {
    match name {
        "light" => ThemePreference::Light,
        "dark" => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}
