//! `chooseHighestPriorityVersion` of `planner.ts`.
use std::cmp::Ordering;

use whmm_core::js::cmp_utf16;

use crate::compose::{package_id, package_version};
use crate::discovery::{normalized_virtual_path, Candidate};
use crate::index::path_identity;
use crate::semver;

/// Per package id, the highest version wins; equal versions go to the higher pack priority; equal priority in the same
/// pack goes to the smaller normalised manifest path. The result is sorted by package id (UTF-16 order).
pub fn choose_highest_priority_version(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut winners: Vec<Candidate> = Vec::new();
    for candidate in candidates {
        let id = package_id(&candidate.manifest).to_string();
        let Some(slot) = winners.iter().position(|winner| package_id(&winner.manifest) == id) else {
            winners.push(candidate);
            continue;
        };
        let current = &winners[slot];
        let by_version = semver::compare(package_version(&candidate.manifest), package_version(&current.manifest));
        let replace = by_version == Ordering::Greater
            || (by_version == Ordering::Equal && candidate.pack.priority > current.pack.priority)
            || (by_version == Ordering::Equal
                && candidate.pack.priority == current.pack.priority
                && path_identity(&candidate.pack.path) == path_identity(&current.pack.path)
                && cmp_utf16(&normalized_virtual_path(&candidate.manifest_path), &normalized_virtual_path(&current.manifest_path)) == Ordering::Less);
        if replace {
            winners[slot] = candidate;
        }
    }
    winners.sort_by(|first, second| cmp_utf16(package_id(&first.manifest), package_id(&second.manifest)));
    winners
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use whmm_core::js::cmp_utf16;

    #[test]
    fn ordinal_order_is_by_utf16_code_unit() {
        // U+1F600 is the surrogate pair D83D DE00, which sorts before U+FFFD in UTF-16 (but after it by code point).
        assert_eq!(cmp_utf16("\u{1f600}", "\u{fffd}"), Ordering::Less);
        assert_eq!(cmp_utf16("Z", "a"), Ordering::Less);
        assert_eq!(cmp_utf16("a", "a1"), Ordering::Less);
    }
}
