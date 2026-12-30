//! What every window keeps to (docs/ui.md), checked on the source.

use std::fs;
use std::path::Path;

/// A path is asked with `Chooser::field`, which has the button to choose it.
#[test]
fn no_path_field_is_made_by_hand() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(source).expect("source") {
        let file = entry.expect("entry").path();
        if file.ends_with("file_picker.rs") {
            continue;
        }
        let text = fs::read_to_string(&file).expect("read");
        for (number, line) in text.lines().enumerate() {
            let by_hand = line.contains("TextEdit::") || line.contains("text_edit_singleline");
            let path = [
                ".path)",
                ".key_file)",
                ".backup)",
                ".folder)",
                ".source)",
                ".ca_file)",
                ".log_path)",
            ]
            .iter()
            .any(|field| line.contains(field));
            if by_hand && path {
                wrong.push(format!("{}:{}", file.display(), number + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "use Chooser::field: {wrong:?}");
}

/// A secret is typed in `secret_field`, which forgets what undo would bring
/// back.
#[test]
fn no_secret_field_is_made_by_hand() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut wrong = Vec::new();
    for entry in fs::read_dir(source).expect("source") {
        let file = entry.expect("entry").path();
        if file.ends_with("gate.rs") {
            continue;
        }
        let text = fs::read_to_string(&file).expect("read");
        for (number, line) in text.lines().enumerate() {
            if line.contains(".password(true)") {
                wrong.push(format!("{}:{}", file.display(), number + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "use gate::secret_field: {wrong:?}");
}
