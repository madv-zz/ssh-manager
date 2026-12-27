//! Which parts of a line on screen get a colour, per kind of device.
//!
//! For display only. The input is the text of a line as it is on screen, the
//! answer is a list of positions in it: the text itself is never changed, so
//! that copies and logs stay as the device sent them.

mod own;
mod vendor;

use std::time::{Duration, Instant};

use regex::Regex;

pub use linesender::Vendor;
pub use own::{MAX_PATTERN, MAX_RULES, Rule, RuleError};

/// Only this much of a line is coloured, so that no line takes long.
pub const MAX_LINE: usize = 4096;
/// Per rule and line.
const MAX_MATCHES: usize = 256;
/// One search of the matcher can take as long as the rest of the line times
/// the size of the pattern, and finding all matches repeats it. So all rules
/// together get this much per line: bytes still ahead, summed over searches.
const WORK: usize = 512 * MAX_LINE;
/// And this much time, for patterns where a byte is expensive.
const TIME: Duration = Duration::from_millis(50);

/// What is left for one line.
struct Budget {
    work: usize,
    until: Instant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Colour {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
}

/// Bytes `start..end` of the line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub colour: Colour,
}

/// The rules for one session.
pub struct Highlighter {
    vendor: Vendor,
    own: Vec<(Regex, Colour)>,
    built_in: Vec<(Regex, Colour)>,
}

impl Highlighter {
    pub fn new(vendor: Vendor) -> Self {
        Self {
            vendor,
            own: Vec::new(),
            built_in: vendor::rules(vendor),
        }
    }

    /// With the user's rules, which go before the built-in ones; an earlier
    /// rule wins over a later one. The error names the rule it is about.
    pub fn with_rules(vendor: Vendor, rules: &[Rule]) -> Result<Self, (usize, RuleError)> {
        if rules.len() > MAX_RULES {
            return Err((MAX_RULES, RuleError::TooManyRules));
        }
        let mut own = Vec::new();
        for (index, rule) in rules.iter().enumerate() {
            if rule.vendor.is_none_or(|wanted| wanted == vendor) {
                own.push((rule.compile().map_err(|error| (index, error))?, rule.colour));
            }
        }
        Ok(Self {
            own,
            ..Self::new(vendor)
        })
    }

    /// Spans in order, without overlap. An error line of the device is red,
    /// except where a rule of the user says otherwise.
    pub fn spans(&self, line: &str) -> Vec<Span> {
        self.spans_within(line, TIME)
    }

    fn spans_within(&self, line: &str, time: Duration) -> Vec<Span> {
        let mut budget = Budget {
            work: WORK,
            until: Instant::now() + time,
        };
        let line = &line[..line.floor_char_boundary(MAX_LINE)];
        let mut paint = vec![None; line.len()];
        for (pattern, colour) in &self.own {
            mark(&mut paint, pattern, *colour, line, &mut budget);
        }
        if self.vendor.is_error(line) {
            for cell in &mut paint {
                cell.get_or_insert(Colour::Red);
            }
        }
        for (pattern, colour) in &self.built_in {
            mark(&mut paint, pattern, *colour, line, &mut budget);
        }
        collect(&paint)
    }
}

/// Colour the matches that nothing has coloured yet, while the budget lasts.
/// An empty match colours nothing but counts, as it costs a search.
fn mark(
    paint: &mut [Option<Colour>],
    pattern: &Regex,
    colour: Colour,
    line: &str,
    budget: &mut Budget,
) {
    let mut matches = pattern.find_iter(line);
    let mut from = 0;
    for _ in 0..MAX_MATCHES {
        let cost = line.len() - from + 1;
        if budget.work < cost || Instant::now() >= budget.until {
            budget.work = 0;
            return;
        }
        budget.work -= cost;
        let Some(found) = matches.next() else {
            return;
        };
        from = found.end();
        let part = &mut paint[found.range()];
        if part.iter().all(Option::is_none) {
            part.fill(Some(colour));
        }
    }
}

fn collect(paint: &[Option<Colour>]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut start = 0;
    for run in paint.chunk_by(|a, b| a == b) {
        let end = start + run.len();
        if let Some(colour) = run[0] {
            spans.push(Span { start, end, colour });
        }
        start = end;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_searched_after_the_time_is_up() {
        let highlighter = Highlighter::new(Vendor::Other);
        assert_eq!(
            highlighter
                .spans_within("up", Duration::from_secs(60))
                .len(),
            1
        );
        assert_eq!(highlighter.spans_within("up", Duration::ZERO), []);
    }
}
