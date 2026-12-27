use std::time::{Duration, Instant};

use highlight::{Colour, Highlighter, MAX_LINE, MAX_PATTERN, MAX_RULES, Rule, RuleError, Vendor};

fn rule(pattern: &str, colour: Colour) -> Rule {
    Rule {
        pattern: pattern.into(),
        colour,
        vendor: None,
        ignore_case: false,
    }
}

fn coloured<'a>(rules: &[Rule], vendor: Vendor, line: &'a str) -> Vec<(&'a str, Colour)> {
    Highlighter::with_rules(vendor, rules)
        .expect("rules")
        .spans(line)
        .iter()
        .map(|span| (&line[span.start..span.end], span.colour))
        .collect()
}

#[test]
fn own_rules_go_first_in_their_order() {
    use Colour::{Green, Magenta, Red, Yellow};
    let rules = [
        rule("peer-a", Magenta),
        rule("peer", Yellow),
        rule("up", Red),
    ];
    assert_eq!(
        coloured(&rules, Vendor::Other, "peer-a peer up Up"),
        [
            ("peer-a", Magenta),
            ("peer", Yellow),
            ("up", Red),
            ("Up", Green)
        ]
    );
    // Also on an error line.
    assert_eq!(
        coloured(&rules, Vendor::Huawei, "Error: peer gone"),
        [("Error: ", Red), ("peer", Yellow), (" gone", Red)]
    );
}

#[test]
fn a_rule_can_be_for_one_vendor_and_ignore_case() {
    let rules = [Rule {
        vendor: Some(Vendor::Cisco),
        ignore_case: true,
        ..rule("uplink", Colour::Magenta)
    }];
    assert_eq!(
        coloured(&rules, Vendor::Cisco, "UpLink"),
        [("UpLink", Colour::Magenta)]
    );
    assert_eq!(coloured(&rules, Vendor::Juniper, "UpLink"), []);
}

#[test]
fn bad_rules_are_refused_with_their_place() {
    for (pattern, error) in [
        ("", RuleError::Pattern),
        ("a\nb", RuleError::Pattern),
        (&"a".repeat(MAX_PATTERN + 1), RuleError::Pattern),
        ("(", RuleError::Invalid),
        (r"(a)\1", RuleError::Invalid),
        (r"\w{1000}{1000}", RuleError::Invalid),
        ("x*", RuleError::MatchesNothing),
    ] {
        let rules = [rule("fine", Colour::Red), rule(pattern, Colour::Red)];
        let refused = Highlighter::with_rules(Vendor::Other, &rules).err();
        assert_eq!(refused, Some((1, error)), "{pattern:?}");
    }
    let many = vec![rule("a", Colour::Red); MAX_RULES + 1];
    assert!(Highlighter::with_rules(Vendor::Other, &many).is_err());
}

#[test]
fn stored_rules_come_back() {
    for vendor in [None, Some(Vendor::H3c)] {
        for colour in [Colour::Red, Colour::Cyan] {
            let rule = Rule {
                vendor,
                ignore_case: vendor.is_some(),
                ..rule(r"a\tb c", colour)
            };
            assert_eq!(Rule::from_line(&rule.to_line()), Ok(rule));
        }
    }
    for wrong in [
        "",
        "red\t*\t-",
        "pink\t*\t-\ta",
        "red\tnone\t-\ta",
        "red\t*\tx\ta",
    ] {
        assert_eq!(Rule::from_line(wrong), Err(RuleError::Line), "{wrong:?}");
    }
    assert_eq!(Rule::from_line("red\t*\t-\ta\tb"), Err(RuleError::Pattern));
}

#[test]
fn heavy_patterns_on_long_lines_do_not_hang() {
    // Patterns that make a backtracking matcher take forever.
    let rules: Vec<Rule> = ["(a+)+$", "(a|aa)+b", ".*[^a]|a", "(?:a?){30}a{30}"]
        .iter()
        .map(|pattern| rule(pattern, Colour::Red))
        .collect();
    let highlighter = Highlighter::with_rules(Vendor::Other, &rules).expect("rules");
    let line = "a".repeat(100 * MAX_LINE);
    let start = Instant::now();
    let _ = highlighter.spans(&line);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn empty_matches_count_towards_the_limit() {
    // `\b` alone matches nothing at every word boundary.
    let rules = [rule(r"zz|\b", Colour::Magenta)];
    let near = "a zz";
    assert_eq!(
        coloured(&rules, Vendor::Other, near),
        [("zz", Colour::Magenta)]
    );
    let far = format!("{}zz", "a ".repeat(300));
    assert_eq!(coloured(&rules, Vendor::Other, &far), []);
}

#[test]
fn all_rules_together_have_one_budget_per_line() {
    // Each rule for `x` searches the whole long line many times.
    let mut rules = vec![rule("x", Colour::Red); 10];
    rules.push(rule("zz", Colour::Magenta));
    let short = "x zz";
    assert!(coloured(&rules, Vendor::Other, short).contains(&("zz", Colour::Magenta)));
    let long = format!("{}{} zz", "x ".repeat(256), "-".repeat(3000));
    let found = coloured(&rules, Vendor::Other, &long);
    assert!(found.contains(&("x", Colour::Red)));
    assert!(!found.contains(&("zz", Colour::Magenta)));
    // The budget is per line: the next one starts afresh.
    assert!(coloured(&rules, Vendor::Other, short).contains(&("zz", Colour::Magenta)));
}
