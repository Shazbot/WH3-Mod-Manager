# zstd decoder of the `whmm.load.unpacking` package

`blob.dll` is `wh3.c` built with zstd 1.5.6 (unchanged, BSD licence, see `LICENSE`). It is only a container: no imports,
relocations or writable data. `export_game_optimizations.py` copies its code, constants and unwind data into the
manifest and accepts only the tested file (SHA-256 in the exporter). Anything that ships the manifest ships the zstd
licence with it.

The zstd sources are not stored here. To rebuild, take `lib/common`, `lib/decompress`, `lib/zstd.h` and
`lib/zstd_errors.h` of the 1.5.6 release from https://github.com/facebook/zstd/releases/tag/v1.5.6 into `src/` and run
`bash make_blob.sh` (clang in WSL, `link.exe` of Visual Studio 2022; edit the path to it if the version differs). Then
update the SHA-256 in the exporter and run the unpacking fixture and the unwind check again.
