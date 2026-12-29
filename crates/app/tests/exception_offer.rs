//! The button that adds an exception from under the terminal.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ssh_manager::exception_offer::{Answer, Offer};
use ssh_manager::lang::ENGLISH;

#[test]
fn no_offer_for_a_name_that_is_a_pattern() {
    let old = ["ssh-rsa".to_owned()];
    assert!(Offer::new("sw-1.example.com", &old).is_some());
    for name in ["*", "sw-?", "a b", "a,b", "!a", "tag:lab", ""] {
        assert!(Offer::new(name, &old).is_none(), "{name:?}");
    }
}

#[test]
fn an_exception_needs_a_reason() {
    let offer = Offer::new("sw-1", &["ssh-rsa".to_owned()]).unwrap();
    let mut harness = Harness::new_ui_state(
        |ui, state: &mut (Offer, Option<String>)| {
            if let Answer::Add(exception) = state.0.ui(ui, &ENGLISH) {
                let what = exception.algorithms.join(" ");
                state.1 = Some(format!("{} {} {what}", exception.hosts, exception.reason));
            }
        },
        (offer, None),
    );
    harness.get_by_label("Allow with an exception…").click();
    harness.run();
    harness.get_by_label("Add and connect again").click();
    harness.run();
    assert_eq!(harness.state().1, None);
    harness.event(egui::Event::Text("old switch".to_owned()));
    harness.run();
    harness.get_by_label("Add and connect again").click();
    harness.run();
    assert_eq!(
        harness.state().1.as_deref(),
        Some("sw-1 old switch ssh-rsa")
    );
}
