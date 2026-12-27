//! Which parts of a line on screen get a colour, per kind of device.
//!
//! For display only. The input is the text of a line as it is on screen, the
//! answer is a list of positions in it: the text itself is never changed, so
//! that copies and logs stay as the device sent them.

mod own;
mod vendor;

use regex::Regex;

pub use linesender::Vendor;
pub use own::{MAX_PATTERN, MAX_RULES, Rule, RuleError};

/// Only this much of a line is coloured, so that no line takes long.
pub const MAX_LINE: usize = 4096;
/// Per rule and line.
const MAX_MATCHES: usize = 256;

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
        let line = &line[..line.floor_char_boundary(MAX_LINE)];
        let mut paint = vec![None; line.len()];
        for (pattern, colour) in &self.own {
            mark(&mut paint, pattern, *colour, line);
        }
        if self.vendor.is_error(line) {
            for cell in &mut paint {
                cell.get_or_insert(Colour::Red);
            }
        }
        for (pattern, colour) in &self.built_in {
            mark(&mut paint, pattern, *colour, line);
        }
        collect(&paint)
    }
}

/// Colour the matches that nothing has coloured yet.
fn mark(paint: &mut [Option<Colour>], pattern: &Regex, colour: Colour, line: &str) {
    for found in pattern
        .find_iter(line)
        .filter(|found| !found.is_empty())
        .take(MAX_MATCHES)
    {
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
