/**
 * What the S8-0 fixtures must cover. A tag is attached to a fixture through its `covers` list. The parity test fails when
 * a tag in REQUIRED_TAGS is neither covered by a fixture nor listed in NOT_COVERED (with the reason), and when a tag in
 * NOT_COVERED is covered after all (the list must stay honest).
 *
 * Tag prefixes: `s2.diff-N` = audit section 2 "Every difference" N; `s3.*` = audit section 3 (planner rules);
 * `s6.*` = the `indexNativePatchPack` replica (audit section 6 step 7); `s7.*` = D-NP-SOURCE-PATH; `fn:` = exported function.
 */
export const REQUIRED_TAGS: Record<string, string> = {
  // audit section 2: decoder differences
  "s2.diff-1": "offset order and set: zstd/LZ4 at magic offsets 0,4,1..32; inflate only at 4,0,8,12,16",
  "s2.diff-2": "no magicless zstd step; a skippable-frame magic is not decodable",
  "s2.diff-3":
    "zstd declared size: refused without a size, refused above the bound before decoding, equality afterwards",
  "s2.diff-4": "truncated zstd input",
  "s2.diff-5": "concatenated or trailing zstd frames",
  "s2.diff-6": "the bound is the caller's, not a fixed 256 MiB",
  "s2.diff-7": "LZ4: only the first frame, trailing bytes ignored",
  "s2.diff-8": "LZ4 content size bound",
  "s2.diff-9": "LZ4 legacy, skippable, reserved bits and block-size codes",
  "s2.diff-10": "empty input",
  "s2.diff-11": "error text: structural messages and the 3+3 join",
  "s2.diff-12": "index range checks (safe integers, live file size, stored limit, expected size)",
  "s2.diff-13": "which pack files are opened to read entries",
  "s2.diff-14": "inflate raw and zlib, output bound",
  // audit section 3: discovery
  "s3.disc.manifest-name-match": "manifest names: whmm_patches/ prefix and .wh3patch.json suffix, case-insensitive",
  "s3.disc.separators": "backslash and slash names",
  "s3.disc.leading-slash": "a leading slash or backslash",
  "s3.disc.dup-normalized": "duplicate normalized names in one pack",
  "s3.disc.dup-unicode-lowercase": "non-ASCII toLowerCase duplicates (U+0130)",
  "s3.disc.virtual-path-reject": "traversal and empty component rejects",
  "s3.disc.drive-prefix": "a drive prefix reject",
  "s3.disc.budget-64mib": "the 64 MiB aggregate manifest budget",
  "s3.disc.budget-bound-per-entry": "each manifest read bounded by min(8 MiB, remaining)",
  "s3.disc.cap-4096": "the 4096 candidate cap",
  "s3.disc.invalid-abort": "an invalid manifest aborts (no on_failure, abort, bad value)",
  "s3.disc.invalid-json": "invalid JSON / UTF-8 / duplicate keys",
  "s3.disc.invalid-warn-version": "warn/silent with a valid id and version is kept for selection",
  "s3.disc.invalid-warn-no-version": "warn/silent without a valid version is skipped at discovery",
  "s3.disc.invalid-kept-for-selection": "a kept invalid higher version hides lower versions",
  "s3.disc.compressed": "compressed manifests",
  "s3.disc.terminal-pack": "terminal contributions form a runtime source pack",
  // contributions
  "s3.contrib.stored": "stored contributions",
  "s3.contrib.terminal": "terminal contributions",
  "s3.contrib.duplicate-names": "duplicate contribution names",
  "s3.contrib.stored-size-limit": "stored-size limit 160 MiB + 1 MiB",
  "s3.contrib.aggregate-512": "the aggregate 512 MiB contribution input limit",
  "s3.contrib.invalid-text": "invalid contribution text",
  "s3.contrib.invalid-identity": "contribution identity or fingerprint mismatch",
  "s3.contrib.fallback-identity": "the fallback identity native-patch-flow-contribution and provenance names",
  "s3.contrib.template-conflict": "template identity conflicts",
  "s3.contrib.cap-4096": "more than 4096 contributions",
  "s3.contrib.aggregate-rows": "aggregate input rows over 100000",
  "s3.contrib.aggregate-input-bytes": "aggregate input bytes over 64 MiB",
  "s3.contrib.scalar-conflict": "scalar conflicts",
  "s3.contrib.scalar-merge": "scalar merge, defaults",
  "s3.contrib.table-conflict": "table group conflicts",
  "s3.contrib.table-merge-order": "table merge order (ordinal)",
  "s3.contrib.merged-max-rows": "merged rows over max_rows",
  "s3.contrib.merged-aggregate-row-limit": "merged rows over the aggregate row limit",
  "s3.contrib.empty-merged-drop": "an empty merged table drops the package",
  "s3.contrib.standalone-collision": "collision with a standalone package",
  "s3.contrib.priority-display-join": "priority maximum and display-name join",
  "s3.contrib.source-paths": "distinct provider pack paths",
  "s3.contrib.raw-template-inputs": "raw templateRoot.inputs",
  "s3.contrib.destination-before-policy": "destinations validated before failure policy",
  // selection
  "s3.sel.version": "version selection (SemVer)",
  "s3.sel.priority": "priority at equal versions",
  "s3.sel.path-tiebreak": "path tie-break",
  "s3.sel.win32-case": "win32 case-insensitive same-pack path comparison",
  "s3.sel.build-metadata": "build metadata ignored",
  "s3.sel.sorted-by-id": "result sorted by package id (ordinal)",
  // composition
  "s3.comp.validation-error": "a validationError fails composition",
  "s3.comp.more-than-256": "more than 256 packages",
  "s3.comp.target-hashes": "different target hashes",
  "s3.comp.requires": "requires",
  "s3.comp.conflicts": "conflicts",
  "s3.comp.claims": "shared claims",
  "s3.comp.write-overlap": "module write overlap",
  "s3.comp.payload-total-limit": "declared payload total over 512 MiB",
  // payloads
  "s3.pay.file-embedded": "file blocks from embedded contribution payloads",
  "s3.pay.embedded-mismatch": "embedded payload size mismatch",
  "s3.pay.file-in-pack": "file blocks from the origin pack",
  "s3.pay.file-exactly-one": "exactly one pack entry",
  "s3.pay.file-origin-only": "origin pack only",
  "s3.pay.file-hash": "file hash mismatch",
  "s3.pay.file-size": "file size against the block size",
  "s3.pay.path-escape": "payload path escaping the manifest directory",
  "s3.pay.base64": "Base64 blocks",
  "s3.pay.base64-noncanonical": "non-canonical Base64",
  "s3.pay.base64-invalid": "invalid Base64 (planner text)",
  "s3.pay.base64-schema-rejects": "invalid Base64 rejected by the schema (ajv text)",
  "s3.pay.base64-hash": "Base64 hash mismatch",
  "s3.pay.hex": "hex blocks",
  "s3.pay.hex-hash": "hex hash mismatch",
  "s3.pay.hex-bad-pair": "hex bad pair truncation",
  "s3.pay.zero": "zero-filled blocks",
  "s3.pay.size-mismatch": "block size mismatch",
  "s3.pay.multi-block": "several blocks in manifest order",
  "s3.pay.total-512-load": "the 512 MiB total check inside loadCandidatePayloads",
  // references
  "s3.ref.unknown-block": "unknown block",
  "s3.ref.block-offset": "block offset past the block size",
  "s3.ref.unknown-symbol": "unknown symbol",
  "s3.ref.cycle": "symbol cycle",
  "s3.ref.unknown-signature": "unknown signature",
  "s3.ref.nesting": "address reference nesting over 64",
  "s3.ref.nesting-json-limit": "deeply nested references (the JSON parser limit comes first)",
  "s3.ref.fixup-at": "fixup beyond its block",
  "s3.ref.fixup-write": "fixup write references",
  "s3.ref.overlap": "overlapping fields",
  "s3.ref.parameter-destination": "parameter destinations",
  // parameters
  "s3.param.bool": "bool parameter",
  "s3.param.u32": "u32 bounds",
  "s3.param.i32": "i32 bounds",
  "s3.param.f32-round-even": "f32 rounding to even",
  "s3.param.f32-large": "f32 large finite value",
  "s3.param.ascii-key-dedupe": "ascii_key_list dedupe in declaration order",
  "s3.param.ascii-nonascii": "non-ASCII key (latin1 low byte)",
  "s3.param.table-capacity": "table capacity error",
  "s3.param.table-empty": "table without rows",
  "s3.param.copy-truncation": "copy truncation",
  "s3.param.overrides-own-property": "hasOwnProperty for overrides (ids like toString)",
  "s3.param.symbols-inherited-name": "name in symbols (constructor, toString)",
  // assets
  "s3.asset.winner-priority": "asset winner by effective priority",
  "s3.asset.duplicate": "duplicate normalized asset in a pack",
  "s3.asset.missing": "missing asset",
  "s3.asset.hash-mismatch": "asset hash mismatch",
  "s3.asset.lazy-once": "the effective pack list is computed lazily, once",
  // target
  "s3.target.present-ok": "target hash present and matching",
  "s3.target.absent": "target hash absent: the file is not read",
  "s3.target.mismatch": "target hash mismatch",
  // retry
  "s3.retry.warn-skip": "warn skipped with a notice",
  "s3.retry.silent-skip": "silent skipped with a notice",
  "s3.retry.abort-throw": "abort throws",
  "s3.retry.empty-ids-all": "empty packageIds implicate all packages",
  "s3.retry.error-package-ids": "package ids of NativePatchPackageError",
  "s3.retry.active-package-only": "a plain Error implicates only the active package",
  "s3.retry.fixpoint": "dependency fixpoint",
  "s3.retry.fixpoint-abort": "a dependent with abort throws",
  "s3.retry.notice-order": "notices in package order",
  "s3.retry.all-skipped-undefined": "everything skipped: undefined",
  // pack file order (top risk 1)
  "s3.order.notices": "notice order follows file order",
  "s3.order.error-identity": "the first error in file order is the one reported",
  "s3.order.duplicate": "duplicate detection names the later entry in file order",
  "s3.order.tie": "ties and equal priorities follow file/pack order",
  "s3.order.contributions": "contribution provider order follows file order",
  // index replica (D-NP-INDEX-ERROR)
  "s6.index": "errors from the indexing step",
  "s6.index.missing": "a missing final pack",
  "s6.index.not-a-pack": "a file that is not a pack",
  "s6.index.truncated": "a truncated pack",
  "s6.index.effective": "effective content packs indexed lazily",
  "s6.index.memo": "one object per pack with the maximum priority",
  "s6.hand-index": "hand-made index form",
  // D-NP-SOURCE-PATH
  "s7.source-path": "a terminal contribution path that differs from the enabled pack path",
  // exported functions
  "fn:buildNativePatchLaunchPlan": "buildNativePatchLaunchPlan",
  "fn:readNativePatchPackEntry": "readNativePatchPackEntry",
};

export const NOT_COVERED: Record<string, string> = {
  "s3.disc.drive-prefix":
    "unreachable: a name must start with whmm_patches/ to be a manifest, so a drive prefix can never reach the check",
  "s3.contrib.aggregate-512":
    "needs more than 344 MiB of real contribution bytes (the aggregate counts bytes actually read); the limits are frozen in src",
  "s3.contrib.aggregate-rows":
    "needs more than 100000 input rows (several MB of contribution JSON per fixture); Rust unit tests use the same constant",
  "s3.contrib.aggregate-input-bytes": "needs 64 MiB of contribution inputs",
  "s3.contrib.merged-aggregate-row-limit": "needs more than 100000 merged rows",
  "s3.sel.win32-case":
    "unreachable through startGame: packs are memoized by their lower-cased resolved path, so two pack objects never differ only by case; the manifest-path comparison itself is covered (case-insensitive ordinal)",
  "s3.pay.path-escape":
    "unreachable: the schema/pathValue check rejects any .. component in source.file before resolvePayloadPath runs",
  "s3.pay.base64-invalid":
    "unreachable: the manifest schema (ajv pattern) rejects non-canonical-looking Base64 first; the fixtures pin the ajv text under s3.pay.base64-schema-rejects",
  "s3.pay.hex-bad-pair": "unreachable: the manifest validation rejects odd length and non-hex characters first",
  "s3.pay.total-512-load":
    "unreachable: buildNativePatchLaunchPlan checks the same declared sum (same threshold) before any block is loaded",
  "s3.ref.nesting":
    "unreachable: the JSON parser's nesting limit (about 32 nested relative references) is reached before 65 levels; the fixture records the JSON error",
  "s3.param.ascii-nonascii":
    "unreachable: ascii_key_list keys and table ascii cells are validated as [A-Za-z0-9_.:-] before materialization",
  "s3.param.table-capacity":
    "unreachable: merged rows are bounded by max_rows, which validation keeps at or below the capacity",
  "s3.param.copy-truncation":
    "unreachable: column and key widths are validated against the slot and the destination against the block",
};

/** Exported functions with no fixture of their own, and why. */
export const INDIRECT_FUNCTIONS: Record<string, string> = {
  nativePatchIdentity: "covered through every notice and package error identity of the planner fixtures",
  NativePatchPackageError: "covered through the class, packageIds and packages recorded for every package error",
  skipFailedNativePatches:
    "covered through the retry fixtures (planner retry loop); its direct launch-loop use is step 2",
};

// ---- step 2 (helper protocol) ----------------------------------------------------------------------------------------
Object.assign(REQUIRED_TAGS, {
  "fn:writeNativePatchLaunchFiles": "writeNativePatchLaunchFiles",
  "fn:resolveNativePatchLaunchInvocation": "resolveNativePatchLaunchInvocation",
  "fn:ensureHelperInAppData": "ensureHelperInAppData (through the invocation resolver)",
  "fn:launchNativePatchHelper": "launchNativePatchHelper",
  "fn:launchNativePatchPlan": "launchNativePatchPlan",
  "fn:nativePatchUserMessage": "nativePatchUserMessage",
  "p2.plan-json": "plan.json exact bytes (keys, order, numbers)",
  "p2.plan-json-dropped-keys": "undefined targetSha256 keys dropped, signatures default []",
  "p2.plan-json-hash": "target hash present in plan and package",
  "p2.plan-json-key-order": "integer-like object keys first",
  "p2.plan-json-mutations": "lower-cased hashes, normalized RVA, defaulted scope",
  "p2.plan-json-unicode": "non-ASCII strings and a lone surrogate",
  "p2.to-helper-path": "toHelperPath win32 identity and the linux Z: form",
  "p2.block-size-changed": "Prepared block changed size",
  "p2.run-folder-orphan": "a failed write leaves the run folder (D-NP-ORPHAN)",
  "p2.run-folder-exists": "EEXIST for an existing run folder",
  "p2.payload-names": "payload file names and hashes",
  "p2.invocation": "argv for Windows, protontricks, flatpak and the error texts",
  "p2.ensure-helper": "ensureHelperInAppData cases",
  "p2.life.1": "activated, release_ready, released",
  "p2.life.2": "failure before activation, warn package skipped, second attempt",
  "p2.life.3": "failed with empty failedPackageIds",
  "p2.life.4": "retryable false",
  "p2.life.5": "terminationConfirmed false and failed statuses",
  "p2.life.6": "timeout before activation, cancel acknowledged",
  "p2.life.7": "timeout with no cancel answer (child running or exited)",
  "p2.life.8": "committed release",
  "p2.life.9": "released during the plain cancel wait (D-NP-CANCEL-RELEASED)",
  "p2.life.10": "foreign and empty runId statuses",
  "p2.life.11": "all packages skipped: unpatched",
  "p2.life.12": "write failure midway (D-NP-ORPHAN)",
  "p2.life.13": "missing helper with warn and abort packages",
  "p2.life.cleanup": "the run folder is removed after a start",
  "p2.life.folder-kept": "the run folder is kept when not acknowledged",
  "p2.life.linux-exit": "non-windows launcher exit (D-NP-LINUX-EXIT)",
  "p2.life.cancel-released": "D-NP-CANCEL-RELEASED",
  "p2.life.spawn-error": "a synchronous spawn failure",
  "p2.retry.second-attempt": "a retry in a new run folder",
  "p2.messages": "message tables",
  "p2.file-modes": "file modes of the run folder and payloads",
});
Object.assign(NOT_COVERED, {
  "p2.file-modes":
    "file and folder modes (0o700/0o600) are not observable on Windows: the golden records what stat reports there, and the mode bits are not compared",
});
Object.assign(INDIRECT_FUNCTIONS, {
  cleanupNativePatchLaunchFiles:
    "covered through the run-folder removal of the launchNativePatchPlan fixtures (helper-lifecycle-plan-*)",
  toWinePath:
    "covered through the linux platform plan.json and invocation fixtures (win32-host form: Z: + the resolved Windows path)",
  nativePatchHelperResourcePath:
    "reads process.resourcesPath (Electron) and the repo tools folder; the resource path is injected by every fixture, the packaged lookup is S8-3",
  nativePatchHelperResourceCandidates:
    "returns the Electron resource path and the repo tools path unchanged; the Rust launch selects between them (native_patches.rs tests, nativePatchesNative packaged precedence and development fallback)",
});

// ---- step 3 (templates IPC) ------------------------------------------------------------------------------------------
Object.assign(REQUIRED_TAGS, {
  "s8.templates-ipc": "listNativePatchFlowTemplates",
  "s8.templates.sorted": "templates sorted by path (ordinal), stable",
  "s8.templates.names": "entry name forms (separators, leading slash, case, nesting, compressed)",
  "s8.templates.errors": "per-entry errors with the raw entry name",
  "s8.templates.descriptors": "scalar and table descriptors",
  "s8.templates.unreadable": "an unreadable pack: success false",
  "s8.templates.docs": "the docs example templates",
});
