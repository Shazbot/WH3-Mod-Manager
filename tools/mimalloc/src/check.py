#!/usr/bin/env python3
"""Offline check of the mimalloc launch patch: runs fixture.exe (from build.ps1) on images of Warhammer3.exe 9.0.6 with the
patch and with every launch patch it can be combined with. Nothing of the game is started and the EXE is only read.
Run from WSL with the Python of the exporters (keystone, capstone):

    python3 -B tools/mimalloc/src/check.py <Warhammer3.exe> [build directory]
"""
import base64
import copy
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / "nativePatchPackages"))
import export_load_patches as load
import materialize


def windows(path):
    return subprocess.run(["wslpath", "-w", str(path)], capture_output=True, text=True, check=True).stdout.strip()


def with_path(manifest, path):
    """What `mimalloc_manifest` in launch_packs.rs does at launch."""
    manifest = copy.deepcopy(manifest)
    block = next(item for item in manifest["blocks"] if item["id"] == "dll_path")
    data = path.encode("utf-16-le").ljust(block["size"], b"\0")
    block["source"] = {"base64": base64.b64encode(data).decode(), "sha256": hashlib.sha256(data).hexdigest()}
    return manifest


def loadable(data):
    """Windows only loads an image whose sections follow each other: stretch the added code section up to the data one."""
    data = bytearray(data)
    at = data.index(b".whmmc\0\0", 0, 4096)
    start, following = (struct.unpack_from("<I", data, header + 12)[0] for header in (at, at + 40))
    struct.pack_into("<I", data, at + 8, following - start)
    return data


def main():
    exe = Path(sys.argv[1])
    build = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else HERE / ".build"
    manifests = {path.name.split(".")[0]: (path, json.loads(path.read_text(encoding="utf8")))
                 for path in sorted(load.OUTPUT.glob("*.wh3patch.json"))}
    path, mimalloc = manifests.pop("mimalloc")
    del manifests["ai_small_blocks"]  # replaced by mimalloc
    dll = windows(build / "WHMMMimalloc.dll")
    cases = (("alone", "attached", dll, []), ("with every other patch", "attached", dll, list(manifests.values())),
             ("DLL missing", "stock", dll + ".missing", []))
    failed = 0
    image = build / "patched.exe"
    for name, mode, dll_path, others in cases:
        wanted = [(path, with_path(mimalloc, dll_path)), *others]
        data, applied = materialize.materialize(exe, wanted)
        if len(applied) != len(wanted):
            raise SystemExit(f"{name}: not every patch applied")
        image.write_bytes(loadable(data))
        try:
            done = subprocess.run([str(build / "fixture.exe"), windows(image), mode], cwd="/mnt/c",
                                  capture_output=True, text=True, errors="replace", timeout=300)
        finally:
            image.unlink()
        print(f"{name}: exit {done.returncode}: {(done.stdout + done.stderr).strip()}")
        failed += done.returncode != 0
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
