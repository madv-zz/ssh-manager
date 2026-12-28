//! What a connection is set up with.

use std::time::Duration;

use crate::{Policy, Security};

/// Asking a server that says nothing whether it is still there, so that a
/// connection that was lost without notice ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepAlive {
    /// Ask after this much silence; `None` never asks.
    pub interval: Option<Duration>,
    /// Unanswered questions after which the connection is given up.
    pub count: usize,
}

impl Default for KeepAlive {
    /// A lost connection is noticed after two minutes.
    fn default() -> Self {
        Self {
            interval: Some(Duration::from_secs(30)),
            count: 3,
        }
    }
}

impl KeepAlive {
    /// From `ServerAliveInterval` (in seconds, 0 is off) and
    /// `ServerAliveCountMax`; what is not named keeps its default.
    pub fn configured(interval: Option<u32>, count: Option<u32>) -> Self {
        let default = Self::default();
        Self {
            interval: match interval {
                Some(0) => None,
                Some(seconds) => Some(Duration::from_secs(seconds.into())),
                None => default.interval,
            },
            // The library takes 0 as "never give up".
            count: count.map_or(default.count, |count| {
                usize::try_from(count.max(1)).unwrap_or(usize::MAX)
            }),
        }
    }
}

/// The algorithms and the keepalive of a connection. A [`Policy`] or a
/// [`Security`] alone gives the default keepalive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub security: Security,
    pub keepalive: KeepAlive,
}

impl From<Security> for Options {
    fn from(security: Security) -> Self {
        Self {
            security,
            keepalive: KeepAlive::default(),
        }
    }
}

impl From<Policy> for Options {
    fn from(policy: Policy) -> Self {
        Security::from(policy).into()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::KeepAlive;

    #[test]
    fn reads_the_configured_values() {
        let of = KeepAlive::configured;
        assert_eq!(of(None, None), KeepAlive::default());
        assert_eq!(of(Some(0), None).interval, None);
        assert_eq!(of(Some(5), Some(7)).interval, Some(Duration::from_secs(5)));
        assert_eq!(of(Some(5), Some(7)).count, 7);
        assert_eq!(of(None, Some(0)).count, 1);
    }
}
