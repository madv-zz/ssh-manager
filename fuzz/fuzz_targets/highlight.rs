//! Any line, with the built-in rules and a rule of the user's own.
#![no_main]

use std::sync::OnceLock;

use highlight::{Colour, Highlighter, Rule, Vendor};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (u8, &str, &str)| {
    let (which, pattern, line) = input;
    let vendors = [
        Vendor::Huawei,
        Vendor::H3c,
        Vendor::Cisco,
        Vendor::Juniper,
        Vendor::Other,
    ];
    let vendor = vendors[usize::from(which) % 5];
    let rule = Rule {
        pattern: pattern.to_owned(),
        colour: Colour::Cyan,
        vendor: None,
        ignore_case: which & 0x80 != 0,
    };
    // Compiled once: building the rules for every line would leave little time
    // to try lines.
    static BUILT_IN: [OnceLock<Highlighter>; 5] = [const { OnceLock::new() }; 5];
    let built_in = BUILT_IN[usize::from(which) % 5].get_or_init(|| Highlighter::new(vendor));
    check(built_in, line);
    // A rule of the user's own, now and then: it has to be compiled each time.
    if !pattern.is_empty()
        && which & 0x40 != 0
        && let Ok(own) = Highlighter::with_rules(vendor, std::slice::from_ref(&rule))
    {
        check(&own, line);
    }
});

fn check(highlighter: &Highlighter, line: &str) {
    for span in highlighter.spans(line) {
        // The screen cuts the line at these.
        assert!(line.get(span.start..span.end).is_some(), "{span:?}");
    }
}
