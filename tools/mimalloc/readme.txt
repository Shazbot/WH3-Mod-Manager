These files are helper tools used by WH3 Mod Manager.

## WHMMMimalloc.dll

An optional memory allocator for Total War: WARHAMMER III: Microsoft's mimalloc 3.6.1 (MIT, see MIMALLOC-LICENSE) and a small bridge. It is only used when "Replace the memory allocator (mimalloc)" is turned on in "Choose optimizations..." and "Optimize game" is on. Both are off by default, and it is never loaded otherwise.

WH3 Mod Manager copies it to <appData>/mimalloc/<hash>/. The launch patch whmm.mimalloc loads it from there on the game's first allocation; no file of the game is changed. If it cannot be loaded, the game keeps its own allocator.

SHA256: f648a82aaaca02053fceb5cbe84ef3564c864636914d22c2f27507e1f187db9b
Source: the src folder here in the WHMM repository, and https://github.com/microsoft/mimalloc at tag v3.6.1 (commit 56dc5eb80145f9a3ba7ca23d47c6a248b9d8586c), unmodified.

## Game updates

The DLL contains no address of the game. The patch finds the game's code by byte patterns; if one no longer matches, the whole patch is skipped with a warning.

## Rebuilding

With Visual Studio's C++ tools, from src:

    powershell -ExecutionPolicy Bypass -File build.ps1 -Mimalloc "<mimalloc 3.6.1 checkout>" -Install

This builds in src/.build and replaces the DLL here. Update the SHA256 above afterwards. Then, from WSL, run the offline check, which runs the game's own allocation code against the DLL without starting the game:

    python3 -B check.py "<path to Warhammer3.exe 9.0.6>"
