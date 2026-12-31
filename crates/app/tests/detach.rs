//! Tool windows with a window of their own.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::detach::Desk;
use ssh_manager::session::Session;
use ssh_manager::workspace::Workspace;

#[test]
fn a_tool_window_is_drawn_apart_and_the_system_can_close_it() {
    let workspace = Workspace::new(Box::new(|_, _| -> Session { unreachable!() }));
    let desk = Desk::default();
    let installed = desk.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui_state(
            move |ui, workspace: &mut Workspace| {
                installed.install(ui.ctx());
                workspace.ui(ui);
            },
            workspace,
        );
    harness.state_mut().updates.open = true;
    harness.step();
    {
        let windows = desk.lock();
        let child = windows.children.values().next().expect("a window");
        assert_eq!(child.title, "Software updates");
        assert!(child.output.as_ref().is_some_and(|o| !o.shapes.is_empty()));
    }
    // Not inside the main window as well.
    assert!(harness.query_by_label_contains("newer version").is_none());
    let mut windows = desk.lock();
    windows.children.values_mut().for_each(|child| {
        child.close = true;
        child.shown = false;
    });
    drop(windows);
    harness.step();
    assert!(!harness.state().updates.open);
    assert!(desk.lock().children.values().all(|child| !child.shown));
}

#[test]
fn a_tool_window_is_zoomed_like_the_main_window() {
    let workspace = Workspace::new(Box::new(|_, _| -> Session { unreachable!() }));
    let desk = Desk::default();
    let installed = desk.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui_state(
            move |ui, workspace: &mut Workspace| {
                installed.install(ui.ctx());
                workspace.ui(ui);
            },
            workspace,
        );
    harness.state_mut().updates.open = true;
    harness.ctx.set_zoom_factor(1.5);
    harness.step();
    harness.step();
    let windows = desk.lock();
    let child = windows.children.values().next().expect("a window");
    assert!((child.context.zoom_factor() - 1.5).abs() < f32::EPSILON);
}

#[test]
fn escape_closes_a_tool_window() {
    let workspace = Workspace::new(Box::new(|_, _| -> Session { unreachable!() }));
    let desk = Desk::default();
    let installed = desk.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 500.0))
        .build_ui_state(
            move |ui, workspace: &mut Workspace| {
                installed.install(ui.ctx());
                workspace.ui(ui);
            },
            workspace,
        );
    harness.state_mut().updates.open = true;
    harness.step();
    desk.lock().children.values_mut().for_each(|child| {
        child.input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    });
    harness.step();
    harness.step();
    assert!(!harness.state().updates.open);
}
