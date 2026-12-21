# Synthetic flow and overwrite inputs

Use these inputs only in the disposable fixture described in `README.md`. They
are checked-in synthetic pack bytes; no game installation, Workshop pack, or
user data is needed. Copy inputs into a fresh fixture before each trace and
record their SHA-256 hashes with the trace provenance.

## Flow-enabled mod

The validated flow parity case at
`test/fixtures/flowParity/launch-user-flow-options/packs/opt_mod.pack` is a
regression fixture built with a synthetic schema. Its companion `graph.json`
documents the configured values for the two flows: `whmmflows\\named_by_option` saves
`chosen_by_player.pack`, while `whmmflows\\switched_off` is disabled. The
expected flow output is `whmm_flows/chosen_by_player.pack`; the parity golden
is `test/fixtures/flowParity/launch-user-flow-options/golden.json`.

In the launch options JSON, use the fixture mod's absolute path as the key in
`userFlowOptions`. Keep paths rooted under that run's disposable fixture. The
shape is:

```json
{
  "userFlowOptions": {
    "<absolute fixture mod path>": {
      "whmmflows\\named_by_option": {
        "optionValues": { "outname": "chosen_by_player" }
      },
      "whmmflows\\switched_off": { "graphEnabled": false }
    }
  }
}
```

The pinned Electron trace at
`native/target/t6-baseline-reference/run-close-on-play/flow-user-options-trace.json` confirms
that `opt_mod.pack` is accepted in the enabled-mod list, but it does not
generate the expected `whmm_flows/chosen_by_player.pack`. This does not
establish a runnable flow baseline. The parity graph supplies its own schema:
its `land_units_tables` has seven fields
(`key, category, hit_points, damage, speed, is_ranged, cost`), while the
bundled `schema/schema_wh3.json` defines WH3 `land_units_tables` version 54
with a different field layout. The parity corpus therefore cannot be used as
a production-schema launch fixture. No runnable flow+overwrite fixture is
currently identified among these inputs; use the case only for parity tests.

## XML flow after a data overwrite

The original XML probe reached the flow runner and failed because its XML had
no `<components>` element. The corrected
[flow-live-xml-input.json](flow-live-xml-input.json) contains the launch graph
and a synthetic XML file with that element.

Use the permissions pack described below as the base pack. For `pack write`,
take the two `files` entries from the XML fixture and add `"op": "add"` to
each. Write the combined pack to `flow-overwrite.pack`. Place it in the
disposable game’s `data` folder, enable it in the fixture’s saved preset and
`alwaysEnabledModNames`, and pass it as the enabled mod to the recorder.
Use the overwrite payload below with the combined pack’s absolute path as
the key. The enabled preset supplies the same source pack to the flow’s
`allenabledmods` node.

The pinned Electron launch loaded `whmm_overwrites/flow-overwrite.pack`
and `whmm_flows/xml_targets_shared.pack`. The table query verified the
overwrite and the extracted XML contained `<item id="t" n="v" />`.
The same graph also produced identical output without the overwrite. Repeated
launches produced the same bytes and reported flow processing again.

## Pack-data overwrite input

For a successful overwrite, use [t6-permissions.tsv](t6-permissions.tsv).
It has two synthetic rows in `units_custom_battle_permissions_tables` version
11, which the bundled WH3 schema supports.

1. Copy the TSV to the disposable game's
   `data/modding/T6Permissions/db/units_custom_battle_permissions_tables/t6_permissions.tsv`.
   A plain fixture launch writes `whmm_modding/T6Permissions.pack`.
2. Copy the generated pack to a disposable mod source as
   `t6-permissions.pack`. Remove the loose source from the fixture’s modding
   folder so later launches use the copied pack.
3. Include the copy in the recorder's enabled `mods` array. Use this launch
   payload, with the exact absolute mod path as the key.

```json
{
  "packDataOverwrites": {
    "<absolute fixture mod path>": [
      {
        "packFilePath": "db\\units_custom_battle_permissions_tables\\t6_permissions",
        "columnsId": "unit",
        "columnIndices": [2],
        "columnValues": ["t6_fixture_unit_a"],
        "operation": "EDIT",
        "overwriteIndex": 1,
        "overwriteData": true
      }
    ]
  }
}
```

The pinned launch wrote `whmm_overwrites/t6-permissions.pack`, loaded that
copy, and changed `general_unit` to true for `t6_fixture_unit_a`. The two
negative cases use `pfh5-two-tables.pack` with targets
`db/hdr_tables/target` (schema unavailable) and `db/hdr_tables/missing`
(absent entry). Both warned and continued with the original pack.

## Units as generals

Use the same validated permissions pack as the enabled mod and as the
disposable game's `data/db.pack`. Put the tiny synthetic
`test/fixtures/optionPack/wh3-script-logging.pack` at both `data/data.pack`
and `data/data_script.pack`. The pinned launcher reads all three vanilla
pack paths when this option is enabled. Set `isMakeUnitsGeneralsEnabled` to
true and leave `packDataOverwrites` empty.

The pinned option pack passed version 11 validation. For each of the two
input packs, it has the non-general row promoted to general and the original
general row in both states. The queried rows are included in the golden
bundle.

## Offline checks

Before recording a launch trace, check the selected pack hashes against the
manifest and run the existing focused fixture checks from the backend repo:

```sh
yarn test test/overwritePackGoldens.node.test.ts
yarn test test/flowParity.node.test.ts
```

The launch recorder should still be used only with its isolated Electron
instance and fixture-root guards. Do not copy fixture packs into Steam data,
Workshop content, or a real user's WHMM directories.
