//! What a prompt, an error and a question look like per kind of device.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Vendor {
    /// Huawei VRP.
    Huawei,
    /// H3C Comware.
    H3c,
    /// Cisco IOS and look-alikes.
    Cisco,
    Juniper,
    Linux,
    #[default]
    Other,
}

impl Vendor {
    pub const ALL: [Self; 6] = [
        Self::Huawei,
        Self::H3c,
        Self::Cisco,
        Self::Juniper,
        Self::Linux,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Huawei => "Huawei",
            Self::H3c => "H3C",
            Self::Cisco => "Cisco",
            Self::Juniper => "Juniper",
            Self::Linux => "Linux",
            Self::Other => "Other",
        }
    }

    /// Guess from a tag such as `vrp` or `junos`.
    pub fn from_tag(tag: &str) -> Self {
        let tag = tag.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| tag.contains(w));
        if has(&["vrp", "huawei"]) {
            Self::Huawei
        } else if has(&["comware", "h3c"]) {
            Self::H3c
        } else if has(&["cisco", "ios"]) {
            Self::Cisco
        } else if has(&["junos", "juniper"]) {
            Self::Juniper
        } else if has(&["linux", "debian", "ubuntu"]) {
            Self::Linux
        } else {
            Self::Other
        }
    }

    /// Whether this unfinished line is the device waiting for a command.
    pub fn is_prompt(self, line: &str) -> bool {
        let text = line.trim_end();
        // A prompt is short and not a sentence.
        if text.is_empty() || text.len() > 120 {
            return false;
        }
        let name = |text: &str| !text.is_empty() && !text.contains(' ');
        match self {
            // <device> in user view, [device] or [~device] in system view.
            Self::Huawei | Self::H3c => {
                let inner = text
                    .strip_prefix('<')
                    .and_then(|t| t.strip_suffix('>'))
                    .or_else(|| text.strip_prefix('[').and_then(|t| t.strip_suffix(']')));
                inner.is_some_and(name)
            }
            Self::Cisco => text
                .strip_suffix('#')
                .or_else(|| text.strip_suffix('>'))
                .is_some_and(name),
            Self::Juniper => text
                .strip_suffix(['>', '#', '%'])
                .map(str::trim_end)
                .is_some_and(|t| name(t) && t.contains('@')),
            // "user@host:~$ " or a bare "# ".
            Self::Linux => line.ends_with(' ') && (text.ends_with('$') || text.ends_with('#')),
            Self::Other => text.ends_with(['>', '#', '$', ']', '%']),
        }
    }

    /// Whether a line of output reports that a command failed.
    pub fn is_error(self, line: &str) -> bool {
        let text = line.trim_start();
        let lower = text.to_ascii_lowercase();
        let starts = |words: &[&str]| words.iter().any(|w| lower.starts_with(w));
        match self {
            Self::Huawei => starts(&["error:"]),
            Self::H3c => starts(&["% ", "error:"]),
            Self::Cisco => starts(&["% ", "%error"]),
            Self::Juniper => starts(&[
                "syntax error",
                "unknown command",
                "error:",
                "invalid ",
                "missing argument",
            ]),
            Self::Linux => {
                lower.ends_with(": command not found")
                    || lower.ends_with(": no such file or directory")
                    || lower.ends_with(": permission denied")
                    || starts(&["error:"])
            }
            Self::Other => starts(&["error:", "% ", "syntax error"]),
        }
    }

    /// Whether the device waits for an answer instead of a command.
    pub fn is_question(self, line: &str) -> bool {
        let lower = line.trim().to_ascii_lowercase();
        let asks = ["[y/n]", "(y/n)", "[yes/no]", "(yes/no)", "[confirm]"]
            .iter()
            .any(|mark| lower.contains(mark));
        let password = lower.ends_with("password:") || lower.ends_with("passphrase:");
        asks || password || self.is_pager(line)
    }

    /// Whether the device holds back output until a key is pressed.
    pub fn is_pager(self, line: &str) -> bool {
        let lower = line.to_ascii_lowercase();
        ["---- more ----", "--more--", "---(more"]
            .iter()
            .any(|mark| lower.contains(mark))
    }
}
