#[test]
fn blank_fillers_are_not_part_of_a_name() {
    for filler in [
        '\u{3164}', '\u{180e}', '\u{115f}', '\u{ffa0}', '\u{34f}', '\u{2800}',
    ] {
        assert!(!sync::is_label(&format!("router{filler}")), "{filler:?}");
    }
    assert!(sync::is_label("core router"));
}
