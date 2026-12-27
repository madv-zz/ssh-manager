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

#[derive(Clone, Copy, Debug)]
pub struct Prefs {
    pub language: Language,
    pub theme: ThemePreference,
    pub profile: Profile,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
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
