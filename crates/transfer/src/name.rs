//! Names that come from a server.

/// Text with everything replaced that could mislead on screen: control
/// characters and the marks that change the order or visibility of letters.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if misleading(c) { '\u{fffd}' } else { c })
        .collect()
}

fn misleading(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::printable;

    #[test]
    fn misleading_characters_are_not_shown() {
        for bad in ["a\nb", "a\u{1b}[2J", "gpj\u{202e}exe", "a\u{200b}"] {
            assert!(printable(bad).contains('\u{fffd}'), "{bad:?}");
            assert!(!printable(bad).contains(['\n', '\u{1b}', '\u{202e}', '\u{200b}']));
        }
    }
}
