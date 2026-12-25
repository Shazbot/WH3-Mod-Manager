//! Bounded legacy `searchInsidePacks`: stream each pack's raw bytes and match UTF-8/UTF-16LE windows.
use std::io::Read;

use serde::Deserialize;
use specta::Type;
use whmm_search::matcher::Matcher;

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

const CHUNK_BYTES: usize = 4 * 1024 * 1024;
const OVERLAP_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PackSearchArgs {
    pub search_term: String,
    pub pack_paths: Vec<String>,
}

fn contains_match(units: &[u16], matcher: &Matcher, allow_start: bool, allow_end: bool) -> bool {
    matcher
        .find_constrained(units, 0, allow_start, allow_end)
        .is_some()
}

fn search_window(bytes: &[u8], matcher: &Matcher, allow_start: bool, allow_end: bool) -> bool {
    let utf8: Vec<u16> = String::from_utf8_lossy(bytes).encode_utf16().collect();
    if contains_match(&utf8, matcher, allow_start, allow_end) {
        return true;
    }
    let utf16: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if contains_match(&utf16, matcher, allow_start, allow_end) {
        return true;
    }
    if bytes.len() > 1 {
        let unaligned: Vec<u16> = bytes[1..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if contains_match(&unaligned, matcher, false, allow_end) {
            return true;
        }
    }
    false
}

fn keep_tail_len(window_len: usize) -> usize {
    let kept = OVERLAP_BYTES.min(window_len);
    if (window_len - kept) % 2 == 0 {
        kept
    } else {
        kept.saturating_sub(1)
    }
}

fn file_contains(path: &str, matcher: &Matcher) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0_u8; CHUNK_BYTES];
    let mut tail = Vec::new();
    let mut pending: Option<Vec<u8>> = None;
    let mut first = true;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let chunk = buffer[..count].to_vec();
        if let Some(previous) = pending.take() {
            let mut window = tail;
            window.extend_from_slice(&previous);
            if search_window(&window, matcher, first, false) {
                return Ok(true);
            }
            let keep = keep_tail_len(window.len());
            tail = window[window.len() - keep..].to_vec();
            first = false;
        }
        pending = Some(chunk);
    }
    if let Some(last) = pending {
        let mut window = tail;
        window.extend_from_slice(&last);
        return Ok(search_window(&window, matcher, first, true));
    }
    Ok(contains_match(&[], matcher, true, true))
}

/// Search each raw pack file in input order. Unreadable packs are ignored; duplicate paths keep their first position.
#[specta::specta]
pub async fn pack_search(
    ctx: CommandContext,
    args: PackSearchArgs,
) -> Result<Vec<String>, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let regex = Matcher::new_unbounded(
                &args.search_term.encode_utf16().collect::<Vec<_>>(),
                false,
                true,
            );
            let matcher = if regex.is_valid_regex() {
                regex
            } else {
                Matcher::new_unbounded(
                    &args.search_term.encode_utf16().collect::<Vec<_>>(),
                    false,
                    false,
                )
            };
            if args.search_term.is_empty() {
                let mut seen = std::collections::HashSet::new();
                return Ok(args
                    .pack_paths
                    .into_iter()
                    .filter(|path| seen.insert(path.clone()))
                    .collect());
            }
            let mut seen = std::collections::HashSet::new();
            let mut found = Vec::new();
            for path in args.pack_paths {
                if !seen.insert(path.clone()) {
                    continue;
                }
                if file_contains(&path, &matcher).unwrap_or(false) {
                    found.push(path);
                }
            }
            Ok(found)
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![pack_search]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(query: &str) -> Matcher {
        let regex = Matcher::new_unbounded(&query.encode_utf16().collect::<Vec<_>>(), false, true);
        if regex.is_valid_regex() {
            regex
        } else {
            Matcher::new_unbounded(&query.encode_utf16().collect::<Vec<_>>(), false, false)
        }
    }

    #[test]
    fn recognizes_both_encodings_and_literal_fallback() {
        let root = std::env::temp_dir().join(format!("whmm-pack-search-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("x.pack");
        std::fs::write(&path, b"other\nneed(le\n").unwrap();
        assert!(file_contains(path.to_str().unwrap(), &matcher("need(le")).unwrap());
        let utf16: Vec<u8> = "prefixneedle"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&path, utf16).unwrap();
        assert!(file_contains(path.to_str().unwrap(), &matcher("needle")).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn carries_matches_across_chunk_boundaries_and_honors_whole_file_anchors() {
        let root =
            std::env::temp_dir().join(format!("whmm-pack-search-boundary-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("x.pack");
        let mut bytes = vec![b'x'; CHUNK_BYTES + 2];
        bytes[CHUNK_BYTES - 1..CHUNK_BYTES + 1].copy_from_slice(b"ab");
        *bytes.last_mut().unwrap() = b"y"[0];
        std::fs::write(&path, &bytes).unwrap();
        assert!(file_contains(path.to_str().unwrap(), &matcher("ab")).unwrap());
        assert!(file_contains(path.to_str().unwrap(), &matcher("^x")).unwrap());
        assert!(!file_contains(path.to_str().unwrap(), &matcher("^ab")).unwrap());
        assert!(!file_contains(path.to_str().unwrap(), &matcher("x$")).unwrap());
        assert!(file_contains(path.to_str().unwrap(), &matcher("y$")).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// `packSearch`: the empty term and empty pack cases, and a multi-byte term split across a chunk.
    #[tokio::test]
    async fn empty_terms_and_empty_packs_answer_as_before() {
        let root =
            std::env::temp_dir().join(format!("whmm-pack-search-empty-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let empty = root.join("empty.pack").to_string_lossy().into_owned();
        std::fs::write(&empty, b"").unwrap();
        assert!(!file_contains(&empty, &matcher("needle")).unwrap());
        assert!(file_contains(&empty, &matcher("^$")).unwrap());

        let missing = root.join("missing.pack").to_string_lossy().into_owned();
        let backend = crate::Backend::new("test", std::sync::Arc::new(crate::events::NullSink));
        let search = |term: &str| {
            let (ctx, request) = backend.begin(None).unwrap();
            let args = PackSearchArgs {
                search_term: term.to_owned(),
                pack_paths: vec![empty.clone(), missing.clone(), empty.clone()],
            };
            async move {
                let _request = request;
                pack_search(ctx, args).await.unwrap()
            }
        };
        assert_eq!(search("").await, [empty.clone(), missing.clone()]);
        assert!(search("needle").await.is_empty());

        let split = root.join("split.pack");
        let mut bytes = vec![b'x'; CHUNK_BYTES + 8];
        bytes[CHUNK_BYTES - 1..CHUNK_BYTES + 1].copy_from_slice("é".as_bytes());
        std::fs::write(&split, &bytes).unwrap();
        assert!(file_contains(split.to_str().unwrap(), &matcher("é")).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
