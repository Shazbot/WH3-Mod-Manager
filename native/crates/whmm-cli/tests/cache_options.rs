//! Ports `test/cli/cacheOptions.node.test.ts`.
use std::path::PathBuf;
use std::process::Command;

/// A folder of its own with an empty WH3 mod pack and one with one file.
fn workspace(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("whmm-cli-cache-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut index = Vec::new();
    index.extend(3_i32.to_le_bytes());
    index.push(0);
    index.extend(b"one.txt\0");
    let mut bytes = b"PFH5".to_vec();
    for value in [3, 0, 0, 1, index.len() as i32, 0x7fff_ffff] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(index);
    bytes.extend(b"one");
    std::fs::write(root.join("input.pack"), bytes).unwrap();
    root
}

/// Exit code, standard output and the parsed `[cache-stats]` line.
fn run(root: &PathBuf, extra: &[&str]) -> (i32, String, Option<String>) {
    let output = Command::new(env!("CARGO_BIN_EXE_whmm-cli"))
        .args(["pack", "info", "input.pack", "--format", "json"])
        .args(extra)
        .current_dir(root)
        .env("LOCALAPPDATA", root.join("local"))
        .env("XDG_CACHE_HOME", root.join("xdg"))
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let stats = stderr
        .lines()
        .find_map(|line| line.strip_prefix("[cache-stats] "))
        .map(str::to_string);
    let stdout = String::from_utf8(output.stdout).unwrap();
    (output.status.code().unwrap(), stdout, stats)
}

#[test]
fn statistics_go_to_standard_error_and_leave_the_result_alone() {
    let root = workspace("stats");
    let (code, stdout, stats) = run(&root, &["--cache-stats"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("\"fileCount\":1"), "{stdout}");
    assert!(!stdout.contains("cache-stats") && !stdout.contains("memoryLimit"));
    let stats = stats.unwrap();
    assert!(
        stats.starts_with("{\"enabled\":true,\"memoryLimitBytes\":134217728,"),
        "{stats}"
    );
    assert!(stats.contains("\"misses\":{\"packIndexes\":1,"), "{stats}");
    let (_, without, _) = run(&root, &["--no-cache"]);
    assert_eq!(stdout, without);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn no_cache_wins_over_the_other_settings_and_sizes_are_checked() {
    let root = workspace("off");
    let (code, _, stats) = run(
        &root,
        &[
            "--no-cache",
            "--cache-memory-mib",
            "0",
            "--cache-dir",
            "not-created",
            "--cache-stats",
        ],
    );
    assert_eq!(code, 0);
    assert!(stats
        .unwrap()
        .starts_with("{\"enabled\":false,\"memoryLimitBytes\":0,"));
    assert!(!root.join("not-created").exists());

    let (code, stdout, _) = run(&root, &["--cache-memory-mib", "1025"]);
    assert_eq!(code, 2);
    assert!(stdout.contains("INVALID_ARGUMENT"), "{stdout}");
    // Nothing is written to a cache folder.
    let (code, ..) = run(&root, &["--cache-dir", "cache"]);
    assert_eq!(code, 0);
    assert!(!root.join("cache").exists());
    assert!(!root.join("local").exists() && !root.join("xdg").exists());
    let _ = std::fs::remove_dir_all(&root);
}
