# Native patch exporters

`export.py` and `export_target_unit_sets.py` generate pack-ready files under the ignored `native-patches/` directory
from the preserved original EXE (9.0.5) and upstream feature code. `export_load_patches.py` and `export_logging.py`
generate the tracked manifests of the two built-in start options into
`native/crates/whmm-backend/resources/launch-patches/` from the current game EXE (9.0.6). None of them installs patches
or modifies game files.

```sh
python3 -B tools/nativePatchPackages/export.py
python3 -B tools/nativePatchPackages/export_target_unit_sets.py
python3 -B tools/nativePatchPackages/export_load_patches.py [exe]
python3 -B tools/nativePatchPackages/export_logging.py [exe]
```

The first command exports the independent projectile-casting and officer-death packages.

`export_load_patches.py` exports the five campaign loading packages. Its machine code is assembled from the text in the
script; the byte patterns are literal, so a game whose code changed stops the export instead of producing a manifest.

`export_logging.py` compiles `native_logging/logger.c` with GCC and exports `wh3.native-logging`; the manifest requires
the Lua bootstrap `resources/launch-patches/wh3_ext_native_logging.lua`. The function addresses at the top of the script
are only used to form signatures; a new game version needs them found again.

Both built-in exporters resolve their result against the input EXE the way the loader does before writing it
(`materialize.py`, also usable on its own: `python3 -B materialize.py <exe> <output> <manifest>...` writes a patched
copy of the image for offline tests). Re-running them gives identical files with the same compiler and libraries.

`python3 -B tools/nativePatchPackages/test_logging.py` runs the logger of the generated manifest on Linux against Win64
fixtures (`native_logging/fixture.c`) and Lua 5.3; it needs the extracted vanilla scripts (`wh3dump`).

`export_target_unit_sets.py` exports the experimental target-unit template and its editable
flag/unit-set flow into `native-patches/target-unit-sets/`. Pack its
`whmm_patch_templates/` and `whmmflows/` directories together. See the
[flow example](../../docs/examples/target-unit-sets/) for input and executable
requirements. This template uses expected hook-byte checks without a runtime
whole-executable hash requirement.

Defaults point to this workspace's supplied WH3 project/game files. See `--help`
for alternate source, original, dependency and output paths.

The exporters use Python Capstone and Keystone. Logging and target unit sets also use GCC and GNU
binutils. The analysis libraries are needed only while exporting. `--analysis-deps` selects their import directory.

Only the generated `.wh3patch.json` files belong under `whmm_patches/` in a mod
pack. Payloads are embedded. Runtime packages use format v2 signatures/relative references and retain
exact expected-byte checks; future game versions can still require an update.

Every exported package uses `on_failure: "warn"` and requires loader 2.1.0.
