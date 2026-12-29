# Native patch exporters

`export.py` and `export_target_unit_sets.py` generate pack-ready files under the ignored `native-patches/` directory
from the preserved original EXE (9.0.5) and upstream feature code. `export_load_patches.py` and `export_logging.py`
generate tracked manifests of the built-in start options into
`native/crates/whmm-backend/resources/launch-patches/` from the current game EXE (9.0.6). None of them installs patches
or modifies game files.

```sh
python3 -B tools/nativePatchPackages/export.py
python3 -B tools/nativePatchPackages/export_target_unit_sets.py
python3 -B tools/nativePatchPackages/export_load_patches.py [exe]
python3 -B tools/nativePatchPackages/export_logging.py [exe]
```

The first command exports the independent projectile-casting and officer-death packages.

`export_load_patches.py` exports five of the campaign loading packages. Its machine code is assembled from the text in the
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

## Optimize game

`export_game_optimizations.py [exe]` exports fourteen "Optimize game" packages (`ai_fp_check`, `ai_small_blocks`,
`ai_pool_free`, `ai_sorted_lookup`, `ai_text_filter`, `ai_text_compare`, `ai_trade_prices`, `ai_list_erase`,
`load_read_files`, `load_file_mapping`, `load_unpacking`, `load_memory_steps`, `save_affinity`, `mimalloc`) into the same `launch-patches/` directory;
the app adds them to the option pack for "Optimize game" (see `docs/NATIVE_PATCHES.md`). It accepts only the audited 9.0.6 EXE (checked here, not in the manifests), finds code by
signatures made from it, derives every other address from matched instructions, and fails unless all manifests of the
directory resolve together. `zstd/` holds the decoder of the unpacking package (see its README).

`mimalloc` and `ai_small_blocks` replace the same code, so only one of them can be applied; `run.py` below leaves
`mimalloc` out, which has its own check in `tools/mimalloc/src/check.py`. Give `unwind_check.py` one of the two.

`fixtures/` checks them offline; nothing of the game is started and the game folder is only read:

```sh
python3 -B tools/nativePatchPackages/fixtures/run.py <Warhammer3.exe> <work directory>
python3 -B tools/nativePatchPackages/fixtures/read_files.py <Warhammer3.exe> <work directory>
python3 -B tools/nativePatchPackages/fixtures/diplomacy_fast.py
python3 -B tools/nativePatchPackages/fixtures/unwind_check.py <copy of Warhammer3.exe> <work directory> \
    native/crates/whmm-backend/resources/launch-patches/*.wh3patch.json
```

`run.py` (WSL: gcc, libzstd, about 2 GB of free memory) builds one image with all packages and calls the stock and the
patched code of each fix natively, runs deliberately broken builds of the small-block cache that must fail, and prints
the timings. Run it on a new, empty work directory. `unwind_check.py` needs Windows Python: it has Windows' own unwinder
unwind from every instruction of the new code of the optimization and light probe packages.

`read_files.py` builds `read_files_windows.c` with Visual Studio's C++ tools and runs it on Windows: the real view
functions of the stock EXE and of the image with all packages read the game's own packs, so `load.file-mapping` and
`load.read-files` are tested together, also with failing reads, a hard disk, a missing Windows function and threads that
look the functions up at once. `diplomacy_fast.py` tests `launch-patches/load_diplomacy_fast.lua` with the game's own
`force_diplomacy` from the extracted scripts (`wh3dump`) in liblua5.3.

Defaults point to this workspace's supplied WH3 project/game files. See `--help`
for alternate source, original, dependency and output paths.

The exporters use Python Capstone and Keystone. Logging and target unit sets also use GCC and GNU
binutils. The analysis libraries are needed only while exporting. `--analysis-deps` selects their import directory.

Only the generated `.wh3patch.json` files belong under `whmm_patches/` in a mod
pack. Payloads are embedded. Runtime packages use format v2 signatures/relative references and retain
exact expected-byte checks; future game versions can still require an update.

Every exported package uses `on_failure: "warn"` and requires loader 2.1.0.
