# Flow execution cache key: what the S7-6 key must cover

Today's key is `buildFlowExecutionSignature` (ipcMainListeners ~3983): `object-hash` (SHA-1) over an object with the
fields below, stored in `flow-execution-cache.bin` (zstd level 1 JSON `{version, byGame}`, `version` 16). The Rust key
is new (v17, SHA-256 over canonical JSON), so the SHA-1 value is **not** pinned anywhere. What is pinned instead is the
entry shape and the output stamp rules (`launch-*` fixtures: `cache.entry` and `cache.checks`).

## Fields today's key already covers (keep all of them)

1. `cacheVersion` (16 -> 17).
2. `game` (`appData.currentGame`).
3. `gamePath` (`|| ""`).
4. `enabledMods`: the launch list (`sortedMods`, after the generated modding-pack replacement), each
   `{path, name, loadOrder | null, size, mtimeMs}` from `fs.stat`, sorted by `path.localeCompare`. The new key must sort
   deterministically without ICU (code point order) and still capture load order through `loadOrder` and `name`.
5. `vanillaPacks`: `gameToVanillaPacksData[game]` (wh3: data.pack, db.pack, data_script.pack only), each
   `{path, size, mtimeMs}`, sorted by path.
6. `userFlowOptions`, keys sorted recursively.
7. `packDataOverwrites`, keys sorted recursively.
8. A failed `stat` of any mod or vanilla pack gives no key at all (flows then run without a cache).

## Gaps the new key must add or consciously accept (audit section 4, K1 to K5)

- **K1 app version.** Flow logic changes with the app.
- **K2 schema stamp.** Flows depend on the DB schema file (`getSchemaForGame`, default table versions): its size and
  mtime (or content hash) belong in the key.
- **K3 packs read through `appData.allMods`** that are not enabled (`packedfiles`, `packfilesdropdown`, the
  `readtsvfrompack` fallback): their identity (path, size, mtime) when a flow names them.
- **K4 the other vanilla packs** `allenabledmods` with Include Base Game hands out (text, xml, lua and ui nodes edit them;
  about 257 packs for wh3) and the `manifest.txt` content that orders them.
- **K5 `appData.enabledMods` versus the launch list.** `allenabledmods`, `buildFlowPackPriority` and the readtsv fallback
  use the UI list; the key uses `sortedMods`. The Rust command is given the launch list explicitly: key on that, and
  decide whether the UI list differs (generated packs, staging).
- K6 (secondary): `appData.moddersPrefix` (Deep Clone), the ONNX runtime and model changes, the current game's schema.
- K8: `FLOW_EXECUTION_CACHE_VERSION` is the only guard for logic changes; the Rust bump to 17 is a one-time miss per game.

## Entry and checks (pinned by the launch goldens, same in Rust)

- Entry: `{signatureHash, createdAt, modsWithFlows: [{path, name}], createdFlowPackFiles: [{fileName, size, mtimeMs}],
  replacedPackPaths?, hasRuntimeNativePatchContributions?}`. With no flow mods the entry is
  `{signatureHash, createdAt, modsWithFlows: [], createdFlowPackFiles: []}`.
- Stamps are taken after every flow write and set-aside move, from `statSync` (a regular file only). A missing or
  non-regular output removes the previous entry (`stamping an output that vanished`).
- `checkCachedFlowOutputs`: not an array -> "the entry has no output stamps"; a stamp with a path in `fileName` or a
  non-finite size or mtime -> "an output stamp is malformed"; missing files win over changed ones ("missing" before
  "changed since they were cached"); a size or mtime that is not strictly equal is "changed". `mtimeMs` must survive a JSON
  round trip exactly (use `serde_json` with float round trip).
- Writes: atomic in Rust (D-ATOMIC); the hit path with `modsWithFlows: []` checks no files; an entry with
  `hasRuntimeNativePatchContributions` always misses; a launch with any failed flow leaves the old entry in place.

## Not covered by the goldens (inside the startGame closure)

The signature construction itself, the hit/miss decision and its log lines (L2, L3), the overwrite copy creation (L1
beyond the substitute map), toasts, and staging cleanup. `test/launchFlowOutputs.node.test.ts` pins the closure's source
text for the addon-off path.
