//! Versions as `MAJOR.MINOR.PATCH`, the only form a release has.

/// Ordered as numbers, not as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Exactly three numbers without sign, spaces or leading zeros, so that a
    /// version has one way to be written.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let mut next = || number(parts.next()?).and_then(|n| u32::try_from(n).ok());
        let version = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }
}

/// A decimal number as it is written only one way.
pub(crate) fn number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let zero = text.len() > 1 && text.starts_with('0');
    (digits && !zero).then(|| text.parse().ok()).flatten()
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_is_numeric() {
        let v = |t| Version::parse(t).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
    }

    #[test]
    fn only_one_spelling() {
        for bad in [
            "",
            "1",
            "1.2",
            "0.1.2.3",
            "v1.2.3",
            "1.2.3-rc1",
            "01.2.3",
            "1.+2.3",
            " 1.2.3",
            "1.2.3\n",
            "1..3",
            "4294967296.0.0",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }
}
