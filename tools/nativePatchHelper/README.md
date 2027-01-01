# Native patch helper

Build the Windows x64 helper from a Visual Studio 2022 x64 developer shell with CMake 3.24 or newer:

```powershell
.\build.ps1
```

The build uses the static MSVC runtime and reproducible compiler/linker flags. It writes `WH3NativePatchHelper.exe` next to this file. The same Windows executable runs directly on Windows and through Protontricks in the Warhammer III Steam prefix.

The startup harness in `harness/` builds an EXE and a companion DLL, then verifies activation before their TLS callbacks and entrypoints. It exercises the normal (not debug) Windows heap, signature scanning, relative address decoding, chained unwind registration, final page protections, and six rejected or cancelled launches. Run it with:

```powershell
.\harness\run.ps1
```

`run.ps1` first runs `SignatureScanTest.exe`, which checks the signature scan (`signature_scan.h`) against a naive search
on buffers. To time the scan against a game executable, pass it the executable and a file with one pattern per line:

```powershell
.\.build\harness-bin\SignatureScanTest.exe <Warhammer3.exe> <patterns.txt>
```

The status file stays protocol 1. From `activated` on, and in `failed` as far as the attempt got, it has an optional
`timings` object with `startupMs`, `scanMs` and `patchMs`.

The harness is synthetic and does not launch Warhammer III or touch game files.
