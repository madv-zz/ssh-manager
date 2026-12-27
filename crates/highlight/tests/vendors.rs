use std::time::{Duration, Instant};

use highlight::{Colour, Highlighter, MAX_LINE, Span, Vendor};

/// The coloured pieces of a line.
fn coloured(vendor: Vendor, line: &str) -> Vec<(&str, Colour)> {
    Highlighter::new(vendor)
        .spans(line)
        .iter()
        .map(|span| (&line[span.start..span.end], span.colour))
        .collect()
}

#[test]
fn each_vendor_marks_state_interfaces_and_addresses() {
    use Colour::{Blue, Cyan, Green, Red};
    let cases = [
        (
            Vendor::Huawei,
            "GigabitEthernet0/0/1.100  up  *down",
            "GigabitEthernet0/0/1.100",
        ),
        (
            Vendor::H3c,
            "Ten-GigabitEthernet1/0/49  up  *down",
            "Ten-GigabitEthernet1/0/49",
        ),
        (Vendor::Cisco, "Gi1/0/1  up  *down", "Gi1/0/1"),
        (Vendor::Juniper, "xe-0/0/1.0  up  *down", "xe-0/0/1.0"),
        (Vendor::Linux, "enp3s0  up  *down", "enp3s0"),
    ];
    for (vendor, line, interface) in cases {
        assert_eq!(
            coloured(vendor, line),
            [(interface, Blue), ("up", Green), ("*down", Red)],
            "{vendor:?}"
        );
    }
    assert_eq!(
        coloured(Vendor::Other, "peer 192.0.2.7/31 Down, warning"),
        [
            ("192.0.2.7/31", Cyan),
            ("Down", Red),
            ("warning", Colour::Yellow)
        ]
    );
    // Parts of other words stay plain.
    assert_eq!(coloured(Vendor::Cisco, "download uptime ensure"), []);
}

#[test]
fn an_error_line_of_the_device_is_red_as_a_whole() {
    let line = "Error: peer 192.0.2.7 is up";
    assert_eq!(coloured(Vendor::Huawei, line), [(line, Colour::Red)]);
    let line = "% Invalid input";
    assert_eq!(coloured(Vendor::Cisco, line), [(line, Colour::Red)]);
    assert_eq!(coloured(Vendor::Huawei, line), []);
}

#[test]
fn spans_are_ordered_and_on_character_boundaries() {
    let line = "\u{e9}t\u{e9} up \u{20ac} down\u{301} 192.0.2.1 up";
    let spans = Highlighter::new(Vendor::Linux).spans(line);
    assert!(spans.len() >= 3);
    assert!(spans.windows(2).all(|w| w[0].end <= w[1].start));
    for Span { start, end, .. } in spans {
        assert!(start < end && line.is_char_boundary(start) && line.is_char_boundary(end));
    }
}

#[test]
fn a_very_long_line_is_quick_and_coloured_only_in_part() {
    // A character of two bytes right across the limit.
    let line = format!(
        "{}\u{e9}{}",
        "u".repeat(MAX_LINE - 1),
        " up 1.1".repeat(200_000)
    );
    let start = Instant::now();
    for vendor in Vendor::ALL {
        let spans = Highlighter::new(vendor).spans(&line);
        assert!(spans.iter().all(|span| span.end < MAX_LINE));
        let spans = Highlighter::new(vendor).spans(&" up".repeat(1_000_000));
        assert!(spans.last().is_some_and(|span| span.end <= MAX_LINE));
    }
    assert!(start.elapsed() < Duration::from_secs(5));
}
