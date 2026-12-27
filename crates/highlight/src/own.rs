//! Rules the user writes. They are stored as text, one rule per line:
//! colour, vendor (or `*`), `i` to ignore case (or `-`) and the pattern,
//! separated by tabs.

use std::fmt;

use regex::{Regex, RegexBuilder};

use crate::{Colour, Vendor};

/// Longest pattern, in bytes.
pub const MAX_PATTERN: usize = 256;
pub const MAX_RULES: usize = 100;
/// Memory per pattern, compiled and while matching.
const MAX_COMPILED: usize = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    /// A regular expression.
    pub pattern: String,
    pub colour: Colour,
    /// Only for this kind of device; `None` for all.
    pub vendor: Option<Vendor>,
    pub ignore_case: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub enum RuleError {
    /// Empty, too long or with a control character (write `\t` for a tab).
    Pattern,
    /// Not a regular expression, or one that takes too much memory.
    Invalid,
    /// It matches empty text, so there is nothing to colour.
    MatchesNothing,
    TooManyRules,
    /// A stored line that does not have the form of a rule.
    Line,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pattern => write!(f, "use 1 to {MAX_PATTERN} visible characters"),
            Self::Invalid => f.write_str("this pattern cannot be used"),
            Self::MatchesNothing => f.write_str("the pattern also matches nothing at all"),
            Self::TooManyRules => write!(f, "at most {MAX_RULES} rules"),
            Self::Line => f.write_str("this is not a stored rule"),
        }
    }
}

impl std::error::Error for RuleError {}

const COLOURS: [(&str, Colour); 6] = [
    ("red", Colour::Red),
    ("green", Colour::Green),
    ("yellow", Colour::Yellow),
    ("blue", Colour::Blue),
    ("magenta", Colour::Magenta),
    ("cyan", Colour::Cyan),
];

impl Rule {
    pub(crate) fn compile(&self) -> Result<Regex, RuleError> {
        if self.pattern.is_empty()
            || self.pattern.len() > MAX_PATTERN
            || self.pattern.chars().any(char::is_control)
        {
            return Err(RuleError::Pattern);
        }
        let pattern = RegexBuilder::new(&self.pattern)
            .case_insensitive(self.ignore_case)
            .size_limit(MAX_COMPILED)
            .dfa_size_limit(MAX_COMPILED)
            .build()
            .map_err(|_| RuleError::Invalid)?;
        if pattern.is_match("") {
            return Err(RuleError::MatchesNothing);
        }
        Ok(pattern)
    }

    /// Whether the rule can be used; also for an editor while typing.
    pub fn check(&self) -> Result<(), RuleError> {
        self.compile().map(drop)
    }

    /// The stored form, without line end. [`Rule::check`] first: a pattern
    /// with a line end would not survive.
    pub fn to_line(&self) -> String {
        let colour = COLOURS
            .iter()
            .find(|(_, colour)| *colour == self.colour)
            .map_or("red", |(name, _)| name);
        let vendor = self.vendor.map_or("*", Vendor::name);
        let case = if self.ignore_case { "i" } else { "-" };
        format!("{colour}\t{vendor}\t{case}\t{}", self.pattern)
    }

    pub fn from_line(line: &str) -> Result<Self, RuleError> {
        let mut parts = line.splitn(4, '\t');
        let mut next = || parts.next().ok_or(RuleError::Line);
        let (colour, vendor, case, pattern) = (next()?, next()?, next()?, next()?);
        let colour = COLOURS
            .iter()
            .find(|(name, _)| *name == colour)
            .ok_or(RuleError::Line)?
            .1;
        let vendor = match vendor {
            "*" => None,
            name => Some(
                Vendor::ALL
                    .into_iter()
                    .find(|vendor| vendor.name() == name)
                    .ok_or(RuleError::Line)?,
            ),
        };
        let ignore_case = match case {
            "i" => true,
            "-" => false,
            _ => return Err(RuleError::Line),
        };
        let rule = Self {
            pattern: pattern.to_owned(),
            colour,
            vendor,
            ignore_case,
        };
        rule.check()?;
        Ok(rule)
    }
}
