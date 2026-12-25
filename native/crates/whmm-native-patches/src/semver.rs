//! The two `semver` calls the native patch manifest makes: `semver.valid(text, {loose: false})` and `semver.gte`.
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<Identifier>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Identifier {
    Number(u64),
    Text(String),
}

const MAX_SAFE: u64 = 9_007_199_254_740_991;

fn numeric_part(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse::<u64>().ok().filter(|value| *value <= MAX_SAFE)
}

/// `semver.parse(text)` (strict): trimmed, an optional leading `v`, at most 256 characters.
pub fn parse(text: &str) -> Option<SemVer> {
    if text.encode_utf16().count() > 256 {
        return None;
    }
    let trimmed = whmm_core::js::js_trim(text);
    let body = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let (rest, build) = match body.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (body, None),
    };
    if let Some(build) = build {
        if build.split('.').any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) {
            return None;
        }
    }
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let mut numbers = core.split('.');
    let major = numeric_part(numbers.next()?)?;
    let minor = numeric_part(numbers.next()?)?;
    let patch = numeric_part(numbers.next()?)?;
    if numbers.next().is_some() {
        return None;
    }
    let mut prerelease = Vec::new();
    if let Some(pre) = pre {
        for part in pre.split('.') {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
                return None;
            }
            if part.bytes().all(|byte| byte.is_ascii_digit()) {
                prerelease.push(Identifier::Number(numeric_part(part)?));
            } else {
                prerelease.push(Identifier::Text(part.to_string()));
            }
        }
    }
    Some(SemVer { major, minor, patch, prerelease })
}

pub fn valid(text: &str) -> bool {
    parse(text).is_some()
}

impl SemVer {
    fn compare(&self, other: &SemVer) -> Ordering {
        let main = (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if main != Ordering::Equal {
            return main;
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        for (left, right) in self.prerelease.iter().zip(&other.prerelease) {
            let order = match (left, right) {
                (Identifier::Number(a), Identifier::Number(b)) => a.cmp(b),
                (Identifier::Number(_), Identifier::Text(_)) => Ordering::Less,
                (Identifier::Text(_), Identifier::Number(_)) => Ordering::Greater,
                (Identifier::Text(a), Identifier::Text(b)) => a.as_str().cmp(b.as_str()),
            };
            if order != Ordering::Equal {
                return order;
            }
        }
        self.prerelease.len().cmp(&other.prerelease.len())
    }
}

/// `semver.compare(left, right)` for two valid versions (build metadata is ignored). Invalid text compares equal; the
/// planner only compares versions its manifest validation accepted.
pub fn compare(left: &str, right: &str) -> Ordering {
    match (parse(left), parse(right)) {
        (Some(left), Some(right)) => left.compare(&right),
        _ => Ordering::Equal,
    }
}

/// `semver.gte(left, right)` for two valid versions.
pub fn gte(left: &str, right: &str) -> bool {
    match (parse(left), parse(right)) {
        (Some(left), Some(right)) => left.compare(&right) != Ordering::Less,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_versions() {
        for good in ["1.2.3", " v1.0.0 ", "1.0.0-alpha.1+build", "0.0.0"] {
            assert!(valid(good), "{good}");
        }
        for bad in ["1.2", "01.2.3", "1.2.3.4", "=1.2.3", "1.2.x", "", "1.0.0-", "1.0.0-a..b", "1.0.0+"] {
            assert!(!valid(bad), "{bad}");
        }
        assert!(gte("2.2.0", "2.1.9"));
        assert!(gte("2.2.0", "2.2.0"));
        assert!(!gte("2.2.0", "2.2.1"));
        assert!(gte("2.2.0", "2.2.0-rc.1"));
        assert!(!gte("2.2.0-rc.1", "2.2.0"));
        // build metadata is ignored; prerelease identifiers: numeric < text, shorter set first, numbers numerically
        assert_eq!(compare("1.0.0+a", "1.0.0+b"), Ordering::Equal);
        assert_eq!(compare("1.0.0-alpha", "1.0.0"), Ordering::Less);
        assert_eq!(compare("1.0.0-alpha.1", "1.0.0-alpha"), Ordering::Greater);
        assert_eq!(compare("1.0.0-alpha.2", "1.0.0-alpha.10"), Ordering::Less);
        assert_eq!(compare("1.0.0-1", "1.0.0-a"), Ordering::Less);
        assert_eq!(compare("1.0.0-B", "1.0.0-a"), Ordering::Less);
        assert_eq!(compare("v2.0.0", "1.9.9"), Ordering::Greater);
    }
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn a_version_is_trimmed_like_javascript() {
        assert!(parse("\u{feff}1.0.0 ").is_some());
        assert!(parse("1.0.0\u{85}").is_none());
    }
}
