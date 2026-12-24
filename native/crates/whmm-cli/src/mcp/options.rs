//! The arguments of `whmm-cli mcp` and the checks made before the server starts, in the order of `server.ts`.
use whmm_automation::cache::{validate_configured_paths, DEFAULT_MEMORY_MIB};
use whmm_automation::policy::FilesystemPolicy;
use whmm_automation::{AutomationError, CancelToken, Code, Result};

use crate::args;

const DEFAULT_MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MIN_MAX_RESPONSE_BYTES: usize = 1024;
const MAX_MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub const HELP: &str = "WH3 Mod Manager headless MCP server

Usage:
  whmm-cli mcp --read-root <directory> [--read-root <directory> ...]
    [--write-root <directory> ...] [--max-response-bytes <1024..1048576>]
    [--cache-dir <directory>] [--whmm-cache-dir <directory>]
    [--cache-memory-mib <1..1024>] [--no-cache] [--cache-stats] [--allow-game-control]

At least one existing read root is required. Writes are denied unless a write root is supplied.
--allow-game-control adds mods_set, game_launch and game_stop, which change WHMM's mod list and start or stop the game.
The server uses JSON-RPC over stdio; keep stdout reserved for protocol messages.
";

#[derive(Debug)]
pub struct Options {
    pub read_roots: Vec<String>,
    pub write_roots: Vec<String>,
    pub max_response_bytes: usize,
    pub cache_dir: Option<String>,
    pub whmm_cache_dir: Option<String>,
    /// `None` with `--no-cache`.
    pub cache_memory_mib: Option<u64>,
    pub cache_stats: bool,
    pub allow_game_control: bool,
    pub help: bool,
}

/// A non-negative integer; `None` when it is not one. Too large for the type counts as the largest.
fn digits(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().unwrap_or(u64::MAX))
}

pub fn parse(arguments: &[String]) -> Result<Options> {
    let args = args::parse_with(
        arguments,
        "read-root write-root max-response-bytes cache-dir whmm-cache-dir cache-memory-mib",
        "no-cache cache-stats allow-game-control help",
    )?;
    if !args.positionals.is_empty() {
        return Err(AutomationError::invalid(format!(
            "Unexpected arguments: {}",
            args.positionals.join(" ")
        )));
    }
    let max_response_bytes = match args.get("max-response-bytes") {
        None => DEFAULT_MAX_RESPONSE_BYTES,
        Some(value) => {
            let value = digits(value).ok_or_else(|| {
                AutomationError::invalid("--max-response-bytes must be an integer")
            })?;
            usize::try_from(value).unwrap_or(usize::MAX)
        }
    };
    if !(MIN_MAX_RESPONSE_BYTES..=MAX_MAX_RESPONSE_BYTES).contains(&max_response_bytes) {
        return Err(AutomationError::invalid(format!(
            "--max-response-bytes must be between {MIN_MAX_RESPONSE_BYTES} and {MAX_MAX_RESPONSE_BYTES}"
        )));
    }
    let cache_memory_mib = match (args.has("no-cache"), args.get("cache-memory-mib")) {
        (true, _) => None,
        (false, None) => Some(DEFAULT_MEMORY_MIB),
        (false, Some(value)) => {
            let value = digits(value).ok_or_else(|| {
                AutomationError::invalid("--cache-memory-mib must be an integer between 1 and 1024")
            })?;
            if !(1..=1024).contains(&value) {
                return Err(AutomationError::invalid(
                    "--cache-memory-mib must be between 1 and 1024",
                ));
            }
            Some(value)
        }
    };
    let roots = |name: &str| args.all(name).map(<[String]>::to_vec).unwrap_or_default();
    Ok(Options {
        read_roots: roots("read-root"),
        write_roots: roots("write-root"),
        max_response_bytes,
        cache_dir: args.get("cache-dir").map(str::to_string),
        whmm_cache_dir: args.get("whmm-cache-dir").map(str::to_string),
        cache_memory_mib,
        cache_stats: args.has("cache-stats"),
        allow_game_control: args.has("allow-game-control"),
        help: args.has("help"),
    })
}

fn canonical_roots(roots: &[String], kind: &str) -> Result<Vec<String>> {
    let policy = FilesystemPolicy::new(None, None, CancelToken::default());
    let mut canonical: Vec<String> = Vec::new();
    for root in roots {
        let resolved = policy.assert_read_path(root)?;
        if !std::fs::metadata(&resolved).is_ok_and(|meta| meta.is_dir()) {
            return Err(AutomationError::new(
                Code::IoAccess,
                format!("--{kind}-root must name an existing directory: {root}"),
            ));
        }
        if !canonical.contains(&resolved) {
            canonical.push(resolved);
        }
    }
    Ok(canonical)
}

impl Options {
    /// With canonical roots, and the cache folders checked against them.
    pub fn validated(mut self) -> Result<Self> {
        if self.read_roots.is_empty() {
            return Err(AutomationError::invalid(
                "At least one --read-root is required",
            ));
        }
        self.read_roots = canonical_roots(&self.read_roots, "read")?;
        self.write_roots = canonical_roots(&self.write_roots, "write")?;
        if self.cache_memory_mib.is_some() {
            validate_configured_paths(
                &self.policy(CancelToken::default()),
                self.cache_dir.as_deref(),
                self.whmm_cache_dir.as_deref(),
            )?;
        }
        Ok(self)
    }

    /// The policy of one request. No write root: every write is denied.
    pub fn policy(&self, cancel: CancelToken) -> FilesystemPolicy {
        FilesystemPolicy::new(
            Some(self.read_roots.clone()),
            Some(self.write_roots.clone()),
            cancel,
        )
    }
}
