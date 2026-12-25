//! The command line where the parity corpus does not reach. Ports the applicable cases of
//! `test/cli/{assetUsers,feedback}.node.test.ts`.
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value as J};

/// A folder of its own, removed with the value, holding `input.pack` with one mesh definition and its texture.
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("whmm-cli-commands-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let files: [(&str, &str); 2] = [
            (
                "variantmeshes\\a.variantmeshdefinition",
                "<root><source>textures/a.dds</source></root>",
            ),
            ("textures\\a.dds", "dds"),
        ];
        let mut index = Vec::new();
        for (name, content) in files {
            index.extend((content.len() as i32).to_le_bytes());
            index.push(0);
            index.extend(name.as_bytes());
            index.push(0);
        }
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, files.len() as i32, index.len() as i32, 0x7fff_ffff] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(index);
        for (_, content) in files {
            bytes.extend(content.as_bytes());
        }
        std::fs::write(root.join("input.pack"), bytes).unwrap();
        Workspace(root)
    }

    /// Exit code, standard output and standard error.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        run(&self.0, args)
    }

    fn json(&self, args: &[&str]) -> (J, String) {
        let (code, stdout, stderr) = self.run(args);
        assert_eq!(code, 0, "{stdout}{stderr}");
        (serde_json::from_str(&stdout).unwrap(), stderr)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_whmm-cli"))
        .args(args)
        .current_dir(root)
        .env("LOCALAPPDATA", root.join("cache"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn flags_of_asset_users_override_the_input_file_and_are_range_checked() {
    let work = Workspace::new("users");
    std::fs::write(
        work.0.join("input.json"),
        json!({"maxDepth": 10, "maxNodes": 20, "maxEdges": 30, "maxRoots": 40, "maxWorkNodes": 50,
               "maxWorkEdges": 60, "unitKeys": ["from_json"], "rootGlob": "json/**/*.vmd"})
        .to_string(),
    )
    .unwrap();
    let users = [
        "asset",
        "users",
        "input.pack",
        "textures/a.dds",
        "--format",
        "json",
    ];
    let mut args = users.to_vec();
    args.extend(
        "--input input.json --max-depth 0 --max-nodes 2 --max-edges 3 --max-roots 4".split(' '),
    );
    args.extend("--max-work-nodes 5 --max-work-edges 6 --unit Unit_A --unit LAND_A".split(' '));
    args.extend(["--root-glob", "**/VISUAL*.VMD"]);
    let (result, _) = work.json(&args);
    let coverage = &result["data"]["coverage"];
    assert_eq!(
        coverage["scope"]["unitKeys"],
        json!(["land_a", "unit_a"]),
        "{result}"
    );
    assert_eq!(coverage["scope"]["rootGlob"], "**/visual*.vmd");
    for (budget, value) in [
        ("maxDepth", 0),
        ("maxNodes", 2),
        ("maxEdges", 3),
        ("maxRoots", 4),
        ("maxWorkNodes", 5),
        ("maxWorkEdges", 6),
    ] {
        assert_eq!(coverage["budgets"][budget], value, "{budget}");
    }
    for (flag, value) in [
        ("--max-depth", "33"),
        ("--max-nodes", "0"),
        ("--max-edges", "1.5"),
        ("--max-roots", "10001"),
        ("--max-work-nodes", "1000001"),
        ("--max-work-edges", "5000001"),
    ] {
        let mut args = users.to_vec();
        args.extend([flag, value]);
        let (code, stdout, _) = work.run(&args);
        assert_ne!(code, 0, "{flag} {value}");
        let response: J = serde_json::from_str(&stdout).unwrap();
        assert_eq!(response["ok"], false, "{stdout}");
    }
}

#[test]
fn an_affected_diff_takes_large_budgets_and_keeps_progress_off_the_result() {
    let work = Workspace::new("diff");
    let diff = [
        "pack",
        "diff",
        "input.pack",
        "input.pack",
        "--affected-units",
        "--no-cache",
    ];
    let mut args = diff.to_vec();
    args.extend("--max-edges 500001 --max-scan-sources 7 --progress --format json".split(' '));
    let (result, stderr) = work.json(&args);
    assert_eq!(
        result["data"]["affectedUnits"]["analysis"]["before"]["graph"]["maxEdges"], 500_001,
        "{result}"
    );
    assert!(stderr.contains("[progress]"), "{stderr}");
    let mut args = diff.to_vec();
    args.extend(["--no-progress", "--format", "checklist"]);
    let (code, stdout, stderr) = work.run(&args);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("[progress]"));
    assert!(stdout.contains("0 affected units; complete"), "{stdout}");
    assert_eq!(
        work.run(&["pack", "info", "input.pack", "--format", "checklist"])
            .0,
        2
    );
}

#[test]
fn references_are_kept_on_disk_between_calls_unless_no_cache() {
    let work = Workspace::new("disk");
    std::fs::write(
        work.0.join("input.json"),
        json!({"packPaths": ["input.pack"], "roots": ["variantmeshes/a.variantmeshdefinition"],
               "traversal": "direct"})
        .to_string(),
    )
    .unwrap();
    let args = [
        "asset",
        "resolve",
        "--input",
        "input.json",
        "--cache-stats",
        "--format",
        "json",
    ];
    let stats = |args: &[&str]| -> J {
        let (_, stderr) = work.json(args);
        let line = stderr
            .lines()
            .find_map(|line| line.strip_prefix("[cache-stats] "))
            .unwrap();
        serde_json::from_str(line).unwrap()
    };
    assert!(stats(&args)["visuals"]["sourceParses"].as_u64().unwrap() > 0);
    let warm = stats(&args);
    assert_eq!(warm["visuals"]["sourceParses"], 0, "{warm}");
    assert_eq!(warm["visuals"]["referenceHits"], 1);
    assert!(work
        .0
        .join("cache/wh3mm/headless/visuals/references")
        .is_dir());
    let mut off = args.to_vec();
    off.push("--no-cache");
    assert_eq!(stats(&off)["enabled"], false);
}

#[test]
fn an_unusable_default_cache_is_left_out_and_an_explicit_one_is_refused() {
    let work = Workspace::new("fallback");
    std::fs::create_dir_all(work.0.join("cache")).unwrap();
    std::fs::write(work.0.join("cache/wh3mm"), "not a directory").unwrap();
    let info = ["pack", "info", "input.pack", "--format", "json"];
    let (_, stderr) = work.json(&info);
    assert!(
        stderr.contains("Default disk cache unavailable; using memory cache"),
        "{stderr}"
    );
    let mut explicit = info.to_vec();
    explicit.extend(["--cache-dir", "cache/wh3mm"]);
    assert_eq!(work.run(&explicit).0, 3);
}

#[test]
fn a_path_list_line_is_trimmed_like_javascript() {
    let work = Workspace::new("list-trim");
    std::fs::write(work.0.join("paths.txt"), "textures/a.dds\u{85}\u{a0}\n").unwrap();
    let (result, _) = work.json(&["asset", "users", "input.pack", "--paths-from", "paths.txt", "--format", "json", "--no-cache"]);
    // U+0085 is not whitespace to `trim`, U+00A0 is.
    assert_eq!(result["data"]["targets"][0]["targetPath"], "textures\\a.dds\u{85}", "{result}");
}

#[test]
fn a_path_list_may_have_a_byte_order_mark_and_is_not_overwritten_by_the_report() {
    let work = Workspace::new("list");
    let content = "\u{feff}textures/a.dds\r\n\r\nvariantmeshes/a.variantmeshdefinition\r\n";
    std::fs::write(work.0.join("paths.txt"), content).unwrap();
    let users = [
        "asset",
        "users",
        "input.pack",
        "--paths-from",
        "paths.txt",
        "--format",
        "json",
        "--no-cache",
    ];
    let (result, _) = work.json(&users);
    assert_eq!(result["data"]["totalTargets"], 2, "{result}");
    assert_eq!(
        result["data"]["targets"][0]["targetPath"],
        "textures\\a.dds"
    );
    let mut report = users.to_vec();
    report.extend(["--report", "paths.txt", "--overwrite"]);
    assert_ne!(work.run(&report).0, 0);
    assert_eq!(
        std::fs::read_to_string(work.0.join("paths.txt")).unwrap(),
        content
    );
}
