//! Language, theme and the behaviour of keys and mouse.

use egui::{Event, Modifiers, OutputCommand, PointerButton, Pos2, ThemePreference};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::lang::{PAIRS, fill};
use ssh_manager::prefs::{Language, Profile};
use ssh_manager::window::View;
use ssh_manager::workspace::Workspace;

/// 1F.1: the compiler sees that nothing is missing; this sees that nothing is
/// empty and that both languages take the same values.
#[test]
fn every_text_is_translated() {
    for (name, english, dutch) in PAIRS {
        assert!(!english.is_empty() && !dutch.is_empty(), "{name}");
        assert_eq!(
            english.matches("{}").count(),
            dutch.matches("{}").count(),
            "{name}"
        );
    }
    assert_eq!(fill("{} of {}", &["1", "{}"]), "1 of {}");
    assert_eq!(Language::from_locale("nl-NL"), Language::Dutch);
    assert_eq!(Language::from_locale("nl_BE.UTF-8"), Language::Dutch);
    assert_eq!(Language::from_locale("de-DE"), Language::English);
    assert_eq!(Language::from_locale(""), Language::English);
}

fn workspace() -> Harness<'static, Workspace> {
    let workspace = Workspace::new(Box::new(|_, _| panic!("no session in this test")));
    Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui_state(|ui, w: &mut Workspace| w.ui(ui), workspace)
}

#[test]
fn the_language_changes_the_window() {
    let mut harness = workspace();
    harness.run();
    harness.get_by_label("Group by");
    harness.state_mut().prefs.language = Language::Dutch;
    harness.run();
    harness.get_by_label("Groeperen op");
}

/// 1F.2
#[test]
fn the_theme_can_be_light_dark_or_the_system_one() {
    let mut harness = workspace();
    for (choice, dark) in [
        (ThemePreference::Light, false),
        (ThemePreference::Dark, true),
    ] {
        harness.state_mut().prefs.theme = choice;
        harness.run();
        assert_eq!(harness.ctx.global_style().visuals.dark_mode, dark);
    }
    harness.state_mut().prefs.theme = ThemePreference::System;
    for (system, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
        harness.input_mut().system_theme = Some(system);
        harness.run();
        assert_eq!(harness.ctx.global_style().visuals.dark_mode, dark);
    }
}

#[test]
fn the_terminal_follows_the_theme() {
    let mut harness = Harness::new_ui_state(|ui, view: &mut View| view.ui(ui), View::default());
    harness.ctx.set_theme(ThemePreference::Light);
    harness.run();
    assert_eq!(harness.state().terminal.theme(), &termscreen::LIGHT);
    harness.ctx.set_theme(ThemePreference::Dark);
    harness.run();
    assert_eq!(harness.state().terminal.theme(), &termscreen::DARK);
}

#[test]
fn the_first_start_asks_which_program_you_know() {
    let mut harness = workspace();
    harness.state_mut().ask_profile = true;
    harness.run();
    harness.get_by_label("Xshell").click();
    harness.run();
    assert_eq!(harness.state().prefs.profile, Profile::Xshell);
    assert!(!harness.state().ask_profile);
    assert!(harness.query_by_label("PuTTY").is_none());
}

fn click(harness: &mut Harness<'_, View>, at: Pos2, button: PointerButton) {
    harness.event(Event::PointerMoved(at));
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

fn copied(harness: &Harness<'_, View>) -> bool {
    let commands = &harness.output().platform_output.commands;
    commands
        .iter()
        .any(|c| matches!(c, OutputCommand::CopyText(_)))
}

fn asked_to_paste(harness: &Harness<'_, View>) -> bool {
    harness
        .output()
        .viewport_output
        .values()
        .any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste))
}

/// 1F.3: what selecting and the buttons do, per profile.
#[test]
fn each_profile_behaves_its_own_way() {
    for profile in Profile::ALL {
        let mut view = View::default();
        view.prefs.profile = profile;
        view.terminal.feed(b"some words here");
        // Short frames: two clicks have to be close enough to be a double one.
        let mut harness = Harness::builder()
            .with_step_dt(0.01)
            .build_ui_state(|ui, view: &mut View| view.ui(ui), view);
        harness.run();
        let word = Pos2::new(20.0, 15.0);

        // Double click selects a word.
        click(&mut harness, word, PointerButton::Primary);
        click(&mut harness, word, PointerButton::Primary);
        harness.step();
        assert_eq!(copied(&harness), profile.copy_on_select(), "{profile:?}");
        harness.run();

        click(&mut harness, word, PointerButton::Middle);
        harness.step();
        assert_eq!(
            asked_to_paste(&harness),
            profile.middle_click_pastes(),
            "{profile:?}"
        );
        harness.run();

        click(&mut harness, word, PointerButton::Secondary);
        harness.step();
        assert_eq!(
            asked_to_paste(&harness),
            profile.right_click_pastes(),
            "{profile:?}"
        );
        harness.run();
        assert_eq!(
            harness.query_by_label("Copy").is_some(),
            !profile.right_click_pastes(),
            "{profile:?}"
        );
    }
}
