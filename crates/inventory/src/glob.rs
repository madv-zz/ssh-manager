//! `*` and `?` patterns, as OpenSSH uses them for hosts and included files.

use std::path::{Component, Path, PathBuf};

/// Linear matching without backtracking blow-up.
pub fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = star {
            p = at + 1;
            t = from + 1;
            star = Some((at, from + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// A comma or space separated list; a matching `!pattern` rules it out.
pub fn matches_list<'a>(patterns: impl IntoIterator<Item = &'a str>, text: &str) -> bool {
    let mut found = false;
    for pattern in patterns {
        match pattern.strip_prefix('!') {
            Some(negated) if matches(negated, text) => return false,
            Some(_) => {}
            None => found |= matches(pattern, text),
        }
    }
    found
}

/// The existing files a path with wildcards stands for, in name order.
pub fn expand(path: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in path.components() {
        let name = part.as_os_str().to_string_lossy().into_owned();
        if !matches!(part, Component::Normal(_)) || !name.contains(['*', '?']) {
            for path in &mut found {
                path.push(part);
            }
            continue;
        }
        let mut next = Vec::new();
        for base in found {
            let Ok(entries) = std::fs::read_dir(&base) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                // Like a shell: a wildcard does not match a leading dot.
                .filter(|n| matches(&name, n) && (name.starts_with('.') || !n.starts_with('.')))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|n| base.join(n)));
        }
        found = next;
    }
    found.retain(|path| path.is_file());
    found
}

#[cfg(test)]
mod tests {
    use super::{matches, matches_list};

    #[test]
    fn patterns() {
        assert!(matches("sw-*", "sw-01"));
        assert!(matches("*", ""));
        assert!(!matches("sw-?", "sw-01"));
        assert!(matches_list(
            ["*.example.com", "!old.example.com"],
            "a.example.com"
        ));
        assert!(!matches_list(
            ["*.example.com", "!old.example.com"],
            "old.example.com"
        ));
        assert!(!matches_list(["!x"], "y"), "only negations never match");
    }
}
